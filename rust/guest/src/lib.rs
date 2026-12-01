//! Host operations available to a Rust-authored Atom. The same handler runs
//! against Wasm imports in a Worker and a scoped Host in native tests.
use std::{future::Future, pin::Pin, rc::Rc};

use serde::{Deserialize, Serialize};
pub use serde_json::{Value, json, value::RawValue};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Error {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
}

impl Error {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            class: (code == "atom_exception").then(|| "atoms_guest::Error".to_owned()),
        }
    }

    pub fn domain(message: impl Into<String>) -> Self {
        Self::new("atom_exception", message)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
pub type Operation<'a> = Pin<Box<dyn Future<Output = Result<Value>> + 'a>>;

pub trait Host {
    fn sync(&self, message: Value) -> Result<Value>;
    fn transaction(&self, callback: &mut dyn FnMut() -> Result<()>) -> Result<()>;
    fn request(&self, message: Value) -> Operation<'_>;
}

#[derive(Debug, Serialize, Deserialize)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: std::collections::BTreeMap<String, Vec<String>>,
    #[serde(deserialize_with = "response_bytes")]
    pub body: Vec<u8>,
}

fn response_bytes<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Vec<u8>, D::Error> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let encoded = String::deserialize(input)?;
    STANDARD.decode(encoded).map_err(serde::de::Error::custom)
}

#[derive(Clone)]
pub struct Context {
    host: Rc<dyn Host>,
    atom: Value,
}

impl Context {
    pub fn new(host: Rc<dyn Host>, atom: Value) -> Self {
        Self { host, atom }
    }

    pub fn db(&self) -> Database<'_> {
        Database(self.host.as_ref())
    }

    pub fn config(&self, key: &str) -> Result<Value> {
        Ok(self.host.sync(json!({"op":"config.get","key":key}))?["value"].clone())
    }

    pub async fn app(&self, method: &str, args: &[Value]) -> Result<Value> {
        let body = json!({"atom":self.atom,"method":method,"args":args}).to_string();
        let response = self
            .host
            .request(json!({"op":"app.call","body":body}))
            .await?;
        let failure = |reason: &str| {
            let atom = format!(
                "{}/{}",
                self.atom["type"].as_str().unwrap_or(""),
                self.atom["id"].as_str().unwrap_or("")
            );
            Error::domain(atoms_wire::catalog(
                "ATOMS-E083",
                &[("atom", &atom), ("method", method), ("reason", reason)],
            ))
        };
        let status = response["status"].as_u64().unwrap_or(0);
        let response_body = response["body"].as_str().unwrap_or("");
        if status != 200 {
            return Err(failure(&format!(
                "the monolith answered HTTP {status}: {}",
                callback_excerpt(response_body)
            )));
        }
        let envelope: Value = serde_json::from_str(response_body)
            .map_err(|e| failure(&format!("invalid callback response: {e}")))?;
        envelope
            .get("result")
            .cloned()
            .ok_or_else(|| failure("the monolith did not answer with a result envelope"))
    }

    pub fn dispatch(&self, job: &str, args: &serde_json::Map<String, Value>) -> Result<()> {
        enqueue(self.host.as_ref(), job, args)
    }

    pub async fn http(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
    ) -> Result<HttpResponse> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let reply = self
            .host
            .request(json!({
                "op":"http.fetch", "method":method, "url":url, "headers":headers,
                "body":body.map(|bytes| STANDARD.encode(bytes))
            }))
            .await?;
        serde_json::from_value(reply).map_err(|e| Error::new("ATOMS-E123", e.to_string()))
    }

    pub fn schedule(&self, name: &str, due_at_ms: i64) -> Result<()> {
        self.host
            .sync(json!({"op":"timer.schedule","name":name,"due_at_ms":due_at_ms}))?;
        Ok(())
    }

    pub fn cancel(&self, name: &str) -> Result<()> {
        self.host.sync(json!({"op":"timer.cancel","name":name}))?;
        Ok(())
    }

    pub fn scheduled_at(&self, name: &str) -> Result<Option<i64>> {
        Ok(self.host.sync(json!({"op":"timer.get","name":name}))?["due_at_ms"].as_i64())
    }

    pub fn send(&self, conn: &str, text: &str) -> Result<()> {
        self.host
            .sync(json!({"op":"ws.send","conn":conn,"payload":text}))?;
        Ok(())
    }

    pub fn send_binary(&self, conn: &str, bytes: &[u8]) -> Result<()> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        self.host
            .sync(json!({"op":"ws.send","conn":conn,"payload_b64":STANDARD.encode(bytes)}))?;
        Ok(())
    }

    /// A borrowed RawValue keeps its original number tokens, object order and whitespace.
    pub fn send_json<T: Serialize + ?Sized>(&self, conn: &str, value: &T) -> Result<()> {
        let payload = frame_payload(value)?;
        if let Some(array) = payload.get().trim_start().strip_prefix('[') {
            if array.trim_start().starts_with(']') {
                return self.send(conn, "{}");
            }
            return Err(Error::domain(
                "A structured WebSocket frame must be a JSON object, got list.",
            ));
        }
        self.send(conn, payload.get())
    }

    pub fn broadcast<T: Serialize + ?Sized>(&self, channel: &str, payload: &T) -> Result<()> {
        #[derive(Serialize)]
        struct Frame<'a> {
            kind: &'static str,
            channel: &'a str,
            payload: &'a RawValue,
        }
        // The frame is the enclosing object. Its nested payload can be a list,
        // including an empty list, just like the PHP broadcast method's array.
        let payload = frame_payload(payload)?;
        let frame = serde_json::to_string(&Frame {
            kind: "broadcast",
            channel,
            payload: &payload,
        })
        .map_err(|e| Error::domain(e.to_string()))?;
        self.host
            .sync(json!({"op":"ws.broadcast","channel":channel,"frame":frame}))?;
        Ok(())
    }

    pub fn close(&self, conn: &str, code: u16, reason: &str) -> Result<()> {
        self.host
            .sync(json!({"op":"ws.close","conn":conn,"code":code,"reason":reason}))?;
        Ok(())
    }
}

