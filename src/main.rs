//! Thin binary entrypoint (R1): bootstrap, then dispatch to the CLI surface.

#![deny(unsafe_code)]

use clap::Parser;
use std::process::ExitCode;

fn main() -> ExitCode {
    let cli = innervate_rs::commands::Cli::parse();

    // Bootstrap registers the capabilities (the daemon needs them; a client command is
    // harmless to bootstrap and keeps one entry path).
    if let Err(error) = innervate_rs::boot::bootstrap() {
        eprintln!("innervate: {error}");
        return error.exit().into();
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("build the tokio runtime");
    runtime.block_on(innervate_rs::commands::dispatch::run(cli))
}
