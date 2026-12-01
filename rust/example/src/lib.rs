pub mod counter;

use atoms_laravel::{AtomsConfig, AtomsServiceProvider, Client};
use axum::extract::Path;
use counter::Counter;
use laravel::config::config;
use laravel::{
    Application,
    container::Inject,
    foundation::ApplicationBuilder,
    http::{HeaderMap, Json},
};
use serde_json::{Value, json};

struct CounterType(String);

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_providers(|providers| {
            providers.add(AtomsServiceProvider);
        })
        .with_config(|config, env| {
            config.set(CounterType(
                env.get("ATOMS_COUNTER_TYPE")
                    .unwrap_or_else(|| "Counter".into()),
            ));
            if let Some(endpoint) = env.get("ATOMS_BASE_URL") {
                config.section_mut::<AtomsConfig>().endpoint = endpoint;
            }
        })
        .with_routing(|routing, _| {
            routing.routes(|routes| {
                routes.post("/counters/{id}/{by}", increment_and_read);
            });
        })
}

async fn increment_and_read(
    client: Inject<Client>,
    Path((id, by)): Path<(String, i64)>,
    headers: HeaderMap,
) -> laravel::Result<Json<Value>> {
    let client = client.with_traceparent(headers.get("traceparent").and_then(|h| h.to_str().ok()));
    let config = config();
    let counter = Counter::new(&client, &config.section::<CounterType>().0, &id);
    Ok(Json(
        json!({ "increment":counter.increment(by).await?, "value":counter.get_value().await? }),
    ))
}
