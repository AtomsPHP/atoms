//! Boot the actual example binary, including the framework's dotenv initialization.
#![cfg(unix)]
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn forwarded_command_uses_the_caller_environment_before_laravel_reads_dotenv() {
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("atoms");
    fs::write(
        &tool,
        r#"#!/bin/sh
set -eu
test "$CALLER_MARKER" = "from caller"
test "$CLOUDFLARE_API_TOKEN" = "caller test value"
test -z "${ATOMS_SHARED_SECRET+x}"
test -z "${DOTENV_ONLY+x}"
printf '%s\n' "$@" > "$CAPTURE_PATH"
"#,
    )
    .unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.path().join(".env"),
        "DOTENV_ONLY=dotenv-only-test\nCALLER_MARKER=from-file\nATOMS_SHARED_SECRET=dotenv-test-secret\nATOMS_CLI_BIN=missing-tool\nCLOUDFLARE_API_TOKEN=dotenv-test-value\n").unwrap();
    let capture = dir.path().join("arguments");
    for command in ["deploy", "dev", "status", "rollback"] {
        let mut cli = Command::new(env!("CARGO_BIN_EXE_atoms-example"));
        // Exercise both the installed binary on PATH and an explicit override.
        cli.current_dir(dir.path())
            .env_clear()
            .env("PATH", dir.path())
            .env("HOME", dir.path())
            .env("CAPTURE_PATH", &capture)
            .env("CALLER_MARKER", "from caller")
            .env("CLOUDFLARE_API_TOKEN", "caller test value");
        if command == "rollback" {
            cli.env("ATOMS_CLI_BIN", &tool)
                .env("PATH", dir.path().join("missing-bin"));
        }
        let output = cli
            .args([
                &format!("atoms:{command}"),
                "--env",
                "one argument",
                "--flag",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            fs::read_to_string(&capture).unwrap(),
            format!("{command}\n--env\none argument\n--flag\n")
        );
        let logs = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        for value in [
            "caller test value",
            "dotenv-test-secret",
            "dotenv-test-value",
        ] {
            assert!(!logs.contains(value));
        }
    }
}
