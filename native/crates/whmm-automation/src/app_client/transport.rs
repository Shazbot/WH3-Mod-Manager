//! The local pipe or socket: connect, send one line, read one line.
use std::io;

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

use super::{internal, Failure, MAX_REPLY_BYTES};
use crate::error::{AutomationError, Code};

/// Node's text for a socket error, with `automationErrorFromUnknown`'s code.
fn socket_error(error: &io::Error, call: &str, target: &str) -> Failure {
    let (code, name) = match error.kind() {
        io::ErrorKind::PermissionDenied if cfg!(windows) => (Code::IoAccess, "EPERM"),
        io::ErrorKind::PermissionDenied => (Code::IoAccess, "EACCES"),
        io::ErrorKind::ConnectionReset => (Code::Internal, "ECONNRESET"),
        io::ErrorKind::BrokenPipe => (Code::Internal, "EPIPE"),
        _ => {
            return Failure::Error(internal(format!("{call} {error}{target}")));
        }
    };
    Failure::Error(AutomationError::new(code, format!("{call} {name}{target}")))
}

#[cfg(unix)]
async fn connect(endpoint: &str) -> Result<tokio::net::UnixStream, Failure> {
    match tokio::net::UnixStream::connect(endpoint).await {
        Ok(stream) => Ok(stream),
        // No socket file, or one that a crashed app left behind.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            Err(Failure::NotRunning)
        }
        Err(error) => Err(socket_error(&error, "connect", &format!(" {endpoint}"))),
    }
}

#[cfg(windows)]
async fn connect(
    endpoint: &str,
) -> Result<tokio::net::windows::named_pipe::NamedPipeClient, Failure> {
    use std::time::{Duration, Instant};
    use tokio::net::windows::named_pipe::ClientOptions;

    /// The server may identify this user, not act as them.
    const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
    const ERROR_PIPE_BUSY: i32 = 231;

    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        // Tokio adds SECURITY_SQOS_PRESENT, without which the level is ignored.
        let opened = ClientOptions::new()
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(endpoint);
        match opened {
            Ok(client) => return Ok(client),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(Failure::NotRunning)
            }
            // Every instance is taken: the app is running.
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                if Instant::now() >= deadline {
                    return Err(Failure::Error(AutomationError::new(
                        Code::IoAccess,
                        "WHMM's control pipe stayed busy",
                    )));
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(error) => {
                return Err(socket_error(&error, "connect", &format!(" {endpoint}")));
            }
        }
    }
}

/// The reply up to its newline.
async fn converse(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    line: &str,
    limit: usize,
) -> Result<Vec<u8>, Failure> {
    stream
        .write_all(format!("{line}\n").as_bytes())
        .await
        .map_err(|error| socket_error(&error, "write", ""))?;
    let mut reply = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let read = match stream.read(&mut chunk).await {
            Ok(read) => read,
            // How a Windows pipe says that the other end closed.
            Err(error) if cfg!(windows) && error.kind() == io::ErrorKind::BrokenPipe => 0,
            Err(error) => return Err(socket_error(&error, "read", "")),
        };
        if read == 0 {
            return Err(Failure::Error(internal(
                "WHMM closed the connection without answering",
            )));
        }
        let newline = chunk[..read].iter().position(|byte| *byte == b'\n');
        let wanted = newline.unwrap_or(read);
        if reply.len() + wanted > limit {
            return Err(Failure::Error(internal(format!(
                "WHMM sent a reply larger than {} MiB",
                limit / (1024 * 1024)
            ))));
        }
        reply.extend_from_slice(&chunk[..wanted]);
        if newline.is_some() {
            return Ok(reply);
        }
    }
}

pub(super) async fn exchange(endpoint: &str, line: &str) -> Result<Vec<u8>, Failure> {
    converse(connect(endpoint).await?, line, MAX_REPLY_BYTES).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_reply_over_the_limit_is_refused_without_waiting_for_its_end() {
        let (client, mut server) = tokio::io::duplex(4 * 1024 * 1024);
        server
            .write_all(&vec![b'x'; 3 * 1024 * 1024])
            .await
            .unwrap();
        let Err(Failure::Error(error)) = converse(client, "{}", 1024 * 1024).await else {
            panic!("the reply was taken");
        };
        assert_eq!(error.code, Code::Internal);
        assert_eq!(error.message, "WHMM sent a reply larger than 1 MiB");
    }
}
