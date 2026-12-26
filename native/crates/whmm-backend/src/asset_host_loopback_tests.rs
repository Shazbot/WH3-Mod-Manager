use tokio::io::AsyncWriteExt;

use super::*;

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!(
            "whmm-loopback-{}",
            whmm_native_patches::helper::host::random_uuid()
        )))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn deadline(milliseconds: u64) -> Instant {
    Instant::now() + Duration::from_millis(milliseconds)
}

#[tokio::test]
async fn the_connect_file_is_private_and_goes_with_the_listener() {
    use std::os::unix::fs::PermissionsExt;

    let folder = Folder::new();
    let loopback = Loopback::bind(&folder.0).await.unwrap();
    let file = loopback.connect_file().to_path_buf();

    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let expected = format!(
        "{{\"port\":{},\"token\":\"{}\"}}",
        loopback.port, loopback.token
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), expected);
    assert_eq!(loopback.token.len(), TOKEN_BYTES * 2);
    assert!(loopback.token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    drop(loopback);
    assert!(!file.exists());
}

#[tokio::test]
async fn only_the_connection_that_sends_the_token_is_accepted() {
    let folder = Folder::new();
    let loopback = Loopback::bind(&folder.0).await.unwrap();
    let (address, token) = (loopback.address(), loopback.token.clone());
    let client = tokio::spawn(async move {
        // One that says nothing and stays, one with a wrong token, one that hangs up, then the host.
        let silent = TcpStream::connect(&address).await.unwrap();
        let mut wrong = TcpStream::connect(&address).await.unwrap();
        wrong
            .write_all("0".repeat(TOKEN_BYTES * 2).as_bytes())
            .await
            .unwrap();
        drop(TcpStream::connect(&address).await.unwrap());
        let mut host = TcpStream::connect(&address).await.unwrap();
        host.write_all(format!("{token}first frame").as_bytes())
            .await
            .unwrap();
        let mut dropped = Vec::new();
        // Closed or reset, never answered.
        let _ = wrong.read_to_end(&mut dropped).await;
        assert!(dropped.is_empty());
        (silent, host)
    });

    let (mut reader, _writer) = loopback.accept(deadline(4000)).await.unwrap();
    let mut frame = [0u8; 11];
    reader.read_exact(&mut frame).await.unwrap();

    assert_eq!(&frame, b"first frame");
    assert!(!loopback.connect_file().exists());
    client.await.unwrap();
}

#[tokio::test]
async fn without_the_token_the_deadline_ends_the_wait() {
    let folder = Folder::new();
    let loopback = Loopback::bind(&folder.0).await.unwrap();
    let _silent = TcpStream::connect(loopback.address()).await.unwrap();

    let error = loopback.accept(deadline(100)).await.unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
}
