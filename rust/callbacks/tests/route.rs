mod support;

use atoms_callbacks::{CallbackConfig, NonceDriver};
use atoms_client::Keys;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use laravel::{
    Application, queue,
    testing::{MakesHttpRequests, TestResponse},
};
use serde_json::{Value, json};
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};
use support::*;

struct Signed {
    body: String,
    kind: &'static str,
    nonce: String,
    timestamp: String,
    signature: String,
}
impl Signed {
    fn new(root: &str, kind: &'static str, nonce: &str, body: String) -> Self {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            .to_string();
        let keys = Keys::from_base64(root).unwrap();
        let mut mac = Hmac::<Sha256>::new_from_slice(keys.callback_key()).unwrap();
        mac.update(format!("v1\n{timestamp}\n{nonce}\n{body}").as_bytes());
        Self {
            body,
            kind,
            nonce: nonce.into(),
            timestamp,
            signature: STANDARD.encode(mac.finalize().into_bytes()),
        }
    }
    async fn post(&self, app: &Application) -> TestResponse {
        app.post(PATH)
            .header("content-type", "application/json")
            .header("x-atoms-kind", self.kind)
            .header("x-AToms-Timestamp", &self.timestamp)
            .header("x-atoms-nonce", &self.nonce)
            .header("x-atoms-signature", &self.signature)
            .body(self.body.clone())
            .await
    }
    fn method(root: &str, nonce: &str) -> Self {
        Self::new(
            root,
            "methods",
            nonce,
            format!(
                "{}\n",
                json!({
                    "atom":{"type":"Vault","id":"é/1"}, "method":"echoBig", "args":[i64::MAX]
                })
            ),
        )
    }
}

