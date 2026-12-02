# atoms/cli

The command-line tool for creating, validating, building, running, deploying,
inspecting, and rolling back Atoms applications. Builds are deterministic and
do not execute customer code; Cloudflare operations use the Wrangler binary
already installed in your committed Worker directory (`atoms-worker/`).

```sh
composer require --dev atoms/cli:^0.12
vendor/bin/atoms --help
```

For a Rust project, `cargo install --locked atoms-packager` installs a native `atoms` executable. It builds, validates and runs Rust Atoms without PHP or Composer. Compile the guest Wasm with Cargo first. In a PHP or mixed project the native executable delegates to this Composer package.

Start with the [installation guide](https://docs.atomsphp.dev/getting-started/install/).

## Development and support

This package is developed in the
[Atoms monorepo](https://github.com/AtomsPHP/atoms). Its standalone repository
is a read-only distribution mirror; report issues and send pull requests to
the monorepo. Licensed under the [MIT License](LICENSE).
