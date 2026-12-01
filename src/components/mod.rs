//! Business-logic components (JigsawFlow §5): the run loop, the fragment accumulator
//! and session storage. Components depend on contracts, never on concrete types.

pub mod accumulator;
pub mod run_loop;
pub mod session;

#[cfg(test)]
mod tests;
