//! Bounded parallel fan-out planning (R23): which tool calls may run together.
//!
//! The planner is pure and deliberately conservative. A call is eligible for a concurrent wave
//! **iff** it is declared `ReadOnly` **and** `idempotent`; every other call — a `Write`, a
//! `Destructive` call, or anything whose idempotence is not declared — is a barrier of its own
//! ([`Wave::Solo`]). The taxonomy is closed today, but R23 says *declared*, not inferred: a
//! future effect class this function does not know about falls through to the non-eligible arm
//! and is therefore serialised. That is the safe default, and it is the point.
//!
//! The planner emits maximal runs of consecutive eligible calls as one [`Wave::Concurrent`];
//! read-vs-read cannot conflict, so two reads of the same resource may share a wave. The order
//! inside a wave is the declared order, and the run loop commits results in that same order, so
//! planning changes *when* a call executes, never the recorded sequence.
//!
//! An eligible call surrounded by barriers still gets its own one-call wave; that keeps the
//! planner's output a total, ordered partition of the input rather than a special case.

use crate::domain::effect::{Effect, EffectClass};

/// One call as the planner sees it: position, declared effect and resource identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedCall {
    /// Position in the model message's declared order.
    pub index: usize,
    /// The declared effect (R11).
    pub effect: Effect,
    /// The canonical resource the call operates on, when the tool declares one.
    pub resource: Option<String>,
    /// Whether the tool declares the call safe to retry (R23).
    pub idempotent: bool,
}

/// One execution step. `Concurrent` calls may overlap; a `Solo` call never shares its step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wave {
    /// Calls that may execute together, in declared order.
    Concurrent(Vec<usize>),
    /// A barrier call that executes alone.
    Solo(usize),
}

/// Partition a batch of admitted calls into execution waves, preserving declared order.
pub fn plan(calls: &[PlannedCall]) -> Vec<Wave> {
    let mut waves = Vec::new();
    let mut run: Vec<usize> = Vec::new();

    for call in calls {
        if is_parallel_eligible(call) {
            run.push(call.index);
            continue;
        }
        if !run.is_empty() {
            waves.push(Wave::Concurrent(std::mem::take(&mut run)));
        }
        waves.push(Wave::Solo(call.index));
    }

    if !run.is_empty() {
        waves.push(Wave::Concurrent(run));
    }
    waves
}

/// The whole concurrency rule, in one place: only a declared read-only, idempotent call may
/// share a wave with another call.
fn is_parallel_eligible(call: &PlannedCall) -> bool {
    call.effect.class == EffectClass::ReadOnly && call.idempotent
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(index: usize, effect: Effect) -> PlannedCall {
        PlannedCall {
            index,
            effect,
            resource: None,
            idempotent: effect.idempotent,
        }
    }

    fn read(index: usize) -> PlannedCall {
        call(index, Effect::read_only())
    }

    fn write(index: usize) -> PlannedCall {
        call(index, Effect::write())
    }

    #[test]
    fn consecutive_reads_share_one_wave() {
        let calls = vec![read(0), read(1), read(2)];
        assert_eq!(plan(&calls), vec![Wave::Concurrent(vec![0, 1, 2])]);
    }

    #[test]
    fn reads_of_the_same_resource_may_share_a_wave() {
        let mut first = read(0);
        first.resource = Some("/srv/work/a.txt".to_string());
        let mut second = read(1);
        second.resource = Some("/srv/work/a.txt".to_string());
        assert_eq!(plan(&[first, second]), vec![Wave::Concurrent(vec![0, 1])]);
    }

    #[test]
    fn a_write_is_a_barrier_and_splits_the_runs() {
        let calls = vec![read(0), read(1), write(2), read(3), read(4)];
        assert_eq!(
            plan(&calls),
            vec![
                Wave::Concurrent(vec![0, 1]),
                Wave::Solo(2),
                Wave::Concurrent(vec![3, 4]),
            ]
        );
    }

    #[test]
    fn a_non_idempotent_read_is_serialised() {
        let mut non_idempotent = read(0);
        non_idempotent.idempotent = false;
        let calls = vec![non_idempotent, read(1)];
        assert_eq!(plan(&calls), vec![Wave::Solo(0), Wave::Concurrent(vec![1])]);
    }

    #[test]
    fn a_destructive_call_never_shares_a_wave() {
        let calls = vec![read(0), call(1, Effect::destructive()), read(2)];
        assert_eq!(
            plan(&calls),
            vec![
                Wave::Concurrent(vec![0]),
                Wave::Solo(1),
                Wave::Concurrent(vec![2]),
            ]
        );
    }

    #[test]
    fn the_plan_is_a_total_ordered_partition() {
        let calls = vec![write(0), read(1), read(2), write(3)];
        let waves = plan(&calls);
        let mut seen = Vec::new();
        for wave in &waves {
            match wave {
                Wave::Concurrent(indices) => seen.extend(indices),
                Wave::Solo(index) => seen.push(*index),
            }
        }
        assert_eq!(seen, vec![0, 1, 2, 3]);
    }

    #[test]
    fn an_empty_batch_plans_no_waves() {
        assert!(plan(&[]).is_empty());
    }
}
