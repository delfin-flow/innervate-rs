//! # innervate-rs
//!
//! A Rust library + single binary that attaches an LLM to an application's **own**
//! capability registry: the host registers what exists, the host owns the policy for
//! what is allowed, and every tool call is validated, authorised, executed with the
//! least authority available, transformed and audited before the model sees a result.
//!
//! The crate grants no capability the host has not registered, and it does not claim
//! that in-process policy replaces OS isolation (R15).

#![deny(unsafe_code)]
// D17/R32: panic is never control flow. Non-test code has no `unwrap`/`expect`/`panic!`/
// `todo!`/`unimplemented!`; unit tests keep them as the testing idiom, hence `not(test)`.
// The mechanical twin of the hygiene test: `just panic-free` reports the remaining sites.
// `indexing_slicing`/`arithmetic_side_effects` stay allow-by-default for now: a crate-level
// `warn` overrides the gate's `-A`, so raising them needs its own card (verified 2026-12-01).
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented
    )
)]

pub mod boot;
#[cfg(feature = "cli")]
pub mod commands;
pub mod components;
pub mod contracts;
pub mod domain;
pub mod facades;
pub mod registry;
#[cfg(feature = "test-support")]
pub mod testsupport;
