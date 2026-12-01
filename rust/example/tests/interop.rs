use atoms_example::counter::Counter;
use atoms_laravel::Client;
use futures_util::StreamExt;
use laravel::{
    Application,
    config::Env,
    http::{Method, client},
    testing::MakesHttpRequests,
};
use serde_json::{Value, json};

const VECTOR_ROOT: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
const TRACE: &str = "00-1234567890abcdef1234567890abcdef-0123456789abcdef-01";

fn application(endpoint: &str, root: &str) -> Application {
    let env = Env::from_iter([
        ("ATOMS_BASE_URL", endpoint),
        ("ATOMS_SHARED_SECRET", root),
        ("ATOMS_MANIFEST_HASH", "example-manifest"),
    ]);
    atoms_example::configure().replace_env(env).create()
}

#[tokio::test]
async fn handler_captures_the_php_counter_requests() {
    let app = application("https://atoms.example/v1", VECTOR_ROOT);
    app.scope(async || {
        let http = client::fake().with("*", json!({"result":7}));
        app.post("/counters/captured%20id/7")
            .header("traceparent", TRACE)
            .await
            .assert_ok()
            .assert_json(json!({"increment":7,"value":7}));
        http.assert_sent_count(2);
        let requests = http.sent();
        for (req, (method, args)) in requests
            .iter()
            .zip([("increment", json!([7])), ("getValue", json!([]))])
        {
            assert_eq!(
                req.url(),
                format!("https://atoms.example/v1/invoke/Counter/captured%20id/{method}")
            );
            assert_eq!(req.method(), Method::POST);
            assert_eq!(req.data(), json!({"args":args}));
            assert_eq!(req.header("traceparent"), Some(TRACE));
            assert_eq!(
                req.header("x-atoms-manifest-hash"),
                Some("example-manifest")
            );
            let expected = atoms_laravel::Keys::from_base64(VECTOR_ROOT).unwrap();
            assert!(req.has_header(
                "authorization",
                format!("Bearer {}", expected.bearer()).as_str()
            ));
        }
    })
    .await;
}

#[tokio::test]
async fn a_deadline_and_a_lost_destroy_response_each_send_once() {
    let app = application("https://atoms.example", VECTOR_ROOT);
    app.scope(async || {
        let http = client::fake()
            .with(
                "*/invoke/*",
                client::response()
                    .status(504)
                    .json(json!({"error":{"code":"turn_deadline_exceeded","retryable":true}})),
            )
            .with("*/atoms/*", client::failed_connection());
        let client = app.resolve::<Client>().await;
        let e = Counter::new(&client, "Counter", "deadline")
            .increment(1)
            .await
            .unwrap_err();
        assert_eq!(e.code, "turn_deadline_exceeded");
        assert!(!e.retryable);
        assert!(e.message.contains("ATOMS-E061"));
        let e = client.destroy("Destructible", "lost").await.unwrap_err();
        assert!(e.message.contains("outcome unknown"));
        http.assert_sent_count(2);
    })
    .await;
}

#[tokio::test]
async fn destroy_requires_a_literal_bool() {
    let app = application("https://atoms.example", VECTOR_ROOT);
    app.scope(async || {
        let fake = client::fake().with("*", json!({"destroyed":1}));
        assert_eq!(
            app.resolve::<Client>()
                .await
                .destroy("Destructible", "test")
                .await
                .unwrap_err()
                .code,
            "invalid_response"
        );
        fake.assert_sent_count(1);
    })
    .await;
}

#[tokio::test]
#[ignore = "requires the bearer-required local conformance Worker"]
async fn handler_calls_php_worker() {
    let endpoint = std::env::var("ATOMS_BASE_URL").unwrap();
    assert!(endpoint.starts_with("http://127.0.0.1:") || endpoint.starts_with("http://localhost:"));
    let app = application(&endpoint, &std::env::var("ATOMS_SHARED_SECRET").unwrap());
    let id = format!(
        "rs-{}-{}",
        std::process::id(),
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    );
    app.scope(async || {
        let forbidden = client::post(format!("{endpoint}/invoke/Counter/{id}/getValue"))
            .json(json!({"args":[]}))
            .await
            .unwrap();
        assert_eq!(forbidden.status(), 401);
        app.post(format!("/counters/{id}/7"))
            .await
            .assert_ok()
            .assert_json(json!({"increment":7,"value":7}));
        let client = app.resolve::<Client>().await;
        for n in [i64::MIN, i64::MAX] {
            client
                .call::<Value>("Vault", &id, "putBig", ("entry", n))
                .await
                .unwrap();
            assert_eq!(
                client
                    .call::<i64>("Vault", &id, "getBig", ["entry"])
                    .await
                    .unwrap(),
                n
            );
        }
        client
            .call::<Value>("Destructible", &id, "setTag", ["tag"])
            .await
            .unwrap();
        assert!(client.destroy("Destructible", &id).await.unwrap());
        assert!(!client.destroy("Destructible", &id).await.unwrap());
    })
    .await;
}

