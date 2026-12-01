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
    Database {
        db: laravel::db::AnyConnection,
        persistent: tokio::sync::OnceCell<bool>,
    },
    #[cfg(feature = "redis")]
    Redis(String),
}

#[cfg(feature = "database")]
fn database_backend(db: laravel::db::AnyConnection) -> Backend {
    use laravel::config::database::{Host, Source};
    use percent_encoding::percent_decode_str;

    fn temporary_url(url: &str) -> bool {
        let database = url.strip_prefix("sqlite:").unwrap_or(url);
        let database = database.strip_prefix("//").unwrap_or(database);
        let (path, query) = database.split_once('?').unwrap_or((database, ""));
        let path = percent_decode_str(path).decode_utf8_lossy();
        let path = path.strip_prefix("file:").unwrap_or(&path);
        path.trim_ascii().is_empty()
            || path == ":memory:"
            || query
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .any(|(key, value)| {
                    percent_decode_str(key).decode_utf8_lossy() == "mode"
                        && percent_decode_str(value).decode_utf8_lossy() == "memory"
                })
    }

    let config = db.configuration();
    let persistent = if db.driver() != laravel::db::Driver::Sqlite {
        Some(true)
    } else if let Some(writer) = &config.write
        && !writer.hosts.is_empty()
    {
        Some(
            !writer
                .hosts
                .iter()
                .any(|host| matches!(host, Host::Url(url) if temporary_url(url))),
        )
    } else if let Source::Url(url) = &config.source {
        Some(!temporary_url(url))
    } else {
        #[cfg(feature = "database-sqlite")]
        if let Source::Sqlite(options) = &config.source
            && options
                .get_filename()
                .to_string_lossy()
                .trim_ascii()
                .is_empty()
        {
            // Laravel would resolve an empty SQLite filename to its base directory.
            return Backend::Invalid;
        }
        // Native options can come from a driver enabled only by the application.
        // Inspect the private writer when the first authenticated claim uses it.
        None
    };
    if persistent == Some(false) {
        Backend::Invalid
    } else {
        Backend::Database {
            db,
            persistent: tokio::sync::OnceCell::new_with(persistent),
        }
    }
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
                    .map_or(Backend::Invalid, database_backend)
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
            Backend::Database { db, persistent } => {
                use laravel::db::Driver;
                let persistent = persistent
                    .get_or_try_init(|| async {
                        db.query("SELECT file FROM pragma_database_list WHERE name = 'main'")
                            .use_write_connection()
                            .scalar::<String>()
                            .await
                            .map_err(|_| "ATOMS-E112")?
                            .map(|file| !file.is_empty())
                            .ok_or("ATOMS-E112")
                    })
                    .await?;
                if !persistent {
                    return Err("ATOMS-E111");
                }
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

#[cfg(all(test, feature = "database-sqlite"))]
mod tests {
    use super::*;
    use laravel::{
        config::database::ConnectionConfig,
        db::{DatabaseManager, sqlx::sqlite::SqliteConnectOptions},
    };

    #[test]
    fn blank_native_sqlite_filename_is_invalid_before_laravel_resolves_it() {
        let manager = DatabaseManager::new(&Default::default(), "/app");
        let db = manager
            .connect(ConnectionConfig::sqlite(
                SqliteConnectOptions::new().filename(""),
            ))
            .unwrap();
        assert!(matches!(database_backend(db), Backend::Invalid));
    }
}
