use super::*;
use std::sync::atomic::AtomicUsize;
use tokio::io::{duplex, DuplexStream, ReadHalf, WriteHalf};

const LONG: Duration = Duration::from_secs(30);

/// The fake host: the other end of the duplex pipe.
struct Host {
    reader: ReadHalf<DuplexStream>,
    writer: WriteHalf<DuplexStream>,
    decoder: FrameDecoder,
    queued: std::collections::VecDeque<String>,
}

impl Host {
    /// Next frame the client sent, parsed.
    async fn next(&mut self) -> serde_json::Value {
        serde_json::from_str(&self.next_raw().await).unwrap()
    }
    async fn next_raw(&mut self) -> String {
        loop {
            if let Some(frame) = self.queued.pop_front() {
                return frame;
            }
            let mut buf = [0u8; 4096];
            let n = tokio::time::timeout(Duration::from_secs(5), self.reader.read(&mut buf)).await.expect("host read").unwrap();
            assert!(n > 0, "client closed the pipe");
            self.queued.extend(self.decoder.push(&buf[..n]).unwrap());
        }
    }
    async fn send_raw(&mut self, json: &str) {
        self.writer.write_all(&encode_frame(json).unwrap()).await.unwrap();
        self.writer.flush().await.unwrap();
    }
    async fn send(&mut self, value: serde_json::Value) {
        self.send_raw(&value.to_string()).await;
    }
    async fn reply(&mut self, request: &serde_json::Value, result: serde_json::Value) {
        self.send(serde_json::json!({
            "protocolVersion": 1, "requestId": request["requestId"], "success": true,
            "command": request["command"], "result": result, "error": null
        }))
        .await;
    }
    async fn send_bytes(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).await.unwrap();
        self.writer.flush().await.unwrap();
    }
    /// Closes the host's side (EOF for the client).
    fn hang_up(self) {
        drop(self);
    }
}

fn start() -> (Session, Host, Arc<Mutex<Vec<String>>>) {
    let decisions = Arc::new(Mutex::new(Vec::new()));
    let sink = decisions.clone();
    let (client, host) = duplex(1 << 20);
    let (client_reader, client_writer) = tokio::io::split(client);
    let (host_reader, host_writer) = tokio::io::split(host);
    let session = Session::new(
        client_reader,
        client_writer,
        SessionOptions { on_decision: Arc::new(move |json| sink.lock().unwrap().push(json)), end_grace: Duration::ZERO },
    );
    (session, Host { reader: host_reader, writer: host_writer, decoder: FrameDecoder::new(), queued: Default::default() }, decisions)
}

fn hello_result(capabilities: &[&str], version: u64) -> serde_json::Value {
    serde_json::json!({"hostVersion": "test-host", "protocolVersion": version, "capabilities": capabilities, "maxFrameBytes": 8388608})
}

fn assert_err(result: Result<String, CommandError>, code: &str, message: &str) {
    let error = result.expect_err("expected an error");
    assert_eq!((error.code.as_str(), error.message.as_str()), (code, message));
}

/// Spawns a request and returns its join handle plus the request the host received.
async fn issue(session: &Session, host: &mut Host, command: &str, fields: &str) -> (tokio::task::JoinHandle<Reply>, serde_json::Value) {
    let s = session.clone();
    let (command, fields) = (command.to_string(), fields.to_string());
    let handle = tokio::spawn(async move { s.request(&command, &fields, LONG).await });
    let request = host.next().await;
    (handle, request)
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(50)).await;
}

// ---- correlation ------------------------------------------------------------------------------------------------

