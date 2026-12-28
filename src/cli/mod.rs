// The command line. Only the commands of the Crane command set exist; every other word is an
// unknown command. 'crane agent hook' is the internal entry point the installed agent hooks call
// (it is how every pre and post hook passes through Crane) and is refused when an agent runs it.

mod agent;
mod alert;
mod anchor;
mod approval;
pub(crate) mod args;
mod audit;
mod brick;
mod budget;
mod capability;
mod capture;
mod compile;
mod constraint;
mod contract;
mod data;
mod discover;
mod evolution;
mod family;
mod flow;
mod governance;
mod impact;
mod insight;
mod invoke;
mod isolation;
mod lab;
mod link;
mod network;
mod network_draft;
mod operator;
mod permission;
mod precondition;
mod protocol;
mod provenance;
mod prverify;
mod recovery;
mod repo;
mod resident;
mod revocation;
mod runbook;
mod runtime;
mod scope;
mod secret;
mod selection;
mod session;
mod skill;
mod verification;
mod workspace;

use std::env;

/** Read the exit code a family command's result carries (see protocol)
 * Input
    - error: &str - error returned by run()
 * Output
    - Option<(i32, &str)> code and message, None for an ordinary error
*/
pub(crate) fn exit_code(error: &str) -> Option<(i32, &str)> {
    protocol::exit(error)
}

/** Dispatch the command line to its handler
 * Input
    - None (arguments are read from the process environment)
 * Output
    - Result<(), String>
    - Error if the command is unknown or its handler fails
*/
pub(crate) fn run() -> Result<(), String> {
    let arguments = env::args().skip(1).collect::<Vec<_>>();
    let started = crate::platform::now_millis();
    let result = dispatch(&arguments);
    audit::record(&arguments, &result, started);
    result
}

