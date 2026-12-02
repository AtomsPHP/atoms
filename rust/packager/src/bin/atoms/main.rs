mod project;
mod secrets;
mod worker;
use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use project::Sources;
use serde_json::json;
use std::{
    env,
    ffi::OsString,
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, ExitCode},
};

#[derive(Parser)]
#[command(name = "atoms", version, about = "Build, validate and run Atoms")]
struct Cli {
    #[arg(long, global = true, default_value = ".")]
    root: PathBuf,
    #[command(subcommand)]
    task: Task,
}
#[derive(Subcommand)]
enum Task {
    /// Create atoms.json for a Rust application or guest.
    Init {
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        project: Option<String>,
    },
    /// Package the compiled Rust guests.
    Build {
        #[arg(long)]
        wasm: Option<PathBuf>,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Validate guest sources and compiled Wasm, or a saved artifact.
    Validate {
        artifact: Option<PathBuf>,
        #[arg(long, conflicts_with = "artifact")]
        wasm: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Install saved artifacts in a Worker directory.
    Stage {
        #[arg(required = true)]
        artifacts: Vec<PathBuf>,
        #[arg(long)]
        worker: Option<PathBuf>,
        #[arg(long)]
        php: Option<PathBuf>,
    },
    /// Run the Worker locally.
    Dev {
        #[command(flatten)]
        target: Target,
        #[arg(long, default_value_t = 8787)]
        port: u16,
        #[arg(long, conflicts_with = "rust_bundle")]
        no_build: bool,
    },
    /// Deploy the Worker or package it locally with --dry-run.
    Deploy {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        outdir: Option<PathBuf>,
    },
    /// List Worker versions.
    Status {
        #[command(flatten)]
        target: EnvironmentArgs,
    },
    /// Roll the Worker back to a previous version.
    Rollback {
        #[command(flatten)]
        target: EnvironmentArgs,
        version: Option<String>,
        #[arg(short, long)]
        message: Option<String>,
    },
    #[command(flatten)]
    Secret(worker::SecretTask),
    /// Print the bearer token for a local application.
    Token {
        #[arg(long)]
        worker_dir: Option<PathBuf>,
    },
}
#[derive(Args)]
pub struct EnvironmentArgs {
    #[arg(long)]
    env: String,
    #[arg(long)]
    worker_dir: Option<PathBuf>,
}
#[derive(Args)]
pub struct Target {
    #[command(flatten)]
    environment: EnvironmentArgs,
    #[arg(long)]
    callback_url: Option<String>,
    #[arg(long)]
    rust_bundle: Vec<PathBuf>,
}

// PHP projects can use their full Composer command set, including commands
// and options that are deliberately unknown to the native Rust parser.
fn php_cli(args: &[OsString]) -> Result<Option<PathBuf>> {
    let mut start = env::current_dir()?;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--" {
            break;
        }
        if arg == "--root" {
            if let Some(dir) = iter.next() {
                start = start.join(dir);
            }
        } else if let Some(dir) = arg.to_str().and_then(|s| s.strip_prefix("--root=")) {
            start = start.join(dir);
        }
    }
    if !start.is_dir() {
        return Ok(None);
    }
    let start = start.canonicalize()?;
    let build = args.iter().any(|s| s == "build" || s == "validate");
    let sources = Sources::locate(&start, build)?;
    let explicit_php = args
        .iter()
        .take_while(|s| *s != "--")
        .any(|s| s == "--bundle" || s.to_str().is_some_and(|s| s.starts_with("--bundle=")));
    if !explicit_php
        && !sources.php
        && (!sources.crates.is_empty() || start.ancestors().any(|p| p.join("Cargo.toml").is_file()))
    {
        return Ok(None);
    }
    let composer = start
        .ancestors()
        .find(|p| p.join("vendor/bin/atoms").is_file())
        .map(|p| p.join("vendor/bin/atoms"));
    if sources.php
        || explicit_php
        || start
            .ancestors()
            .any(|dir| dir.join("composer.json").is_file())
    {
        return Ok(Some(composer.context(
            "install atoms/cli with Composer in the project to build PHP Atoms",
        )?));
    }
    Ok(composer)
}

