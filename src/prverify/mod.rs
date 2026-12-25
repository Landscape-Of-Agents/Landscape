// PR verification ("Landscape / Verification"): one versioned report for every pull request and
// every revision of an enabled repository, rendered by the CLI, the GitHub check, VS Code and
// DataSea. The domain is platform-free (model, evaluate, render, attest, ledger); GitHub is a client
// of it (github/). The evaluation reuses Crane's independent verifier and decides only from the
// base revision's signed stores; see docs/features/pr-verification.md.

pub(crate) mod attest;
pub(crate) mod evaluate;
pub(crate) mod github;
pub(crate) mod ledger;
pub(crate) mod model;
pub(crate) mod render;
pub(crate) mod store;
#[cfg(test)]
mod tests;