// "correlates concurrent responses by requestId even when they arrive out of order"
#[tokio::test]
async fn correlates_concurrent_responses_by_request_id_even_when_they_arrive_out_of_order() {
    let (session, mut host, _) = start();
    let (first, first_request) = issue(&session, &mut host, "getAnimationCatalog", r#"{"assetPath":"a"}"#).await;
    let (second, second_request) = issue(&session, &mut host, "getAnimationCatalog", r#"{"assetPath":"b"}"#).await;
    assert_eq!((first_request["requestId"].as_str(), second_request["requestId"].as_str()), (Some("1"), Some("2")));
    host.reply(&second_request, serde_json::json!({"value": "second"})).await;
    host.reply(&first_request, serde_json::json!({"value": "first"})).await;
    let second: serde_json::Value = serde_json::from_str(&second.await.unwrap().unwrap()).unwrap();
    let first: serde_json::Value = serde_json::from_str(&first.await.unwrap().unwrap()).unwrap();
    assert_eq!(first["result"]["value"], "first");
    assert_eq!(second["result"]["value"], "second");
    session.dispose();
}

// ---- envelope and fields ----------------------------------------------------------------------------------------

// "sends initialize, getAnimationCatalog and exportModel with canonical fields and defaults" (envelope part)
#[tokio::test]
async fn envelope_is_protocol_version_request_id_command_then_the_given_members_in_order() {
    let (session, mut host, _) = start();
    let s = session.clone();
    let task = tokio::spawn(async move {
        s.request("initialize", r#"  { "packPaths" : ["a.pack"], "outputRoot":"C:\\cache" }  "#, LONG).await
    });
    let raw = host.next_raw().await;
    assert_eq!(raw, r#"{"protocolVersion":1,"requestId":"1","command":"initialize","packPaths" : ["a.pack"], "outputRoot":"C:\\cache"}"#);
    let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["outputRoot"], "C:\\cache");
    session.dispose();
    let _ = task.await;
}

#[tokio::test]
async fn an_empty_fields_object_gives_the_envelope_alone() {
    let (session, mut host, _) = start();
    for fields in ["{}", " { } "] {
        let s = session.clone();
        let fields = fields.to_string();
        let task = tokio::spawn(async move { s.request("shutdown", &fields, LONG).await });
        let raw = host.next_raw().await;
        assert!(raw.starts_with(r#"{"protocolVersion":1,"requestId":""#) && raw.ends_with(r#""command":"shutdown"}"#), "{raw}");
        task.abort();
    }
    session.dispose();
}

#[tokio::test]
async fn fields_json_with_reserved_keys_or_a_non_object_is_refused_before_anything_is_sent() {
    let (session, mut host, _) = start();
    for (fields, expect) in [
        (r#"{"protocolVersion":2}"#, "fieldsJson must not contain 'protocolVersion'."),
        (r#"{"a":1,"requestId":"x"}"#, "fieldsJson must not contain 'requestId'."),
        (r#"{"command":"x"}"#, "fieldsJson must not contain 'command'."),
        (r#"{"comm\u0061nd":"x"}"#, "fieldsJson must not contain 'command'."),
        ("[]", "fieldsJson must be a JSON object."),
        ("1", "fieldsJson must be a JSON object."),
        ("null", "fieldsJson must be a JSON object."),
    ] {
        let error = session.request("initialize", fields, LONG).await.unwrap_err();
        assert_eq!((error.code.as_str(), error.message.as_str()), ("INVALID_ARGS", expect), "{fields}");
    }
    let error = session.request("initialize", "{", LONG).await.unwrap_err();
    assert_eq!(error.code, "INVALID_ARGS");
    // Nothing was written and no request id was consumed.
    let (task, request) = issue(&session, &mut host, "hello", "{}").await;
    assert_eq!(request["requestId"], "1");
    task.abort();
    session.dispose();
}

#[tokio::test]
async fn nested_reserved_key_names_are_allowed() {
    let (session, mut host, _) = start();
    let (task, request) = issue(&session, &mut host, "exportModel", r#"{"items":[{"command":"x","requestId":"y"}]}"#).await;
    assert_eq!(request["items"][0]["requestId"], "y");
    task.abort();
    session.dispose();
}

// "rejects values whose JSON representation exceeds the protocol limit" (request side): an 8 MiB request is refused
// with FrameTooLarge and, as in TypeScript, the request id was already consumed.
#[tokio::test]
async fn an_oversized_request_is_a_frame_too_large_rejection() {
    let (session, mut host, _) = start();
    let big = format!(r#"{{"blob":"{}"}}"#, "x".repeat(crate::asset_host_frame::MAX_FRAME_BYTES));
    assert_err(session.request("initialize", &big, LONG).await, "FrameTooLarge", "The frame payload exceeds the 8388608-byte limit.");
    let (task, request) = issue(&session, &mut host, "hello", "{}").await;
    assert_eq!(request["requestId"], "2");
    task.abort();
    session.dispose();
}

const EMPTY_ID_ERROR: &str = r#"{"protocolVersion":1,"requestId":"","success":false,"command":null,"result":null,"error":{"code":"MalformedRequest","message":"The request was not valid JSON.","details":"d"}}"#;

/// S16 bug fix 1: with the option on, an unattributable host error frame completes the oldest pending request with the
/// raw payload (so the remote-error mapping reports the host's own code and message) and leaves the others alone.
#[tokio::test]
async fn an_empty_request_id_error_frame_fails_the_oldest_pending_request_when_enabled() {
    let (session, mut host, _) = start();
    session.fail_oldest_on_empty_request_id();
    let (first, first_request) = issue(&session, &mut host, "exportModel", "{}").await;
    let (second, second_request) = issue(&session, &mut host, "exportModel", "{}").await;
    assert_eq!((first_request["requestId"].as_str(), second_request["requestId"].as_str()), (Some("1"), Some("2")));
    host.send_raw(EMPTY_ID_ERROR).await;
    assert_eq!(first.await.unwrap().unwrap(), EMPTY_ID_ERROR);
    settle().await;
    assert!(!second.is_finished() && session.is_connected());
    host.reply(&second_request, serde_json::json!({"value": "second"})).await;
    assert!(second.await.unwrap().is_ok());
    session.dispose();
}

/// The oldest is the lowest id, also past 9 (ids are compared as numbers, not text).
#[tokio::test]
async fn the_oldest_pending_request_is_chosen_by_numeric_id() {
    let (session, mut host, _) = start();
    session.fail_oldest_on_empty_request_id();
    let mut tasks = Vec::new();
    for _ in 0..11 {
        tasks.push(issue(&session, &mut host, "getAnimationCatalog", r#"{"assetPath":"a"}"#).await);
    }
    // Request 2 ends first, so the oldest left is 1; then 1 goes, and the next oldest must be 3 (not 10 or 11).
    host.reply(&tasks[1].1, serde_json::json!({})).await;
    host.send_raw(EMPTY_ID_ERROR).await;
    host.send_raw(EMPTY_ID_ERROR).await;
    settle().await;
    let finished: Vec<bool> = tasks.iter().map(|(task, _)| task.is_finished()).collect();
    assert_eq!(finished, [true, true, true, false, false, false, false, false, false, false, false]);
    session.dispose();
}

#[tokio::test]
async fn an_empty_request_id_error_frame_with_nothing_pending_or_with_success_is_dropped() {
    let (session, mut host, _) = start();
    session.fail_oldest_on_empty_request_id();
    host.send_raw(EMPTY_ID_ERROR).await;
    settle().await;
    assert!(session.is_connected());
    let (task, request) = issue(&session, &mut host, "hello", "{}").await;
    host.send_raw(r#"{"protocolVersion":1,"requestId":"","success":true,"result":{}}"#).await;
    settle().await;
    assert!(!task.is_finished() && session.is_connected());
    host.reply(&request, hello_result(&REQUIRED_CAPABILITIES, 1)).await;
    assert!(task.await.unwrap().is_ok());
    session.dispose();
}

/// A frame with an empty id and `success:false` but a wrong protocol version still completes the oldest request (raw).
#[tokio::test]
async fn the_empty_id_fix_ignores_the_frames_protocol_version() {
    let (session, mut host, _) = start();
    session.fail_oldest_on_empty_request_id();
    let (task, _) = issue(&session, &mut host, "exportModel", "{}").await;
    let raw = r#"{"protocolVersion":2,"requestId":"","success":false,"error":{"code":"X","message":"m"}}"#;
    host.send_raw(raw).await;
    assert_eq!(task.await.unwrap().unwrap(), raw);
    session.dispose();
}

#[test]
fn parse_decision_request_reads_the_manager_facing_fields() {
    let frame = r#"{"protocolVersion":1.0,"requestId":"d\u00e91","command":"decisionRequest","decisionType":"missingSkeleton","skeletonName":"sk","message":"m"}"#;
    let parsed = parse_decision_request(frame).unwrap();
    assert_eq!((parsed.request_id.as_str(), parsed.skeleton_name.as_str(), parsed.message.as_deref()), ("d\u{e9}1", "sk", Some("m")));
    let no_message = r#"{"protocolVersion":1,"requestId":"d","command":"decisionRequest","decisionType":"missingSkeleton","skeletonName":"","message":5}"#;
    assert_eq!(parse_decision_request(no_message).unwrap().message, None);
    assert!(parse_decision_request(r#"{"protocolVersion":1,"requestId":"","command":"decisionRequest","decisionType":"missingSkeleton","skeletonName":"s"}"#).is_none());
    assert!(parse_decision_request("[]").is_none());
}

// ---- responses --------------------------------------------------------------------------------------------------

// "preserves host error code, details, request id, command and result": success:false returns the raw payload.
#[tokio::test]
async fn a_success_false_response_is_returned_as_the_raw_payload() {
    let (session, mut host, _) = start();
    let (task, request) = issue(&session, &mut host, "exportModel", "{}").await;
    let raw = r#"{"protocolVersion":1,"requestId":"1","success":false,"command":"exportModel","result":{"errors":[{"code":"AssetNotFound"}]},"error":{"code":"AssetNotFound","message":"missing","details":"d"}}"#;
    assert_eq!(request["requestId"], "1");
    host.send_raw(raw).await;
    assert_eq!(task.await.unwrap().unwrap(), raw);
    session.dispose();
}

// "ignores a reply with an unknown requestId"
#[tokio::test]
async fn ignores_a_reply_with_an_unknown_request_id() {
    let (session, mut host, _) = start();
    let (task, request) = issue(&session, &mut host, "getAnimationCatalog", r#"{"assetPath":"a"}"#).await;
    host.send(serde_json::json!({"protocolVersion":1,"requestId":"does-not-exist","success":true,"result":{"stray":true}})).await;
    settle().await;
    assert!(!task.is_finished());
    assert!(session.is_connected());
    host.reply(&request, serde_json::json!({"value":"answer"})).await;
    let reply: serde_json::Value = serde_json::from_str(&task.await.unwrap().unwrap()).unwrap();
    assert_eq!(reply["result"], serde_json::json!({"value":"answer"}));
    session.dispose();
}

// "a response with the wrong protocolVersion rejects only its own request"
#[tokio::test]
async fn a_response_with_the_wrong_protocol_version_rejects_only_its_own_request() {
    let (session, mut host, _) = start();
    let (first, first_request) = issue(&session, &mut host, "getAnimationCatalog", "{}").await;
    let (second, second_request) = issue(&session, &mut host, "getAnimationCatalog", "{}").await;
    host.send(serde_json::json!({"protocolVersion":2,"requestId":first_request["requestId"],"success":true,"result":{}})).await;
    assert_err(first.await.unwrap(), "ProtocolVersionMismatch", "WH3AssetHost response used protocol version 2; expected 1.");
    assert!(!second.is_finished());
    assert!(session.is_connected());
    host.reply(&second_request, serde_json::json!({"value":"second"})).await;
    assert!(second.await.unwrap().is_ok());
    session.dispose();
}

#[test]
fn js_number_formatting_matches_number_to_string() {
    for (n, expected) in [
        (2.0, "2"), (-3.0, "-3"), (1.5, "1.5"), (0.1, "0.1"), (100.0, "100"), (1e21, "1e+21"), (1.5e300, "1.5e+300"),
        (123456789012345680000.0, "123456789012345680000"), (1e-7, "1e-7"), (0.000001, "0.000001"), (1.25e-7, "1.25e-7"),
        (f64::INFINITY, "Infinity"), (f64::NEG_INFINITY, "-Infinity"), (-0.0, "0"),
    ] {
        assert_eq!(whmm_core::js::number_to_string(n), expected, "{n}");
    }
}

#[tokio::test]
async fn a_version_mismatch_prints_the_number_like_javascript() {
    let (session, mut host, _) = start();
    for (raw, shown) in [("1.5", "1.5"), ("2.0", "2"), ("1e999", "Infinity"), ("0", "0"), ("-1", "-1"), ("-574.90264892578125", "-574.9026489257812")] {
        let (task, request) = issue(&session, &mut host, "hello", "{}").await;
        host.send_raw(&format!(r#"{{"protocolVersion":{raw},"requestId":"{}","success":true}}"#, request["requestId"].as_str().unwrap())).await;
        assert_err(task.await.unwrap(), "ProtocolVersionMismatch", &format!("WH3AssetHost response used protocol version {shown}; expected 1."));
    }
    session.dispose();
}

// ---- JS type checks of handleResponse ---------------------------------------------------------------------------

#[tokio::test]
async fn protocol_version_1_equals_1_0_and_1e0_as_in_javascript() {
    let (session, mut host, _) = start();
    for raw in ["1", "1.0", "1e0", "10E-1"] {
        let (task, request) = issue(&session, &mut host, "getAnimationCatalog", "{}").await;
        host.send_raw(&format!(r#"{{"protocolVersion":{raw},"requestId":"{}","success":true,"result":null}}"#, request["requestId"].as_str().unwrap())).await;
        assert!(task.await.unwrap().is_ok(), "{raw}");
    }
    session.dispose();
}

// "a malformed response fails every pending request with MalformedResponse"
#[tokio::test]
async fn a_malformed_response_fails_every_pending_request_with_malformed_response() {
    let not_object = "WH3AssetHost response was not an object.";
    let missing = "WH3AssetHost response was missing envelope fields.";
    let cases: Vec<(&str, &str)> = vec![
        (r#""not an object""#, not_object),
        ("[1,2]", not_object),
        ("null", not_object),
        ("7", not_object),
        (r#"{"requestId":"1","success":true}"#, missing),
        // each envelope check on its own: typeof number / string / boolean
        (r#"{"protocolVersion":"1","requestId":"1","success":true}"#, missing),
        (r#"{"protocolVersion":null,"requestId":"1","success":true}"#, missing),
        (r#"{"protocolVersion":1,"requestId":1,"success":true}"#, missing),
        (r#"{"protocolVersion":1,"requestId":null,"success":true}"#, missing),
        (r#"{"protocolVersion":1,"requestId":"1","success":"true"}"#, missing),
        (r#"{"protocolVersion":1,"requestId":"1","success":1}"#, missing),
        (r#"{"protocolVersion":1,"requestId":"1"}"#, missing),
        // a non-string command is not a decision request
        (r#"{"command":5,"protocolVersion":1,"requestId":"1"}"#, missing),
    ];
    for (raw, message) in cases {
        let (session, mut host, _) = start();
        let (first, _) = issue(&session, &mut host, "hello", "{}").await;
        let (second, _) = issue(&session, &mut host, "getAnimationCatalog", "{}").await;
        host.send_raw(raw).await;
        assert_err(first.await.unwrap(), "MalformedResponse", message);
        assert_err(second.await.unwrap(), "MalformedResponse", message);
        assert!(!session.is_connected(), "{raw}");
        assert_err(session.request("hello", "{}", LONG).await, "NotConnected", "WH3AssetHost is not connected.");
    }
}

/// An empty `requestId` string is still a string: it passes the envelope check and, being unknown, is ignored.
#[tokio::test]
async fn an_empty_request_id_passes_the_envelope_check_and_is_ignored() {
    let (session, mut host, _) = start();
    let (task, request) = issue(&session, &mut host, "hello", "{}").await;
    host.send_raw(r#"{"protocolVersion":1,"requestId":"","success":false,"error":{"code":"MalformedRequest","message":"x"}}"#).await;
    settle().await;
    assert!(session.is_connected() && !task.is_finished());
    host.reply(&request, hello_result(&REQUIRED_CAPABILITIES, 1)).await;
    assert!(task.await.unwrap().is_ok());
    session.dispose();
}

#[tokio::test]
async fn routing_uses_the_last_duplicate_key_and_decodes_escaped_keys() {
    let (session, mut host, _) = start();
    let (task, request) = issue(&session, &mut host, "getAnimationCatalog", "{}").await;
    let id = request["requestId"].as_str().unwrap();
    // First requestId is wrong, the last one counts; "success" is spelled with an escape.
    host.send_raw(&format!(r#"{{"protocolVersion":1,"requestId":"nope","requestId":"{id}","succe\u0073s":true,"result":1}}"#)).await;
    assert!(task.await.unwrap().is_ok());
    session.dispose();
}

/// Routing must accept every frame the codec accepts: lone surrogates (in values and keys) and very deep nesting.
#[tokio::test]
async fn routes_frames_with_lone_surrogates_and_deep_nesting() {
    let (session, mut host, _) = start();
    let deep = format!("{}{}", "[".repeat(5000), "]".repeat(5000));
    for extra in [
        r#""note":"\ud800 and \udc00 alone""#.to_string(),
        r#""\ud800key":1"#.to_string(),
        format!(r#""deep":{deep}"#),
        r#""big":1e999,"dup":1,"dup":2"#.to_string(),
    ] {
        let (task, request) = issue(&session, &mut host, "getAnimationCatalog", "{}").await;
        let id = request["requestId"].as_str().unwrap();
        host.send_raw(&format!(r#"{{"protocolVersion":1,"requestId":"{id}","success":true,{extra},"result":{{"n":{deep}}}}}"#)).await;
        assert!(task.await.unwrap().is_ok(), "{}", &extra[..extra.len().min(40)]);
        assert!(session.is_connected());
    }
    // A decision request with a lone surrogate in an unrelated value is routed too.
    host.send_raw(r#"{"protocolVersion":1,"requestId":"d","command":"decisionRequest","decisionType":"missingSkeleton","skeletonName":"s","message":"\ud800"}"#).await;
    settle().await;
    assert!(session.is_connected());
    session.dispose();
}

// ---- decisions --------------------------------------------------------------------------------------------------

// "handles a manager decision request while an export is in flight"
#[tokio::test]
async fn handles_a_manager_decision_request_while_an_export_is_in_flight() {
    let (session, mut host, decisions) = start();
    let (export, export_request) = issue(&session, &mut host, "exportModel", r#"{"assetPath":"m"}"#).await;
    let decision = r#"{"protocolVersion":1,"requestId":"decision-1","command":"decisionRequest","decisionType":"missingSkeleton","skeletonName":"missing_skeleton","message":"A skeleton is not present."}"#;
    host.send_raw(decision).await;
    settle().await;
    assert_eq!(*decisions.lock().unwrap(), vec![decision.to_string()]);
    session.decide("decision-1", "continueWithoutSkeleton").unwrap();
    let response = host.next().await;
    assert_eq!(
        response,
        serde_json::json!({"protocolVersion":1,"requestId":"decision-1","command":"decisionResponse","success":true,"action":"continueWithoutSkeleton"})
    );
    host.reply(&export_request, serde_json::json!({"success": true})).await;
    assert!(export.await.unwrap().is_ok());
    session.dispose();
}

// "answers cancelExport when the decision callback throws, rejects or returns an unknown action"
#[tokio::test]
async fn any_action_other_than_continue_becomes_cancel_export() {
    let (session, mut host, _) = start();
    for (id, action) in [("d1", "somethingElse"), ("d2", ""), ("d3", "cancelExport"), ("d4", "CONTINUEWITHOUTSKELETON")] {
        session.decide(id, action).unwrap();
        let response = host.next().await;
        assert_eq!((response["requestId"].as_str(), response["action"].as_str()), (Some(id), Some("cancelExport")));
    }
    session.dispose();
}

// "answers cancelExport when no decision callback is installed": the callback decides; with none the adapter answers
// cancelExport through `decide`. Here the request id is echoed verbatim, escapes included.
#[tokio::test]
async fn decision_response_echoes_the_request_id() {
    let (session, mut host, _) = start();
    session.decide("decision-\"q\"\\", "x").unwrap();
    let response = host.next().await;
    assert_eq!(response["requestId"], "decision-\"q\"\\");
    session.dispose();
}

#[tokio::test]
async fn deciding_after_the_session_ended_is_a_silent_ok() {
    let (session, _host, _) = start();
    session.dispose();
    assert!(session.decide("d", "continueWithoutSkeleton").is_ok());
}

// "a malformed decision request fails every pending request with MalformedDecisionRequest"
#[tokio::test]
async fn a_malformed_decision_request_fails_every_pending_request() {
    let base = |patch: &str| format!(r#"{{"command":"decisionRequest",{patch}}}"#);
    let cases = [
        base(r#""protocolVersion":1,"requestId":"d","decisionType":"other","skeletonName":"s""#),
        base(r#""protocolVersion":1,"requestId":"","decisionType":"missingSkeleton","skeletonName":"s""#),
        base(r#""protocolVersion":2,"requestId":"d","decisionType":"missingSkeleton","skeletonName":"s""#),
        base(r#""protocolVersion":1,"requestId":"d","decisionType":"missingSkeleton""#),
        // each JS check on its own
        base(r#""protocolVersion":"1","requestId":"d","decisionType":"missingSkeleton","skeletonName":"s""#),
        base(r#""requestId":"d","decisionType":"missingSkeleton","skeletonName":"s""#),
        base(r#""protocolVersion":1,"requestId":5,"decisionType":"missingSkeleton","skeletonName":"s""#),
        base(r#""protocolVersion":1,"decisionType":"missingSkeleton","skeletonName":"s""#),
        base(r#""protocolVersion":1,"requestId":"d","decisionType":5,"skeletonName":"s""#),
        base(r#""protocolVersion":1,"requestId":"d","skeletonName":"s""#),
        base(r#""protocolVersion":1,"requestId":"d","decisionType":"missingSkeleton","skeletonName":null"#),
        base(r#""protocolVersion":1,"requestId":"d","decisionType":"missingSkeleton","skeletonName":7"#),
    ];
    for raw in cases {
        let (session, mut host, decisions) = start();
        let (first, _) = issue(&session, &mut host, "getAnimationCatalog", "{}").await;
        let (second, _) = issue(&session, &mut host, "hello", "{}").await;
        host.send_raw(&raw).await;
        let message = "WH3AssetHost decision request was malformed.";
        assert_err(first.await.unwrap(), "MalformedDecisionRequest", message);
        assert_err(second.await.unwrap(), "MalformedDecisionRequest", message);
        assert!(!session.is_connected() && decisions.lock().unwrap().is_empty(), "{raw}");
    }
}

#[tokio::test]
async fn valid_decision_requests_accept_1_0_and_an_empty_skeleton_name() {
    let (session, mut host, decisions) = start();
    host.send_raw(r#"{"command":"decisionRequest","protocolVersion":1.0,"requestId":"d","decisionType":"missingSkeleton","skeletonName":""}"#).await;
    settle().await;
    assert_eq!(decisions.lock().unwrap().len(), 1);
    assert!(session.is_connected());
    session.dispose();
}

// ---- hello ------------------------------------------------------------------------------------------------------

#[tokio::test]
async fn hello_returns_the_raw_payload_when_valid() {
    let (session, mut host, _) = start();
    let (task, request) = issue(&session, &mut host, "hello", "{}").await;
    assert_eq!(request["command"], "hello");
    let mut caps: Vec<&str> = REQUIRED_CAPABILITIES.to_vec();
    caps.push("exportModel.ddsTextures");
    host.reply(&request, hello_result(&caps, 1)).await;
    let payload: serde_json::Value = serde_json::from_str(&task.await.unwrap().unwrap()).unwrap();
    assert_eq!(payload["result"]["hostVersion"], "test-host");
    session.dispose();
}

// "rejects hello when the bundled host is missing a required capability"
#[tokio::test]
async fn rejects_hello_when_the_bundled_host_is_missing_a_required_capability() {
    let (session, mut host, _) = start();
    let (task, request) = issue(&session, &mut host, "hello", "{}").await;
    host.reply(&request, hello_result(&["hello", "initialize", "exportModel", "missingSkeletonDecision", "shutdown"], 1)).await;
    assert_err(task.await.unwrap(), "MissingCapabilities", "WH3AssetHost is missing required capabilities: getAnimationCatalog, exportModelBatch, exportAnimations, exportPaintedVariant, paintedVariantRgba, paintedVariantSourceOverride.");
    session.dispose();
}

// "rejects a pre-RGBA painted-variant host even when the older painter capability exists"
// "rejects a painter host that cannot override the source VMD path"
#[tokio::test]
async fn rejects_painter_hosts_missing_rgba_or_source_override() {
    for (drop, expected) in [("paintedVariantRgba", "paintedVariantRgba"), ("paintedVariantSourceOverride", "paintedVariantSourceOverride")] {
        let (session, mut host, _) = start();
        let (task, request) = issue(&session, &mut host, "hello", "{}").await;
        let caps: Vec<&str> = REQUIRED_CAPABILITIES.iter().copied().filter(|c| *c != drop).chain(["paintedVariant"]).collect();
        host.reply(&request, hello_result(&caps, 1)).await;
        assert_err(task.await.unwrap(), "MissingCapabilities", &format!("WH3AssetHost is missing required capabilities: {expected}."));
        session.dispose();
    }
}

// "rejects hello when the host reports an incompatible protocol"
#[tokio::test]
async fn rejects_hello_when_the_host_reports_an_incompatible_protocol() {
    for result in [hello_result(&REQUIRED_CAPABILITIES, 2), serde_json::json!("x"), serde_json::json!(null), serde_json::json!([1]), serde_json::json!({"protocolVersion":"1","capabilities":[]})] {
        let (session, mut host, _) = start();
        let (task, request) = issue(&session, &mut host, "hello", "{}").await;
        host.reply(&request, result).await;
        assert_err(task.await.unwrap(), "ProtocolVersionMismatch", "WH3AssetHost did not report protocol version 1.");
        session.dispose();
    }
}

// "rejects a hello without a capability list"
#[tokio::test]
async fn rejects_a_hello_without_a_capability_list() {
    for result in [serde_json::json!({"protocolVersion":1}), serde_json::json!({"protocolVersion":1,"capabilities":"hello"}), serde_json::json!({"protocolVersion":1,"capabilities":{}})] {
        let (session, mut host, _) = start();
        let (task, request) = issue(&session, &mut host, "hello", "{}").await;
        host.reply(&request, result).await;
        assert_err(task.await.unwrap(), "MalformedHello", "WH3AssetHost hello response has no capability list.");
        session.dispose();
    }
}

#[tokio::test]
async fn non_string_capabilities_never_match_and_a_failed_hello_is_returned_raw() {
    let (session, mut host, _) = start();
    let (task, request) = issue(&session, &mut host, "hello", "{}").await;
    let mut caps: Vec<serde_json::Value> = REQUIRED_CAPABILITIES.iter().skip(1).map(|c| serde_json::json!(c)).collect();
    caps.push(serde_json::json!(5));
    host.reply(&request, serde_json::json!({"protocolVersion":1,"capabilities":caps})).await;
    assert_err(task.await.unwrap(), "MissingCapabilities", "WH3AssetHost is missing required capabilities: hello.");
    let (task, request) = issue(&session, &mut host, "hello", "{}").await;
    let raw = format!(r#"{{"protocolVersion":1,"requestId":"{}","success":false,"error":{{"code":"X","message":"m"}}}}"#, request["requestId"].as_str().unwrap());
    host.send_raw(&raw).await;
    assert_eq!(task.await.unwrap().unwrap(), raw);
    session.dispose();
}

// ---- timeout ----------------------------------------------------------------------------------------------------

#[test]
fn the_timeout_message_matches_typescript_for_the_default_and_painted_variant_timeouts() {
    assert_eq!(timeout_error("initialize", "7", Duration::from_millis(120_000)).message, "WH3AssetHost 'initialize' request '7' timed out after 120000 ms.");
    assert_eq!(timeout_error("exportPaintedVariant", "8", Duration::from_secs(600)).message, "WH3AssetHost 'exportPaintedVariant' request '8' timed out after 600000 ms.");
}

// "times out an unanswered request, keeps the session usable and ignores the late reply"
#[tokio::test]
async fn times_out_an_unanswered_request_keeps_the_session_usable_and_ignores_the_late_reply() {
    let (session, mut host, _) = start();
    let s = session.clone();
    let slow = tokio::spawn(async move { s.request("hello", "{}", Duration::from_millis(25)).await });
    let slow_request = host.next().await;
    assert_err(slow.await.unwrap(), "RequestTimeout", &format!("WH3AssetHost 'hello' request '{}' timed out after 25 ms.", slow_request["requestId"].as_str().unwrap()));
    assert!(session.is_connected());
    host.reply(&slow_request, hello_result(&REQUIRED_CAPABILITIES, 1)).await;
    settle().await;
    assert!(session.is_connected());
    let (task, request) = issue(&session, &mut host, "hello", "{}").await;
    host.reply(&request, hello_result(&REQUIRED_CAPABILITIES, 1)).await;
    assert!(task.await.unwrap().is_ok());
    session.dispose();
}

#[tokio::test]
async fn a_timeout_rejects_only_its_own_request() {
    let (session, mut host, _) = start();
    let s = session.clone();
    let short = tokio::spawn(async move { s.request("getAnimationCatalog", "{}", Duration::from_millis(25)).await });
    let short_request = host.next().await;
    let (long, long_request) = issue(&session, &mut host, "getAnimationCatalog", "{}").await;
    assert_ne!(short_request["requestId"], long_request["requestId"]);
    assert_eq!(short.await.unwrap().unwrap_err().code, "RequestTimeout");
    assert!(!long.is_finished());
    host.reply(&long_request, serde_json::json!(1)).await;
    assert!(long.await.unwrap().is_ok());
    session.dispose();
}

// ---- failure ----------------------------------------------------------------------------------------------------

// "rejects pending requests when the pipe closes"
#[tokio::test]
async fn rejects_pending_requests_when_the_pipe_closes() {
    let (session, mut host, _) = start();
    let (task, _) = issue(&session, &mut host, "hello", "{}").await;
    host.hang_up();
    assert_err(task.await.unwrap(), "Disconnected", "WH3AssetHost pipe ended.");
    assert!(!session.is_connected());
    assert_err(session.request("hello", "{}", LONG).await, "NotConnected", "WH3AssetHost is not connected.");
    assert_eq!(session.closed().await.unwrap().code, "Disconnected");
}

// "fails the pending requests with ProcessExited when the host dies mid-request": step 3 feeds the process failure in.
#[tokio::test]
async fn an_injected_process_failure_rejects_every_pending_request() {
    let (session, mut host, _) = start();
    let (first, _) = issue(&session, &mut host, "hello", "{}").await;
    let (second, _) = issue(&session, &mut host, "getAnimationCatalog", "{}").await;
    let message = "WH3AssetHost exited unexpectedly (code 7, signal none).\ncrash dump";
    session.fail(client_error("ProcessExited", message));
    assert_err(first.await.unwrap(), "ProcessExited", message);
    assert_err(second.await.unwrap(), "ProcessExited", message);
    assert!(!session.is_connected());
    assert_eq!(session.closed().await.unwrap().message, message);
}

// "a host exit after start and before the first request gives NotConnected"
#[tokio::test]
async fn a_host_exit_before_the_first_request_gives_not_connected() {
    let (session, _host, _) = start();
    session.fail(client_error("ProcessExited", "boom"));
    assert_err(session.request("hello", "{}", LONG).await, "NotConnected", "WH3AssetHost is not connected.");
}

// "reports protocol framing failures as client failures"
#[tokio::test]
async fn reports_protocol_framing_failures_as_client_failures() {
    let (session, mut host, _) = start();
    let (task, _) = issue(&session, &mut host, "hello", "{}").await;
    host.send_bytes(&[0, 0, 0, 0]).await;
    assert_err(task.await.unwrap(), "EmptyFrame", "A frame payload must contain at least one byte.");
    assert!(!session.is_connected());
}

#[tokio::test]
async fn every_framing_error_fails_the_session_with_its_code() {
    let cases: Vec<(Vec<u8>, &str)> = vec![
        (((crate::asset_host_frame::MAX_FRAME_BYTES + 1) as u32).to_le_bytes().to_vec(), "FrameTooLarge"),
        ([&[2u8, 0, 0, 0][..], &[0xc3, 0x28]].concat(), "InvalidUtf8"),
        ([&[1u8, 0, 0, 0][..], b"{"].concat(), "MalformedJson"),
    ];
    for (bytes, code) in cases {
        let (session, mut host, _) = start();
        let (task, _) = issue(&session, &mut host, "hello", "{}").await;
        host.send_bytes(&bytes).await;
        assert_eq!(task.await.unwrap().unwrap_err().code, code);
    }
}

/// Decoder errors in the middle of a push drop the payloads decoded earlier in the same chunk.
#[tokio::test]
async fn a_framing_error_mid_chunk_drops_the_earlier_payloads_of_that_chunk() {
    let (session, mut host, _) = start();
    let (first, first_request) = issue(&session, &mut host, "getAnimationCatalog", "{}").await;
    let (second, _) = issue(&session, &mut host, "hello", "{}").await;
    let good = format!(r#"{{"protocolVersion":1,"requestId":"{}","success":true,"result":1}}"#, first_request["requestId"].as_str().unwrap());
    let mut chunk = encode_frame(&good).unwrap();
    chunk.extend_from_slice(&[1, 0, 0, 0, b'{']); // valid header, malformed payload
    host.send_bytes(&chunk).await;
    assert_err(first.await.unwrap(), "MalformedJson", "The frame payload was not valid JSON.");
    assert_err(second.await.unwrap(), "MalformedJson", "The frame payload was not valid JSON.");
}

#[tokio::test]
async fn eof_in_the_middle_of_a_frame_is_a_truncated_frame() {
    let (session, mut host, _) = start();
    let (task, _) = issue(&session, &mut host, "hello", "{}").await;
    host.send_bytes(&[9, 0, 0, 0, b'{']).await;
    host.hang_up();
    assert_err(task.await.unwrap(), "TruncatedFrame", "The pipe ended before the current frame was complete.");
}

#[tokio::test]
async fn a_write_error_rejects_only_that_request() {
    // The host side is dropped before the client writes: the write fails, the read side then sees EOF.
    let (client, host) = duplex(8);
    let (r, w) = tokio::io::split(client);
    let session = Session::new(r, w, SessionOptions { on_decision: Arc::new(|_| {}), end_grace: Duration::ZERO });
    drop(host);
    let result = session.request("hello", "{}", LONG).await;
    let error = result.unwrap_err();
    assert!(matches!(error.code.as_str(), "WriteFailed" | "Disconnected"), "{error:?}");
}

#[tokio::test]
async fn a_decision_write_error_fails_the_whole_session() {
    let (client, host) = duplex(8);
    let (r, w) = tokio::io::split(client);
    let session = Session::new(r, w, SessionOptions { on_decision: Arc::new(|_| {}), end_grace: Duration::ZERO });
    // Keep the host's read half open but never read it: the 8-byte buffer fills and a write cannot complete; dropping the
    // host then fails it.
    let (task_session, other) = (session.clone(), session.clone());
    let pending = tokio::spawn(async move { task_session.request("hello", "{}", LONG).await });
    settle().await;
    other.decide("d", "continueWithoutSkeleton").unwrap();
    drop(host);
    let error = pending.await.unwrap().unwrap_err();
    assert!(matches!(error.code.as_str(), "WriteFailed" | "Disconnected"), "{error:?}");
    assert!(!session.is_connected());
}

// ---- shutdown and dispose ---------------------------------------------------------------------------------------

// "sends shutdown and ignores the host's expected process exit afterwards"
#[tokio::test]
async fn sends_shutdown_and_ignores_the_hosts_expected_exit_afterwards() {
    let (session, mut host, _) = start();
    let s = session.clone();
    let task = tokio::spawn(async move { s.shutdown(LONG).await });
    let request = host.next().await;
    assert_eq!(request["command"], "shutdown");
    host.reply(&request, serde_json::json!({"shuttingDown": true})).await;
    let reply = task.await.unwrap().unwrap().unwrap();
    assert!(reply.contains("shuttingDown"));
    host.hang_up();
    session.fail(client_error("ProcessExited", "exit 0")); // the step 3 process watcher; nothing is pending
    assert!(!session.is_connected());
    assert_err(session.request("hello", "{}", LONG).await, "NotConnected", "WH3AssetHost is not connected.");
    assert_eq!(session.closed().await, None);
}

// "shutdown rejects the other pending requests with Shutdown"
#[tokio::test]
async fn shutdown_rejects_the_other_pending_requests_with_shutdown() {
    let (session, mut host, _) = start();
    let (other, other_request) = issue(&session, &mut host, "getAnimationCatalog", "{}").await;
    let s = session.clone();
    let shutdown = tokio::spawn(async move { s.shutdown(LONG).await });
    let shutdown_request = host.next().await;
    assert_eq!((other_request["command"].as_str(), shutdown_request["command"].as_str()), (Some("getAnimationCatalog"), Some("shutdown")));
    host.reply(&shutdown_request, serde_json::json!({"shuttingDown": true})).await;
    assert!(shutdown.await.unwrap().is_ok());
    assert_err(other.await.unwrap(), "Shutdown", "WH3AssetHost client shut down.");
    assert!(!session.is_connected());
    // The writer was closed: the host sees EOF.
    let mut buf = [0u8; 8];
    assert_eq!(host.reader.read(&mut buf).await.unwrap(), 0);
}

#[tokio::test]
async fn shutdown_on_a_session_that_is_not_connected_disposes() {
    let (session, _host, _) = start();
    session.fail(client_error("Disconnected", "gone"));
    assert_eq!(session.shutdown(LONG).await, Ok(None));
}

// "dispose rejects every pending request with Disposed and acts synchronously"
#[tokio::test]
async fn dispose_rejects_every_pending_request_with_disposed_and_acts_synchronously() {
    let (session, mut host, _) = start();
    let (first, _) = issue(&session, &mut host, "getAnimationCatalog", "{}").await;
    let (second, _) = issue(&session, &mut host, "hello", "{}").await;
    assert!(session.is_connected());
    session.dispose();
    // Nothing has been awaited since dispose().
    assert!(!session.is_connected());
    let message = "WH3AssetHost client was disposed.";
    assert_err(first.await.unwrap(), "Disposed", message);
    assert_err(second.await.unwrap(), "Disposed", message);
    session.dispose();
    assert_err(session.request("hello", "{}", LONG).await, "NotConnected", "WH3AssetHost is not connected.");
    assert_eq!(session.closed().await.unwrap().code, "Disposed");
    // Both halves were dropped: the host sees EOF.
    let mut buf = [0u8; 8];
    assert_eq!(tokio::time::timeout(Duration::from_secs(5), host.reader.read(&mut buf)).await.unwrap().unwrap_or(0), 0);
}

// "rejects use before start": a session only exists once connected; the equivalent is a request after the end.
#[tokio::test]
async fn rejects_use_after_the_session_ended() {
    let (session, _host, _) = start();
    session.dispose();
    assert_err(session.request("initialize", r#"{"packPaths":[],"outputRoot":"x"}"#, LONG).await, "NotConnected", "WH3AssetHost is not connected.");
}

#[tokio::test]
async fn a_cancelled_request_ignores_its_late_reply() {
    let (session, mut host, _) = start();
    let s = session.clone();
    let task = tokio::spawn(async move { s.request("hello", "{}", LONG).await });
    let request = host.next().await;
    task.abort();
    let _ = task.await;
    host.reply(&request, serde_json::json!({})).await;
    settle().await;
    assert!(session.is_connected());
    assert_eq!(session.inner.state.lock().unwrap().pending.len(), 0);
    session.dispose();
}

#[tokio::test]
async fn the_request_ids_count_up_as_strings() {
    let (session, mut host, _) = start();
    let calls = AtomicUsize::new(0);
    for expected in ["1", "2", "3"] {
        let (task, request) = issue(&session, &mut host, "hello", "{}").await;
        assert_eq!(request["requestId"], expected);
        assert_eq!(request["protocolVersion"], 1);
        calls.fetch_add(1, Ordering::SeqCst);
        task.abort();
    }
    session.dispose();
}
