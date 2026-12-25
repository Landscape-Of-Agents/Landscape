# Landscape for VS Code

The editor side of Crane: protect or target code from a selection, draw zones and flows, and see
the context agents receive next to the code. It works only through the `crane` command line and never
reads the trust directory, keys, or secrets.

Install: search for **Landscape** in the Extensions view, or
`code --install-extension agentscript.foxx`. It needs `crane` 0.4.3 or later on `PATH` and a
trusted workspace.

## Everyday use

1. **Set up**: "Landscape: Set Up Crane in This Repository" connects the clone and runs `crane init`
   (in a repository a teammate set up, it shows the owner key's fingerprint to confirm).
2. **Govern code**: select lines, click the fox icon (or Ctrl+Alt+F), then search for what you want:
   preserve, target, zone, flow, or context.
3. **See the map**: "Landscape: Show Governance Graph" draws zones, flows, and selections; drag one
   zone onto another to link them into a flow.
4. **Check**: "Validate Governance" and "Test Policies" turn findings into editor diagnostics and
   CodeLens results.
5. **Connect agents**: "Install Agent Hooks" for Claude Code, Codex, Copilot CLI, or Gemini CLI, then
   commit `.crane`.
6. **Attach meaning**: select code and choose **Landscape → Attach meaning** (the editor's context
   menu, the command palette, or "Meaning" in the Landscape panel).
   - **Choose the entity.** The smallest entity is chosen, and a breadcrumb offers wider ones. The
     exact lines are highlighted while you choose.
   - **Answer one question:** "What should someone changing this know?" The title is inferred.
   - **Choose a mode.** Guidance is the default. Protect and Target use the existing rules, after
     their own policy approval.
   - **More details** (optional): owner, tests, Flow and Zone. Tests are prefilled only with tests
     the analyzer found calling the code, and the facts it cites are shown for reference.
   - **Save.** The draft, its diff, and the policy consequence are shown before it is saved.
     Source files are never changed.

   Anchored code gets a label after its first line, with its status in words. Its hover shows the
   meaning, scope, review state, and effective access, with links to **Show evidence**, **Where
   used**, and **Preview agent context** (the exact text a session would receive, with its budget).
   "Landscape: Review an anchor" opens the reviewed and current definitions side by side and records
   your decision. Approving meaning and approving its policy are separate choices. Unsaved changes
   are looked up as a preview, which cannot be approved.

## Agent network

When the repository has an agent network ([features/agent-network.md](../features/agent-network.md)),
**Landscape → Agent Network** shows the agent this window acts as (setting `foxx.networkNode`;
**Choose the Agent This Window Acts As**), its inbox with each state in words, and each message's
thread.
- **Request Inspection** (editor context menu or Source Control): the committed patch of the file,
  a recipient, the question, and a due time. A preview shows the recipient, scope, patch digest,
  due time, question, and what the recipient may not do before anything is sent.
- On a request for you: **Inspect Diff** (takes the lease, reads the patch through the broker, and
  checks its digest; read-only), **Request Changes**, and **Return Finding** (a pass first fetches
  the Flow context, so the evidence is real).
- The view refreshes every 20 seconds while visible and never within 4 seconds of typing; new
  messages only update its badge.
- **Open Agent Network Editor** (the view's title button): build the draft as a graph (shapes,
  nodes, edges with bounds and delivery, limits), with the findings after every edit, Simulate and
  Diff; watch runs live (`crane run live` every 2 seconds while visible); release, redirect, or
  drop held messages; and switch models or apply a recommendation. Approving and delivery controls
  need the admin key, so the editor types them in a terminal where an admin runs them; it signs
  nothing itself.

## Flow contracts

When the repository has signed flow contracts ([features/flow-contracts.md](../features/flow-contracts.md)):
- **Problems**: the last result on this machine (`crane flow contract explain`) is underlined at the
  earliest actionable place. For a missing check that is the protected call on the offending route;
  for a forbidden origin it is the call that leaves the origin. The diagnostic states the rule, the
  outcome in words, whether it blocks, the contract version, the location, the message, the
  evidence a gap needs, and the next step. Its related information is the witness path, step by
  step. A stale result shows as information with why it is stale, never as an error or a pass.
- **Quick fixes**: **Open source** (where the path starts), **Run tests** (the contract's suite in a
  terminal you see), and **Request owner review** (the request text beside the editor; it grants
  nothing).
- **On save**: saving a file inside an active contract's scope recomputes the static rules
  (`crane flow contract verify --stage post-edit --no-tests`). Setting:
  `foxx.contracts.recomputeOnSave`.
- **Open Flow Contracts** (command palette) opens a panel with five tabs:
  - Contracts: the signed contracts and drafts, each with its last result and whether that result
    is still current.
  - Author: a sentence builder with Flow, scope, subject keys, protected operation, state changes,
    suite and stage. The symbol pickers come from `crane flow contract symbols`. Each rule reads
    back as a sentence, and unsupported conditions are explained at the field. Compose turns it
    into AgentScript; Advanced shows and validates the AgentScript; Save draft stores it locally
    with no authority.
  - Try: the draft against the current code, optionally with its tests, labelled as a preview.
  - Publish: the version diff (weakening changes marked), the affected paths, the approver and the
    signature status. Approve types `crane flow contract approve` into the admin terminal; the
    panel signs nothing.
  - Results: the last verification with stale marking, the path list, and the same three actions.

Tested: `npm test` covers the panel page and the pure helpers against real Crane output.
`scripts/editor-e2e-contracts.sh` opens real VS Code on a prepared repository and checks the
diagnostics, the quick fixes, the panel, recompute on save and stale marking. It runs locally only;
CI does not run it.

## Change impact

Works in any Git repository, with or without `crane init` ([features/change-impact.md](../features/change-impact.md)):
- **Landscape → Preview Impact of This Symbol** (hypothetical: who uses it, what it touches),
  **of My Changes** (the open buffer while it is unsaved, else the working tree), or **of Staged
  Changes**. These are in the editor's Landscape menu and on Source Control resources and the
  Staged Changes group.
- The **Change impact** panel opens beside the editor without taking the keyboard. It shows:
  - the five lines with their state (Unsaved, Staged, Committed, Hypothetical), the revisions and
    the coverage;
  - **Why?**: Callers and consumers, Dependencies and effects, Contracts and tests, Coverage gaps,
    three entries each and "N more";
  - **Path** per finding, as a list, optionally as a small graph, with **Back to the diff**.
- **Open affected code** picks a place. **Copy summary** copies the lines without evidence ids.
  **Run approved tests** appears only when a recommended test has a registered Flow runner. It asks
  first, then runs `crane flow tests run FLOW` in a terminal you see. Suggested tests are never
  shown as passed.
- A save or an edit of the analyzed file asks again. The newer request stops the older Crane
  process and drops its answer.

Tested: `npm test` covers the helpers, the panel session (unsaved buffer, supersede, refusal) and
the page script against real `crane impact` output. No real-VS Code end-to-end run exists for this
panel.

## Session protection

When the repository has enabled session protection ([features/session-protection.md](../features/session-protection.md)):
- **Status item**: the active session's mode, agent, task and time left (for example
  `enforce · claude · MER-184 · 27m`), or the reason none is active. It refreshes every 20 seconds.
  Repositories without the feature show nothing.
