//! `whmm-cli mcp`: the headless operations as MCP tools over stdio. A port of `src/mcp/server.ts` (commit 732f20cb).
//!
//! stdout carries only protocol messages, written by one thread ([`session`]). Messages are read and answered by our
//! own code ([`protocol`]): the answers must have the bytes of the Node server, and the result types of the SDK keep no
//! key order. Tool calls pass through the SDK ([`sdk`]) and run one after another on a thread outside the async
//! runtime ([`worker`]).
mod limit;
mod options;
mod protocol;
mod sdk;
mod session;
mod tools;
mod worker;

use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;

use whmm_automation::{CancelToken, Code};

use crate::signals;
use options::Options;

/// How long running work may take to stop once the server ends.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(10);

pub fn run(arguments: &[String]) -> i32 {
    let started = options::parse(arguments).and_then(|options| match options.help {
        true => Ok(None),
        false => options.validated().map(Some),
    });
    match started {
        Ok(None) => {
            let _ = std::io::stdout().write_all(options::HELP.as_bytes());
            0
        }
        Ok(Some(options)) => serve(options),
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "{error}");
            match error.code {
                Code::IoAccess => 3,
                _ => 2,
            }
        }
    }
}

fn serve(options: Options) -> i32 {
    let signal = CancelToken::default();
    signals::install(signal.clone());
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "INTERNAL: {error}");
            return 1;
        }
    };
    let options = Arc::new(options);
    let session = session::Session::new();
    let writer = session::start_writer(session.clone());
    let worker = worker::start(options.clone(), session.clone());
    let incoming = session::start_reader(options, session.clone(), worker.queue);
    runtime.block_on(async {
        let running = sdk::serve(incoming, session.clone());
        let mut running = std::pin::pin!(running);
        let mut poll = tokio::time::interval(Duration::from_millis(50));
        loop {
            tokio::select! {
                _ = &mut running => break,
                // A signal, the end of the input, or output nobody reads: nothing more will be answered.
                _ = poll.tick() => {
                    if signal.is_cancelled() || session.closing() {
                        break;
                    }
                }
            }
        }
    });
    // Cancelled work removes its temporary files before the process ends.
    session.shut_down();
    let _ = worker.done.recv_timeout(SHUTDOWN_WAIT);
    writer.close(Duration::from_secs(2));
    0
}
