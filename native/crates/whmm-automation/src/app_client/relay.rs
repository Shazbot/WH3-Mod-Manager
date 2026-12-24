//! WSL: the app's Windows pipe is not reachable from Linux sockets, so `powershell.exe` relays each request, and
//! `wslpath` converts paths.
use std::path::Path;
use std::process::Stdio;

use tokio::io::AsyncReadExt as _;
use tokio::process::Command;
use whmm_core::db::{base64_decode, base64_encode};

use super::{internal, unreadable, AppHost, Failure, Link, MAX_REPLY_BYTES};
use crate::error::{AutomationError, Code, Result};

/// `runCommand`: the exit code and what was printed. A cancel drops the future, which kills the child.
async fn run(program: &Path, args: &[&str]) -> Result<(i32, String)> {
    let name = program.to_string_lossy();
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => {
                AutomationError::new(Code::IoAccess, format!("spawn {name} ENOENT"))
            }
            std::io::ErrorKind::PermissionDenied => {
                AutomationError::new(Code::IoAccess, format!("spawn {name} EACCES"))
            }
            _ => internal(format!("spawn {name} {error}")),
        })?;
    let mut printed = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        // Base64 of the largest reply.
        let limit = (MAX_REPLY_BYTES / 3 * 4) as u64;
        stdout
            .take(limit + 1)
            .read_to_end(&mut printed)
            .await
            .map_err(|error| internal(error.to_string()))?;
        if printed.len() as u64 > limit {
            return Err(internal(format!(
                "WHMM sent a reply larger than {} MiB",
                MAX_REPLY_BYTES / (1024 * 1024)
            )));
        }
    }
    let status = child
        .wait()
        .await
        .map_err(|error| internal(error.to_string()))?;
    let code = status
        .code()
        .ok_or_else(|| internal(format!("Command failed: {name} was ended by a signal")))?;
    Ok((code, String::from_utf8_lossy(&printed).into_owned()))
}

async fn powershell(host: &AppHost, script: &str) -> Result<(i32, String)> {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut encoded = String::new();
    base64_encode(&bytes, &mut encoded);
    let args = [
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-EncodedCommand",
        &encoded,
    ];
    run(&host.powershell, &args).await
}

/// Exit 3: no pipe. Exit 4: the app hung up. The pipe name must match `pipe_name`. The request is in the script only as
/// base64.
fn exchange_script(line: &str) -> String {
    let mut request = String::new();
    base64_encode(line.as_bytes(), &mut request);
    [
        "$ErrorActionPreference='Stop'",
        "$name='wh3mm-control-'+$env:USERNAME.ToLower()",
        "$pipe=New-Object System.IO.Pipes.NamedPipeClientStream('.',$name,[System.IO.Pipes.PipeDirection]::InOut)",
        "try { $pipe.Connect(1000) } catch { exit 3 }",
        "$enc=New-Object System.Text.UTF8Encoding($false)",
        "$writer=New-Object System.IO.StreamWriter($pipe,$enc); $writer.AutoFlush=$true",
        "$reader=New-Object System.IO.StreamReader($pipe,$enc)",
        &format!("$writer.WriteLine($enc.GetString([Convert]::FromBase64String('{request}')))"),
        "$response=$reader.ReadLine()",
        "if ($null -eq $response) { exit 4 }",
        "[Console]::Out.Write([Convert]::ToBase64String($enc.GetBytes($response)))",
    ]
    .join("\n")
}

pub(super) async fn exchange(host: &AppHost, line: &str) -> std::result::Result<Vec<u8>, Failure> {
    let (code, printed) = powershell(host, &exchange_script(line)).await?;
    match code {
        0 => Ok(base64_decode(printed.trim()).map_err(|_| unreadable())?),
        3 => Err(Failure::NotRunning),
        4 => Err(internal("WHMM closed the connection without answering").into()),
        _ => Err(AutomationError::new(
            Code::IoAccess,
            format!("Could not reach WHMM through powershell.exe (exit {code})"),
        )
        .into()),
    }
}

/// `X:\`, `X:/` or `\\`.
fn is_windows_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    value.starts_with(r"\\")
        || (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'))
}

/// A Windows path as this system sees it: converted under WSL, else unchanged.
pub(super) async fn to_local_path(host: &AppHost, value: &str) -> Result<String> {
    if !matches!(host.link, Link::WindowsRelay) || !is_windows_path(value) {
        return Ok(value.to_string());
    }
    let (code, printed) = run(&host.wslpath, &["-u", "--", value]).await?;
    if code != 0 {
        return Err(AutomationError::new(
            Code::IoAccess,
            format!("Could not convert the Windows path: {value}"),
        ));
    }
    Ok(printed.trim().to_string())
}

/// `%APPDATA%` of the Windows user, as a Windows path.
pub(super) async fn windows_app_data(host: &AppHost) -> Result<Option<String>> {
    let (code, printed) = powershell(
        host,
        "[Console]::Out.Write([Environment]::GetFolderPath('ApplicationData'))",
    )
    .await?;
    Ok(Some(printed.trim().to_string()).filter(|folder| code == 0 && !folder.is_empty()))
}

/// The inside of a single-quoted PowerShell string. PowerShell ends such a string at the typographic quotes too, and
/// takes each of them doubled as itself.
fn quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out
}

/// `Start-Process` detaches the app from this WSL process.
pub(super) async fn start_app(host: &AppHost, executable: &str) -> Result<()> {
    let (_, printed) = run(&host.wslpath, &["-w", "--", executable]).await?;
    let script = format!("Start-Process -FilePath '{}'", quoted(printed.trim()));
    let (code, _) = powershell(host, &script).await?;
    if code != 0 {
        return Err(AutomationError::new(
            Code::IoAccess,
            format!("Could not start WHMM: {executable}"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quote_in_a_path_cannot_end_the_string() {
        assert_eq!(quoted(r"C:\Tom's\wh3mm.exe"), r"C:\Tom''s\wh3mm.exe");
        assert_eq!(quoted("a\u{2019}; calc #"), "a\u{2019}\u{2019}; calc #");
        assert_eq!(quoted("''"), "''''");
    }

    #[test]
    fn only_windows_paths_are_converted() {
        for path in [r"C:\a", "c:/a", r"\\server\share"] {
            assert!(is_windows_path(path), "{path}");
        }
        for path in ["/mnt/c/a", "C:", "relative", "1:/a"] {
            assert!(!is_windows_path(path), "{path}");
        }
    }

    #[test]
    fn the_request_is_in_the_script_only_as_base64() {
        let script = exchange_script("{\"preset\":\"'; calc #\"}");
        assert!(!script.contains("calc"));
        assert!(script.contains("FromBase64String('"));
    }
}
