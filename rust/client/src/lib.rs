//! Application-side RPC and ticket issuance. The HTTP transport is supplied by the adapter.
mod keys;
use async_trait::async_trait;
pub use atoms_wire::catalog;
pub use keys::{Keys, ResumableTicket, ResumeCookie, Ticket};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use rand::Rng;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt, sync::Arc, time::Duration};

const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');
fn segment(value: &str) -> Result<String, Error> {
    // WHATWG URL parsers, including the framework transport, normalize even
    // percent-encoded dot segments. They cannot identify a literal Atom there.
    if matches!(value, "" | "." | "..") {
        return Err(Error::invalid(
            "An Atom route segment cannot be empty, '.' or '..'",
        ));
    }
    Ok(escape(value))
}

fn escape(value: &str) -> String {
    utf8_percent_encode(value, SEGMENT).to_string()
}

#[derive(Debug)]
pub struct Error {
    pub code: String,
    pub status: Option<u16>,
    pub remote_class: Option<String>,
    pub retryable: bool,
    pub retry_after: Option<Duration>,
    pub message: String,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
impl Error {
    pub fn catalog(code: &str, params: &[(&str, &str)]) -> Self {
        Self::new(code, catalog(code, params))
    }
    fn new(code: &str, message: String) -> Self {
        Self {
            code: code.into(),
            status: None,
            remote_class: None,
            retryable: false,
            retry_after: None,
            message,
        }
    }
    fn invalid(message: &str) -> Self {
        Self::new("invalid_request", message.into())
    }
}
impl From<atoms_wire::WireError> for Error {
    fn from(e: atoms_wire::WireError) -> Self {
        Self::catalog("ATOMS-E022", &[("type", &e.to_string())])
    }
}

pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: BTreeMap<&'static str, String>,
    pub body: Option<Vec<u8>>,
}
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    pub retry_after: Option<Duration>,
}
/// Reading the remote response can fail after its side effects have committed.
pub enum TransportError {
    Connection,
    InvalidRequest,
}

#[async_trait]
pub trait Transport: Send + Sync {
    async fn send(&self, request: &Request) -> Result<Response, TransportError>;
}

#[derive(Clone)]
pub struct RetryPolicy {
    pub attempts: u32,
    pub backoff_base_ms: u64,
    pub jitter: bool,
}
impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            attempts: 3,
            backoff_base_ms: 100,
            jitter: true,
        }
    }
}

#[derive(Clone)]
pub struct Client {
    endpoint: String,
    pub keys: Keys,
    pub retry: RetryPolicy,
    pub manifest_hash: Option<String>,
    traceparent: Option<String>,
    transport: Arc<dyn Transport>,
}

#[derive(Clone, Copy)]
enum Operation<'a> {
    Invoke(&'a str),
    Destroy,
    Revoke,
}

