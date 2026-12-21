//! Inert `WH3AssetHost` stand-in for the launch optimizer fixtures (the Rust counterpart of
//! `test/launch-baseline/inert-host/Program.cs`). It answers the version and capability probes and, for an optimize
//! request, copies the source pack to the requested output without parsing it. When `WHMM_INERT_HOST_RECORD` names a
//! file, one JSON line per call is appended to it. Never run it on real data.

use std::env;
use std::fs;
use std::io::Write;
use std::process;

fn record(entry: serde_json::Value) {
    let Ok(path) = env::var("WHMM_INERT_HOST_RECORD") else {
        return;
    };
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{entry}");
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["--version"] => {
            record(serde_json::json!({ "command": "version" }));
            println!("WH3AssetHost 0.6.0+t6-inert output=1 scan=1 check=1");
        }
        ["optimize", "--check-dds"] => {
            record(serde_json::json!({ "command": "check-dds" }));
            println!("{{\"type\":\"result\",\"status\":\"succeeded\"}}");
        }
        ["optimize", "--request", request, ..] => {
            let outcome = (|| -> Result<(String, String), String> {
                let text = fs::read_to_string(request).map_err(|error| error.to_string())?;
                let value: serde_json::Value =
                    serde_json::from_str(&text).map_err(|error| error.to_string())?;
                let source = value["sourcePackPath"]
                    .as_str()
                    .ok_or("request source path missing")?
                    .to_owned();
                let output = value["outputPackPath"]
                    .as_str()
                    .ok_or("request output path missing")?
                    .to_owned();
                if let Some(parent) = std::path::Path::new(&output).parent() {
                    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                fs::copy(&source, &output).map_err(|error| error.to_string())?;
                Ok((source, output))
            })();
            match outcome {
                Ok((source, output)) => {
                    record(
                        serde_json::json!({ "command": "optimize", "sourcePackPath": source, "outputPackPath": output }),
                    );
                    println!("{{\"type\":\"result\",\"status\":\"succeeded\",\"hostVersion\":\"WH3AssetHost 0.6.0+t6-inert\",\"outputVersion\":1,\"summary\":{{}},\"consumerPacks\":[]}}");
                }
                Err(message) => {
                    eprintln!("{message}");
                    println!(
                        "{}",
                        serde_json::json!({ "type": "error", "message": message })
                    );
                    process::exit(1);
                }
            }
        }
        _ => {
            eprintln!(
                "Usage: WH3AssetHost --version | optimize --check-dds | optimize --request <file>"
            );
            process::exit(2);
        }
    }
}
