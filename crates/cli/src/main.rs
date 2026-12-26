mod args;
mod commands;
mod out;

use agentdock_core::{Env, mask};
use clap::Parser;
use std::process::ExitCode;

fn main() -> ExitCode {
    let cli = args::Cli::parse();
    // Selects the TLS implementation. Deprecated upstream in favour of
    // aws-lc-rs, which needs a slow C build that not every user can run.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let json = cli.global.json;
    let result = Env::from_system(cli.global.project.clone()).and_then(|env| commands::run(cli, env));
    match result {
        Ok(code) => code,
        Err(error) => {
            // Errors can quote configuration files.
            let text = agentdock_core::printable(&mask::redact(&format!("{error:#}")));
            if json {
                eprintln!("{}", serde_json::json!({ "error": text }));
            } else {
                eprintln!("error: {text}");
            }
            ExitCode::FAILURE
        }
    }
}