impl Client {
    pub fn new(endpoint: &str, keys: Keys, transport: Arc<dyn Transport>) -> Result<Self, Error> {
        let url =
            url::Url::parse(endpoint).map_err(|_| Error::invalid("Invalid Atoms endpoint URL"))?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(Error::invalid(
                "Atoms endpoint requires an HTTP origin and optional path",
            ));
        }
        Ok(Self {
            endpoint: url.as_str().trim_end_matches('/').into(),
            keys,
            retry: RetryPolicy::default(),
            manifest_hash: None,
            traceparent: None,
            transport,
        })
    }

    /// Derive a per-request client so concurrent inbound requests retain their own traces.
    pub fn with_traceparent(&self, traceparent: Option<&str>) -> Self {
        Self {
            traceparent: traceparent.map(String::from),
            ..self.clone()
        }
    }

    pub fn ws_url(
        &self,
        atom_type: &str,
        id: &str,
        query: &[(&str, &str)],
    ) -> Result<String, Error> {
        let base = self.endpoint.replacen("http", "ws", 1);
        let mut url = format!("{base}/ws/{}/{}", segment(atom_type)?, segment(id)?);
        for (i, (key, value)) in query.iter().enumerate() {
            url.push(if i == 0 { '?' } else { '&' });
            url.push_str(&escape(key));
            url.push('=');
            url.push_str(&escape(value));
        }
        Ok(url)
    }

    pub async fn call<T: DeserializeOwned>(
        &self,
        atom_type: &str,
        id: &str,
        method: &str,
        args: impl Serialize,
    ) -> Result<T, Error> {
        let args = atoms_wire::encode(args)?;
        if !args.is_array() {
            return Err(Error::invalid("Invocation arguments must be positional"));
        }
        let url = format!(
            "{}/invoke/{}/{}/{}",
            self.endpoint,
            segment(atom_type)?,
            segment(id)?,
            segment(method)?
        );
        let mut request = self.request("POST", url);
        request
            .headers
            .insert("Content-Type", "application/json".into());
        request.body = Some(
            serde_json::to_vec(&json!({ "args":args }))
                .map_err(|_| Error::invalid("Invalid arguments"))?,
        );
        let result = self
            .execute(request, atom_type, id, Operation::Invoke(method))
            .await?;
        atoms_wire::decode(result).map_err(Error::from)
    }

    /// A lost DELETE response has an unknown outcome. Reusing this ID makes even a manual retry unsafe.
    pub async fn destroy(&self, atom_type: &str, id: &str) -> Result<bool, Error> {
        let url = format!(
            "{}/atoms/{}/{}",
            self.endpoint,
            segment(atom_type)?,
            segment(id)?
        );
        let value = self
            .execute(
                self.request("DELETE", url),
                atom_type,
                id,
                Operation::Destroy,
            )
            .await?;
        Ok(value
            .as_bool()
            .expect("decode_response validated destroyed"))
    }

    /// Revoke one browser grant. Supply the initial ticket's expiry to cover unspent tickets.
    /// Returns true when this request revoked access, false if no live grant was found.
    /// Repeating this operation is safe, including after a lost response.
    pub async fn revoke_grant(
        &self,
        atom_type: &str,
        id: &str,
        grant_id: &str,
        admit_expires_at: Option<u64>,
    ) -> Result<bool, Error> {
        if !keys::is_lower_hex(grant_id, 32) {
            return Err(Error::catalog(
                "ATOMS-E068",
                &[
                    ("type", atom_type),
                    ("id", id),
                    ("reason", "Invalid grant ID"),
                ],
            ));
        }
        let mut url = format!(
            "{}/atoms/{}/{}/grants?grantId={}",
            self.endpoint,
            segment(atom_type)?,
            segment(id)?,
            grant_id
        );
        if let Some(exp) = admit_expires_at {
            url.push_str(&format!("&admitExpiresAt={exp}"));
        }
        let value = self
            .execute(
                self.request("DELETE", url),
                atom_type,
                id,
                Operation::Revoke,
            )
            .await?;
        Ok(value.as_bool().expect("decode validated revoked"))
    }

    fn request(&self, method: &'static str, url: String) -> Request {
        let mut headers = BTreeMap::new();
        headers.insert("Authorization", format!("Bearer {}", self.keys.bearer()));
        headers.insert(
            "traceparent",
            self.traceparent.clone().unwrap_or_else(|| {
                let mut rng = rand::thread_rng();
                format!(
                    "00-{}-{}-01",
                    hex::encode(rng.r#gen::<[u8; 16]>()),
                    hex::encode(rng.r#gen::<[u8; 8]>())
                )
            }),
        );
        if let Some(hash) = &self.manifest_hash {
            headers.insert("X-Atoms-Manifest-Hash", hash.clone());
        }
        Request {
            method,
            url,
            headers,
            body: None,
        }
    }

    async fn execute(
        &self,
        request: Request,
        atom_type: &str,
        id: &str,
        operation: Operation<'_>,
    ) -> Result<Value, Error> {
        let attempts = if matches!(operation, Operation::Destroy) {
            1
        } else {
            self.retry.attempts.max(1)
        };
        for attempt in 1..=attempts {
            let mut error = match self.transport.send(&request).await {
                Ok(response) => match response.decode(atom_type, id, operation) {
                    Ok(value) => return Ok(value),
                    Err(error) => error,
                },
                Err(failure) => {
                    let mut error = Error::new(
                        "transport",
                        "Failed to send or read the Atoms request".into(),
                    );
                    error.retryable = matches!(failure, TransportError::Connection);
                    if matches!(operation, Operation::Destroy) {
                        error.message = "Destroy response unavailable; outcome unknown".into();
                    }
                    error
                }
            };
            if matches!(operation, Operation::Destroy) {
                error.retryable = false;
            }
            if !error.retryable || attempt == attempts {
                return Err(error);
            }
            let delay = self.retry.delay(attempt, error.retry_after);
            tokio::time::sleep(delay).await;
        }
        unreachable!("at least one attempt")
    }
}

impl RetryPolicy {
    fn delay(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {
        if let Some(hint) = retry_after.filter(|d| !d.is_zero()) {
            return hint;
        }
        let base = self
            .backoff_base_ms
            .saturating_mul(2u64.saturating_pow(attempt - 1))
            .max(1);
        Duration::from_millis(if self.jitter {
            rand::thread_rng().gen_range(base.div_ceil(2)..=base)
        } else {
            base
        })
    }
}

impl Response {
    fn decode(self, atom_type: &str, id: &str, operation: Operation<'_>) -> Result<Value, Error> {
        let mut envelope = serde_json::from_slice::<Value>(&self.body).unwrap_or(Value::Null);
        let success = (200..300).contains(&self.status);
        if success && !envelope["error"].is_object() {
            let (key, detail) = match operation {
                Operation::Invoke(_) => ("result", "Expected an invocation result"),
                Operation::Destroy => ("destroyed", "Expected a literal boolean destroyed field"),
                Operation::Revoke => ("revoked", "Expected a literal boolean revoked field"),
            };
            if let Some(value) = envelope.get_mut(key)
                && (matches!(operation, Operation::Invoke(_)) || value.is_boolean())
            {
                return Ok(value.take());
            }
            let mut error = Error::new("invalid_response", detail.into());
            error.status = Some(self.status);
            return Err(error);
        }

        let frame = &envelope["error"];
        let code = frame["code"].as_str().unwrap_or("invalid_response");
        let reason = frame["message"].as_str().unwrap_or(code);
        let class = frame["class"].as_str().filter(|_| code == "atom_exception");
        let (catalog_code, retryable) = match code {
            "unknown_atom_type" => (Some("ATOMS-E060"), false),
            "turn_deadline_exceeded" => (Some("ATOMS-E061"), false),
            "capacity_refused" | "rate_limited" => (Some("ATOMS-E062"), true),
            "atom_exception" if class.is_some() => (Some("ATOMS-E063"), false),
            "invalid_request" | "misconfigured" => (None, false),
            "machine_unavailable" | "directory_unavailable" | "deploy_in_progress" | "internal" => {
                (None, true)
            }
            _ => (None, frame["retryable"] == true),
        };
        let message = match catalog_code {
            Some(catalog_code) => catalog(
                catalog_code,
                &[
                    ("type", atom_type),
                    ("id", id),
                    (
                        "method",
                        match operation {
                            Operation::Invoke(name) => name,
                            _ => "",
                        },
                    ),
                    ("reason", reason),
                    ("message", reason),
                    ("class", class.unwrap_or("")),
                ],
            ),
            None => reason.into(),
        };
        Err(Error {
            code: code.into(),
            status: Some(self.status),
            remote_class: class.map(String::from),
            retryable: retryable && !success,
            retry_after: self.retry_after,
            message,
        })
    }
}
