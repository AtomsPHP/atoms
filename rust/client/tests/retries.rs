use async_trait::async_trait;
use atoms_client::{Client, Keys, Request, Response, Transport, TransportError};
use serde_json::json;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

struct Fake(Mutex<VecDeque<Result<Response, TransportError>>>);
#[async_trait]
impl Transport for Fake {
    async fn send(&self, _: &Request) -> Result<Response, TransportError> {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .expect("no additional requests")
    }
}
fn response(
    code: u16,
    body: serde_json::Value,
    retry_after: Option<u64>,
) -> Result<Response, TransportError> {
    Ok(Response {
        status: code,
        body: serde_json::to_vec(&body).unwrap(),
        retry_after: retry_after.map(Duration::from_secs),
    })
}

#[tokio::test(start_paused = true)]
async fn retry_after_overrides_backoff_and_connection_errors_use_the_attempt_number() {
    let replies = [
        response(429, json!({"error":{"code":"rate_limited"}}), Some(3)),
        Err(TransportError::Connection),
        response(200, json!({"result":14}), None),
    ];
    let transport = Arc::new(Fake(Mutex::new(replies.into_iter().collect())));
    let keys = Keys::from_base64("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").unwrap();
    let mut client = Client::new("http://localhost", keys, transport.clone()).unwrap();
    client.retry.jitter = false;
    let start = tokio::time::Instant::now();
    assert_eq!(
        client
            .call::<i64>("Bookings", "id", "count", [] as [i64; 0])
            .await
            .unwrap(),
        14
    );
    assert_eq!(start.elapsed(), Duration::from_millis(3200));
    assert!(transport.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_remote_exception_in_a_success_envelope_is_typed_by_its_wire_code() {
    let transport = Arc::new(Fake(Mutex::new([response(200,json!({"error":{"code":"atom_exception","class":"DomainException","message":"invalid reservation","retryable":true}}),None)].into_iter().collect())));
    let keys = Keys::from_base64("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").unwrap();
    let client = Client::new("https://atoms.example", keys, transport).unwrap();
    let e = client
        .call::<i64>("Bookings", "id", "count", [] as [i64; 0])
        .await
        .unwrap_err();
    assert_eq!(e.code, "atom_exception");
    assert!(!e.retryable);
    assert!(e.message.contains(
        "ATOMS-E063: DomainException thrown inside Bookings/id::count: invalid reservation"
    ));
}

#[tokio::test]
async fn invalid_grant_id_reports_the_revocation_fix_before_sending() {
    let keys = Keys::from_base64("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").unwrap();
    let client = Client::new(
        "https://atoms.example",
        keys,
        Arc::new(Fake(Mutex::default())),
    )
    .unwrap();
    let error = client
        .revoke_grant("Room", "room", "incorrect-grant-value", None)
        .await
        .unwrap_err();
    assert_eq!(error.code, "ATOMS-E069");
    assert!(
        error
            .message
            .contains("Cannot revoke the WebSocket grant for Room/room")
    );
    assert!(
        error
            .message
            .contains("Fix: Pass the 32-character lowercase hexadecimal grant ID")
    );
    assert!(!error.message.contains("incorrect-grant-value"));
}

#[tokio::test]
async fn revoke_grant_uses_server_bearer_and_encodes_initial_expiry() {
    struct RevokeTransport;
    #[async_trait]
    impl Transport for RevokeTransport {
        async fn send(&self, request: &Request) -> Result<Response, TransportError> {
            assert_eq!(request.method, "DELETE");
            assert_eq!(
                request.url,
                "https://atoms.example/atoms/Room/room%201/grants?grantId=000102030405060708090a0b0c0d0e0f&admitExpiresAt=1755200060000"
            );
            assert_eq!(
                request.headers["Authorization"],
                "Bearer Dx6RY9LS43pOQhM4PMdaUWx3lk9mfyiiJZFfJtvl9E0="
            );
            response(200, json!({"revoked":true}), None)
        }
    }
    let keys = Keys::from_base64("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").unwrap();
    let client = Client::new("https://atoms.example", keys, Arc::new(RevokeTransport)).unwrap();
    assert!(
        client
            .revoke_grant(
                "Room",
                "room 1",
                "000102030405060708090a0b0c0d0e0f",
                Some(1755200060000)
            )
            .await
            .unwrap()
    );
}
