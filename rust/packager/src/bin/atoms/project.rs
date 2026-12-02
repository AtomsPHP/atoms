use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;
use wasmparser::{Parser, Payload};

#[derive(Deserialize)]
pub struct Config {
    pub project: String,
    pub paths: Paths,
    #[serde(default)]
    pub environments: BTreeMap<String, Environment>,
}
#[derive(Deserialize)]
pub struct Paths {
    pub atoms: PathBuf,
}
#[derive(Deserialize)]
pub struct Environment {
    pub worker_name: String,
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub callback_url: String,
    #[serde(default)]
    pub debug_endpoints: bool,
    #[serde(default)]
    pub custom_domains: Vec<String>,
    #[serde(flatten)]
    other: BTreeMap<String, serde_json::Value>,
}
pub fn config(dir: &Path) -> Result<Config> {
    read_config(dir).map_err(|e| {
        anyhow::anyhow!(atoms_wire::catalog(
            "ATOMS-E070",
            &[("reason", &format!("{e:#}"))]
        ))
    })
}
fn read_config(dir: &Path) -> Result<Config> {
    let config: Config = serde_json::from_slice(&fs::read(dir.join("atoms.json"))?)?;
    ensure!(
        !config.project.trim().is_empty()
            && !config.paths.atoms.as_os_str().is_empty()
            && config.paths.atoms.is_relative(),
        "expected project and a relative paths.atoms in atoms.json"
    );
    for (name, env) in &config.environments {
        ensure!(
            !env.worker_name.trim().is_empty(),
            "missing worker_name in {name}"
        );
        ensure!(
            !env.other.contains_key("route") && !env.other.contains_key("routes"),
            "use custom_domains in environment {name}"
        );
        ensure!(
            env.custom_domains
                .iter()
                .all(|host| !host.trim().is_empty()),
            "empty custom domain in {name}"
        );
    }
    Ok(config)
}
pub fn guest(dir: &Path) -> bool {
    dir.join("atom.json").is_file() && dir.join("Cargo.toml").is_file()
}
pub fn app(dir: &Path) -> Result<&Path> {
    dir.ancestors()
        .find(|p| p.join("atoms.json").is_file())
        .ok_or_else(|| {
            anyhow::anyhow!(atoms_wire::catalog(
                "ATOMS-E070",
                &[("reason", "could not find atoms.json; run atoms init")]
            ))
        })
}

pub struct Sources {
    pub root: PathBuf,
    pub crates: Vec<PathBuf>,
    pub php: bool,
}
impl Sources {
    pub fn locate(start: &Path, single: bool) -> Result<Self> {
        for dir in start.ancestors() {
            if dir.join("atoms.json").is_file() {
                let source = dir.join(config(dir)?.paths.atoms);
                return Self::configured(dir, &source);
            }
            if single && guest(dir) {
                return Self::configured(dir, dir);
            }
        }
        Ok(Self {
            root: start.into(),
            crates: Vec::new(),
            php: false,
        })
    }
    fn configured(root: &Path, source: &Path) -> Result<Self> {
        let mut crates = Vec::new();
        let mut php = false;
        if guest(source) {
            crates.push(source.canonicalize()?);
        } else if source.is_dir() {
            for entry in fs::read_dir(source)? {
                let path = entry?.path();
                if guest(&path) {
                    crates.push(path);
                }
            }
            crates.sort();
            for entry in WalkDir::new(source).into_iter().filter_entry(|e| {
                (e.depth() != 1 || !crates.iter().any(|c| c == e.path()))
                    && e.file_name() != "migrations"
            }) {
                let file = entry?;
                if file.file_type().is_file() && file.path().extension().is_some_and(|s| s == "php")
                {
                    php = true;
                    break;
                }
            }
        }
        Ok(Self {
            root: root.into(),
            crates,
            php,
        })
    }

    pub fn pack(&self, wasm: Option<&Path>, output: Option<&Path>) -> Result<Vec<PathBuf>> {
        ensure!(
            !self.crates.is_empty(),
            "no Rust Atom crates found; set paths.atoms to a crate with Cargo.toml and atom.json or its parent directory"
        );
        ensure!(
            wasm.is_none() || self.crates.len() == 1,
            "--wasm requires one guest; use --root to select the crate"
        );
        let mut paths = Vec::new();
        for dir in &self.crates {
            let descriptor = dir.join("atom.json");
            let module = match wasm {
                Some(file) => file.into(),
                None => release_module(dir, &descriptor)?,
            };
            let data = atoms_packager::pack(&descriptor, &module)?;
            if let Some(output) = output {
                fs::create_dir_all(output)?;
                let mut name = dir
                    .file_name()
                    .context("guest crate needs a directory name")?
                    .to_owned();
                name.push(".atmr");
                let path = output.join(name);
                atoms_packager::write_atomic(&path, &data)?;
                paths.push(path);
            }
        }
        Ok(paths)
    }
}
fn release_module(dir: &Path, descriptor: &Path) -> Result<PathBuf> {
    let relative = Path::new("wasm32-unknown-unknown/release");
    let target = env::var_os("CARGO_TARGET_DIR")
        .filter(|s| !s.is_empty())
        .map(|s| PathBuf::from(s).join(relative));
    let release = target.or_else(|| {
        dir.ancestors()
            .filter(|p| p.join("Cargo.toml").is_file())
            .map(|p| p.join("target").join(relative))
            .find(|p| p.is_dir())
    });
    let hint = || {
        format!(
            "compile {} with cargo build --release --target wasm32-unknown-unknown or pass --wasm FILE",
            dir.display()
        )
    };
    let mut modules = Vec::new();
    for item in fs::read_dir(release.with_context(hint)?).with_context(hint)? {
        let path = item?.path();
        if path.is_file() && path.extension().is_some_and(|e| e == "wasm") {
            modules.push(path);
        }
    }
    if modules.len() > 1 {
        let expected = fs::read(descriptor)?;
        let mut matching = Vec::new();
        for path in modules {
            let bytes = fs::read(&path)?;
            if Parser::new(0).parse_all(&bytes).any(|p| matches!(p, Ok(Payload::CustomSection(s)) if s.name() == "atoms.descriptor" && s.data() == expected)) {
                matching.push(path);
            }
        }
        modules = matching;
    }
    ensure!(
        modules.len() == 1,
        "could not select a unique Wasm module; {}",
        hint()
    );
    Ok(modules.remove(0))
}
