fn main() -> anyhow::Result<std::process::ExitCode> {
    catchlight_editor_cli::run("catchlight-editor-cli", std::env::args_os())
}
