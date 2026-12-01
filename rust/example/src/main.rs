fn main() -> std::process::ExitCode {
    atoms_laravel::commands::CallerEnv::capture();
    atoms_example::configure().run()
}
