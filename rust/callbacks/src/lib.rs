//! Laravel application services for signed Atom callbacks.
mod nonce;
mod receiver;

use atoms_client::Keys;
use laravel::{
    config::{Config, Env},
    container::Registrar,
    queue,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{collections::HashMap, future::Future, pin::Pin, sync::Arc};

pub use nonce::NonceDriver;
pub use receiver::CallbackError;

type Handler<A, R> =
    Arc<dyn Fn(A) -> Pin<Box<dyn Future<Output = Result<R, CallbackError>> + Send>> + Send + Sync>;
#[derive(Clone, Default)]
struct Methods {
    name: String,
    handlers: HashMap<String, Handler<Vec<Value>, Value>>,
}

/// Configure with `with_config`; the default rejects signed callbacks until an
/// operator selects shared nonce storage or explicitly requests test memory.
#[derive(Clone)]
pub struct CallbackConfig {
    pub path: String,
    pub max_body_bytes: usize,
    pub timestamp_window: u64,
    pub clock_allowance: u64,
    pub retention_seconds: Option<u64>,
    pub namespace: String,
    pub nonces: NonceDriver,
    methods: HashMap<String, Methods>,
    jobs: HashMap<String, Handler<Value, ()>>,
}

impl Default for CallbackConfig {
    fn default() -> Self {
        Self {
            path: "/atoms/callback".into(),
            max_body_bytes: 1024 * 1024,
            timestamp_window: 300,
            clock_allowance: 60,
            retention_seconds: None,
            namespace: String::new(),
            nonces: NonceDriver::Unconfigured,
            methods: HashMap::new(),
            jobs: HashMap::new(),
        }
    }
}

impl CallbackConfig {
    /// Register an explicit wire name. The handler runs in the request's
    /// application scope and can resolve its typed services with laravel::resolve.
    pub fn method<F, Fut>(&mut self, atom: &str, methods: &str, name: &str, handler: F)
    where
        F: Fn(Vec<Value>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Value, CallbackError>> + Send + 'static,
    {
        let methods = self.methods.entry(atom.into()).or_insert_with(|| Methods {
            name: methods.into(),
            handlers: HashMap::new(),
        });
        methods
            .handlers
            .insert(name.into(), Arc::new(move |args| Box::pin(handler(args))));
    }

    /// Decode named wire arguments, construct the concrete framework job and
    /// dispatch it through the application's current queue (including its fake).
    pub fn job<A, J, F>(&mut self, name: &str, constructor: F)
    where
        A: DeserializeOwned + Send + 'static,
        J: queue::Job + Send + 'static,
        F: Fn(A) -> J + Send + Sync + 'static,
    {
        let constructor = Arc::new(constructor);
        self.jobs.insert(
            name.into(),
            Arc::new(move |args| {
                let constructor = constructor.clone();
                Box::pin(async move {
                    let args = serde_json::from_value(args)
                        .map_err(|error| CallbackError::argument(error.to_string()))?;
                    queue::dispatch(constructor(args)).await.map_err(|error| {
                        tracing::error!(%error, "Callback job enqueue failed");
                        CallbackError::internal("Job could not be enqueued.")
                    })?;
                    Ok(())
                })
            }),
        );
    }
}

pub fn register_defaults(config: &mut Config, env: &Env) {
    let mut settings = CallbackConfig::default();
    settings.path = env.get("ATOMS_CALLBACK_PATH").unwrap_or(settings.path);
    settings.timestamp_window = env
        .get("ATOMS_CALLBACK_TIMESTAMP_WINDOW")
        .unwrap_or(settings.timestamp_window);
    settings.max_body_bytes = env
        .get("ATOMS_CALLBACK_MAX_BODY_BYTES")
        .unwrap_or(settings.max_body_bytes);
    settings.clock_allowance = env
        .get("ATOMS_CALLBACK_NONCE_CLOCK_ALLOWANCE_SECONDS")
        .unwrap_or(settings.clock_allowance);
    settings.retention_seconds = env.get("ATOMS_CALLBACK_NONCE_RETENTION_SECONDS");
    settings.namespace = env
        .get("ATOMS_CALLBACK_NONCE_NAMESPACE")
        .unwrap_or_default();
    settings.nonces = match env.get::<String>("ATOMS_CALLBACK_NONCE_DRIVER").as_deref() {
        Some("memory") => NonceDriver::TestMemory,
        #[cfg(feature = "database")]
        Some("database") => NonceDriver::Database {
            connection: env
                .get("ATOMS_CALLBACK_NONCE_DB_CONNECTION")
                .unwrap_or_default(),
        },
        #[cfg(feature = "redis")]
        Some("redis") => NonceDriver::Redis {
            connection: env
                .get("ATOMS_CALLBACK_NONCE_REDIS_CONNECTION")
                .unwrap_or_else(|| "default".into()),
        },
        _ => NonceDriver::Unconfigured,
    };
    config.set(settings);
}

pub fn register(app: &mut Registrar, current_root: String, previous_root: Option<String>) {
    let previous_root =
        previous_root.filter(|root| root.bytes().any(|b| !matches!(b, b' ' | b'\t'..=b'\r')));
    let config = app.config().section::<CallbackConfig>().clone();
    let path = config.path.clone();
    let limit = config.max_body_bytes;
    #[cfg(feature = "database")]
    app.migrations().add(laravel::db::migrations!("migrations"));
    let store = nonce::Store::new(app, &config);
    app.singleton(move |_| {
        let keys = std::iter::once(current_root.as_str())
            .chain(previous_root.as_deref())
            .map(Keys::from_base64)
            .collect::<Result<Vec<_>, _>>();
        let config = config.clone();
        let store = store.clone();
        async move {
            let keys = keys.map_err(|e| laravel::abort_with(500, e.to_string()))?;
            Ok(receiver::Receiver::new(keys, store, config))
        }
    });
    app.routing().routes(move |route| {
        route
            .post(&path, receiver::receive)
            .middleware(laravel::http::middleware::LimitBody::bytes(limit));
    });
}
