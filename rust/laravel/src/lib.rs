//! Laravel application-side service provider. Register it with Application::configure().with_providers.
pub mod commands;
use async_trait::async_trait;
pub use atoms_callbacks as callbacks;
pub use atoms_client::{Client, Error, Keys, ResumableTicket, ResumeCookie, RetryPolicy};
use atoms_client::{Request, Response, Transport, TransportError};
use laravel::{
    config::{Config, Env},
    container::Registrar,
    foundation::ServiceProvider,
    http::{Method, client},
};
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub struct AtomsConfig {
    pub endpoint: String,
    pub shared_secret: String,
    pub previous_secret: Option<String>,
    pub manifest_hash: Option<String>,
    pub retry: RetryPolicy,
}

fn nonblank<T: AsRef<str>>(value: Option<T>) -> Option<T> {
    value.filter(|s| {
        s.as_ref()
            .bytes()
            .any(|b| !matches!(b, b' ' | b'\t'..=b'\r'))
    })
}

pub struct AtomsServiceProvider;
impl ServiceProvider for AtomsServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.set(AtomsConfig {
            endpoint: env
                .get("ATOMS_ENDPOINT")
                .unwrap_or_else(|| "http://127.0.0.1:8787".into()),
            shared_secret: env.get("ATOMS_SHARED_SECRET").unwrap_or_default(),
            previous_secret: nonblank(env.get("ATOMS_SHARED_SECRET_PREVIOUS")),
            manifest_hash: nonblank(env.get("ATOMS_MANIFEST_HASH")),
            retry: RetryPolicy::default(),
        });
        callbacks::register_defaults(config, env);
    }
    fn register(&self, app: &mut Registrar) {
        commands::register(app);
        app.singleton(|app| async move {
            let settings = app.config().section::<AtomsConfig>();
            let keys = Keys::from_base64(&settings.shared_secret)?;
            if let Some(previous) = nonblank(settings.previous_secret.as_deref()) {
                Keys::from_base64(previous)?;
            }
            let mut client = Client::new(&settings.endpoint, keys, Arc::new(LaravelTransport))?;
            client.retry = settings.retry.clone();
            client.manifest_hash = nonblank(settings.manifest_hash.as_ref()).cloned();
            Ok(client)
        });
        let config = app.config().section::<AtomsConfig>();
        callbacks::register(
            app,
            config.shared_secret.clone(),
            config.previous_secret.clone(),
        );
    }
}

struct LaravelTransport;
#[async_trait]
impl Transport for LaravelTransport {
    async fn send(&self, request: &Request) -> Result<Response, TransportError> {
        let method = Method::from_bytes(request.method.as_bytes())
            .map_err(|_| TransportError::InvalidRequest)?;
        let mut pending = client::request(method, request.url.clone());
        for (key, value) in &request.headers {
            pending = pending.header(key, value);
        }
        if let Some(bytes) = &request.body {
            pending = pending.body(bytes.clone(), "application/json");
        }
        let response = pending.await.map_err(|e| match e {
            client::Error::Connection(_) => TransportError::Connection,
            _ => TransportError::InvalidRequest,
        })?;
        Ok(Response {
            status: response.status().as_u16(),
            retry_after: response
                .header("retry-after")
                .and_then(|s| s.trim().parse::<u64>().ok())
                .map(Duration::from_secs),
            body: response.bytes().to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_optional_environment_settings_are_unset() {
        for blank in ["", " \t\n\x0b\x0c\r"] {
            let env = Env::from_iter([
                ("ATOMS_SHARED_SECRET_PREVIOUS", blank),
                ("ATOMS_MANIFEST_HASH", blank),
            ]);
            let mut config = Config::from_env(&env);
            AtomsServiceProvider.config(&mut config, &env);
            let settings = config.section::<AtomsConfig>();
            assert!(settings.previous_secret.is_none());
            assert!(settings.manifest_hash.is_none());
        }
    }
}
