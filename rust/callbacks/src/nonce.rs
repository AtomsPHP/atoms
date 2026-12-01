use super::CallbackConfig;
use laravel::container::Registrar;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
pub enum NonceDriver {
    #[default]
    Unconfigured,
    /// A process-local store only for tests.
    TestMemory,
    #[cfg(feature = "database")]
    Database { connection: String },
    #[cfg(feature = "redis")]
    Redis { connection: String },
}

#[derive(Clone)]
pub(crate) struct Store {
    backend: Arc<Backend>,
    namespace: String,
    retention: Option<i64>,
}
enum Backend {
    Invalid,
    TestMemory(Mutex<HashMap<String, i64>>),
    #[cfg(feature = "database")]
    Database(laravel::db::AnyConnection),
    #[cfg(feature = "redis")]
    Redis(String),
}

impl Store {
    pub(crate) fn new(_app: &Registrar, config: &CallbackConfig) -> Self {
        let backend = match &config.nonces {
            NonceDriver::Unconfigured => Backend::Invalid,
            NonceDriver::TestMemory => Backend::TestMemory(Mutex::default()),
            #[cfg(feature = "database")]
            NonceDriver::Database { connection } => {
                // A private manager creates a separate connection identity. Its
                // writes cannot join a transaction open on an application pool.
                let manager = laravel::db::DatabaseManager::new(
                    &_app.config().database,
                    &_app.config().app.base_path,
                );
                let name = if connection.is_empty() {
                    &_app.config().database.default
                } else {
                    connection
                };
                manager
                    .connection(name)
                    .map_or(Backend::Invalid, Backend::Database)
            }
            #[cfg(feature = "redis")]
            NonceDriver::Redis { connection } => Backend::Redis(connection.clone()),
        };
        let retention = config
            .timestamp_window
            .checked_mul(2)
            .and_then(|n| n.checked_add(1))
            .and_then(|n| n.checked_add(config.clock_allowance))
            .and_then(|minimum| {
                let value = config.retention_seconds.unwrap_or(minimum);
                (value >= minimum).then_some(value)
            })
            .and_then(|n| i64::try_from(n).ok());
        Self {
            backend: Arc::new(backend),
            namespace: config.namespace.clone(),
            retention,
        }
    }

    /// Returns true only for a new, committed claim.
    pub(crate) async fn claim(&self, nonce: &str, now: i64) -> Result<bool, &'static str> {
        let ttl = self.retention.ok_or("ATOMS-E111")?;
        let expires = now
            .checked_add(ttl)
            .filter(|v| *v < i64::MAX / 1000)
            .ok_or("ATOMS-E111")?;
        if !matches!(self.backend.as_ref(), Backend::TestMemory(_))
            && (self.namespace.trim().is_empty() || self.namespace.contains('\0'))
        {
            return Err("ATOMS-E111");
        }
        let mut digest = Sha256::new();
        digest.update(self.namespace.as_bytes());
        digest.update([0]);
        digest.update(nonce.as_bytes());
        let key = format!("{:x}", digest.finalize());
        match self.backend.as_ref() {
            Backend::Invalid => Err("ATOMS-E111"),
            Backend::TestMemory(nonces) => {
                let mut nonces = nonces.lock().map_err(|_| "ATOMS-E112")?;
                nonces.retain(|_, expiry| *expiry >= now);
                if nonces.contains_key(&key) {
                    return Ok(false);
                }
                nonces.insert(key, expires);
                Ok(true)
            }
            #[cfg(feature = "database")]
            Backend::Database(db) => {
                use laravel::db::Driver;
                let delete = match db.driver() {
                    Driver::Postgres => "DELETE FROM atoms_callback_nonces WHERE expires_at < $1",
                    _ => "DELETE FROM atoms_callback_nonces WHERE expires_at < ?",
                };
                db.query(delete)
                    .bind(now)
                    .statement()
                    .await
                    .map_err(|_| "ATOMS-E112")?;
                let insert = match db.driver() {
                    Driver::Postgres => {
                        "INSERT INTO atoms_callback_nonces (nonce_hash, expires_at) VALUES ($1, $2)"
                    }
                    _ => "INSERT INTO atoms_callback_nonces (nonce_hash, expires_at) VALUES (?, ?)",
                };
                match db.query(insert).bind(key).bind(expires).statement().await {
                    Ok(result) if result.rows_affected() == 1 => Ok(true),
                    Err(error) if laravel::db::is_unique_violation(&error) => Ok(false),
                    _ => Err("ATOMS-E112"),
                }
            }
            #[cfg(feature = "redis")]
            Backend::Redis(connection) => {
                let redis = laravel::redis::connection(connection).map_err(|_| "ATOMS-E111")?;
                let result: Option<String> = redis
                    .command("SET")
                    .arg(format!("atoms:callback-nonce:{key}"))
                    .arg("1")
                    .arg("NX")
                    .arg("EX")
                    .arg(ttl)
                    .await
                    .map_err(|_| "ATOMS-E112")?;
                match result.as_deref() {
                    Some("OK") => Ok(true),
                    None => Ok(false),
                    _ => Err("ATOMS-E112"),
                }
            }
        }
    }
}
