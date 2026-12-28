//! Repo-hygiene guard (the guardian boundary made mechanical).
//!
//! Scans every file git would track and fails if any private path, private guideline
//! file name, or client/sibling-project name appears. This is a surface guard — a
//! mechanical scan of the whole repo — not a deny-list the author must remember, and it
//! protects the sanitised `docs/proposal.md` from silent reintroduction.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Private tokens that must never appear in a tracked file.
const FORBIDDEN: &[&str] = &[
    "/development",
    "llm_profiles",
    "rust_development_guidelines",
    "jigsawflow_guidelines",
    "cli_first_guidelines",
    "development_process_guidelines",
    "package_management_guidelines",
    "project_structure_guidelines",
    "software_development_style_guides",
    "icm_mwp_guidelines",
    "meta-discipline",
    "cove",
    "iterifact",
    "delfin-flow",
    "FOLLOWUPS.md",
    "agent-runtime-crate-market-and-naming",
];

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn tracked_files() -> Vec<PathBuf> {
    let output = Command::new("git")
        .args(["ls-files", "--cached", "--others", "--exclude-standard"])
        .current_dir(repo_root())
        .output()
        .expect("run `git ls-files` in the repo root");
    assert!(
        output.status.success(),
        "`git ls-files` failed; the hygiene guard must run inside the git repository"
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        // Handoff notes are local session artifacts whose frontmatter carries the handoff tool's
        // absolute project path. They are not shipped material, so the surface guard skips them;
        // every product file remains scanned.
        .filter(|line| !line.starts_with("handoffs/"))
        .map(|line| repo_root().join(line))
        .collect()
}

/// Whether `token` appears in `haystack` as a whole token (not inside a larger word),
/// so e.g. "cove" is not flagged inside "recover".
fn contains_token(haystack: &str, token: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(token) {
        let absolute = start + pos;
        let before = haystack[..absolute].chars().next_back();
        let after = haystack[absolute + token.len()..].chars().next();
        let clean_before = before.is_none_or(|c| !c.is_alphanumeric());
        let clean_after = after.is_none_or(|c| !c.is_alphanumeric());
        if clean_before && clean_after {
            return true;
        }
        start = absolute + 1;
    }
    false
}

#[test]
fn no_private_material_in_tracked_files() {
    let self_path = Path::new(file!());
    let mut violations: Vec<String> = Vec::new();

    for path in tracked_files() {
        if path.ends_with(self_path) {
            continue; // the guard necessarily contains the tokens it checks for
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue; // binary or non-UTF-8: nothing a text leak can hide behind
        };
        for token in FORBIDDEN {
            if contains_token(&content, token) {
                violations.push(format!("{}: forbidden token {:?}", path.display(), token));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "hygiene violations:\n{}",
        violations.join("\n")
    );
}
