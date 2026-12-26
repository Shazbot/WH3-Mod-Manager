//! The loopback transport of `serve --connect`, used where a named pipe cannot reach the host (Linux, where it runs
//! under Proton). We listen on a random 127.0.0.1 port and put the port and a one-time token into a file only this user
//! can read; the host connects and sends the token before the first frame. Every other connection is dropped.
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::error::CommandError;

const TOKEN_BYTES: usize = 32;
/// The host sends the token at once; this only limits what a stranger can hold open.
const TOKEN_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PENDING_CONNECTIONS: usize = 16;

pub(crate) struct Loopback {
    listener: TcpListener,
    token: String,
    port: u16,
    connect_file: PathBuf,
}

impl Loopback {
    /// Listens and writes the connect file into `folder`.
    pub(crate) async fn bind(folder: &Path) -> Result<Self, CommandError> {
        let failed = |error: io::Error| {
            CommandError::internal(format!(
                "Could not prepare the WH3AssetHost connection: {error}"
            ))
        };
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(failed)?;
        let port = listener.local_addr().map_err(failed)?.port();
        let token = random_token().map_err(failed)?;
        std::fs::create_dir_all(folder).map_err(failed)?;
        let connect_file = folder.join(format!(
            "connect-{}.json",
            whmm_native_patches::helper::host::random_uuid()
        ));
        let loopback = Self {
            listener,
            token,
            port,
            connect_file,
        };
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&loopback.connect_file)
            .map_err(failed)?;
        write!(file, "{{\"port\":{port},\"token\":\"{}\"}}", loopback.token).map_err(failed)?;
        Ok(loopback)
    }

    pub(crate) fn connect_file(&self) -> &Path {
        &self.connect_file
    }

    pub(crate) fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// The first connection that sends the token, until `deadline`. Removes the connect file once it has one.
    pub(crate) async fn accept(
        &self,
        deadline: Instant,
    ) -> io::Result<(OwnedReadHalf, OwnedWriteHalf)> {
        let mut pending: JoinSet<Option<TcpStream>> = JoinSet::new();
        let accepted = async {
            loop {
                tokio::select! {
                    connection = self.listener.accept(), if pending.len() < MAX_PENDING_CONNECTIONS => {
                        let (stream, _) = connection?;
                        pending.spawn(authenticate(stream, self.token.clone()));
                    }
                    Some(checked) = pending.join_next() => {
                        if let Ok(Some(stream)) = checked {
                            return Ok::<_, io::Error>(stream);
                        }
                        log::warn!("Dropped a connection to the WH3AssetHost port that did not send its token.");
                    }
                }
            }
        };
        let stream = tokio::time::timeout_at(deadline, accepted)
            .await
            .map_err(|_| {
                io::Error::new(io::ErrorKind::TimedOut, "The host did not connect in time.")
            })??;
        let _ = std::fs::remove_file(&self.connect_file);
        stream.set_nodelay(true)?;
        Ok(stream.into_split())
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.connect_file);
    }
}

async fn authenticate(mut stream: TcpStream, token: String) -> Option<TcpStream> {
    let mut sent = [0u8; TOKEN_BYTES * 2];
    tokio::time::timeout(TOKEN_TIMEOUT, stream.read_exact(&mut sent))
        .await
        .ok()?
        .ok()?;
    same_token(&sent, token.as_bytes()).then_some(stream)
}

/// Looks at every byte whatever the first difference is, so timing does not tell how much was right.
fn same_token(sent: &[u8], expected: &[u8]) -> bool {
    sent.len() == expected.len()
        && std::hint::black_box(
            sent.iter()
                .zip(expected)
                .fold(0u8, |difference, (a, b)| difference | (a ^ b)),
        ) == 0
}

/// 256 random bits from the system, as hex.
fn random_token() -> io::Result<String> {
    let mut bytes = [0u8; TOKEN_BYTES];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
#[path = "asset_host_loopback_tests.rs"]
mod tests;