/** Match the arguments to the handler of their command
 * Input
    - arguments: &[String] - arguments after "crane"
 * Output
    - Result<(), String>
    - Error if the command is unknown or its handler fails
*/
fn dispatch(arguments: &[String]) -> Result<(), String> {
    let words = arguments.iter().map(String::as_str).collect::<Vec<_>>();
    let rest = |count: usize| arguments[count.min(arguments.len())..].to_vec();
    // Only a human runs Crane. Inside an agent session only the entry points the agent's own hooks
    // start are allowed (the hooks deny typing them from the agent's shell), and read-only commands
    // while the operator's switch allows them (trust/agent_commands.rs)
    if let Some(marker) = crate::trust::agent_environment() {
        if !matches!(words.as_slice(), ["agent", "hook", ..] | ["agent", "sync"]) {
            if let Err(reason) = crate::trust::agent_commands::agent_may_run(&words) {
                return Err(format!(
                    "crane cannot be executed by an AI agent ({marker} is set): {reason}"
                ));
            }
        }
    }
    match words.as_slice() {
        [] | ["help" | "--help" | "-h", ..] => {
            print!("{HELP}");
            Ok(())
        }
        ["--version" | "-V", ..] => {
            println!("crane {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["workspace", ..] => workspace::run(&arguments[1..]),
        ["init", ..] => governance::init(&rest(1)),
        ["checkpoint", ..] => governance::checkpoint(&rest(1)),
        ["protect", ..] => governance::select(crate::selection::registry::Operation::Preserve, &rest(1)),
        ["target", ..] => governance::select(crate::selection::registry::Operation::Target, &rest(1)),
        ["--set", "default", "policy", ..] => governance::set_default_policy(&rest(3)),
        ["--set", "default", "checkpoint", ..] => governance::set_default_checkpoint(&rest(3)),
        ["--set", ..] => Err("usage: crane --set default policy NAME | crane --set default checkpoint NAME".into()),
        ["parse", "file", ..] => governance::parse(&rest(2)),
        ["parse", ..] => Err("usage: crane parse file FILE".into()),
        ["validate", ..] => governance::validate(&rest(1)),
        ["test", ..] => governance::test(&rest(1)),
        ["add", "policy-context", "file", ..] => governance::add_context(&rest(3)),
        ["add", "policy", ..] => governance::move_marker(&rest(2)),
        ["add", ..] => Err("usage: crane add policy-context file FILE [policy NAME] | crane add policy NAME marker MARKER".into()),
        ["policy-context", ..] => governance::view_context(&rest(1)),
        ["create", "policy", ..] => governance::create_policy(&rest(2)),
        ["create", ..] => Err("usage: crane create policy NAME FILENAME".into()),
        ["policy", _, "status", ..] => governance::policy_status(&words[1..2].iter().map(std::string::ToString::to_string).chain(rest(3)).collect::<Vec<_>>()),
        ["policy", ..] => Err("usage: crane policy NAME status".into()),
        ["repo", ..] => repo::repo(&rest(1)),
        ["data", ..] => data::data(&rest(1)),
        ["github", ..] => repo::github(&rest(1)),
        ["task", ..] => runtime::task(&rest(1)),
        ["session", ..] => session::session(&rest(1)),
        ["review", ..] => crate::telemetry::review::command(&words[1..]),
        ["doctor", ..] => session::doctor(&rest(1)),
        ["verify", ..] if words.contains(&"--pr") => prverify::verify(&rest(1)),
        ["verify", ..] => session::verify(&rest(1)),
        ["report", ..] => prverify::report(&rest(1)),
        ["app", ..] => prverify::app(&rest(1)),
        ["evidence", ..] => session::evidence(&rest(1)),
        ["agent", ..] => agent::run(&rest(1)),
        ["integrate", ..] => repo::integrate(&rest(1)),
        ["alert", ..] => alert::alert(&rest(1)),
        ["admin", ..] => governance::admin(&rest(1)),
        ["governance", ..] => governance::governance(&rest(1)),
        ["scope", ..] => scope::scope(&rest(1)),
        ["skill", ..] => skill::skill(&rest(1)),
        ["runbook", ..] => runbook::runbook(&rest(1)),
        ["brick", ..] => brick::brick(&rest(1)),
        ["flow", ..] => flow::flow(&rest(1)),
        ["anchor", ..] => anchor::anchor(&rest(1)),
        ["context", ..] => anchor::context_command(&rest(1)),
        ["impact", ..] => impact::impact(&rest(1)),
        ["network", ..] => network::network(&rest(1)),
        ["message", ..] => network::message(&rest(1)),
        ["inbox", ..] => network::inbox(&rest(1)),
        ["run", ..] => network::run(&rest(1)),
        ["secret", ..] => secret::secret(&rest(1)),
        ["resident", ..] => resident::resident(&rest(1)),
        ["permission", ..] => permission::permission(&rest(1)),
        ["precondition", ..] => precondition::precondition(&rest(1)),
        ["constraint", ..] => constraint::constraint(&rest(1)),
        ["approval", ..] => approval::approval(&rest(1)),
        ["isolation", ..] => isolation::isolation(&rest(1)),
        ["verification", ..] => verification::verification(&rest(1)),
        ["provenance", ..] => provenance::provenance(&rest(1)),
        ["budget", ..] => budget::budget(&rest(1)),
        ["recovery", ..] => recovery::recovery(&rest(1)),
        ["revocation", ..] => revocation::revocation(&rest(1)),
        ["selection", ..] => selection::selection(&rest(1)),
        ["capture", ..] => capture::capture(&rest(1)),
        ["insight", ..] => insight::insight(&rest(1)),
        ["capability", ..] => capability::capability(&rest(1)),
        ["compile", ..] => compile::compile(&rest(1)),
        ["lab", ..] => lab::lab(&rest(1)),
        ["evolution", ..] => evolution::evolution(&rest(1)),
        ["operator", ..] => operator::operator(&rest(1)),
        ["foxx", "event", ..] => audit::foxx_event(&rest(2)),
        ["foxx", "live", ..] => audit::foxx_live(&rest(2)),
        #[cfg(feature = "server")]
        ["server", ..] => crate::server::run(&rest(1)),
        [command, ..] => Err(format!("unknown command '{command}'; run 'crane help'")),
    }
}

/** The command reference printed by crane help */
const HELP: &str = r#"Crane: signed selection contracts and runtime enforcement for AI coding agents

Workspace (uses the clone's origin)
  crane workspace setup [--profile claude|codex|copilot|gemini]
  crane workspace init                 (connect and initialize or join without a checkpoint)
  crane workspace delete [--profile PROFILE]  (disconnect, keep signed rules and keys)
  crane workspace rebind OLD_REMOTE    (after updating origin for a move or rename)

Basic
  crane --version
  crane init
  crane checkpoint [NAME]
  crane protect FILE context TEXT [policy NAME] [checkpoint NAME] [start-line N] [end-line N]
                [name LABEL]
  crane target FILE context TEXT [policy NAME] [checkpoint NAME] [start-line N] [end-line N]
               [name LABEL] [change_type logical_bn|logical_cn|logical_sn|semantic]
  crane --set default policy NAME
  crane --set default checkpoint NAME
  crane parse file FILE
  crane validate [--json]
  crane test . [--json]
  crane add policy-context file FILE [policy NAME]
  crane policy-context NAME --view

Repository
  crane repo --ssh|--https|--gh-cli REMOTE [rf] [codeowners] [contributors] [ci-cd]
             [gh-actions] [gh-branches] [gh-insights]
  crane github
  crane github days DAYS
  crane review show [SESSION] | history zone:ID|flow:ID
  crane review notify slack|whatsapp|gmail ADDRESS|off
  crane review send SESSION slack|whatsapp|gmail ADDRESS|pr NUMBER
  crane review approve SESSION ["amended feedback"] | reject SESSION
  crane review list | lessons | deliveries | retry SESSION
  crane review assess SESSION ABSOLUTE_PROGRAM "acceptance criteria"
  crane repo status
  crane repo --view
  crane repo del
  crane repo rebind OLD_REMOTE  (after a transfer or rename: proves the move, then re-signs)

Hosted data
  crane data clear           (CODEOWNERS only; permanently clears this repository's hosted data)

Policies
  crane create policy NAME FILENAME
  crane add policy NAME marker MARKER
  crane policy NAME status

Tasks and sessions
  crane task current [TASK_ID]
  crane task .
  crane session current [SESSION_ID]
  crane session .


Zones and flows (.crane/governance.yaml)
  crane governance sign
  crane governance graph [--json]   (zones, flows, and selections as an acyclic graph)

Anchors (reviewed meaning of code entities, bound by identity; source files stay clean)
  crane anchor add --at PATH:LINE|PATH:A-B|SYMBOL --meaning TEXT [--title T] [--owner O] [--flow ID]
                   [--zone ID] [--test NAME] [--mode guidance|protect|target] [--carry RULES] [--dry-run]
  crane anchor show ID|PATH:LINE|SYMBOL [--task ID] [--session ID] [--agent] [--budget N] [--json]
  crane anchor list [--status current|stale|ambiguous|missing|pending] [--search TEXT]
  crane anchor diff ID | preview ID | refresh | bench --at PATH:LINE
  crane anchor review ID approve|approve-policy|reject|request-changes --reason TEXT [--evidence D]
  crane anchor rebind ID --to PATH:LINE|SYMBOL --reason TEXT | retire ID --reason TEXT
  crane context --at PATH:LINE|SYMBOL | --anchor ID | --proposed PATH --content-file FILE [--format json]

Change impact (what changed, who uses it, what it touches, what to verify; offline; decides nothing)
  crane impact [--staged | --base REF --head REF | --patch FILE [--base REF] | --at PATH:LINE]
               [--why] [--all] [--markdown FILE] [--report FILE] [--format json]
  crane impact explain ID   (a finding, test, changed entity, or evidence entry of the last report)
  (--at without a patch is hypothetical; the report decides nothing and runs no test)

PR verification (one report per pull request and revision: "Landscape / Verification")
  crane verify --pr --base SHA --head SHA [--merge-group SHA] [--evidence F,F] [--test-evidence F,F]
               [--no-candidate-code] [--report FILE] [--markdown FILE] [--format json|markdown]
  crane report render FILE --format markdown|text|json|annotations | report verify FILE
  crane app init --app-id N | repo enable OWNER/NAME ... | status | history KEY | replay FILE
  crane app work | reconcile | ruleset check OWNER/NAME --branch B | manifest --url U | serve
  (the gate passes only when every applicable mandatory control passed; report-only never blocks)

Agent network (every agent behind a Crane wrapper; edges permit only their declared messages)
  crane network init --preset review [--task ID] [--tenant T] [--write GLOBS] [--suite CMD]
                    [--revisions N] [--editor P] [--reviewer P] [--tester P] [--owner O] [--force]
  crane network init --preset pipeline|ring|fanout|blank --nodes A,B,C [--provider P] [--laps N]
  crane network node add|set|remove NODE ... | edge add|set|remove EDGE ... | join add|remove JOIN ...
  crane network limits [--max-hops N] [--deadline S] [--completes-on A,B|any]   (edit the draft)
  crane network edges | edge hold|release EDGE --reason TEXT
  crane network show [--draft] | validate [--draft] | diff | capabilities | dead-letters | report
  crane network simulate --from NODE --to NODE --kind KIND [--verdict V] [--grant OPS] [--draft]
  crane network approve --confirm POLICY_VERSION --reason TEXT   (an admin; signs the topology)
  crane network disable --reason TEXT                            (an admin; the rollback)
  crane network layout [--set JSON] | broker [--listen ADDR] [--port-file FILE]
                    [--tls-cert PEM --tls-key PEM]   (TLS is required off loopback)
  crane agent list | capabilities | credential NODE [--reinstate] | wrap NODE [--wake [--poll S] [--cooldown S] [--max-wakes N]] -- PROGRAM [ARGS]
  crane agent pause|resume|drain NODE --reason TEXT | revoke NODE --reason TEXT [--yes]
  crane agent reroute NODE --to NODE --reason TEXT
  crane agent run NODE [--model M] [--print] [--wake]   (start the node's provider CLI through its adapter)
  crane agent switch NODE --model M|--default [--provider P] --reason TEXT | adapters | usage | recommend
  crane message send --as NODE --to NODE --kind KIND [--revision R] [--patch FILE] [--question Q]
  crane message ack|accept|context ID --as NODE | artifact REF --as NODE | heartbeat --as NODE
  crane message reply ID --as NODE --kind KIND --lease N [--verdict V] [--digest D] [--finding T]
  crane message effect ID begin|done|reconcile KEY --as NODE --lease N [--happened yes|no]
  crane inbox --as NODE [--wait S] [--all] | crane inbox NODE (operator view)
  crane message hold|release|drop|retry ID --reason TEXT | redirect ID --to NODE --reason TEXT
  crane message explain ID | held
  crane run list | inspect RUN [--node NODE] | pause|resume|cancel RUN --reason TEXT
  crane run live [RUN] | watch [RUN] [--interval S]

Scope (the effective boundary, decided by the same guard the hooks use; read-only)
  crane scope inspect [PATH ...] [--json]   (the boundary, its enforcement, and what is unresolved)
  crane scope resolve read|write|delete|execute|network TARGET [lines A-B] [mode MODE] [--json]
                                            (decide a proposed action and record the decision)
  crane scope explain DECISION_ID|TOOL_CALL_ID [--json]   (why, and whether it still applies)
  crane scope diff [--record] [--json]      (the boundary against the last signed baseline; fails
                                             when it widened)
  crane scope test [--json]                 (positive and adversarial probes; fails when one fails)
  crane scope audit [session ID] [days N] [--json]   (the boundary against recorded attempts)

Work Capture (evidence about a work episode, packaged as a bounded Evidence Pack)
  crane capture demo [--json]        (deterministic failed-deployment investigation from fixtures)
  crane capture sources [--json]     (this repository's evidence sources and their health)
  crane capture investigate [commit SHA] [task TASK_ID] [class CLASS] [checklist ID [version N]] [episode EPI] [--json]
  crane capture replay QUERY_ID [--json]   (re-run a recorded investigation; what changed)
  crane capture verify PACK_ID             (check an Evidence Pack against its manifest)
  crane capture contribute FILE [--json]   (propose context; it stays proposed until reviewed)
  crane capture review CONTRIBUTION_ID accept|reject reason TEXT   (owner and admins only)
  crane capture outcome EPISODE OUTCOME [evidence ID,ID]
  crane capture feedback PACK_ID sufficient yes|no|unknown [missing TYPE,TYPE] [notes TEXT]
  crane capture ask FILE                   (ask a question; it routes to permitted sources only)
  crane capture question QUESTION_ID answer PACK_ID|block|unresolvable|reopen
  crane capture confirm RELATION_ID        (record a reviewed relation; owner and admins only)
  (a question class no checklist serves is explored: the pack is Exploratory, never Sufficient)

Insight (patterns across the work Work Capture kept; proposals people review, nothing applied)
  crane insight report [--json]      (evidence gaps, unanswered questions, trust, outcomes, work)
  crane insight reports [--json]     (the kept reports)
  crane insight propose PATTERN_ID   (a checklist proposal, or context for a zone; stays proposed)
  crane insight checklists [--json]  (checklist proposals and their status)
  crane insight review PROPOSAL_ID accept|reject reason TEXT   (owner and admins only)

Capabilities (versioned, validated reusable procedures; publication needs an admin key)
  crane capability demo [--json]
  crane capability intake episode EPISODE pack PACK digest DIGEST [intent FILE] [risk RISK] [profile NAME]
  crane capability create|propose FILE [profile NAME]
  crane capability validate (ID [version N] [--dry-run] | file FILE)
  crane capability inspect ID [version N] | versions ID | list [state STATE] [--all]
  crane capability publish ID version N reason TEXT [acknowledge CODE,CODE]
  crane capability deprecate|revoke ID [version N] reason TEXT | reject ID version N reason TEXT
  crane capability stale
  crane capability shared [ID] [--json]   (the signed shared skill store, .crane/skills.json)

Capability compiler (evidence of one episode -> a capability candidate; never validates or publishes)
  crane compile demo [--json]
  crane compile episode EPISODE pack PACK digest DIGEST capability ID name TEXT purpose TEXT
                task-class CLASS [intent FILE] [risk RISK] [profile NAME] [--json]

Capability Validation Lab (deterministic checks of an exact candidate; nothing executed)
  crane lab demo [--json]
  crane lab run ID [version N] [digest DIGEST] plan FILE [compilation REPORT_ID] [--json]
  crane lab reports ID [version N] [--json]

Capability discovery (published, eligible capabilities for a task, with explanations; read-only)
  crane capability discover demo [--json]
  crane capability discover task-class CLASS [environment ENV] [repository REPO]
                 [preconditions ID,ID] [entities ID,ID] [pack PACK digest DIGEST] [--json]
  crane capability discover reports [--json]

Capability invocation (exact published versions, registered operations only, verified outcomes)
  crane capability invoke demo [--json]
  crane capability invoke plan ID version N digest DIGEST bindings FILE key KEY [inputs FILE]
                 [environment ENV] [repository REPO] [task TASK] [preconditions ID,ID]
                 [discovery REPORT_ID] [compilation REPORT_ID] [--execute] [--json]
  crane capability invoke approve INVOCATION_ID plan-digest DIGEST
  crane capability invoke run|inspect|reconcile INVOCATION_ID
  crane capability invoke abandon INVOCATION_ID reason TEXT
  crane capability invoke list

Capability evolution (evidence-backed revision proposals and regression checks; never publishes)
  crane evolution demo [--json]
  crane evolution analyze|drift ID [version N] [--json]
  crane evolution signals|proposals [capability ID] [status STATUS] [--json]
  crane evolution signal inspect SIGNAL_ID | signal dismiss SIGNAL_ID reason TEXT
  crane evolution propose SIGNAL_ID [changes FILE] [--json]
  crane evolution proposal inspect PROPOSAL_ID | proposal abandon PROPOSAL_ID reason TEXT
  crane evolution regression plan|run|history PROPOSAL_ID | regression inspect RUN_ID
  crane evolution prepare-review PROPOSAL_ID   (a review packet; nothing is delivered)

Skills (department-neutral names for the capability lifecycle; 'crane skill' for the details)
  crane skill create|validate|inspect|test|plan|activate|invoke|retire|revoke ...

Runbooks (exact skill versions in order, with approvals, branches, retries, and a budget)
  crane runbook create|validate|inspect|activate|plan|test|run|status|cancel|resume|revoke ...

Bricks (reusable modules of a fixed type attached to flows and zones; 'crane brick' for every form)
  crane brick types|list|show|history                     crane brick create|edit|validate|test ...
  crane brick activate|deprecate|revoke ... --reason TEXT  crane brick stack create|show|activate|revoke ...
  crane brick attach ID@N --target flow:ID [--context TEXT] [--dry-run]
  crane brick detach|upgrade ATTACHMENT ...               crane brick context set|preview|status ...
  crane brick destroy ID --reason TEXT                    crane selection remove ID --reason TEXT
  crane brick assign|unassign|agents                      crane brick monitor run|status
  crane brick inbox [apply ID...|--all | dismiss ID... --reason TEXT]   (changes requested on DataSea)

Flows as a knowledge base (traced from a starting point; 'crane flow' for every form)
  crane flow list|show ID                                 crane flow trace --from SYMBOL [--flow ID] [--depth N]
  crane flow retrace|rewind|draft|approve|discard ID ...   crane flow priority ID P0|P1|P2|P3 [--enforce-model on|off]
  crane flow context add|remove ...  person add|remove ...  people suggest ID
  crane flow test add|require|remove ...  tests run [ID] [--required]  proposals [approve|reject ...]
  crane flow watch list|add|stop|run  incidents  limit ...  models ...  routing ...
  (agents ask through their hooks: 'crane-request help'; nothing they ask runs)

Resident agents (assignments that stay idle, with no model, until a trigger or timer wakes them)
  crane resident definition save|activate|revoke|list|show  crane resident create|validate|activate|renew ...
  crane resident pause|resume|revoke ID --reason TEXT       crane resident list|show|context|status|catalog
  crane resident test ID --event EVENT.json                 crane resident trigger --file EVENT.json | tick
  crane resident activations|activation ID                  crane resident approve|answer|reconcile|cancel ...
  crane resident rca save|review|list|show ...
  (types are fixed; drafts grant nothing; activation, attachment, and context changes are signed)

Controls (inspect, check, and test what Crane applies automatically at every protected action)
  crane permission inspect|check|test       crane precondition inspect|validate|evaluate|test
  crane constraint inspect|validate|test    crane approval request|status|approve|deny|revoke|test
  crane isolation profiles|inspect|validate|test
  crane verification inspect|evaluate|report|test
  crane provenance inspect|verify|export|test
  crane budget inspect|evaluate|reserve|settle|release|test
  crane recovery inspect|reconcile|resume|abort|test
  crane revocation inspect|revoke|test
  crane selection protect|target|inspect|validate|repair   (protect and target as above)
  (these commands take --format json; exit codes: 0 ok or passed, 3 denied, failed, or blocked,
   4 approval required, 5 unknown or unresolved)

Admins
  crane admin register          (owner: a GitHub admin confirms the owner key on the dashboard)
  crane admin list
  crane admin add PUBLIC_KEY [name NAME]
  crane admin del PUBLIC_KEY

Agent
  crane agent link              (link this machine's upload key to your GitHub account)
  crane agent install --profile claude|codex|copilot|gemini
  crane agent uninstall --profile claude|codex|copilot|gemini
  crane agent hooks --profile claude|codex|copilot|gemini

Integrations
  crane integrate jira|whatsapp|slack|github

Operator (agents running read-only Crane commands; off unless the operator turns it on)
  crane operator status [--refresh]   (this machine's view of the switch; CRANE_AGENT_COMMANDS=off turns it off here)
  crane operator keygen               (a new operator key pair)
  crane operator serve [--listen ADDR] (the operator dashboard; server builds)

Alert rules (evaluated by the background sync)
  crane alert add NAME metric METRIC above|at_least|below|at_most|equals N [window 15m]
                  [channels slack,whatsapp] [severity high] [cooldown 30]
                  [where PATH OPERATOR VALUES]... [quiet-resolve]
  crane alert list|check [--json]
  crane alert remove|enable|disable|test NAME
  crane alert log [--json]
  crane alert metrics

Selections are created only by protect and target: Crane inserts language-appropriate anchor
comments around the lines (the whole file when no lines are given), generates the 8-character
marker, signs the registry record, and adds 'preserve MARKER;' or 'target MARKER;' to the policy.
checkpoint, protect, target, the defaults, policy changes, repo and github changes, integrations,
admin changes, governance sign, and agent uninstall cannot be executed by an AI agent; the installed hooks also deny them, and
deny every agent change to .crane (including .crane/map), even when approval is requested.
"#;
