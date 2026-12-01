//! # innervate-rs
//!
//! A Rust library + single binary that attaches an LLM to an application's **own**
//! capability registry: the host registers what exists, the host owns the policy for
//! what is allowed, and every tool call is validated, authorised, executed with the
//! least authority available, transformed and audited before the model sees a result.
//!
//! The crate grants no capability the host has not registered, and it does not claim
//! that in-process policy replaces OS isolation (R15).

#![forbid(unsafe_code)]

pub mod boot;
pub mod commands;
pub mod components;
pub mod contracts;
pub mod domain;
pub mod facades;
pub mod registry;
pub mod testsupport;
