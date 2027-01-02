# Desktop implementation and verification checklist

## Repository assessment and implementation sequence

The desktop shell is Electron with a sandboxed, context-isolated renderer. IPC and provider requests run in the main process. SQLite stores account-scoped work. Google Desktop OAuth, password authentication, the seven-day session, the model request code, the CLI installation path and the existing installer targets were retained.

| Existing subsystem | Location | Desktop disposition |
| --- | --- | --- |
| AgentScript, signed state, hooks, task scope, protection | src/governance, src/trust, src/hooks, src/scope, src/protection | Reuse the installed executable for scope inspection, scope comparison and document read decisions. Operator restrictions apply. |
| Zones, selections, anchors, flows, contracts and repository knowledge | src/selection, src/anchor, src/flow, src/contract, src/impact | Available to the relevant Crane reports. The desktop has no graphical policy authoring or protected-selection editor. |
| Work capture, evidence, insights, verification, GitHub worker | src/capture, src/telemetry, src/insight, src/prverify, src/github | Local report actions call Crane. GitHub App enrollment, remote checks and ruleset enforcement remain outside desktop. |
| Network, adapters, residents, skills, runbooks, governed invocation | src/network, src/resident, src/capability, src/runbook, src/invocation | Adapter inventory is an explicit one-time report. Signed execution and runbook engines remain separate. Desktop assessment workflows store a fixed operation and folder reference. |
| DataSea and organizations | src/server and organization documentation | Service-side functionality exists separately. Desktop uses local accounts. Earlier architecture documentation still describes a DataSea web surface. |
| VS Code, landing and distribution | extensions/foxx, landing, desktop/electron-builder.config.js, .github/workflows | Retain branding, extension links and native packaging. No new hosted deployment or billing dependency. |

Work order: preserve account compatibility, establish project ownership and context, add fixed tool execution and consent, persist runs and recovery, enable workflow replay, expose existing verification reports, add provider discovery, then test packaged behavior. Each destructive filesystem operation, shared authorization model and provider runtime needs its own acceptance evidence.

## Current coverage

| Phase | Status | Implemented and remaining work |
| --- | --- | --- |
| 0 Foundation | Implemented and verified locally, live authentication pending | Legacy database migration, password login, identity mismatch, session expiry and logout tests. Google consent and real provider responses still need user-authorized live testing. |
| 1 Projects and memory | Partially implemented | Create, edit, search, archive, restore, duplicate configuration, export and delete projects. Connect several folders and move conversations. Bounded project discovery reports languages, frameworks, tests, documentation and policy markers without executing code or reading source/instruction files; results are not added to memory automatically. Root-level Markdown, reStructuredText and text files can be explicitly attached to a task after a Crane-authorized read and provider-sharing confirmation; attachments are scoped to that task and removed when their folder is detached or document access is denied. Removal or revocation also cancels active requests where possible, but cannot recall content already sent to a provider. Each new model request records instruction, approved-memory and file sources alongside included conversation messages. Project folders are never sent wholesale. Semantic retrieval, memory conflicts, expiry and temporary chats remain open. |
| 2 Executable agents | Partially implemented | Ten editable conversational templates, version history, import for review, export, duplicate, archive, restore, delete and start. An explicit user action starts each project inspection in the desktop runner. Model-directed source edits, diff approval, granular agent tool permissions, transactional write adapters and arbitrary build/test command execution remain open. |
| 3 Supervision | Partially implemented | Activity shows stored chat runs, assessments, locally scheduled workflows, cancellation, outcomes and interruptions, with local filters for project, agent, model, status, tool, event type and date range. Four concurrent assessments and four concurrent model requests maximum. Fixed operations, bounded outputs and native approval per manual execution. One-time adapter inventory is wired. There is no continuous external session monitoring, durable priority queue or centralized pending-approval inbox. |
| 4 Workflows | Partially implemented | Save an eligible completed assessment, rerun with fresh permission, remove workflows, schedule daily/weekly folder inventories and disable them. Schedules are scoped to the same account, operation and folder. Compound procedures, parameters, calendar rules, versioned step editors and repository event triggers remain open. |
| 5 Evidence and verification | Implemented for local inventory, other reports await live verification | Inventory is observed from disk. Crane powers scope inspection, document authorization, scope comparison, staged Git impact, evidence sources, insights, and local verification of HEAD against its first parent. PR analysis disables candidate code execution, requires evidence and distinguishes exit 3 and 5. No GitHub posting or mandatory merge control is configured. A successful signed-project run still needs a permitted operator environment. |
| 6 Providers and services | Implemented but awaiting live verification for supported adapters | Gemini same-account OAuth. OpenAI and Anthropic API-key model discovery. Local Ollama model discovery and chat. API-key access demonstrates provider authorization, without asserting an identity match. Streaming, tool calling, image input, full capability filtering, MCP and productivity-service authorization remain open. |
| 7 Teams and entitlements | Not implemented in desktop | Personal records have local owners. Shared organizations, roles, sync and subscriptions require separate integration and enrollment. |
| 8 Hardening and distribution | Partially implemented | Native file/folder pickers, window bounds, collapsible sidebar, system theme, searchable commands, onboarding actions, help, account export and Windows smoke coverage. Full accessibility review, backup restore wizard, retention, external monitoring, tray execution, signed release and macOS/Linux validation remain open. |

