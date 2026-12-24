//! The app operations against a fake app and against the server of `whmm-backend`. The cases of
//! `test/cli/appControl.node.test.ts`; its flag cases are in `scripts/headless-parity.mjs`.
mod app_support;

use std::time::{Duration, Instant};

use app_support::{context, endpoint, ok, refused, run, unique, FakeApp, Folder, Reply};
use whmm_automation::app_client::Link;
use whmm_automation::{Code, Context, Json};

struct Setup {
    context: Context,
    endpoint: String,
    _folder: Folder,
}

fn setup() -> Setup {
    let folder = Folder::new();
    let endpoint = endpoint(&folder);
    Setup {
        context: context(&folder, Link::Endpoint(endpoint.clone())),
        endpoint,
        _folder: folder,
    }
}

fn params(request: &Json) -> String {
    request.get("params").unwrap().to_json_string()
}

fn method(request: &Json) -> &str {
    request.get("method").and_then(Json::as_str).unwrap()
}

#[test]
fn an_app_that_is_not_running_is_reported_and_not_started() {
    let setup = setup();
    let (data, _) = run(&setup.context, r#"{"operation":"app_status"}"#).unwrap();
    assert_eq!(data, r#"{"running":false}"#);
    let error = run(
        &setup.context,
        r#"{"operation":"mods_list","startApp":false}"#,
    )
    .unwrap_err();
    assert_eq!(error.code, Code::IoAccess);
    assert!(error.message.starts_with("WHMM is not running"));
    let error = run(&setup.context, r#"{"operation":"mods_list"}"#).unwrap_err();
    assert!(error.message.contains("executable is unknown"), "{error}");
}

#[test]
fn an_answer_and_a_large_one_in_pieces() {
    let setup = setup();
    let name = "m".repeat(3 * 1024 * 1024);
    let app = FakeApp::start(
        &setup.endpoint,
        vec![
            ok(r#"{"ready":true}"#),
            Reply::Pieces(format!(r#""ok":true,"result":{{"name":"{name}"}}"#)),
        ],
    );
    let (data, _) = run(&setup.context, r#"{"operation":"app_status"}"#).unwrap();
    assert_eq!(data, r#"{"running":true,"ready":true}"#);
    let (data, _) = run(&setup.context, r#"{"operation":"presets_list"}"#).unwrap();
    assert_eq!(data, format!(r#"{{"name":"{name}","startedApp":false}}"#));
    assert_eq!(app.requests()[0].get("params"), None);
}

#[test]
fn a_hang_up_and_garbage_are_errors() {
    for (reply, message) in [
        (Reply::Close, "WHMM closed the connection without answering"),
        (Reply::Garbage, "WHMM sent an unreadable response"),
    ] {
        let setup = setup();
        let _app = FakeApp::start(&setup.endpoint, vec![reply]);
        for request in [
            r#"{"operation":"app_status"}"#,
            r#"{"operation":"mods_list"}"#,
        ] {
            let error = run(&setup.context, request).unwrap_err();
            assert_eq!(
                (error.code, error.message.as_str()),
                (Code::Internal, message)
            );
        }
    }
}

#[test]
fn waits_while_the_app_loads_then_forwards_the_selection() {
    let setup = setup();
    let app = FakeApp::start(
        &setup.endpoint,
        vec![
            refused("NOT_READY"),
            ok(r#"{"enabledMods":["b.pack"],"warnings":["kept"]}"#),
        ],
    );
    let (data, diagnostics) = run(
        &setup.context,
        r#"{"operation":"mods_set","only":["b"],"preset":"P","order":["c","b"]}"#,
    )
    .unwrap();
    assert_eq!(
        data,
        r#"{"enabledMods":["b.pack"],"warnings":["kept"],"startedApp":false}"#
    );
    assert_eq!(
        diagnostics,
        [r#"{"code":"APP_CONTROL_WARNING","message":"kept","severity":"warning"}"#]
    );
    let requests = app.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(method(&requests[1]), "setMods");
    assert_eq!(
        params(&requests[1]),
        r#"{"preset":"P","only":["b"],"order":["c","b"],"dryRun":false}"#
    );
}

#[test]
fn launch_stop_and_presets_send_their_parameters() {
    let setup = setup();
    let app = FakeApp::start(&setup.endpoint, vec![ok(r#"{"game":"wh3"}"#)]);
    let requests = [
        r#"{"operation":"game_launch","temporary":true,"enable":["a"],"continueLastSave":true,"options":{"skipIntroMovies":true}}"#,
        r#"{"operation":"game_launch","options":{"timeCampaignLoad":true},"campaignLoadTimeoutSeconds":120}"#,
        r#"{"operation":"game_stop","stopTimeoutSeconds":5}"#,
        r#"{"operation":"presets_get","preset":"P"}"#,
    ];
    for request in requests {
        run(&setup.context, request).unwrap();
    }
    let sent: Vec<(String, String)> = app
        .requests()
        .iter()
        .map(|r| (method(r).to_string(), params(r)))
        .collect();
    let expected = [
        (
            "launch",
            r#"{"enable":["a"],"temporary":true,"continueLastSave":true,"options":{"skipIntroMovies":true},"timeoutSeconds":900,"restart":false,"stopTimeoutSeconds":30}"#,
        ),
        (
            "launch",
            r#"{"temporary":false,"continueLastSave":false,"options":{"timeCampaignLoad":true,"autoStartNewCampaign":true,"scriptLogging":true},"timeoutSeconds":900,"campaignLoadTimeoutSeconds":120,"restart":false,"stopTimeoutSeconds":30}"#,
        ),
        ("stopGame", r#"{"timeoutSeconds":5}"#),
        ("listPresets", r#"{"preset":"P"}"#),
    ];
    assert_eq!(sent, expected.map(|(m, p)| (m.to_string(), p.to_string())));
}

#[test]
fn a_refusal_keeps_the_code_of_the_app() {
    let setup = setup();
    let _app = FakeApp::start(&setup.endpoint, vec![refused("LAUNCH_FAILED")]);
    let error = run(&setup.context, r#"{"operation":"game_launch"}"#).unwrap_err();
    assert_eq!(error.code, Code::Internal);
    assert_eq!(error.message, "app says LAUNCH_FAILED");
    assert_eq!(
        error.details.unwrap().to_json(),
        r#"{"appCode":"LAUNCH_FAILED"}"#
    );
}

#[test]
fn conflicting_requests_are_refused_before_anything_is_sent() {
    let setup = setup();
    for request in [
        r#"{"operation":"mods_set"}"#,
        r#"{"operation":"game_launch","temporary":true}"#,
        r#"{"operation":"game_launch","save":"a","continueLastSave":true}"#,
        r#"{"operation":"game_launch","options":{"autoStartNewCampaign":true,"autoStartCustomBattle":true}}"#,
        r#"{"operation":"game_launch","options":{"timeCampaignLoad":true},"continueLastSave":true}"#,
    ] {
        // No app listens: anything sent would fail with IO_ACCESS.
        let error = run(&setup.context, request).unwrap_err();
        assert_eq!(error.code, Code::InvalidArgument, "{request}");
    }
}

fn cancel_after(setup: &Setup, request: &str) {
    let cancel = setup.context.cancel.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        cancel.cancel();
    });
    let start = Instant::now();
    let error = run(&setup.context, request).unwrap_err();
    assert_eq!(error.code, Code::Cancelled);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
    canceller.join().unwrap();
}

#[test]
fn a_cancel_ends_an_unanswered_request_and_a_wait() {
    for reply in [Reply::Silent, refused("NOT_READY")] {
        let setup = setup();
        let _app = FakeApp::start(&setup.endpoint, vec![reply]);
        cancel_after(&setup, r#"{"operation":"game_launch"}"#);
    }
}

#[test]
fn an_app_that_stays_loading_times_out() {
    let setup = setup();
    let app = FakeApp::start(&setup.endpoint, vec![refused("NOT_READY")]);
    let error = run(
        &setup.context,
        r#"{"operation":"mods_list","startTimeoutSeconds":1}"#,
    )
    .unwrap_err();
    assert_eq!(
        error.message,
        "WHMM did not finish loading within 1 seconds"
    );
    assert_eq!(app.requests().len(), 2);
}

/// Every instance is taken by another client: the app is running, so wait for one.
#[cfg(windows)]
#[test]
fn a_busy_pipe_is_waited_for() {
    use tokio::net::windows::named_pipe::ServerOptions;

    let setup = setup();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let entered = runtime.enter();
    let mut server = ServerOptions::new()
        .first_pipe_instance(true)
        .max_instances(1)
        .create(&setup.endpoint)
        .unwrap();
    let other = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&setup.endpoint)
        .unwrap();
    let serving = runtime.spawn(async move {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        server.connect().await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        server.disconnect().unwrap();
        server.connect().await.unwrap();
        let mut request = [0u8; 4096];
        let _ = server.read(&mut request).await.unwrap();
        server
            .write_all(b"{\"ok\":true,\"result\":{\"ready\":true}}\n")
            .await
            .unwrap();
        let _ = server.read(&mut request).await;
    });
    drop(entered);
    let start = Instant::now();
    let (data, _) = run(&setup.context, r#"{"operation":"app_status"}"#).unwrap();
    assert!(start.elapsed() >= Duration::from_millis(300));
    assert_eq!(data, r#"{"running":true,"ready":true}"#);
    drop(other);
    runtime.block_on(serving).unwrap();
}

/// What the app's window would receive.
#[derive(Default, Clone)]
struct Capture(std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>);

impl whmm_backend::EventSink for Capture {
    fn emit(&self, name: &str, payload_json: String) {
        self.0.lock().unwrap().push((name.to_owned(), payload_json));
    }
}

#[test]
fn the_server_of_the_app_answers_this_client() {
    use whmm_backend::app::PlatformFacts;
    use whmm_backend::Backend;

    let setup = setup();
    let user_data = Folder::new();
    let events = Capture::default();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let backend = Backend::new("test", std::sync::Arc::new(events.clone()));
    backend
        .app()
        .state_init(PlatformFacts {
            is_dev: true,
            app_version: "1.2.3".to_owned(),
            user_data_dir: user_data.0.to_string_lossy().into_owned(),
            exe_dir: String::new(),
            start_args: Vec::new(),
            os_locale: Some("en-US".to_owned()),
            external_hooks: false,
            schema_dir: String::new(),
            asset_url_base: String::new(),
            resources_dir: String::new(),
            app_path: String::new(),
            is_packaged: false,
        })
        .unwrap();
    let server = {
        let (backend, endpoint) = (backend.clone(), setup.endpoint.clone());
        let args = format!(r#"{{"endpoint":{}}}"#, Json::Str(endpoint).to_json_string());
        runtime.spawn(async move {
            let id = unique();
            backend.call("app_control_serve", &args, Some(&id)).await
        })
    };
    let status = || {
        run(&setup.context, r#"{"operation":"app_status"}"#)
            .unwrap()
            .0
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while status() == r#"{"running":false}"# {
        assert!(Instant::now() < deadline, "the server did not start");
        assert!(!server.is_finished(), "the server ended");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        status().contains(r#""appVersion":"1.2.3","ready":false"#),
        "{}",
        status()
    );

    // Not ready: the client keeps asking until the window reports.
    let call = |name: &str, args: &str| runtime.block_on(backend.call(name, args, None)).unwrap();
    std::thread::scope(|scope| {
        let client = scope.spawn(|| run(&setup.context, r#"{"operation":"mods_list"}"#));
        std::thread::sleep(Duration::from_millis(200));
        call("app_control_ready", r#"{"source":1}"#);
        let deadline = Instant::now() + Duration::from_secs(5);
        let request = loop {
            let found = events
                .0
                .lock()
                .unwrap()
                .iter()
                .find(|(name, _)| name == "appControlRequest")
                .map(|(_, payload)| Json::parse(payload).unwrap());
            if let Some(request) = found {
                break request;
            }
            assert!(Instant::now() < deadline, "nothing was forwarded");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(method(&request), "listMods");
        let id = request.get("id").unwrap().to_json_string();
        call(
            "app_control_forward_reply",
            &format!(r#"{{"response":{{"v":1,"id":{id},"ok":true,"result":{{"mods":[]}}}}}}"#),
        );
        let (data, _) = client.join().unwrap().unwrap();
        assert_eq!(data, r#"{"mods":[],"startedApp":false}"#);
    });
    server.abort();
}
