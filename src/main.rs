//! Thin binary entrypoint (R1): bootstrap, then dispatch to the CLI surface.

#![forbid(unsafe_code)]

use std::process::ExitCode;

fn main() -> ExitCode {
    if let Err(error) = innervate_rs::boot::bootstrap() {
        eprintln!("innervate: {error}");
        return error.exit().into();
    }
    innervate_rs::commands::dispatch::run(std::env::args().skip(1))
}