#[tokio::test]
#[ignore = "requires the bearer-required local conformance Worker"]
async fn rust_ticket_opens_a_php_room_websocket() {
    let endpoint = std::env::var("ATOMS_BASE_URL").unwrap();
    assert!(endpoint.starts_with("http://127.0.0.1:") || endpoint.starts_with("http://localhost:"));
    let app = application(&endpoint, &std::env::var("ATOMS_SHARED_SECRET").unwrap());
    app.scope(async || {
        let client = app.resolve::<Client>().await;
        let id = format!("rust-ticket-{}", std::process::id());
        let claims = std::collections::BTreeMap::from([("client_id".into(), "rust-user".into())]);
        let ticket = client.keys.ticket("Room", &id, &claims, 60_000).unwrap();
        let url = client
            .ws_url(
                "Room",
                &id,
                &[
                    ("channels", "lobby"),
                    ("client_id", "from-query"),
                    ("ticket", &ticket.value),
                ],
            )
            .unwrap();
        let (mut ws, response) = tokio_tungstenite::connect_async(url)
            .await
            .expect("Worker accepts the locally minted ticket");
        assert_eq!(response.status(), 101);
        let message = tokio::time::timeout(std::time::Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let welcome: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
        assert_eq!(welcome["kind"], "welcome");
        assert_eq!(welcome["params"]["client_id"], "rust-user");
        ws.close(None).await.unwrap();
    })
    .await;
}

#[tokio::test]
#[ignore = "requires the local Worker with RustCounter installed"]
async fn handler_calls_rust_counter() {
    let endpoint = std::env::var("ATOMS_BASE_URL").unwrap();
    assert!(endpoint.starts_with("http://127.0.0.1:") || endpoint.starts_with("http://localhost:"));
    let root = std::env::var("ATOMS_SHARED_SECRET").unwrap();
    let env = Env::from_iter([
        ("ATOMS_BASE_URL", endpoint.as_str()),
        ("ATOMS_SHARED_SECRET", root.as_str()),
        ("ATOMS_COUNTER_TYPE", "RustCounter"),
    ]);
    let app = atoms_example::configure().replace_env(env).create();
    let id = format!(
        "rust-handler-{}",
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    );
    app.post(format!("/counters/{id}/3"))
        .await
        .assert_ok()
        .assert_json(json!({"increment":3,"value":3}));
    app.scope(async || {
        let client = app.resolve::<Client>().await;
        let error = client
            .call::<Value>("RustCounter", &id, "rollback", [] as [i64; 0])
            .await
            .unwrap_err();
        assert_eq!(error.code, "atom_exception");
        assert_eq!(error.remote_class.as_deref(), Some("atoms_guest::Error"));
        assert!(error.message.contains("ATOMS-E063"));
        assert!(!error.retryable);
        let error = client
            .call::<Value>("RustCounter", &id, "failAfterWrite", [] as [i64; 0])
            .await
            .unwrap_err();
        assert_eq!(error.code, "atom_exception");
        assert!(!error.retryable);
        let error = client
            .call::<Value>("RustCounter", &id, "app", ("timeout", [] as [i64; 0]))
            .await
            .unwrap_err();
        assert_eq!(error.code, "callback_timeout");
        assert!(!error.retryable);
        // The debug route inspects the residency without activating a discarded guest.
        let info: Value =
            laravel::http::client::get(format!("{endpoint}/debug/RustCounter/{id}/info"))
                .token(client.keys.bearer())
                .await
                .unwrap()
                .json()
                .unwrap();
        assert_eq!(info["info"]["rust_booted"], true);
        assert_eq!(info["info"]["callback_calls_this_residency"], 1);
        assert_eq!(
            Counter::new(&client, "RustCounter", &id)
                .get_value()
                .await
                .unwrap(),
            4 // A single committed write before failAfterWrite returned its error.
        );
    })
    .await;
}

#[tokio::test]
async fn provider_defaults_and_application_overrides_reach_the_framework_transport() {
    let app = atoms_example::configure()
        .replace_env(Env::from_iter([("ATOMS_SHARED_SECRET", VECTOR_ROOT)]))
        .create();
    assert_eq!(
        app.config()
            .section::<atoms_laravel::AtomsConfig>()
            .endpoint,
        "http://127.0.0.1:8787"
    );
    let app = atoms_example::configure()
        .replace_env(Env::from_iter([(
            "ATOMS_ENDPOINT",
            "https://default.example",
        )]))
        .with_config(|config, _| {
            let overrides = config.section_mut::<atoms_laravel::AtomsConfig>();
            overrides.endpoint = "https://override.example".into();
            overrides.shared_secret = VECTOR_ROOT.into();
        })
        .create();
    app.scope(async || {
        let captured = client::fake().with("*", json!({"result":0}));
        let client = app.resolve::<Client>().await;
        Counter::new(&client, "Counter", "a/b?#é")
            .get_value()
            .await
            .unwrap();
        let requests = captured.sent();
        assert_eq!(requests.len(), 1);
        let req = &requests[0];
        assert_eq!(
            req.url(),
            "https://override.example/invoke/Counter/a%2Fb%3F%23%C3%A9/getValue"
        );
        assert!(req.has_header(
            "authorization",
            "Bearer Dx6RY9LS43pOQhM4PMdaUWx3lk9mfyiiJZFfJtvl9E0="
        ));
        assert_eq!(req.header("x-atoms-manifest-hash"), None);
        let parts: Vec<_> = req.header("traceparent").unwrap().split('-').collect();
        assert_eq!(
            parts.iter().map(|s| s.len()).collect::<Vec<_>>(),
            [2, 32, 16, 2]
        );
    })
    .await;
}

#[tokio::test]
async fn dot_segments_are_refused_before_the_http_transport_normalizes_them() {
    let app = application("https://atoms.example", VECTOR_ROOT);
    app.scope(async || {
        let fake = client::fake();
        let client = app.resolve::<Client>().await;
        for id in ["", ".", ".."] {
            assert!(
                Counter::new(&client, "Counter", id)
                    .get_value()
                    .await
                    .is_err()
            );
            assert!(client.destroy("Destructible", id).await.is_err());
            assert!(client.ws_url("Room", id, &[]).is_err());
        }
        fake.assert_nothing_sent();
    })
    .await;
}