## Data and execution boundaries

The additive, idempotent migration creates project, project_folder, project_task, task_attachment, assessment, assessment_workflow, workflow_schedule, chat_run, agent_revision and agent_settings tables. Existing agent definitions receive an initial revision. Unassigned conversations stay outside projects. Task rows and transcripts survive project deletion. Database foreign keys cascade removal of project-specific folder grants, schedules and active task attachments. No migration requires deleting user data. For a device-level backup, exit Landscape and copy the data directory described in the desktop README. Credential files use the original OS account's key store.

The renderer can call only named operations. The main process resolves the authenticated account, checks ownership and rechecks the session after native permission dialogs. Folder grants originate from the native picker. Structured assessments receive approved folder IDs. The runner uses fixed executable arguments. Document reads are limited to ordinary root-level UTF-8 text documents in governed folders. They require a matching allowed Crane decision and a matching content digest. Attachments are copied into an account-owned task record only after the user confirms that future messages may share the snapshot with the selected provider. Local assessment records are SQLite history. Signed Crane evidence remains governed by Crane.

On startup, running work becomes interrupted. The desktop does not replay uncertain operations. Manual workflows request authorization for every run. Only non-mutating folder inventories can receive recurring authorization. A missed interval is coalesced. Scheduling needs the app, the signed-in account and the connected folder. Sign-out cancels active work. Report-only status never implies enforcement on a remote branch.

## Acceptance record

- Password login, workspace, profile, theme, project creation, starting a project conversation, and opening command search are exercised through the Windows Electron UI smoke test.
- The SQLite/IPC integration fixture exercises project creation, ownership isolation, folder approval, denial, report persistence, no-overwrite export, memory selection, workflow replay, scheduled inventory, interruption recovery and preservation of source files.
- Provider request tests use controlled responses. A real OAuth consent, billable reply, provider outage and restored access need separately authorized live tests.
- The bundled Crane integration test uses a temporary Git repository with a staged change. This machine's signed operator policy denied the request. Successful impact, read authorization and PR reports remain unverified here.
- Protected source modification, external session monitoring and hosted team scenarios are outstanding. Packaging targets and commands are listed in the desktop README.

## Latest verification

- The desktop Node test suite passes 32/32 tests, including attachment consent, folder-boundary rejection, persisted provenance, revocation cleanup, bounded project discovery, approval recording, activity-filter metadata and schedule account isolation.
- The Windows Electron development-tree smoke test passes, including the project attachment entry point and Activity filters.
- A Windows x64 NSIS installer built successfully in `downloads/Landscape-validation-20270102-schedules`, and its packaged `win-unpacked/Landscape.exe --smoke-test` run passed. The installer and executable are unsigned because no signing certificate is configured.
- JavaScript syntax and tracked-file whitespace checks pass.
- The attachment integration test injects a controlled Crane reader. A real user-authorized read against a signed governed repository and live provider transmission were not performed.
- Live OAuth/provider accounts, GitHub App enrollment, protected source modification, the interactive installer wizard, macOS and Linux were not exercised.
