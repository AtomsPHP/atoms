use super::{
    EnvironmentArgs, Target,
    project::{self, Environment, Sources},
    secrets,
};
use anyhow::{Context, Result, anyhow, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};
const STAMP: &str = "atoms-runtime.json";

pub enum Operation {
    Dev {
        port: u16,
        no_build: bool,
    },
    Deploy {
        dry_run: bool,
        outdir: Option<PathBuf>,
    },
}

struct Worker {
    root: PathBuf,
    dir: PathBuf,
    name: String,
    settings: Environment,
    vars: BTreeMap<String, String>,
}
impl Worker {
    fn load(root: &Path, args: EnvironmentArgs) -> Result<Self> {
        let root = project::app(root)?.to_owned();
        let mut config = project::config(&root)?;
        ensure!(
            !args.env.is_empty() && !args.env.contains(['/', '\\']),
            "invalid environment name"
        );
        let settings = config.environments.remove(&args.env).ok_or_else(|| {
            anyhow!(atoms_wire::catalog(
                "ATOMS-E070",
                &[("reason", &format!("unknown environment {}", args.env))]
            ))
        })?;
        ensure!(
            !settings.worker_name.trim().is_empty(),
            "worker_name is required for {}",
            args.env
        );
        let dir = root
            .join(args.worker_dir.unwrap_or_else(|| "atoms-worker".into()))
            .canonicalize()
            .map_err(|e| {
                anyhow!(atoms_wire::catalog(
                    "ATOMS-E076",
                    &[
                        ("environment", &args.env),
                        ("reason", &format!("could not open Worker directory: {e}"))
                    ]
                ))
            })?;
        let vars = secrets::dotenv(&root.join(format!(".env.atoms.{}", args.env)))?;
        Ok(Self {
            root,
            dir,
            name: args.env,
            settings,
            vars,
        })
    }
    fn lookup(&self, key: &str) -> Option<String> {
        env::var(key)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.vars.get(key).filter(|s| !s.trim().is_empty()).cloned())
    }
    fn callback(&self, flag: Option<String>, local: bool) -> Result<Option<String>> {
        if let Some(url) = flag.or_else(|| self.lookup("ATOMS_CALLBACK_URL")) {
            return Ok(Some(url));
        }
        let declared = self.settings.callback_url.trim();
        if !declared.contains("${") {
            return Ok((!declared.is_empty()).then(|| declared.into()));
        }
        let key = declared
            .strip_prefix("${")
            .and_then(|s| s.strip_suffix('}'))
            .filter(|k| secrets::variable_name(k))
            .context("invalid callback_url placeholder")?;
        let value = self.lookup(key);
        ensure!(local || value.is_some(), "callback_url requires {key}");
        Ok(value)
    }
    fn config(&self, callback: Option<&str>) -> Result<Value> {
        let path = ["wrangler.jsonc", "wrangler.json"]
            .map(|s| self.dir.join(s))
            .into_iter()
            .find(|p| p.is_file())
            .context("missing wrangler.jsonc or wrangler.json")?;
        let mut doc: Value = json5::from_str(&fs::read_to_string(path)?)?;
        let obj = doc.as_object_mut().context("invalid Wrangler config")?;
        obj.insert("name".into(), json!(self.settings.worker_name));
        for key in ["env", "route", "routes"] {
            obj.remove(key);
        }
        let routes: Vec<_> = self
            .settings
            .custom_domains
            .iter()
            .map(|p| json!({"pattern":p,"custom_domain":true}))
            .collect();
        if !routes.is_empty() {
            obj.insert("routes".into(), routes.into());
        }
        let vars = obj
            .entry("vars")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("invalid Wrangler vars")?;
        if self.settings.debug_endpoints {
            vars.insert("ATOMS_DEBUG_ENDPOINTS".into(), json!("1"));
        }
        if let Some(url) = callback {
            let code = "import {validateCallbackUrl} from './src/config.js'; const error=validateCallbackUrl(process.env.ATOMS_VALIDATE_CALLBACK_URL); if(error){console.error(error);process.exit(1)}";
            ensure!(
                secrets::plain_child("node")
                    .current_dir(&self.dir)
                    .args(["--input-type=module", "-e", code])
                    .env("ATOMS_VALIDATE_CALLBACK_URL", url)
                    .status()?
                    .success(),
                "invalid callback URL"
            );
            vars.insert("ATOMS_CALLBACK_URL".into(), json!(url));
        }
        Ok(doc)
    }
    fn validate_stamp(&self) -> Result<()> {
        let stamp: Value = serde_json::from_slice(
            &fs::read(self.dir.join(STAMP)).context("missing atoms-runtime.json")?,
        )?;
        let package = "@atomsphp/runtime-cloudflare";
        let version = env!("CARGO_PKG_VERSION");
        let found = stamp["version"].as_str().unwrap_or("unknown");
        ensure!(
            stamp["package"] == package && found == version,
            "{}",
            atoms_wire::catalog(
                "ATOMS-E108",
                &[
                    ("dir", &self.dir.display().to_string()),
                    ("package", package),
                    ("found", found),
                    ("expected", version),
                    ("command", "atoms-runtime-cloudflare upgrade atoms-worker")
                ]
            )
        );
        Ok(())
    }
    fn wrangler(&self) -> Result<Command> {
        let local = self.dir.join("node_modules/.bin/wrangler");
        let bin = match env::var_os("ATOMS_WRANGLER_BIN").filter(|s| !s.is_empty()) {
            Some(s) => fs::canonicalize(s).context("invalid ATOMS_WRANGLER_BIN")?,
            None if local.is_file() => local,
            None => PathBuf::from("wrangler"),
        };
        let mut cmd = Command::new(bin);
        cmd.current_dir(&self.dir)
            .env_remove("ATOMS_SHARED_SECRET")
            .env_remove("ATOMS_SHARED_SECRET_PREVIOUS");
        if env::var_os("CI").is_none() {
            cmd.env("CI", "true");
        }
        if env::var_os("WRANGLER_SEND_METRICS").is_none() {
            cmd.env("WRANGLER_SEND_METRICS", "false");
        }
        if let Some(token) = self.lookup("CLOUDFLARE_API_TOKEN") {
            cmd.env("CLOUDFLARE_API_TOKEN", token);
        }
        if let Some(account) = self.lookup("CLOUDFLARE_ACCOUNT_ID").or_else(|| {
            (!self.settings.account_id.is_empty()).then(|| self.settings.account_id.clone())
        }) {
            cmd.env("CLOUDFLARE_ACCOUNT_ID", account);
        }
        Ok(cmd)
    }
    fn run(&self, mut cmd: Command, task: &str) -> Result<()> {
        let status = foreground(&mut cmd).map_err(|e| {
            anyhow!(atoms_wire::catalog(
                "ATOMS-E073",
                &[("environment", &self.name), ("reason", &e.to_string())]
            ))
        })?;
        ensure!(
            status.success(),
            "{}",
            atoms_wire::catalog(
                "ATOMS-E074",
                &[("command", task), ("status", &status.to_string())]
            )
        );
        Ok(())
    }
}
// Keep the Worker lock and temporary config until Wrangler exits, including
// when a terminal or supervisor interrupts the native CLI.
#[cfg(unix)]
fn foreground(cmd: &mut Command) -> std::io::Result<std::process::ExitStatus> {
    use signal_hook::{
        consts::{SIGHUP, SIGINT, SIGTERM},
        flag, low_level,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let pending = Arc::new(AtomicUsize::new(0));
    let mut handlers = Vec::new();
    let result = (|| {
        for signal in [SIGINT, SIGTERM, SIGHUP] {
            handlers.push(flag::register_usize(
                signal,
                Arc::clone(&pending),
                signal as usize,
            )?);
        }
        let mut child = cmd.spawn()?;
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            let signal = pending.swap(0, Ordering::SeqCst);
            if signal != 0 {
                // The child has not been reaped, so its PID cannot be reused.
                unsafe {
                    libc::kill(child.id() as libc::pid_t, signal as libc::c_int);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    })();
    for handler in handlers {
        low_level::unregister(handler);
    }
    result
}
#[cfg(not(unix))]
fn foreground(cmd: &mut Command) -> std::io::Result<std::process::ExitStatus> {
    cmd.status()
}

pub fn serve(root: &Path, target: Target, operation: Operation) -> Result<()> {
    let worker = Worker::load(root, target.environment)?;
    worker.validate_stamp()?;
    let callback = worker.callback(
        target.callback_url,
        matches!(operation, Operation::Dev { .. }),
    )?;
    let config = worker.config(callback.as_deref()).map_err(|e| {
        anyhow!(atoms_wire::catalog(
            "ATOMS-E076",
            &[("environment", &worker.name), ("reason", &format!("{e:#}"))]
        ))
    })?;
    eprintln!("Worker {} ({})", worker.settings.worker_name, worker.name);
    for domain in &worker.settings.custom_domains {
        eprintln!("Custom domain {domain}");
    }
    let lock_dir = worker.dir.join(".wrangler/deploy");
    fs::create_dir_all(&lock_dir)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_dir.join("atoms.lock"))?;
    lock.try_lock()
        .context("another atoms dev or deploy is using this Worker")?;
    let mut generated = tempfile::Builder::new()
        .prefix(".wrangler.atoms-")
        .suffix(".json")
        .tempfile_in(&worker.dir)?;
    serde_json::to_writer(&mut generated, &config)?;
    generated.flush()?;
    if matches!(operation, Operation::Dev { no_build: true, .. }) {
        let entry = fs::read_to_string(worker.dir.join("src/bundle.generated.js"))?;
        ensure!(
            entry.starts_with("// Atoms Worker Rust ABI 1\n")
                && fs::read_to_string(worker.dir.join("release/rust-abi"))?.trim() == "1",
            "{}",
            atoms_wire::catalog(
                "ATOMS-E115",
                &[(
                    "reason",
                    "Incompatible staged Rust guest ABI. Run atoms dev without --no-build."
                )]
            )
        );
    } else {
        let artifacts = if target.rust_bundle.is_empty() {
            Sources::locate(&worker.root, false)?
                .pack(None, Some(&worker.root.join(".atoms/build")))?
        } else {
            target.rust_bundle
        };
        atoms_packager::stage(&worker.dir, &artifacts, None)?;
    }
    let mut cmd = worker.wrangler()?;
    let task = match operation {
        Operation::Dev { port, .. } => {
            secrets::prepare(&worker.root, &worker.dir)?;
            cmd.args(["dev", "--port", &port.to_string()]);
            "dev"
        }
        Operation::Deploy { dry_run, outdir } => {
            cmd.arg("deploy");
            if dry_run {
                cmd.arg("--dry-run");
            }
            if let Some(dir) = outdir {
                cmd.arg("--outdir").arg(env::current_dir()?.join(dir));
            }
            "deploy"
        }
    };
    cmd.arg("--config").arg(generated.path());
    worker.run(cmd, task)
}
pub fn management(
    root: &Path,
    args: EnvironmentArgs,
    rollback: Option<(Option<String>, Option<String>)>,
) -> Result<()> {
    let worker = Worker::load(root, args)?;
    let mut cmd = worker.wrangler()?;
    let task = if let Some((version, message)) = rollback {
        cmd.arg("rollback");
        if let Some(v) = version {
            cmd.arg(v);
        }
        if let Some(m) = message {
            cmd.arg("--message").arg(m);
        }
        cmd.arg("--yes");
        "rollback"
    } else {
        cmd.args(["versions", "list", "--json"]);
        "versions list"
    };
    cmd.arg("--name").arg(&worker.settings.worker_name);
    worker.run(cmd, task)
}

#[derive(clap::Subcommand)]
pub enum SecretTask {
    /// Store configuration for Atom code.
    #[command(name = "secrets:set")]
    Set {
        #[command(flatten)]
        target: EnvironmentArgs,
        key: String,
        value: Option<String>,
    },
    /// List the names of secrets on the Worker.
    #[command(name = "secrets:list")]
    List {
        #[command(flatten)]
        target: EnvironmentArgs,
    },
    /// Read a base64 shared secret from stdin.
    #[command(name = "shared-secret:set")]
    SharedSet {
        #[command(flatten)]
        target: EnvironmentArgs,
        #[arg(long)]
        previous: bool,
        #[arg(long)]
        force: bool,
    },
    /// Remove the previous shared secret after rotation.
    #[command(name = "shared-secret:unset")]
    SharedUnset {
        #[command(flatten)]
        target: EnvironmentArgs,
    },
}
#[derive(serde::Deserialize)]
struct Secret {
    name: String,
}

impl Worker {
    fn secret_list(&self) -> Result<Vec<Secret>> {
        let result = self
            .wrangler()?
            .args([
                "secret",
                "list",
                "--name",
                &self.settings.worker_name,
                "--format",
                "json",
            ])
            .output()?;
        ensure!(
            result.status.success(),
            "{}",
            atoms_wire::catalog(
                "ATOMS-E074",
                &[
                    ("command", "secret list"),
                    ("status", &result.status.to_string())
                ]
            )
        );
        Ok(serde_json::from_slice(&result.stdout)?)
    }
    fn put(&self, key: &str, value: &str) -> Result<()> {
        use std::process::Stdio;
        let mut child = self
            .wrangler()?
            .args(["secret", "put", key, "--name", &self.settings.worker_name])
            .stdin(Stdio::piped())
            .spawn()?;
        let write = child
            .stdin
            .take()
            .context("missing Wrangler stdin")?
            .write_all(value.as_bytes());
        let status = child.wait()?;
        ensure!(
            status.success(),
            "{}",
            atoms_wire::catalog(
                "ATOMS-E074",
                &[("command", "secret put"), ("status", &status.to_string())]
            )
        );
        Ok(write?)
    }
}
pub fn secret(root: &Path, task: SecretTask) -> Result<()> {
    let primary = "ATOMS_SHARED_SECRET";
    let old = "ATOMS_SHARED_SECRET_PREVIOUS";
    match task {
        SecretTask::List { target } => {
            for item in Worker::load(root, target)?.secret_list()? {
                println!("{}", item.name);
            }
        }
        SecretTask::SharedSet {
            target,
            previous,
            force,
        } => {
            let key = if previous { old } else { primary };
            let value = std::io::read_to_string(std::io::stdin())?;
            let value = value.trim();
            atoms_client::Keys::from_base64(value)?;
            let worker = Worker::load(root, target)?;
            if force || !worker.secret_list()?.iter().any(|s| s.name == key) {
                worker.put(key, value)?;
            }
        }
        SecretTask::SharedUnset { target } => {
            let worker = Worker::load(root, target)?;
            if worker.secret_list()?.iter().any(|s| s.name == old) {
                let mut cmd = worker.wrangler()?;
                cmd.args([
                    "secret",
                    "delete",
                    old,
                    "--name",
                    &worker.settings.worker_name,
                ]);
                worker.run(cmd, "secret delete")?;
            }
        }
        SecretTask::Set { target, key, value } => {
            let worker = Worker::load(root, target)?;
            let doc = worker.config(None)?;
            let vars = &doc["vars"];
            let prefix = vars["ATOMS_CONFIG_ENV_PREFIX"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("ATOMS_CONFIG_");
            let deny=vars["ATOMS_CONFIG_ENV_DENY_KEYS"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or("ATOMS_SHARED_SECRET,ATOMS_SHARED_SECRET_PREVIOUS,ATOMS_CONFIG_ENV_KEYS,ATOMS_CONFIG_ENV_DENY_KEYS");
            ensure!(
                !key.is_empty() && key.bytes().all(|c| (32..=126).contains(&c)),
                "expected a printable ASCII config key"
            );
            ensure!(
                ![primary, old].contains(&key.trim().to_ascii_uppercase().as_str()),
                "use shared-secret:set for the Worker credential"
            );
            let mut name = String::from(prefix);
            let mut separator = false;
            for c in key.bytes() {
                if c.is_ascii_alphanumeric() {
                    name.push(c.to_ascii_uppercase() as char);
                    separator = false;
                } else if !separator {
                    name.push('_');
                    separator = true;
                }
            }
            ensure!(
                ![
                    primary,
                    old,
                    "ATOMS_CONFIG_ENV_PREFIX",
                    "ATOMS_CONFIG_ENV_KEYS",
                    "ATOMS_CONFIG_ENV_DENY_KEYS"
                ]
                .contains(&name.as_str())
                    && !deny.split(',').any(|s| s.trim() == name),
                "{}",
                atoms_wire::catalog(
                    "ATOMS-E077",
                    &[
                        ("key", &key),
                        ("name", &name),
                        ("reason", "reserved or denied Worker variable")
                    ]
                )
            );
            let value = match value {
                Some(v) => v,
                None => std::io::read_to_string(std::io::stdin())?
                    .trim_end_matches(['\r', '\n'])
                    .into(),
            };
            ensure!(!value.is_empty(), "a secret value is required");
            worker.put(&name, &value)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generated_config_scopes_the_name_domains_and_runtime_variables_to_one_environment() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("atoms-worker");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("wrangler.jsonc"),r#"{// preserve user settings
            "name":"template","route":"old.example","env":{"other":{}},"vars":{"CUSTOM":"user"},"main":"src/index.js",
        }"#).unwrap();
        fs::write(temp.path().join("atoms.json"),r#"{"project":"test","paths":{"atoms":"guests"},"environments":{"prod":{"worker_name":"production-worker","debug_endpoints":true,"custom_domains":["prod.example"]}}}"#).unwrap();
        let worker = Worker::load(
            temp.path(),
            EnvironmentArgs {
                env: "prod".into(),
                worker_dir: None,
            },
        )
        .unwrap();
        let config = worker.config(None).unwrap();
        assert_eq!(config["name"], "production-worker");
        assert_eq!(config["main"], "src/index.js");
        assert_eq!(
            config["routes"],
            json!([{"pattern":"prod.example","custom_domain":true}])
        );
        assert!(config.get("env").is_none() && config.get("route").is_none());
        assert_eq!(
            config["vars"],
            json!({"CUSTOM":"user","ATOMS_DEBUG_ENDPOINTS":"1"})
        );
    }
}
