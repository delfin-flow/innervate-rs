//! CLI dispatch (R1). Note 03 replaces this stub with the full command surface.

use std::process::ExitCode;

use crate::domain::exit::Exit;

/// Dispatch parsed CLI arguments. For now: `--version`/`--help` work (R1's invariant),
/// anything else reports that the surface lands in note 03.
pub fn run<I: IntoIterator<Item = String>>(args: I) -> ExitCode {
    let args: Vec<String> = args.into_iter().collect();
    match args.first().map(|s| s.as_str()) {
        Some("--version") | Some("-V") => {
            println!("innervate {}", env!("CARGO_PKG_VERSION"));
            ExitCode::from(Exit::Ok)
        }
        Some("--help") | Some("-h") => {
            println!(
                "innervate — embedded model boundary for Rust applications.\n\n\
                 Usage: innervate [OPTIONS] [COMMAND]\n\n\
                 The full CLI surface lands in the next milestone; see docs/."
            );
            ExitCode::from(Exit::Ok)
        }
        _ => {
            eprintln!("innervate: no command surface yet (note 03); try --help");
            ExitCode::from(Exit::Usage)
        }
    }
}
