use anyhow::{Context, Result, anyhow, ensure};
use atoms_client::Keys;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{ErrorKind, Write},
    path::Path,
    process::{Command, Stdio},
};

const KEY: &str = "ATOMS_SHARED_SECRET";

pub fn plain_child(program: &str) -> Command {
    let mut command = Command::new(program);
    for key in [
        "CLOUDFLARE_API_TOKEN",
        "CLOUDFLARE_ACCOUNT_ID",
        "CLOUDFLARE_API_KEY",
        "CLOUDFLARE_EMAIL",
        "CF_API_TOKEN",
        "CF_ACCOUNT_ID",
        "CF_API_KEY",
        "CF_EMAIL",
        "CLOUDFLARE_ACCESS_CLIENT_ID",
        "CLOUDFLARE_ACCESS_CLIENT_SECRET",
        "WRANGLER_CF_AUTHORIZATION_TOKEN",
        KEY,
        "ATOMS_SHARED_SECRET_PREVIOUS",
    ] {
        command.env_remove(key);
    }
    command
}

fn text(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(s),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn value(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let Some(quote @ ('"' | '\'')) = raw.chars().next() else {
        let end = raw
            .char_indices()
            .find(|(i, c)| *c == '#' && raw[..*i].ends_with(char::is_whitespace))
            .map_or(raw.len(), |(i, _)| i);
        return Some(raw[..end].trim_end().into());
    };
    let mut chars = raw[1..].chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c == quote {
            let rest = chars.as_str().trim();
            return (rest.is_empty() || rest.starts_with('#')).then_some(out);
        }
        if c == '\\' && quote == '"' {
            let escaped = chars.next()?;
            let decoded = match escaped {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                '"' | '\\' | '$' => escaped,
                _ => {
                    out.push('\\');
                    escaped
                }
            };
            out.push(decoded);
        } else {
            out.push(c);
        }
    }
    None
}
pub fn variable_name(key: &str) -> bool {
    key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}
fn assignment(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    let (key, val) = line
        .strip_prefix("export ")
        .unwrap_or(line)
        .split_once('=')?;
    Some((key.trim(), val))
}
pub fn dotenv(path: &Path) -> Result<BTreeMap<String, String>> {
    let mut vars = BTreeMap::new();
    for (index, line) in text(path)?.lines().enumerate() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let (key, val) = assignment(line)
            .filter(|(key, _)| variable_name(key))
            .and_then(|(key, val)| value(val).map(|val| (key, val)))
            .ok_or_else(|| {
                anyhow!(atoms_wire::catalog(
                    "ATOMS-E109",
                    &[
                        ("file", &path.display().to_string()),
                        (
                            "reason",
                            &format!("invalid assignment on line {}", index + 1)
                        )
                    ]
                ))
            })?;
        vars.insert(key.into(), val);
    }
    Ok(vars)
}

fn read_secret(path: &Path) -> Result<Option<String>> {
    let raw = text(path)?;
    let Some((_, val)) = raw
        .lines()
        .filter_map(assignment)
        .filter(|(k, _)| *k == KEY)
        .last()
    else {
        return Ok(None);
    };
    let secret = value(val).context("invalid ATOMS_SHARED_SECRET assignment")?;
    if secret.is_empty() {
        return Ok(None);
    }
    Keys::from_base64(&secret)?;
    Ok(Some(secret))
}

fn git_safe(path: &Path) -> Result<bool> {
    let dir = path.parent().context("missing parent")?;
    if !dir.ancestors().any(|p| p.join(".git").exists()) {
        return Ok(true);
    }
    let status = plain_child("git")
        .current_dir(dir)
        .args(["check-ignore", "--quiet", "--"])
        .arg(path.file_name().context("missing filename")?)
        .stdin(Stdio::null())
        .status()
        .context("checking the dev secret path with git check-ignore")?;
    Ok(status.success())
}

fn set_secret(path: &Path, secret: &str) -> Result<()> {
    ensure!(
        git_safe(path)?,
        "gitignore {} before storing a dev secret",
        path.display()
    );
    ensure!(
        !path.is_symlink(),
        "refusing to replace a symbolic link at {}",
        path.display()
    );
    let raw = text(path)?;
    let mut file = tempfile::NamedTempFile::new_in(path.parent().context("missing parent")?)?;
    for line in raw
        .lines()
        .filter(|line| !assignment(line).is_some_and(|(k, _)| k == KEY))
    {
        writeln!(file, "{line}")?;
    }
    writeln!(file, "{KEY}={secret}")?;
    file.persist(path)?;
    Ok(())
}

pub fn prepare(root: &Path, worker: &Path) -> Result<()> {
    let local = root.join(".env.local");
    let env = root.join(".env");
    let app = if local.is_file() || (env.is_file() && !git_safe(&env)?) {
        Some(local)
    } else {
        env.is_file().then_some(env)
    };
    let projection = worker.join(".dev.vars");
    let source = app.as_deref().unwrap_or(&projection);
    let secret = match read_secret(source)? {
        Some(s) => s,
        None => {
            let mut bytes = [0; 32];
            getrandom::fill(&mut bytes).map_err(|_| anyhow!("unable to generate a dev secret"))?;
            let s = STANDARD.encode(bytes);
            set_secret(source, &s)?;
            s
        }
    };
    if app.is_some() && read_secret(&projection)?.as_deref() != Some(&secret) {
        set_secret(&projection, &secret)?;
    }
    Ok(())
}
pub fn token(root: &Path, worker: Option<&Path>) -> Result<String> {
    let source = match env::var(KEY).ok().filter(|s| !s.is_empty()) {
        Some(s) => Some(s),
        None => {
            let dir = match worker {
                Some(p) => p.to_owned(),
                None => super::project::app(root)?.join("atoms-worker"),
            };
            read_secret(&dir.join(".dev.vars"))?
        }
    };
    Ok(Keys::from_base64(&source.unwrap_or_default())?
        .bearer()
        .into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_dotenv_is_literal_and_reports_the_line_without_echoing_values() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(".env.atoms.prod");
        fs::write(&path, "export API='${UNEXPANDED}'\nHOST=worker # example\n").unwrap();
        let config = dotenv(&path).unwrap();
        assert_eq!(config["API"], "${UNEXPANDED}");
        assert_eq!(config["HOST"], "worker");
        fs::write(&path, "export BAD=\"test-value\n").unwrap();
        let error = dotenv(&path).unwrap_err().to_string();
        assert!(error.contains("ATOMS-E109") && error.contains("line 1"));
        assert!(!error.contains("test-value"));
    }
}
