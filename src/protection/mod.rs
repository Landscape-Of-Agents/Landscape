// Session protection: one end-to-end enforcement path for coding agents, in six layers that share
// one versioned domain contract (model.rs). (1) Session administration admits a person's request
// for an agent to work on a task under the signed policy and keeps a lease with a monotonic
// generation (session.rs, policy.rs). (2) Pre-tool evaluation normalizes every adapter's tool call
// into a typed operation and adds the session's decision to the guard's, binding approvals to the
// exact operation (hook.rs). (3) Isolated execution confines the agent in a disposable checkout
// with bubblewrap on Linux and promotes only verified patches (sandbox.rs, worker.rs). (4)
// Post-execution verification compares the actual effect with what was allowed and observed
// (delta.rs). (5) The independent verifier judges a candidate change in CI under the base's
// signed policy (verifier.rs). (6) Evidence is chained and checkpointed outside the agent's reach
// throughout (evidence.rs). report.rs is the status every surface shows; capability.rs is what each
// agent adapter can do. Repositories without .crane/protection.json behave exactly as before.

pub(crate) mod capability;
pub(crate) mod delta;
pub(crate) mod evidence;
pub(crate) mod hook;
pub(crate) mod model;
pub(crate) mod policy;
pub(crate) mod report;
pub(crate) mod sandbox;
pub(crate) mod session;
pub(crate) mod verifier;
pub(crate) mod worker;

#[cfg(test)]
mod tests;
