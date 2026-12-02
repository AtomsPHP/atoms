//! Verify dispatch where the project-local tool is installed and both languages could be selected.
#![cfg(unix)]
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

fn executable(path: &Path, source: &str) {
    fs::write(path, source).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn php_sources_select_composer_but_rust_guests_do_not_start_php() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::create_dir(root.join("guests")).unwrap();
    fs::create_dir_all(root.join("vendor/bin")).unwrap();
    fs::write(root.join("vendor/bin/atoms"), "").unwrap();
    fs::write(root.join("Cargo.toml"), "").unwrap();
    fs::write(
        root.join("atoms.json"),
        r#"{"project":"host","paths":{"atoms":"guests"}}"#,
    )
    .unwrap();
    fs::write(root.join("guests/Counter.php"), "<?php").unwrap();
    executable(
        &root.join("php"),
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > called\nexit 13\n",
    );
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_atoms"))
            .current_dir(root)
            .env_clear()
            .env("PATH", root)
            .args(["build", "--out", "saved builds"])
            .output()
            .unwrap()
    };
    assert_eq!(run().status.code(), Some(13));
    let expected = format!(
        "{}\nbuild\n--out\nsaved builds\n",
        root.join("vendor/bin/atoms").display()
    );
    assert_eq!(fs::read_to_string(root.join("called")).unwrap(), expected);
    fs::remove_file(root.join("called")).unwrap();
    fs::remove_file(root.join("guests/Counter.php")).unwrap();
    fs::write(root.join("guests/Cargo.toml"), "").unwrap();
    fs::write(root.join("guests/atom.json"), "{}").unwrap();
    let failure = run();
    assert!(!failure.status.success());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("cargo build"));
    assert!(!root.join("called").exists());
}

#[test]
fn operational_commands_use_the_selected_worker_and_send_secrets_on_stdin() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::create_dir(root.join("atoms-worker")).unwrap();
    fs::write(root.join("atoms.json"),r#"{"project":"host","paths":{"atoms":"guests"},"environments":{"local":{"worker_name":"my-worker"}}}"#).unwrap();
    fs::write(
        root.join("atoms-worker/wrangler.jsonc"),
        r#"{"vars":{"ATOMS_CONFIG_ENV_PREFIX":"PUBLIC_"}}"#,
    )
    .unwrap();
    fs::write(
        root.join(".env.atoms.local"),
        "CLOUDFLARE_ACCOUNT_ID=file\nCLOUDFLARE_API_TOKEN=file\n",
    )
    .unwrap();
    let shim = root.join("wrangler");
    executable(
        &shim,
        r#"#!/bin/sh
set -eu
test "$CLOUDFLARE_ACCOUNT_ID" = file && test "$CLOUDFLARE_API_TOKEN" = caller
printf '%s\n' "$@" > arguments
case "$1 $2" in
    'secret put') value=''; read -r value || test -n "$value"; test "$value" = 'sample-value';;
    'secret list') printf '[]\n';;
esac
"#,
    );
    for (args, expected) in [
        (
            vec!["status"],
            "versions\nlist\n--json\n--name\nmy-worker\n",
        ),
        (
            vec!["rollback", "abc", "--message", "reason"],
            "rollback\nabc\n--message\nreason\n--yes\n--name\nmy-worker\n",
        ),
        (
            vec!["secrets:set", "app.token", "sample-value"],
            "secret\nput\nPUBLIC_APP_TOKEN\n--name\nmy-worker\n",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_atoms"))
            .current_dir(root)
            .env_clear()
            .env("PATH", root)
            .env("ATOMS_WRANGLER_BIN", &shim)
            .env("CLOUDFLARE_API_TOKEN", "caller")
            .args(args)
            .args(["--env", "local"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read_to_string(root.join("atoms-worker/arguments")).unwrap(),
            expected
        );
    }
}
