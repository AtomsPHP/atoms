use atoms_callbacks::{CallbackConfig, CallbackError, NonceDriver};
use atoms_laravel::AtomsServiceProvider;
use laravel::{
    Application,
    config::{Config, Env},
    container::Inject,
    queue::{Queueable, job},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Mutex;

pub const PATH: &str = "/receiver/custom-path";
pub const VECTOR: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
pub const PREVIOUS: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHgA=";
const METHODS: &str = r"Atoms\Tests\Integration\Adapters\Fixtures\GameRoom\Methods";
pub const SCORE: &str = r"Atoms\Tests\Integration\Adapters\Fixtures\RecordScoreJob";

#[derive(Default)]
pub struct AppService {
    pub jobs: Mutex<Vec<String>>,
}

impl AppService {
    fn echo(&self, value: i64) -> Value {
        json!(value)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScoreArgs {
    player_id: String,
    score: i64,
}
#[derive(Queueable)]
pub struct ScoreJob {
    pub player_id: String,
    pub score: i64,
}
#[job]
impl ScoreJob {
    async fn handle(self) -> laravel::Result<()> {
        if self.score < 0 {
            return Err(laravel::abort_with(500, "private queue failure"));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotifyArgs {
    atom_id: String,
    note: String,
}
#[derive(Queueable)]
struct Notify {
    atom_id: String,
    note: String,
}
#[job]
impl Notify {
    async fn handle(self, service: Inject<AppService>) -> laravel::Result<()> {
        service
            .jobs
            .lock()
            .unwrap()
            .push(format!("{}/{}", self.atom_id, self.note));
        Ok(())
    }
}

fn integer(value: Option<&Value>) -> Result<i64, CallbackError> {
    let value = value.unwrap_or(&Value::Null);
    value.as_i64().ok_or_else(|| {
        CallbackError::argument(format!(
            "Cannot denormalize {} into int.",
            value
                .as_str()
                .map_or_else(|| value.to_string(), |s| format!("'{s}'")),
        ))
    })
}

pub fn application(
    root: &str,
    previous: &str,
    driver: NonceDriver,
    configure: impl FnOnce(&mut Config) + 'static,
) -> Application {
    Application::configure()
        .replace_env(Env::from_iter([
            ("ATOMS_SHARED_SECRET", root),
            ("ATOMS_SHARED_SECRET_PREVIOUS", previous),
            ("QUEUE_CONNECTION", "sync"),
            ("APP_ENV", "testing"),
        ]))
        .with_providers(|providers| {
            providers.add(AtomsServiceProvider);
        })
        .with_config(move |config, _| {
            let callbacks = config.section_mut::<CallbackConfig>();
            callbacks.path = PATH.into();
            callbacks.nonces = driver;
            callbacks.namespace = "test/atoms".into();
            callbacks.method("GameRoom", METHODS, "add", |args| async move {
                Ok(json!(
                    integer(args.first())?
                        .checked_add(integer(args.get(1))?)
                        .ok_or_else(|| CallbackError::argument("Addition overflows int."))?
                ))
            });
            callbacks.method("GameRoom", METHODS, "snapshot", |_| async {
                Ok(json!({"name":"ada","score":7}))
            });
            callbacks.method("GameRoom", METHODS, "boom", |_| async {
                Err(CallbackError::internal("RuntimeException: boom"))
            });
            callbacks.method("Vault", "VaultMethods", "echoBig", |args| async move {
                let service = laravel::resolve::<AppService>()
                    .await
                    .map_err(|error| CallbackError::internal(error.to_string()))?;
                Ok(service.echo(integer(args.first())?))
            });
            callbacks.job(SCORE, |args: ScoreArgs| ScoreJob {
                player_id: args.player_id,
                score: args.score,
            });
            callbacks.job(r"App\Jobs\Notify", |args: NotifyArgs| Notify {
                atom_id: args.atom_id,
                note: args.note,
            });
            configure(config);
        })
        .with_services(|services| {
            services.instance(AppService::default());
        })
        .with_routing(|routing, _| {
            routing.routes(|route| {
                route.get("/observed-jobs", |service: Inject<AppService>| async move {
                    service.jobs.lock().unwrap().join("\n")
                });
            });
        })
        .create()
}
