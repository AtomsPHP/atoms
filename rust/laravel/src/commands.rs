//! Forward CLI arguments in the environment the caller supplied before Laravel
//! applies application dotenv settings. The standalone CLI owns Wrangler config.
use laravel::console::clap;
use laravel::container::Registrar;
use std::{
    collections::BTreeMap, env, ffi::OsString, io, path::PathBuf, process::Command, sync::OnceLock,
};

static CALLER: OnceLock<CallerEnv> = OnceLock::new();

pub struct CallerEnv(BTreeMap<OsString, OsString>);

impl CallerEnv {
    /// Call as the first statement in main, before Application::configure().
    pub fn capture() {
        CALLER.get_or_init(|| Self(env::vars_os().collect()));
    }

    fn forward(&self, subcommand: &str, args: Vec<OsString>) -> io::Result<()> {
        let default_bin = PathBuf::from("vendor/bin/atoms");
        let bin = self
            .0
            .get(std::ffi::OsStr::new("ATOMS_CLI_BIN"))
            .map(PathBuf::from)
            .unwrap_or(default_bin);
        let status = Command::new(bin)
            .arg(subcommand)
            .args(args)
            .env_clear()
            .envs(&self.0)
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "atoms {subcommand} exited with {status}"
            )))
        }
    }
}

macro_rules! wrapper {
    ($name:ident, $label:literal, $command:literal) => {
        #[derive(clap::Parser)]
        #[command(name = $label, disable_help_flag = true)]
        struct $name {
            #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
            args: Vec<OsString>,
        }
        #[laravel::console::command]
        impl $name {
            async fn handle(self) -> laravel::Result<()> {
                let caller = CALLER.get().ok_or_else(|| {
                    io::Error::other(
                        "Capture CallerEnv before configuring the Laravel application.",
                    )
                })?;
                caller.forward($command, self.args)?;
                Ok(())
            }
        }
    };
}

wrapper!(Dev, "atoms:dev", "dev");
wrapper!(Deploy, "atoms:deploy", "deploy");
wrapper!(Status, "atoms:status", "status");
wrapper!(Rollback, "atoms:rollback", "rollback");

pub(crate) fn register(app: &mut Registrar) {
    app.commands()
        .add::<Dev>()
        .add::<Deploy>()
        .add::<Status>()
        .add::<Rollback>();
}