// Match CallbackFailed::excerpt: expose at most 200 printable ASCII bytes
// from the monolith's error body. Headers never enter the diagnostic.
fn callback_excerpt(body: &str) -> String {
    const EXCERPT_BYTES: usize = 200;
    let mut excerpt: String = body
        .bytes()
        .take(EXCERPT_BYTES)
        .map(|byte| {
            if (b' '..=b'~').contains(&byte) {
                char::from(byte)
            } else {
                '?'
            }
        })
        .collect();
    if body.len() > EXCERPT_BYTES {
        excerpt.push_str("...");
    }
    excerpt
}

fn frame_payload<T: Serialize + ?Sized>(value: &T) -> Result<Box<RawValue>> {
    let payload =
        serde_json::value::to_raw_value(value).map_err(|e| Error::domain(e.to_string()))?;
    // Inspect only the outer shape. Decoding into a Value here would discard
    // number spelling, whitespace and field order from a supplied RawValue.
    if payload.get().trim_start().starts_with(['{', '[']) {
        Ok(payload)
    } else {
        Err(Error::domain(
            "A structured WebSocket payload must be a JSON object or array.",
        ))
    }
}

fn enqueue(host: &dyn Host, job: &str, args: &serde_json::Map<String, Value>) -> Result<()> {
    let body = json!({"job":job,"args":args}).to_string();
    host.sync(json!({"op":"dispatch.enqueue","job":job,"body":body}))?;
    Ok(())
}

pub struct Database<'a>(&'a dyn Host);
pub struct Tx<'a>(Database<'a>);

impl Database<'_> {
    /// The callback returns a synchronous Result. Network I/O cannot be awaited here.
    ///
    /// ```compile_fail
    /// use atoms_guest::{Context, Value, Result};
    /// async fn example(ctx: Context) -> Result<Value> {
    ///     ctx.db().transaction(|_| ctx.app("ping", &[]).await)
    /// }
    /// ```
    ///
    /// ```compile_fail
    /// use atoms_guest::{Context, Value, Result};
    /// async fn example(ctx: Context) -> Result<Value> {
    ///     ctx.db().transaction(|_| async { ctx.http("GET", "https://example.org", &[], None).await.map(|_| Value::Null) })
    /// }
    /// ```
    pub fn transaction<T>(&self, f: impl FnOnce(&mut Tx<'_>) -> Result<T>) -> Result<T> {
        let mut result = None;
        let mut function = Some(f);
        self.0.transaction(&mut || {
            let run = function
                .take()
                .ok_or_else(|| Error::new("tx_state", "Repeated transaction entry"))?;
            result = Some(run(&mut Tx(Database(self.0)))?);
            Ok(())
        })?;
        result.ok_or_else(|| Error::new("tx_state", "Missing transaction entry"))
    }

    pub fn query(&self, sql: &str, bindings: &[Value]) -> Result<Vec<Value>> {
        let reply = self.sql(sql, bindings, "rows")?;
        atoms_wire::decode(reply["rows"].clone()).map_err(|e| Error::domain(e.to_string()))
    }

    pub fn execute(&self, sql: &str, bindings: &[Value]) -> Result<u64> {
        let reply = self.sql(sql, bindings, "run")?;
        reply["rows_written"]
            .as_u64()
            .ok_or_else(|| Error::domain("Missing SQL write count"))
    }

    fn sql(&self, sql: &str, bindings: &[Value], mode: &str) -> Result<Value> {
        // workerd binds every JavaScript number as REAL. Tag every Rust integer
        // parameter, including small ones, so SQLite stores it as INTEGER.
        let bindings = bindings
            .iter()
            .map(|v| match v.as_i64() {
                Some(n) => Ok(json!({"$atoms_int64":n.to_string()})),
                None => atoms_wire::encode(v),
            })
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| Error::domain(e.to_string()))?;
        self.0
            .sync(json!({"op":"sql.exec","sql":sql,"bindings":bindings,"mode":mode}))
    }
}

impl Tx<'_> {
    pub fn query(&self, sql: &str, bindings: &[Value]) -> Result<Vec<Value>> {
        self.0.query(sql, bindings)
    }
    pub fn execute(&self, sql: &str, bindings: &[Value]) -> Result<u64> {
        self.0.execute(sql, bindings)
    }
    pub fn dispatch(&self, job: &str, args: &serde_json::Map<String, Value>) -> Result<()> {
        enqueue(self.0.0, job, args)
    }
}

#[cfg(any(target_arch = "wasm32", test))]
mod pending;

#[cfg(target_arch = "wasm32")]
#[doc(hidden)]
pub mod wasm;

#[macro_export]
macro_rules! export_atom {
    ($handler:path, $descriptor:literal) => {
        #[cfg(target_arch = "wasm32")]
        #[used]
        #[unsafe(link_section = "atoms.descriptor")]
        static ATOM_DESCRIPTOR: [u8; include_bytes!($descriptor).len()] =
            *include_bytes!($descriptor);

        #[cfg(target_arch = "wasm32")]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn turn_start(ptr: u32, len: u32) -> u64 {
            unsafe { $crate::wasm::start(ptr, len, $handler) }
        }
    };
}
