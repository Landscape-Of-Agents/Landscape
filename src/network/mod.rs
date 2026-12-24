// The governed agent network (crane-network/v1): every coding agent runs behind a Crane-controlled
// wrapper, the addressable node that holds its policy, task, mailbox, and execution rights. A
// person connects nodes with edges in a signed topology; an edge permits only its declared
// communication, and a message never grants tool access.
//
//   adapter   - provider adapters: the headless CLI a node starts, its model, the usage it reports
//   model     - the domain contract: topology, message envelope, kinds and their limits, operation
//               catalog, provider capabilities, the review preset
//   validate  - topology checks (cycles with exact paths, delegation subsets, loop bounds, gates) and
//               the one send decision every surface shares
//   topology  - draft, permissions diff, owner activation (signed .crane/network.json), layout
//   broker    - the trusted boundary and durable store: send, deliver, lease, reply, effects,
//               controls, runs, gates, decision log
//   transport - the versioned transport: local store, or an authenticated HTTP broker
//   api       - request bodies from options and the text of answers (CLI and agents share them)
//   hook      - node binding inside agent hooks: tool restriction and the agents' typed tools
//   recommend - a model per node after its first finished run: outcomes, usage, and the ladder
//   report    - the structure-only view uploaded to DataSea
//   shapes    - pipeline, ring, fan-out, and blank drafts, and removing a node with what names it
//
// Repositories without .crane/network.json behave exactly as before: the hooks add no restriction,
// the uploads say "enabled: false", and nothing is stored.

pub(crate) mod adapter;
pub(crate) mod api;
pub(crate) mod broker;
pub(crate) mod hook;
pub(crate) mod model;
pub(crate) mod recommend;
pub(crate) mod report;
pub(crate) mod shapes;
pub(crate) mod topology;
pub(crate) mod transport;
pub(crate) mod validate;

#[cfg(test)]
mod tests;