- **Notices**: newly blocked actions, at most three, grouped by rule and tool.
- **Session protection** panel (click the item, or **Open Session Protection**): the six layers with
  a reason and fix each, blocked actions answering "What was attempted?", "Which rule applied?" and
  "What can I do next?", pending approvals, quarantined patches, and the last CI verdict.
  - Approve once and Deny type `crane session approve|deny OP --reason` into a terminal; the person
    presses Enter. The editor approves nothing itself.
  - View diff, Discard isolated changes, Request review (quarantine); Pause, Resume, Revoke (after
    asking for the reason); Run doctor.

Tested: `npm test` covers the helpers and the panel page against real `crane session status`
output. No real-VS Code end-to-end run exists for this panel.

## Bricks and controls

- **Bricks view** (Landscape sidebar): drafts and active versions by type, Stacks, attachments per
  Flow or Zone with their Current Context, assigned agents with their runtime status, and whether
  the signed store verifies. Problems Crane reports, such as a draft that does not validate or a pin
  that fails closed, appear in Problems.
- **Create, edit, validate, test** a Brick of one of the fixed types. Common Context and
  configuration are written in an editor. `test` can simulate the Brick on a chosen Flow or Zone.
- **Activate, attach, detach, upgrade, edit Current Context, revoke**: each runs Crane with
  `--dry-run` first and shows what the guard will restrict before and after and the snapshot agents
  will receive. Nothing is signed until you confirm, and Crane signs with your admin key.
- **Preview effective context** for any Flows and Zones: every source with its digest, then the
  exact text agents receive.
- **Run a Crane Control**: the command families (scope, permission, precondition, constraint,
  approval, isolation, verification, provenance, budget, recovery, revocation, selection, skill,
  runbook, brick) from a searchable list. It asks for the arguments each command requires, asks
  for confirmation before commands that change state, and shows Crane's result.

- **Resident agents** (in the Bricks view): assignments by Zone or Flow with their status and
  Crane's answer now; show one with its latest activations, preview the context pack it would
  receive, create a draft (Crane's `--dry-run` validation first, then confirmation), validate
  it, and pause, resume, or revoke it after confirming. Activation stays an admin's step. See [resident agents](../features/resident-agents.md).

These need a Crane with `crane brick` (and `crane resident` for resident agents); with an older
Crane the view says so.

## While agents work

When an agent touches governed code, the guidance it receives is highlighted in the editor, so you
see what it was told, including the Brick snapshot of the Flows and Zones it is in.

## What it does not do

It does not sign anything on its own (signing runs `crane` with your key), and it does not author
skills or runbooks (that is the CLI today, and the dashboard Skill Builder later).

Full reference: [extensions/foxx/README.md](../../extensions/foxx/README.md).