#[tokio::test]
async fn configured_raw_route_rotation_replay_and_body_limit() {
    let app = application(VECTOR, PREVIOUS, NonceDriver::TestMemory, |config| {
        config.section_mut::<CallbackConfig>().max_body_bytes = 160;
    });
    app.get(PATH).await.assert_status(405);
    app.post("/atoms/callback").await.assert_status(404);
    for (key, id) in [(PREVIOUS, "old"), (VECTOR, "current")] {
        let signed = Signed::method(key, id);
        let response = signed.post(&app).await;
        response.assert_ok();
        assert_eq!(response.header("set-cookie"), None);
        assert_eq!(response.text(), r#"{"result":9223372036854775807}"#);
        signed.post(&app).await.assert_status(401);
    }
    app.post(PATH)
        .body("a".repeat(161))
        .await
        .assert_status(413);
    Signed::new(VECTOR, "methods", "invalid", "{".into())
        .post(&app)
        .await
        .assert_status(400);
}

#[tokio::test]
async fn blank_optional_settings_in_application_config_allow_signed_calls() {
    use atoms_laravel::{AtomsConfig, Client};
    for blank in ["", " \t\n\x0b\x0c\r"] {
        let app = application(VECTOR, PREVIOUS, NonceDriver::TestMemory, move |config| {
            let settings = config.section_mut::<AtomsConfig>();
            settings.previous_secret = Some(blank.into());
            settings.manifest_hash = Some(blank.into());
        });
        assert!(app.resolve::<Client>().await.manifest_hash.is_none());
        Signed::method(VECTOR, "current")
            .post(&app)
            .await
            .assert_ok();
        Signed::method(PREVIOUS, "previous")
            .post(&app)
            .await
            .assert_status(401);
    }
}

#[tokio::test]
async fn queue_delivery_and_failure_use_the_request_application() {
    let app = application(VECTOR, PREVIOUS, NonceDriver::TestMemory, |_| {});
    let body =
        |score: i64| json!({"job":SCORE,"args":{"score":score,"playerId":"ada"}}).to_string();
    let fake = app.scope(async || queue::fake()).await;
    let response = Signed::new(VECTOR, "job", "A", body(9)).post(&app).await;
    response.assert_ok();
    assert_eq!(response.text(), r#"{"queued":true}"#);
    fake.assert_pushed_where::<ScoreJob>(|j| j.player_id == "ada" && j.score == 9);
    drop(fake);
    let failure = Signed::new(VECTOR, "job", "B", body(-1)).post(&app).await;
    failure.assert_status(500);
    assert_eq!(
        failure.text(),
        r#"{"error":{"code":"internal","message":"Job could not be enqueued."}}"#
    );
}

#[tokio::test]
async fn storage_settings_are_checked_after_authentication() {
    for driver in [NonceDriver::Unconfigured, NonceDriver::TestMemory] {
        let app = application(VECTOR, PREVIOUS, driver, |config| {
            config.section_mut::<CallbackConfig>().retention_seconds = Some(1);
        });
        let signed = Signed::method(VECTOR, "nonce");
        let mut unsigned = Signed::method(VECTOR, "nonce");
        unsigned.signature.clear();
        unsigned.post(&app).await.assert_status(401);
        let response = signed.post(&app).await;
        response.assert_status(503);
        assert_eq!(
            serde_json::from_str::<Value>(&response.text()).unwrap()["error"]["code"],
            "ATOMS-E111"
        );
    }
}

#[cfg(feature = "database-sqlite")]
#[tokio::test]
async fn signed_callbacks_reject_temporary_sqlite_nonce_databases() {
    use laravel::{
        config::database::{ConnectionConfig, Endpoint},
        db::sqlx::sqlite::SqliteConnectOptions,
    };
    let migrated_memory = ConnectionConfig::sqlite(
        SqliteConnectOptions::new().filename("nonces").in_memory(true).shared_cache(true),
    ).initialize(
        "CREATE TABLE IF NOT EXISTS atoms_callback_nonces (nonce_hash TEXT PRIMARY KEY, expires_at INTEGER NOT NULL)",
    );
    for (name, connection) in [
        ("", ConnectionConfig::new("sqlite::memory:")),
        (
            "nonces",
            ConnectionConfig::new("sqlite://file:nonces?cache=shared&mode=memory"),
        ),
        ("nonces", ConnectionConfig::new("sqlite://?mode=rwc")),
        ("nonces", ConnectionConfig::new("sqlite://%3Amemory%3A")),
        (
            "nonces",
            ConnectionConfig::new("sqlite://nonces?m%6fde=%6demory"),
        ),
        (
            "nonces",
            ConnectionConfig::new("sqlite://unused.sqlite").write(Endpoint::new("sqlite::memory:")),
        ),
        ("nonces", migrated_memory),
    ] {
        let app = application(
            VECTOR,
            PREVIOUS,
            NonceDriver::Database {
                connection: name.into(),
            },
            move |config| {
                if name.is_empty() {
                    config.database.default = "nonces".into();
                } else {
                    let default = config.database.default.clone();
                    config
                        .database
                        .add_connection(default, ConnectionConfig::new("sqlite://unused.sqlite"));
                }
                config.database.add_connection("nonces", connection);
            },
        );
        let response = Signed::method(VECTOR, "nonpersistent").post(&app).await;
        response.assert_status(503);
        assert_eq!(
            serde_json::from_str::<Value>(&response.text()).unwrap()["error"]["code"],
            "ATOMS-E111"
        );
    }
}

#[cfg(feature = "database-sqlite")]
#[tokio::test]
async fn independent_apps_claim_once_and_user_rollback_cannot_restore_nonce() {
    use laravel::{
        config::database::ConnectionConfig,
        db::{self, sqlx::sqlite::SqliteConnectOptions},
        testing::MakesConsoleRequests,
    };
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nonces.sqlite");
    let app = |connection| {
        application(
            VECTOR,
            PREVIOUS,
            NonceDriver::Database {
                connection: "test".into(),
            },
            move |config| {
                config.database.default = "test".into();
                config
                    .database
                    .connections
                    .insert("test".into(), connection);
            },
        )
    };
    let first = app(ConnectionConfig::new(format!(
        "sqlite://{}?mode=rwc",
        path.display()
    )));
    let second = app(ConnectionConfig::sqlite(
        SqliteConnectOptions::new().filename(path),
    ));
    let signed = Signed::method(VECTOR, "simultaneous");
    let unavailable = signed.post(&first).await;
    unavailable.assert_status(503);
    assert_eq!(
        serde_json::from_str::<Value>(&unavailable.text()).unwrap()["error"]["code"],
        "ATOMS-E112"
    );
    first.command("migrate").await.assert_successful();
    let (a, b) = tokio::join!(signed.post(&first), signed.post(&second));
    let mut statuses = [a.status().as_u16(), b.status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 401]);

    let retained = Signed::method(VECTOR, "inside-app-transaction");
    first
        .scope(async || {
            let result = db::default_connection()
                .unwrap()
                .transaction(async |_| {
                    retained.post(&first).await.assert_ok();
                    Err::<(), _>(laravel::abort_with(500, "user rollback"))
                })
                .await;
            assert!(result.is_err());
        })
        .await;
    retained.post(&second).await.assert_status(401);
}

#[cfg(all(unix, feature = "redis"))]
#[tokio::test]
#[ignore = "starts an installed redis-server on a temporary Unix socket"]
async fn redis_shared_nonce_claim_has_expiry() {
    use laravel::config::redis::ConnectionConfig;
    use sha2::Digest;
    use std::{
        process::{Child, Command, Stdio},
        time::Duration,
    };
    struct Redis(Child);
    impl Drop for Redis {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("redis.sock");
    let _server = Redis(
        Command::new("redis-server")
            .args([
                "--port",
                "0",
                "--save",
                "",
                "--appendonly",
                "no",
                "--unixsocket",
            ])
            .arg(&socket)
            .current_dir(directory.path())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !socket.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "Redis startup timed out"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let app = || {
        let url = format!("redis+unix://{}", socket.display());
        application(
            VECTOR,
            PREVIOUS,
            NonceDriver::Redis {
                connection: "nonces".into(),
            },
            move |config| {
                config
                    .redis
                    .add_connection("nonces", ConnectionConfig::new(url));
            },
        )
    };
    let a = app();
    let b = app();
    let signed = Signed::method(VECTOR, "redis-claim");
    let (first, second) = tokio::join!(signed.post(&a), signed.post(&b));
    let mut statuses = [first.status().as_u16(), second.status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 401], "{} {}", first.text(), second.text());
    let key = format!(
        "atoms:callback-nonce:{:x}",
        Sha256::digest(b"test/atoms\0redis-claim")
    );
    let ttl: i64 = a
        .scope(async || {
            laravel::redis::connection("nonces")
                .unwrap()
                .command("TTL")
                .arg(key)
                .await
                .unwrap()
        })
        .await;
    assert!((660..=661).contains(&ttl), "unexpected TTL {ttl}");
}
