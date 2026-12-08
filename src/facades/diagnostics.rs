//! The diagnostics facades: stderr (the shipped sink) and the null object.
//!
//! stderr is the honest minimum and the only place a daemon's own report may go (R1: stdout is
//! the protocol's, a client's; nothing here writes to it). One line per event.
//!
//! **Volume** is chosen by `INNERVATE_LOG` (`trace|info|warn|error|off`, default `info`); `trace`
//! adds one line per registry access, which is a debugging aid, not a default.
//!
//! **Colour** follows the terminal: `INNERVATE_COLOR=auto` (default) colours only when stderr is a
//! TTY and `NO_COLOR` is unset; `always` forces it (useful through `less -R`), `never` disables it.

use std::io::{IsTerminal, Write};

use crate::contracts::diagnostics::{Diagnostic, Diagnostics, Level};

/// Writes one line per event to stderr. Never panics: a formatting or write failure is dropped,
/// and a closed pipe simply ends the output.
pub struct StderrDiagnostics {
    /// Events below this level are dropped before any formatting work.
    threshold: Level,
    colour: bool,
    /// `INNERVATE_LOG=off` silences the sink entirely (a daemon under a supervisor that only
    /// wants the protocol stream).
    enabled: bool,
}

impl Default for StderrDiagnostics {
    fn default() -> Self {
        Self::for_process()
    }
}

impl StderrDiagnostics {
    /// The shipped sink, configured from the environment (`INNERVATE_LOG`, `INNERVATE_COLOR`).
    pub fn from_env() -> Self {
        let (threshold, enabled) = match std::env::var("INNERVATE_LOG").as_deref() {
            Ok("trace") => (Level::Trace, true),
            Ok("warn") => (Level::Warn, true),
            Ok("error") => (Level::Error, true),
            Ok("off") => (Level::Error, false),
            _ => (Level::Info, true),
        };
        Self {
            threshold,
            colour: colour_requested(),
            enabled,
        }
    }

    /// The sink a **process** should use: the environment's settings, except that a test build
    /// stays silent unless `INNERVATE_LOG` is set explicitly.
    ///
    /// A unit test drives `boot`, and boot logs; the test harness captures `println!` but not a
    /// direct write to the stderr handle, so an unsilenced sink turns a green `cargo test` into a
    /// wall of lifecycle lines. Naming the environment variable is the way to opt back in.
    pub fn for_process() -> Self {
        if cfg!(test) && std::env::var_os("INNERVATE_LOG").is_none() {
            return Self {
                threshold: Level::Error,
                colour: false,
                enabled: false,
            };
        }
        Self::from_env()
    }

    /// An explicit sink for embedders and tests: a level, and whether to colour.
    pub fn with(threshold: Level, colour: bool) -> Self {
        Self {
            threshold,
            colour,
            enabled: true,
        }
    }
}

impl Diagnostics for StderrDiagnostics {
    fn report(&self, event: Diagnostic) {
        if !self.enabled || event.level < self.threshold {
            return;
        }
        let line = if self.colour {
            format_coloured(&event)
        } else {
            format_plain(&event)
        };
        write_stderr(&line);
    }
}

fn format_plain(event: &Diagnostic) -> String {
    let detail = event
        .detail
        .as_ref()
        .map(|detail| format!(" {detail}"))
        .unwrap_or_default();
    format!(
        "{} {:<5} {:<14} {}{detail}",
        timestamp(),
        event.level.as_str(),
        event.module,
        event.message
    )
}

/// `YYYY-MM-DDTHH:MM:SSZ` in UTC, from the system clock. No dependency, no locale: a log line
/// that sorts lexicographically is worth more than a pretty one.
fn timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0);
    utc_stamp(secs)
}

/// Civil date from a Unix timestamp (days-from-epoch to y/m/d, after Hinnant's algorithm).
fn utc_stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (hour, minute, second) = (rem / 3_600, (rem % 3_600) / 60, rem % 60);

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// `<dim>innervate</dim> <level-colour>level</level-colour> <module-colour>module</module> message`
fn format_coloured(event: &Diagnostic) -> String {
    let detail = event
        .detail
        .as_ref()
        .map(|detail| format!(" {detail}"))
        .unwrap_or_default();
    format!(
        "{DIM}{}{RESET} {}{:<5}{RESET} {}{:<14}{RESET} {}{detail}",
        timestamp(),
        level_colour(event.level),
        event.level.as_str(),
        module_colour(event.module),
        event.module,
        event.message
    )
}

