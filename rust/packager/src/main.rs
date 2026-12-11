mod artifact;
mod module;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use tempfile::NamedTempFile;

#[derive(Parser)]
#[command(about = "Package precompiled Rust Atoms for a Worker")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Validate the descriptor and Wasm, then package them with the listed SQL.
    Pack {
        descriptor: PathBuf,
        wasm: PathBuf,
        output: PathBuf,
    },
    /// Check the format, digest, descriptor and Wasm without staging.
    Validate { artifact: PathBuf },
    /// Stage one or more artifacts in an installed Worker.
    Stage {
        #[arg(required = true, num_args = 1..)]
        artifacts: Vec<PathBuf>,
        #[arg(long)]
        worker: PathBuf,
        /// Include a generated PHP bundle from the same Worker's src directory.
        #[arg(long)]
        php: Option<PathBuf>,
    },
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = NamedTempFile::new_in(dir)?;
    temporary.write_all(bytes)?;
    temporary.persist(path)?;
    Ok(())
}

fn is_staged_dependency(name: &str) -> bool {
    let digest = name
        .strip_prefix("rust-")
        .and_then(|s| s.strip_suffix(".wasm"))
        .or_else(|| {
            name.strip_prefix("rust-php-")?
                .strip_suffix(".generated.js")
        });
    digest.is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn stage(worker: &Path, artifacts: &[PathBuf], php: Option<PathBuf>) -> Result<()> {
    let mut abi_file = fs::File::open(worker.join("release/rust-abi"))
        .context("Worker has no Rust guest ABI capability")?;
    let mut abi = String::new();
    abi_file.read_to_string(&mut abi)?;
    ensure!(
        abi.trim() == "1",
        "Worker does not support Rust guest ABI 1"
    );
    let src = worker.join("src").canonicalize()?;
    let mut imports = String::new();
    let mut php_header = String::new();
    let mut module_files = BTreeMap::new();
    let mut types = BTreeMap::new();
    let mut sql = BTreeMap::new();
    let mut contents = BTreeMap::new();
    let mut php_types = Vec::new();

    if let Some(path) = php {
        let path = path.canonicalize()?;
        ensure!(
            path.parent() == Some(src.as_path()),
            "generate the PHP bundle inside this Worker's src directory"
        );
        let source = fs::read_to_string(path)?;
        let mut lines = source.lines();
        let version = lines
            .next()
            .and_then(|line| line.strip_prefix("// Atoms Worker PHP "))
            .context("expected generated PHP bundle")?;
        let parts: Vec<_> = version.split('.').collect();
        ensure!(
            parts.len() == 3
                && parts
                    .iter()
                    .all(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())),
            "invalid PHP version header"
        );
        php_header = format!("// Atoms Worker PHP {version}\n");
        let header = lines
            .next()
            .and_then(|s| s.strip_prefix("// Atoms types "))
            .context("regenerate the PHP bundle with this runtime")?;
        php_types = serde_json::from_str::<Vec<String>>(header)?;
        let name = format!(
            "rust-php-{:x}.generated.js",
            Sha256::digest(source.as_bytes())
        );
        imports.push_str(&format!("import base from './{name}';\n"));
        contents.insert(name, source.into_bytes());
    } else {
        imports.push_str("const base = {manifest: {atoms: {}}, files: {}};\n");
    }

    // Read and validate everything first. Dependencies have immutable names and
    // the final rename switches the live module graph in a single operation.
    for path in artifacts {
        let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let guest = artifact::unpack(&bytes)?;
        if guest.descriptor.guest_profile == artifact::GuestProfile::TinyGoReactorV1 {
            let profile = fs::read_to_string(worker.join("release/tinygo-reactor"))
                .context("Worker has no TinyGo reactor capability")?;
            ensure!(
                profile.trim() == "1",
                "Worker does not support TinyGo reactor profile 1"
            );
        }
        let name = guest.descriptor.name.clone();
        ensure!(
            !types.contains_key(&name) && !php_types.contains(&name),
            "duplicate Atom type {name}"
        );
        let filename = format!("rust-{:x}.wasm", Sha256::digest(guest.wasm));
        module_files.insert(name.clone(), filename.clone());
        contents.insert(filename, guest.wasm.to_vec());
        let mut entry = serde_json::to_value(guest.descriptor)?;
        entry.as_object_mut().unwrap().remove("type");
        entry["runtime"] = json!("rust-wasm");
        entry["migrations"] = json!(
            guest
                .migrations
                .iter()
                .map(|(path, _)| path)
                .collect::<Vec<_>>()
        );
        sql.extend(
            guest
                .migrations
                .into_iter()
                .map(|(path, text)| (path, text.to_owned())),
        );
        types.insert(name, entry);
    }
    let types = serde_json::to_string(&types)?;
    let sql = serde_json::to_string(&sql)?;
    let mut modules = Vec::new();
    for (i, (name, filename)) in module_files.iter().enumerate() {
        let binding = format!("guest{i}");
        imports.push_str(&format!("import {binding} from './{filename}';\n"));
        modules.push(format!("{}: {binding}", serde_json::to_string(name)?));
    }
    let modules = modules.join(", ");
    let entry = format!(
        "// Atoms Worker Rust ABI 1\n{php_header}{imports}export default {{...base, manifest: {{...base.manifest, atoms: {{...base.manifest.atoms, ...{types}}}}}, files: {{...base.files, ...{sql}}}, rustModules: {{{modules}}}}};\n"
    );
    // Standalone packagers share this stable file even outside the CLI's
    // deployment lock. Hold it until the previous graph has been pruned.
    abi_file.lock().context("locking Worker for Rust staging")?;
    for (name, bytes) in &contents {
        write_atomic(&src.join(name), bytes)?;
    }
    write_atomic(&src.join("bundle.generated.js"), entry.as_bytes())?;
    for file in fs::read_dir(&src)? {
        let file = file?;
        let name = file.file_name();
        if let Some(name) = name.to_str()
            && is_staged_dependency(name)
            && !contents.contains_key(name)
            && file.file_type()?.is_file()
        {
            fs::remove_file(file.path()).with_context(|| format!("removing superseded {name}"))?;
        }
    }
    Ok(())
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::Pack {
            descriptor,
            wasm,
            output,
        } => write_atomic(&output, &artifact::pack(&descriptor, &wasm)?),
        Command::Validate { artifact } => {
            artifact::unpack(&fs::read(artifact)?)?;
            Ok(())
        }
        Command::Stage {
            artifacts,
            worker,
            php,
        } => stage(&worker, &artifacts, php),
    }
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let reason = format!("{error:#}");
            eprintln!(
                "{}",
                atoms_wire::catalog("ATOMS-E042", &[("reason", &reason)])
            );
            ExitCode::FAILURE
        }
    }
}