fn run(cli: Cli) -> Result<()> {
    let root = cli.root.canonicalize()?;
    match cli.task {
        Task::Init { path, project } => {
            let path = path.unwrap_or_else(|| {
                if project::guest(&root) {
                    ".".into()
                } else {
                    "guests".into()
                }
            });
            ensure!(
                path.is_relative() && !path.as_os_str().is_empty(),
                "--path must be a relative directory"
            );
            let name = project.unwrap_or_else(|| {
                root.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
            let value = json!({"project":name,"paths":{"atoms":path},"environments":{"local":{"worker_name":name},"production":{"worker_name":format!("{name}-production")}}});
            let dest = root.join("atoms.json");
            let mut file = tempfile::NamedTempFile::new_in(&root)?;
            writeln!(file, "{}", serde_json::to_string_pretty(&value)?)?;
            file.persist_noclobber(&dest)
                .context("could not create atoms.json")?;
            println!("Created {}", dest.display());
            println!(
                "Run npm exec --package=@atomsphp/runtime-cloudflare@{} -- atoms-runtime-cloudflare init atoms-worker --rust, then npm ci --prefix atoms-worker.",
                env!("CARGO_PKG_VERSION")
            );
        }
        Task::Build { wasm, out } => {
            let sources = Sources::locate(&root, true)?;
            let dir = out.unwrap_or_else(|| sources.root.join(".atoms/build"));
            for path in sources.pack(wasm.as_deref(), Some(&dir))? {
                println!("{}", path.display());
            }
        }
        Task::Validate {
            artifact,
            wasm,
            json,
        } => {
            let result = match artifact {
                Some(path) => fs::read(path)
                    .map_err(anyhow::Error::from)
                    .and_then(|data| atoms_packager::unpack(&data).map(|_| ())),
                None => Sources::locate(&root, true)
                    .and_then(|s| s.pack(wasm.as_deref(), None).map(|_| ())),
            };
            if json {
                match &result {
                    Ok(()) => println!("{}", json!({"ok":true,"errors":[],"warnings":[]})),
                    Err(e) => println!(
                        "{}",
                        json!({"ok":false,"error":{"code":"ATOMS-E042","message":diagnostic(e)}})
                    ),
                }
            } else if result.is_ok() {
                println!("Rust Atom validation passed.");
            }
            result?;
        }
        Task::Stage {
            artifacts,
            worker,
            php,
        } => {
            let worker = match worker {
                Some(dir) => dir,
                None => project::app(&root)?.join("atoms-worker"),
            };
            atoms_packager::stage(&worker, &artifacts, php)?;
        }
        Task::Dev {
            target,
            port,
            no_build,
        } => worker::serve(&root, target, worker::Operation::Dev { port, no_build })?,
        Task::Deploy {
            target,
            dry_run,
            outdir,
        } => worker::serve(&root, target, worker::Operation::Deploy { dry_run, outdir })?,
        Task::Status { target } => worker::management(&root, target, None)?,
        Task::Rollback {
            target,
            version,
            message,
        } => worker::management(&root, target, Some((version, message)))?,
        Task::Secret(task) => worker::secret(&root, task)?,
        Task::Token { worker_dir } => {
            let token = secrets::token(&root, worker_dir.as_deref())?;
            println!("{token}");
        }
    }
    Ok(())
}
fn diagnostic(e: &anyhow::Error) -> String {
    let message = format!("{e:#}");
    if message.starts_with("ATOMS-E") {
        return message;
    }
    atoms_wire::catalog("ATOMS-E042", &[("reason", &message)])
}
fn execute() -> Result<ExitCode> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if let Some(php) = php_cli(&args)? {
        let status = Command::new("php")
            .arg(php)
            .args(args)
            .status()
            .context("starting the project's PHP CLI")?;
        return Ok(ExitCode::from(status.code().unwrap_or(1) as u8));
    }
    run(Cli::parse())?;
    Ok(ExitCode::SUCCESS)
}
fn main() -> ExitCode {
    execute().unwrap_or_else(|error| {
        eprintln!("{}", diagnostic(&error));
        ExitCode::FAILURE
    })
}