const RESET: &str = "\x1b[0m";
const DIM: &str = "\x1b[2m";
/// A stable palette so one module always wears the same colour in one terminal.
const PALETTE: [&str; 6] = [
    "\x1b[36m", // cyan
    "\x1b[35m", // magenta
    "\x1b[34m", // blue
    "\x1b[32m", // green
    "\x1b[33m", // yellow
    "\x1b[91m", // bright red
];

fn level_colour(level: Level) -> &'static str {
    match level {
        Level::Trace => "\x1b[2m",
        Level::Info => "\x1b[36m",
        Level::Warn => "\x1b[33m",
        Level::Error => "\x1b[31m",
    }
}

fn module_colour(module: &str) -> &'static str {
    let seed = module.bytes().fold(0u32, |acc, byte| {
        acc.wrapping_mul(31).wrapping_add(u32::from(byte))
    });
    PALETTE[(seed as usize) % PALETTE.len()]
}

pub fn colour_requested() -> bool {
    match std::env::var("INNERVATE_COLOR").as_deref() {
        Ok("always") => true,
        Ok("never") => false,
        // `auto`: a terminal, and the cross-tool opt-out respected.
        _ => {
            std::env::var_os("NO_COLOR").is_none()
                && std::env::var("TERM").as_deref() != Ok("dumb")
                && std::io::stderr().is_terminal()
        }
    }
}

fn write_stderr(line: &str) {
    let mut stderr = std::io::stderr();
    // A closed stderr (a shell that hung up) ends reporting; it is never an error path.
    let _ = writeln!(stderr, "{line}");
}

/// Keeps nothing. The default for a test or an embedder that has no operator to talk to.
#[derive(Default)]
pub struct NullDiagnostics;

impl Diagnostics for NullDiagnostics {
    fn report(&self, _event: Diagnostic) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_null_sink_accepts_every_level() {
        let sink = NullDiagnostics;
        sink.report(Diagnostic::error("fs", "boom"));
        sink.report(Diagnostic::warn("fs", "degraded").with_detail(json!({ "a": 1 })));
        sink.report(Diagnostic::info("fs", "fine"));
        sink.report(Diagnostic::trace("registry", "get"));
    }

    #[test]
    fn levels_order_from_quiet_to_loud() {
        assert!(Level::Trace < Level::Info);
        assert!(Level::Info < Level::Warn);
        assert!(Level::Warn < Level::Error);
    }

    #[test]
    fn the_plain_line_is_timestamp_level_module_message() {
        let line = format_plain(&Diagnostic::info("boot", "registered fs"));
        // `2026-12-02T11:22:33Z info  boot           registered fs`
        let parts: Vec<&str> = line.split_whitespace().collect();
        assert_eq!(parts[0].len(), 20, "timestamp: {}", parts[0]);
        assert!(parts[0].ends_with('Z'));
        assert_eq!(parts[1], "info");
        assert_eq!(parts[2], "boot");
        assert_eq!(parts[3..].join(" "), "registered fs");
        assert!(
            !line.contains("innervate:"),
            "the banner and the log already say who is talking: {line}"
        );
    }

    #[test]
    fn utc_stamps_are_civil_and_lexicographic() {
        assert_eq!(utc_stamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_stamp(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(
            utc_stamp(1_709_164_800),
            "2024-02-29T00:00:00Z",
            "a leap day"
        );
    }

    #[test]
    fn the_coloured_line_wraps_the_module_in_a_stable_colour() {
        let event = Diagnostic::warn("fs", "degraded");
        let line = format_coloured(&event);
        assert!(line.contains("warn"));
        assert!(line.contains("fs"));
        // dim(name) + level colour + reset + module colour + reset + trailing reset.
        assert!(
            line.matches("\x1b[").count() >= 4,
            "the line is coloured: {line:?}"
        );
        // The same module keeps the same colour; another one differs.
        assert_eq!(module_colour("fs"), module_colour("fs"));
        assert_ne!(module_colour("fs"), module_colour("provider"));
    }

    #[test]
    fn a_threshold_drops_quieter_events_before_formatting() {
        let sink = StderrDiagnostics::with(Level::Warn, false);
        // The filter is a comparison, not a side effect: assert the predicate the sink uses.
        assert!(Level::Info < sink.threshold);
        assert!(Level::Warn >= sink.threshold);
        assert!(Level::Error >= sink.threshold);
    }
}
