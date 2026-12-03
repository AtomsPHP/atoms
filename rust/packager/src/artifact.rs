//! ATMR v1 stores the original descriptor, Wasm, and ordered migration bytes.
//! Each field has a big-endian u32 length. The trailer hashes the complete prefix.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

const MAGIC: &[u8; 8] = b"ATMRUST\x01";

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Serialize)]
pub enum GuestProfile {
    #[default]
    #[serde(skip)]
    Release,
    #[serde(rename = "tinygo-reactor-v1")]
    TinyGoReactorV1,
}

impl GuestProfile {
    fn is_release(&self) -> bool {
        *self == Self::Release
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Descriptor {
    #[serde(rename = "type")]
    pub name: String,
    pub rust_abi: u32,
    #[serde(default, skip_serializing_if = "GuestProfile::is_release")]
    pub guest_profile: GuestProfile,
    pub methods: BTreeMap<String, Method>,
    pub capabilities: Vec<String>,
    pub websocket: bool,
    pub migrations: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Method {
    args: Vec<String>,
    result: String,
}

fn identifier(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && !matches!(s, "__proto__" | "constructor" | "prototype")
}

impl Descriptor {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let d: Self = serde_json::from_slice(bytes).context("invalid guest descriptor")?;
        ensure!(
            d.rust_abi == 1 && identifier(&d.name),
            "unsupported rust_abi or invalid type name"
        );
        ensure!(!d.methods.is_empty(), "no methods declared");
        for (name, method) in &d.methods {
            ensure!(identifier(name), "invalid method name {name}");
            for ty in method.args.iter().chain([&method.result]) {
                ensure!(
                    matches!(
                        ty.as_str(),
                        "null" | "bool" | "int" | "float" | "string" | "list" | "map" | "json"
                    ),
                    "unknown type {ty}"
                );
            }
        }
        let mut seen = BTreeSet::new();
        for cap in &d.capabilities {
            ensure!(
                matches!(
                    cap.as_str(),
                    "sql"
                        | "config"
                        | "app"
                        | "jobs"
                        | "http"
                        | "timers"
                        | "websocket"
                        | "broadcast"
                ) && seen.insert(cap),
                "unknown or duplicate capability {cap}"
            );
        }
        ensure!(
            !d.websocket || seen.iter().any(|s| s.as_str() == "websocket"),
            "socket handler requires websocket capability"
        );
        for (i, path) in d.migrations.iter().enumerate() {
            let prefix = format!("migrations/{:03}_", i + 1);
            let stem = path
                .strip_prefix(&prefix)
                .and_then(|s| s.strip_suffix(".sql"));
            ensure!(
                stem.is_some_and(identifier),
                "expected ordered migration {prefix}<name>.sql, got {path}"
            );
        }
        Ok(d)
    }
}

fn append(output: &mut Vec<u8>, bytes: &[u8]) -> Result<()> {
    output.extend_from_slice(
        &u32::try_from(bytes.len())
            .context("artifact field exceeds u32")?
            .to_be_bytes(),
    );
    output.extend_from_slice(bytes);
    Ok(())
}

fn field<'a>(input: &mut &'a [u8]) -> Result<&'a [u8]> {
    let (len, rest) = input
        .split_at_checked(4)
        .context("truncated artifact length")?;
    let (bytes, tail) = rest
        .split_at_checked(u32::from_be_bytes(len.try_into()?) as usize)
        .context("truncated artifact field")?;
    *input = tail;
    Ok(bytes)
}

pub fn pack(descriptor: &Path, wasm: &Path) -> Result<Vec<u8>> {
    let source = fs::read(descriptor).context("reading guest descriptor")?;
    let decoded = Descriptor::parse(&source)?;
    let module = fs::read(wasm).context("reading precompiled Wasm")?;
    super::module::verify(&module, &source, decoded.guest_profile)?;
    let mut artifact = MAGIC.to_vec();
    append(&mut artifact, &source)?;
    append(&mut artifact, &module)?;
    let root = descriptor
        .canonicalize()?
        .parent()
        .context("missing descriptor directory")?
        .to_owned();
    for path in decoded.migrations {
        let file = root
            .join(&path)
            .canonicalize()
            .with_context(|| format!("reading {path}"))?;
        ensure!(
            file.starts_with(&root),
            "migration outside descriptor directory"
        );
        append(&mut artifact, fs::read_to_string(file)?.as_bytes())?;
    }
    let checksum = Sha256::digest(&artifact);
    artifact.extend_from_slice(&checksum);
    Ok(artifact)
}

pub struct Guest<'a> {
    pub descriptor: Descriptor,
    pub wasm: &'a [u8],
    pub migrations: Vec<(String, &'a str)>,
}

pub fn unpack(bytes: &[u8]) -> Result<Guest<'_>> {
    let (prefix, hash) = bytes
        .split_at_checked(bytes.len().checked_sub(32).context("missing checksum")?)
        .unwrap();
    ensure!(
        Sha256::digest(prefix).as_slice() == hash,
        "artifact SHA-256 mismatch"
    );
    let mut rest = prefix
        .strip_prefix(MAGIC)
        .context("unknown artifact format")?;
    let source = field(&mut rest)?;
    let descriptor = Descriptor::parse(source)?;
    let wasm = field(&mut rest)?;
    super::module::verify(wasm, source, descriptor.guest_profile)?;
    let mut migrations = Vec::new();
    for path in &descriptor.migrations {
        migrations.push((
            format!("/app/{}/{path}", descriptor.name),
            str::from_utf8(field(&mut rest)?)?,
        ));
    }
    ensure!(rest.is_empty(), "unexpected trailing artifact data");
    Ok(Guest {
        descriptor,
        wasm,
        migrations,
    })
}
