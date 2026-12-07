use std::{sync::Arc, time::Duration};

use reqwest::{Method, Url};
use serde::{Deserialize, Serialize};

use crate::{
    backend::CommandContext,
    error::CommandError,
    http_lookup::{self, SteamCollectionLookupResult},
    Backend, Command, NullSink,
};

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
struct HttpTestArgs {
    url: String,
    max_bytes: u32,
    timeout_ms: u32,
}

#[derive(Debug, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
struct HttpTestResult {
    status: u16,
    body: String,
}

async fn http_test_command(
    ctx: CommandContext,
    args: HttpTestArgs,
) -> Result<HttpTestResult, CommandError> {
    let url =
        Url::parse(&args.url).map_err(|error| CommandError::invalid_args(error.to_string()))?;
    let (status, body) = http_lookup::request_body(
        &ctx,
        Method::GET,
        url,
        None,
        args.max_bytes as usize,
        Duration::from_millis(args.timeout_ms as u64),
    )
    .await?;
    Ok(HttpTestResult {
        status: status.as_u16(),
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn test_backend() -> Backend {
    Backend::with_commands(
        "http-test",
        Arc::new(NullSink),
        vec![Command::new("http_test", http_test_command)],
    )
}

async fn fixture(
    response: String,
    delay: Duration,
) -> (String, tokio::sync::oneshot::Receiver<()>) {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let _ = accepted_tx.send(());
        let mut request = [0; 2048];
        let _ = stream.read(&mut request).await;
        tokio::time::sleep(delay).await;
        let _ = stream.write_all(response.as_bytes()).await;
    });
    (format!("http://{address}/fixture"), accepted_rx)
}

async fn delayed_body_fixture(status: u16, body: String, delay: Duration) -> String {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0; 2048];
        let _ = stream.read(&mut request).await;
        let headers = format!(
            "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(headers.as_bytes()).await;
        tokio::time::sleep(delay).await;
        let _ = stream.write_all(body.as_bytes()).await;
    });
    format!("http://{address}/delayed-body")
}

fn wire_response(status: u16, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status} Fixture\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[test]
fn steam_collection_fixture_preserves_order_and_string_precision() {
    let html = br#"
      <div class="collectionHeaderContent"><span class="workshopItemTitle">One</span><span class="workshopItemTitle">Two</span></div>
      <div class="collectionItem" id="sharedfile_90071992547409931234"></div>
      <div class="collectionItem" id="sharedfile_7"></div>
    "#;
    let imported = http_lookup::parse_collection_html(html, true).unwrap();
    assert_eq!(
        imported,
        SteamCollectionLookupResult {
            title: "OneTwo".to_owned(),
            mod_ids: vec!["90071992547409931234".to_owned(), "7".to_owned()],
        }
    );
    assert_eq!(
        http_lookup::parse_collection_html(html, false)
            .unwrap()
            .mod_ids,
        Vec::<String>::new()
    );
    let malformed = br#"<div class="collectionItem" id="sharedfile_12x"></div>"#;
    assert_eq!(
        http_lookup::parse_collection_html(malformed, true)
            .unwrap_err()
            .code,
        "INVALID_COLLECTION_ITEM"
    );
}

#[test]
fn redirect_policy_limits_hops_and_keeps_the_https_origin() {
    let original = Url::parse("https://steamcommunity.com/path").unwrap();
    assert!(http_lookup::redirect_allowed(
        &original,
        &Url::parse("https://steamcommunity.com/next").unwrap(),
        4
    ));
    assert!(!http_lookup::redirect_allowed(
        &original,
        &Url::parse("https://steamcommunity.com/next").unwrap(),
        5
    ));
    assert!(!http_lookup::redirect_allowed(
        &original,
        &Url::parse("https://evil.example/next").unwrap(),
        0
    ));
    assert!(!http_lookup::redirect_allowed(
        &original,
        &Url::parse("https://user@steamcommunity.com/next").unwrap(),
        0
    ));
    assert!(!http_lookup::redirect_allowed(
        &original,
        &Url::parse("http://steamcommunity.com/next").unwrap(),
        0
    ));
}

#[tokio::test]
async fn loopback_http_status_body_limit_and_redirect_are_bounded() {
    let response = wire_response(503, "Content-Type: text/plain\r\n", "unavailable");
    let (url, _) = fixture(response, Duration::ZERO).await;
    let result = test_backend()
        .call(
            "http_test",
            &serde_json::json!({"url": url, "maxBytes": 32, "timeoutMs": 1000}).to_string(),
            None,
        )
        .await
        .unwrap();
    let parsed: HttpTestResult = serde_json::from_str(&result).unwrap();
    assert_eq!(parsed.status, 503);
    assert_eq!(parsed.body, "unavailable");

    let response = wire_response(200, "", "body-too-large");
    let (url, _) = fixture(response, Duration::ZERO).await;
    let error = test_backend()
        .call(
            "http_test",
            &serde_json::json!({"url": url, "maxBytes": 3, "timeoutMs": 1000}).to_string(),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "HTTP_BODY_TOO_LARGE");

    let response = wire_response(
        302,
        "Location: https://other.example/target\r\n",
        "redirect",
    );
    let (url, _) = fixture(response, Duration::ZERO).await;
    let result = test_backend()
        .call(
            "http_test",
            &serde_json::json!({"url": url, "maxBytes": 32, "timeoutMs": 1000}).to_string(),
            None,
        )
        .await
        .unwrap();
    let parsed: HttpTestResult = serde_json::from_str(&result).unwrap();
    assert_eq!(parsed.status, 302);
}

#[tokio::test]
async fn loopback_timeout_and_backend_cancellation_stop_body_reads() {
    let url = delayed_body_fixture(200, "slow".to_owned(), Duration::from_millis(200)).await;
    let error = test_backend()
        .call(
            "http_test",
            &serde_json::json!({"url": url, "maxBytes": 32, "timeoutMs": 30}).to_string(),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, "HTTP_REQUEST_FAILED");

    let (url, accepted) = fixture(wire_response(200, "", "never"), Duration::from_secs(2)).await;
    let backend = test_backend();
    let cancel_backend = backend.clone();
    let request = tokio::spawn(async move {
        backend
            .call(
                "http_test",
                &serde_json::json!({"url": url, "maxBytes": 32, "timeoutMs": 5000}).to_string(),
                Some("http-cancel"),
            )
            .await
    });
    accepted.await.unwrap();
    cancel_backend.cancel("http-cancel");
    let error = tokio::time::timeout(Duration::from_secs(1), request)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(error.code, "CANCELLED");
}
