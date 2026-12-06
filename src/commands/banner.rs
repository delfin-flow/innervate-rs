//! The startup wordmark (D19): a small ASCII banner so a foreground daemon announces itself.
//!
//! Presentation only, and quiet by default when nobody is looking: `INNERVATE_BANNER=auto`
//! (default) prints only when stderr is a terminal, `always` forces it, `never` suppresses it.
//! It goes to stderr (R1: stdout belongs to the protocol) and never appears in a piped log.

use std::io::{IsTerminal, Write};

/// The five-row wordmark for the product name, in a 5x5 `#` font. Kept as literal rows so the
/// art is reviewable in the source, not generated at runtime.
const WORDMARK: [&str; 5] = [
    "##### #...# #...# ##### ####. #...# .###. ##### #####",
    "..#.. ##..# ##..# #.... #...# #...# #...# ..#.. #....",
    "..#.. #.#.# #.#.# ####. ####. #...# ##### ..#.. #....",
    "..#.. #..## #..## #.... #..#. .#.#. #...# ..#.. #....",
    "##### #...# #...# ##### #...# ..#.. #...# ..#.. #####",
];

/// The banner text: the wordmark plus two caption lines (what it is, which instance).
///
/// Pure and colourless, so a test can pin the shape and the caller decides about ANSI.
pub fn banner(instance: &str, version: &str) -> String {
    let caption = format!("innervate {version} - capability runtime");
    let target = format!("instance {instance} - protocol v1");
    format!(
        "{}\n\n{}\n{}",
        WORDMARK.join("\n"),
        centre(&caption, 53),
        centre(&target, 53)
    )
}

fn centre(text: &str, width: usize) -> String {
    let len = text.chars().count();
    if len >= width {
        return text.to_string();
    }
    let pad = (width - len) / 2;
    format!("{}{text}", " ".repeat(pad))
}

/// Whether the banner should be printed at all (`INNERVATE_BANNER`, then the terminal check).
pub fn requested() -> bool {
    match std::env::var("INNERVATE_BANNER").as_deref() {
        Ok("always") => true,
        Ok("never") => false,
        _ => std::env::var_os("NO_COLOR").is_none() && std::io::stderr().is_terminal(),
    }
}

/// Print the banner to stderr, colouring the wordmark only when colour is on.
///
/// A closed stderr is not an error: the daemon keeps serving.
pub fn print(instance: &str, version: &str, colour: bool) {
    let text = banner(instance, version);
    let rendered = if colour { colourise(&text) } else { text };
    let mut stderr = std::io::stderr();
    // One blank line before the art: it separates the wordmark from the boot lines above it.
    let _ = writeln!(stderr, "\n{rendered}");
}

/// Cyan wordmark, dimmed caption: enough to read as a brand, not enough to compete with logs.
fn colourise(text: &str) -> String {
    let mut out = String::new();
    for (index, line) in text.lines().enumerate() {
        match index {
            0..=4 => out.push_str(&format!("\x1b[36m{line}\x1b[0m")),
            5 => out.push_str(line),
            _ => out.push_str(&format!("\x1b[2m{line}\x1b[0m")),
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_banner_names_the_instance_and_stays_narrow() {
        let text = banner("ab12cd34", "0.1.0");
        assert!(text.contains("ab12cd34"));
        assert!(text.contains("capability runtime"));
        assert!(text.contains("protocol v1"));
        for line in text.lines() {
            assert!(
                line.chars().count() <= 80,
                "banner line too wide ({}): {line:?}",
                line.chars().count()
            );
        }
    }

    #[test]
    fn the_wordmark_is_five_rows_of_a_consistent_width() {
        for row in WORDMARK {
            assert_eq!(row.chars().count(), 53, "{row:?}");
            assert!(row.chars().all(|c| c == '#' || c == '.' || c == ' '));
        }
    }

    #[test]
    fn colouring_does_not_change_what_the_lines_say() {
        let text = banner("i", "0.1.0");
        let coloured = colourise(&text);
        let stripped: String = coloured
            .lines()
            .map(|line| {
                // Drop the ANSI escapes, keep the text.
                let mut out = String::new();
                let mut in_escape = false;
                for c in line.chars() {
                    if in_escape {
                        if c == 'm' {
                            in_escape = false;
                        }
                    } else if c == '\x1b' {
                        in_escape = true;
                    } else {
                        out.push(c);
                    }
                }
                out
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(stripped.trim_end(), text.trim_end());
    }
}
