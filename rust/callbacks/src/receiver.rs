use crate::{CallbackConfig, nonce::Store};
use atoms_client::{Keys, catalog};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use hmac::{Hmac, Mac};
use laravel::{
    axum::{
        body::Bytes,
        http::{HeaderMap, StatusCode, header},
        response::{IntoResponse, Response},
    },
    container::Inject,
};
use serde_json::{Value, json};
use sha2::Sha256;
use std::{
    fmt::Write,
    time::{SystemTime, UNIX_EPOCH},
};

pub struct CallbackError {
    status: StatusCode,
    code: &'static str,
    message: String,
}

impl CallbackError {
    fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }
    fn catalog(status: StatusCode, code: &'static str, context: &[(&str, &str)]) -> Self {
        Self::new(status, code, catalog(code, context))
    }
    pub fn argument(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "ATOMS-E024", message)
    }
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            message.into().replace(['\n', '\r', '\0'], " "),
        )
    }
}

pub(crate) struct Receiver {
    keys: Vec<Keys>,
    store: Store,
    config: CallbackConfig,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

impl Receiver {
    pub(crate) fn new(keys: Vec<Keys>, store: Store, config: CallbackConfig) -> Self {
        Self {
            keys,
            store,
            config,
        }
    }

    async fn handle(&self, headers: &HeaderMap, body: &[u8]) -> Result<Value, CallbackError> {
        let timestamp = header(headers, "x-atoms-timestamp");
        let nonce = header(headers, "x-atoms-nonce");
        let signature = STANDARD
            .decode(header(headers, "x-atoms-signature"))
            .unwrap_or_default();
        let prefix = format!("v1\n{timestamp}\n{nonce}\n");
        let valid = self.keys.iter().any(|key| {
            let mut mac =
                Hmac::<Sha256>::new_from_slice(key.callback_key()).expect("valid HMAC key");
            mac.update(prefix.as_bytes());
            mac.update(body);
            mac.verify_slice(&signature).is_ok()
        });
        if !valid {
            return Err(CallbackError::catalog(
                StatusCode::UNAUTHORIZED,
                "ATOMS-E064",
                &[],
            ));
        }
        let fresh = |now: i64| {
            timestamp.parse::<i64>().is_ok_and(|ts| {
                !timestamp.starts_with('+') && now.abs_diff(ts) <= self.config.timestamp_window
            })
        };
        let replay = || CallbackError::catalog(StatusCode::UNAUTHORIZED, "ATOMS-E065", &[]);
        let before_claim = now();
        if !fresh(before_claim) || nonce.is_empty() {
            return Err(replay());
        }
        let claimed = self
            .store
            .claim(nonce, before_claim)
            .await
            .map_err(|code| {
                tracing::error!(code, "Callback nonce recording failed");
                CallbackError::catalog(StatusCode::SERVICE_UNAVAILABLE, code, &[])
            })?;
        if !claimed || !fresh(now()) {
            return Err(replay());
        }

        let payload: Value = if body.iter().all(u8::is_ascii_whitespace) {
            Value::Null
        } else {
            serde_json::from_slice(body).map_err(|_| {
                CallbackError::new(
                    StatusCode::BAD_REQUEST,
                    "ATOMS-E064",
                    "Callback body was not valid JSON.",
                )
            })?
        };
        match header(headers, "x-atoms-kind") {
            "methods" => {
                let atom = payload["atom"]["type"].as_str().unwrap_or("");
                let method = payload["method"].as_str().unwrap_or("");
                let methods = self.config.methods.get(atom).ok_or_else(|| {
                    CallbackError::catalog(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "ATOMS-E066",
                        &[
                            ("atomType", atom),
                            ("expectedClass", &format!("{atom}\\Methods")),
                        ],
                    )
                })?;
                let handler = methods.handlers.get(method).ok_or_else(|| {
                    CallbackError::catalog(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "ATOMS-E030",
                        &[
                            ("atom", atom),
                            ("method", method),
                            ("methodsClass", &methods.name),
                        ],
                    )
                })?;
                let args = match payload.get("args") {
                    Some(Value::Array(args)) => args.clone(),
                    Some(Value::Object(args)) => args.values().cloned().collect(),
                    _ => Vec::new(),
                };
                let value = handler(args).await.inspect_err(|error| {
                    if error.status.is_server_error() {
                        tracing::error!(atom, method, "Callback Methods invocation failed");
                    }
                })?;
                Ok(json!({"result": value}))
            }
            "job" => {
                let name = payload["job"]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .unwrap_or("(none)");
                let handler = self.config.jobs.get(name).ok_or_else(|| {
                    CallbackError::catalog(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "ATOMS-E033",
                        &[("atom", "callback"), ("class", name)],
                    )
                })?;
                let args = payload
                    .get("args")
                    .filter(|v| !v.is_null())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                handler(args).await?;
                Ok(json!({"queued": true}))
            }
            kind => Err(CallbackError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "ATOMS-E066",
                format!("Unknown callback kind '{kind}'."),
            )),
        }
    }
}

pub(crate) async fn receive(
    receiver: Inject<Receiver>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (status, envelope) = match receiver.handle(&headers, &body).await {
        Ok(value) => (StatusCode::OK, value),
        Err(error) => (
            error.status,
            json!({"error":{"code":error.code,"message":error.message}}),
        ),
    };
    // Shared callback cases use PHP JSON_UNESCAPED_SLASHES with its default
    // Unicode escaping. Serialize integers directly through serde_json.
    let encoded = envelope.to_string();
    let mut output = String::with_capacity(encoded.len());
    for c in encoded.chars() {
        if c.is_ascii() {
            output.push(c)
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                write!(output, "\\u{unit:04x}").unwrap();
            }
        }
    }
    (status, [(header::CONTENT_TYPE, "application/json")], output).into_response()
}
