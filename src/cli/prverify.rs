// The command line of PR verification (src/prverify): 'crane verify --pr' computes the canonical
// report for a base and head, 'crane report' renders and verifies saved reports offline, and
// 'crane app' configures and runs the GitHub App integration (replay of redacted event fixtures,
// the durable worker, reconciliation, the ruleset check, and the receiver). Text, Markdown and JSON
// are renderings of the same report. Exit codes follow 'crane verify': 0 when the gate passes,
// 3 when changes are required, 5 when the report is incomplete or pending, 1 for usage errors.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::cli::protocol::{exit_error, parse};
use crate::governance::workspace::Workspace;
use crate::prverify::evaluate::{self, Input, Settings};
use crate::prverify::github::{self, client, publish::Target, worker, Config, Repository};
use crate::prverify::ledger::Ledger;
use crate::prverify::model::Report;
use crate::prverify::{attest, render};
use crate::trust::require_human;

/** The usage of the PR verification commands */
pub(crate) const USAGE: &str = "usage:
  crane verify --pr --base REF --head REF [--merge-group REF] [--evidence F,F] [--test-evidence F,F]
               [--trusted-runner KEY,KEY] [--require-evidence] [--no-applicable pass|block]
               [--no-candidate-code] [--no-impact] [--settings FILE] [--pull-request N]
               [--repository OWNER/NAME] [--report FILE] [--markdown FILE]
               [--emit-test-evidence FILE] [--format json|text|markdown]
  crane report render FILE [--format markdown|text|json|annotations] [--web URL]
  crane report verify FILE [--trusted-key KEY,KEY]
  crane app init --app-id N [--api-url URL] [--web-url URL] [--evidence-url URL]
  crane app repo enable OWNER/NAME --github-id N --installation N --path DIR
               [--mode report-only|required] [--trusted-keys K,K] [--test-evidence-keys K,K]
               [--no-applicable pass|block] [--require-evidence]
  crane app repo disable OWNER/NAME
  crane app status [--format json] | history KEY [--format json]
  crane app replay FILE[,FILE] --secret-file FILE [--publish artifact:DIR] [--no-work]
  crane app work [--publish artifact:DIR|github] [--phase all|evaluate|publish]
  crane app reconcile [OWNER/NAME] | ruleset check OWNER/NAME --branch BRANCH
  crane app manifest --url URL | serve [--listen ADDR]";

/** A comma-separated list option
 * Input
    - value: Option<String> - option
 * Output
    - Vec<String>
*/
fn list(value: Option<String>) -> Vec<String> {
    value
        .map(|text| {
            text.split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/** A number option
 * Input
    - value: Option<String> - option
    - name: &str - its name
 * Output
    - Result<Option<u64>, String>
*/
fn number(value: Option<String>, name: &str) -> Result<Option<u64>, String> {
    value
        .map(|text| {
            text.parse::<u64>()
                .map_err(|_| format!("--{name} must be a number"))
        })
        .transpose()
}

/** Read a report or a {report, attestation} bundle
 * Input
    - path: &Path - file
 * Output
    - Result<(Report, Option<Value>), String>
*/
fn read_report(path: &Path) -> Result<(Report, Option<Value>), String> {
    let size = std::fs::metadata(path)
        .map_err(|error| format!("{}: {error}", path.display()))?
        .len();
    if size > 16 * 1024 * 1024 {
        return Err("REPORT_TOO_LARGE".into());
    }
    let value: Value = serde_json::from_slice(
        &std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?,
    )
    .map_err(|error| format!("REPORT_MALFORMED: {error}"))?;
    let (report, attestation) = if value.get("report").is_some() {
        (
            value["report"].clone(),
            value
                .get("attestation")
                .cloned()
                .filter(|value| !value.is_null()),
        )
    } else {
        (value, None)
    };
    if report["schema"] != crate::prverify::model::SCHEMA {
        return Err(format!(
            "REPORT_MALFORMED: the schema is not {}",
            crate::prverify::model::SCHEMA
        ));
    }
    Ok((
        serde_json::from_value(report).map_err(|error| format!("REPORT_MALFORMED: {error}"))?,
        attestation,
    ))
}

/** 'crane verify --pr': the canonical PR verification report for a base and head
 * Input
    - args: &[String] - arguments after "verify"
 * Output
    - Result<(), String>
*/
pub(crate) fn verify(args: &[String]) -> Result<(), String> {
    let args = parse(
        args,
        &[
            "base",
            "head",
            "merge-group",
            "evidence",
            "test-evidence",
            "trusted-runner",
            "no-applicable",
            "settings",
            "pull-request",
            "repository",
            "installation",
            "event-id",
            "attempt",
            "report",
            "markdown",
            "emit-test-evidence",
            "web",
        ],
        &["pr", "require-evidence", "no-candidate-code", "no-impact"],
    )?;
    let (Some(base), Some(head)) = (args.value("base"), args.value("head")) else {
        return Err(USAGE.into());
    };
    let workspace = Workspace::discover()?;
    let mut settings = match args.value("settings") {
        Some(path) => {
            let value: Value = serde_json::from_slice(
                &std::fs::read(&path).map_err(|error| format!("{path}: {error}"))?,
            )
            .map_err(|error| format!("{path}: {error}"))?;
            Settings {
                no_applicable_passes: value["no_applicable_passes"].as_bool().unwrap_or(false),
                require_agent_evidence: value["require_agent_evidence"].as_bool().unwrap_or(false),
                test_evidence_keys: serde_json::from_value(value["test_evidence_keys"].clone())
                    .unwrap_or_default(),
                max_evidence_age: value["max_evidence_age"].as_u64().unwrap_or(86_400),
                enforced: value["enforced"].as_bool().unwrap_or(false),
                source: value["source"]
                    .as_str()
                    .unwrap_or("settings file")
                    .to_string(),
            }
        }
        None => Settings::default(),
    };
    match args.value("no-applicable").as_deref() {
        None => {}
        Some("pass") => settings.no_applicable_passes = true,
        Some("block") => settings.no_applicable_passes = false,
        Some(other) => {
            return Err(format!(
                "--no-applicable must be pass or block, got '{other}'"
            ))
        }
    }
    if args.flag("require-evidence") {
        settings.require_agent_evidence = true;
    }
    let mut runners = list(args.value("trusted-runner"));
    if runners.is_empty() && args.value("settings").is_none() {
        // A local preview trusts the keys this machine trusts for the repository, and its own
        if let Ok(store) = workspace.trust() {
            runners.extend(store.trusted_public_keys().unwrap_or_default());
        }
        if let Ok(identity) = crate::trust::installation_key() {
            runners.push(identity.public_hex());
        }
    }
    settings
        .test_evidence_keys
        .extend(runners.into_iter().map(|key| key.to_ascii_lowercase()));
    let input = Input {
        base,
        head,
        merge_group: args.value("merge-group"),
        repository: args.value("repository"),
        installation: number(args.value("installation"), "installation")?,
        pull_request: number(args.value("pull-request"), "pull-request")?,
        event_id: args.value("event-id"),
        attempt: u32::try_from(number(args.value("attempt"), "attempt")?.unwrap_or(1)).unwrap_or(1),
        evidence: list(args.value("evidence"))
            .into_iter()
            .map(PathBuf::from)
            .collect(),
        test_evidence: list(args.value("test-evidence"))
            .into_iter()
            .map(PathBuf::from)
            .collect(),
        candidate_code: !args.flag("no-candidate-code"),
        impact: !args.flag("no-impact"),
        settings,
    };
    let (report, results) =
        evaluate::evaluate(&workspace, &input).map_err(|error| exit_error(5, &error))?;
    let identity = crate::trust::installation_key().ok();
    let attestation = identity
        .as_ref()
        .map(|identity| attest::attest(&report, identity));
    if let Some(path) = args.value("report") {
        let bundle = json!({"report": report, "attestation": attestation});
        crate::platform::files::write_atomic(
            Path::new(&path),
            format!(
                "{}\n",
                serde_json::to_string_pretty(&bundle).map_err(|error| error.to_string())?
            )
            .as_bytes(),
        )?;
    }
    let links = render::Links {
        web: args
            .value("web")
            .unwrap_or_else(|| "https://github.com".into()),
        evidence_url: None,
    };
    if let Some(path) = args.value("markdown") {
        crate::platform::files::write_atomic(
            Path::new(&path),
            render::markdown(&report, &links).as_bytes(),
        )?;
    }
    if let Some(path) = args.value("emit-test-evidence") {
        if !input.candidate_code {
            return Err("--emit-test-evidence needs a run that executes the candidate's tests (leave out --no-candidate-code)".into());
        }
        let identity = identity
            .as_ref()
            .ok_or("no installation key to sign test evidence")?;
        let tree = crate::platform::git::git_in(
            &workspace.root,
            &["rev-parse", &format!("{}^{{tree}}", report.subject.head)],
        )?;
        let evidence = evaluate::test_evidence(&report, &results, &tree, identity);
        crate::platform::files::write_atomic(
            Path::new(&path),
            serde_json::to_string_pretty(&evidence)
                .map_err(|error| error.to_string())?
                .as_bytes(),
        )?;
    }
    let _ = crate::prverify::store::save(&workspace, &report);
    if let Ok(dir) = crate::protection::session::dir(&workspace) {
        let _ = crate::protection::evidence::Recorder::open(&dir).record("crane verify --pr", "pr_verification.assessed", json!({"session": "", "report": report.id, "digest": attest::report_digest(&report),
            "subject": report.subject.key(), "verdict": report.verdict, "gate": report.gate.outcome, "base": report.subject.target_base, "head": report.subject.head}));
    }
    match args.value("format").as_deref() {
        Some("json") => println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
        ),
        Some("markdown") => print!("{}", render::markdown(&report, &links)),
        None | Some("text") => print!("{}", render::text(&report)),
        Some(other) => {
            return Err(format!(
                "format must be text, json or markdown, got '{other}'"
            ))
        }
    }
    match report.exit_code() {
        0 => Ok(()),
        code => Err(exit_error(
            code,
            &format!(
                "{} ({})",
                render::verdict_label(&report.verdict),
                report.gate.reason
            ),
        )),
    }
}

/** 'crane report': render or verify a saved report
 * Input
    - args: &[String] - arguments after "report"
 * Output
    - Result<(), String>
*/
pub(crate) fn report(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("render") => {
            let args = parse(&args[1..], &["web", "evidence-url"], &[])?;
            let path = args.positional.first().ok_or(USAGE)?;
            let (report, _) = read_report(Path::new(path))?;
            let links = render::Links {
                web: args
                    .value("web")
                    .unwrap_or_else(|| "https://github.com".into()),
                evidence_url: args.value("evidence-url"),
            };
            match args.value("format").as_deref() {
                None | Some("markdown") => print!("{}", render::markdown(&report, &links)),
                Some("text") => print!("{}", render::text(&report)),
                Some("json") => println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
                ),
                Some("annotations") => println!(
                    "{}",
                    serde_json::to_string_pretty(&render::annotations(&report))
                        .map_err(|error| error.to_string())?
                ),
                Some(other) => {
                    return Err(format!(
                        "format must be markdown, text, json or annotations, got '{other}'"
                    ))
                }
            }
            Ok(())
        }
        Some("verify") => {
            let args = parse(&args[1..], &["trusted-key"], &[])?;
            let path = args.positional.first().ok_or(USAGE)?;
            let (report, attestation) = read_report(Path::new(path))?;
            let attestation = attestation
                .ok_or_else(|| exit_error(5, "ATTESTATION_MISSING: the file has no attestation"))?;
            let mut trusted = list(args.value("trusted-key"));
            if trusted.is_empty() {
                if let Ok(list) = std::env::var("CRANE_TRUSTED_PUBLIC_KEYS") {
                    trusted.extend(list.split(',').map(|key| key.trim().to_string()));
                }
                if let Ok(identity) = crate::trust::installation_key() {
                    trusted.push(identity.public_hex());
                }
            }
            match attest::verify(&report, &attestation, &trusted) {
                Ok(issuer) => {
                    println!(
                        "REPORT_VERIFIED: {} {} for {} (issuer {}…)",
                        report.id,
                        render::verdict_label(&report.verdict),
                        report.subject.key(),
                        &issuer[..12]
                    );
                    Ok(())
                }
                Err(error) => Err(exit_error(3, &error)),
            }
        }
        _ => Err(USAGE.into()),
    }
}

/** 'crane app': the GitHub App integration
 * Input
    - args: &[String] - arguments after "app"
 * Output
    - Result<(), String>
*/
pub(crate) fn app(args: &[String]) -> Result<(), String> {
    let state = github::state_dir()?;
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    match words.as_slice() {
        ["init", ..] => {
            require_human("crane app init")?;
            let args = parse(
                &args[1..],
                &["app-id", "api-url", "web-url", "evidence-url"],
                &[],
            )?;
            let app_id = number(args.value("app-id"), "app-id")?.ok_or(USAGE)?;
            let mut config = Config::load(&state).unwrap_or_default();
            config.app_id = app_id;
            config.api_url = args
                .value("api-url")
                .unwrap_or_else(|| "https://api.github.com".into());
            config.web_url = args
                .value("web-url")
                .unwrap_or_else(|| "https://github.com".into());
            config.evidence_url = args.value("evidence-url").or(config.evidence_url);
            for url in [
                Some(&config.api_url),
                Some(&config.web_url),
                config.evidence_url.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                if !url.starts_with("https://")
                    && !url.starts_with("http://127.0.0.1")
                    && !url.starts_with("http://localhost")
                {
                    return Err(format!("{url} must be an https URL"));
                }
            }
            config.save(&state)?;
            println!(
                "APP_CONFIGURED: App {app_id}, {} repositories, signed by this machine's key ({})",
                config.repositories.len(),
                state.join("config.json").display()
            );
            Ok(())
        }
        ["repo", "enable", name, ..] => {
            require_human("crane app repo enable")?;
            let args = parse(
                &args[3..],
                &[
                    "github-id",
                    "installation",
                    "path",
                    "mode",
                    "trusted-keys",
                    "test-evidence-keys",
                    "no-applicable",
                ],
                &["require-evidence"],
            )?;
            let mut config = Config::load(&state)?;
            let mode = args.value("mode").unwrap_or_else(|| "report-only".into());
            if !matches!(mode.as_str(), "report-only" | "required") {
                return Err("--mode must be report-only or required".into());
            }
            let path = std::fs::canonicalize(args.value("path").ok_or(USAGE)?)
                .map_err(|error| format!("--path: {error}"))?;
            let repo = Repository {
                full_name: (*name).to_string(),
                github_id: number(args.value("github-id"), "github-id")?.ok_or(USAGE)?,
                installation: number(args.value("installation"), "installation")?.ok_or(USAGE)?,
                path: path.to_string_lossy().to_string(),
                mode: mode.clone(),
                ruleset_verified_at: None,
                trusted_keys: list(args.value("trusted-keys")),
                test_evidence_keys: list(args.value("test-evidence-keys")),
                no_applicable_passes: args.value("no-applicable").as_deref() != Some("block"),
                require_agent_evidence: args.flag("require-evidence"),
                active: true,
            };
            config
                .repositories
                .retain(|existing| existing.full_name != repo.full_name);
            config.repositories.push(repo);
            config
                .repositories
                .sort_by(|a, b| a.full_name.cmp(&b.full_name));
            config.save(&state)?;
            println!(
                "REPOSITORY_ENABLED: {name} ({mode}){}",
                if mode == "required" {
                    "; it claims to block merges only after 'crane app ruleset check' finds the ruleset"
                } else {
                    "; report only: the check cannot block merging"
                }
            );
            Ok(())
        }
        ["repo", "disable", name] => {
            require_human("crane app repo disable")?;
            let mut config = Config::load(&state)?;
            let before = config.repositories.len();
            config.repositories.retain(|repo| repo.full_name != *name);
            if config.repositories.len() == before {
                return Err(format!("{name} is not enabled"));
            }
            config.save(&state)?;
            println!("REPOSITORY_DISABLED: {name}; its history stays in the ledger");
            Ok(())
        }
        ["status", ..] => status(&state, &args[1..]),
        ["history", key, ..] => history(&state, key, &args[2..]),
        ["replay", ..] => replay(&state, &args[1..]),
        ["work", ..] => {
            let args = parse(&args[1..], &["publish", "phase"], &[])?;
            let config = Config::load(&state)?;
            let ledger = Ledger::open(&state.join("ledger"))?;
            run_worker(
                &config,
                &ledger,
                &state,
                args.value("publish").as_deref().unwrap_or("github"),
                args.value("phase").as_deref().unwrap_or("all"),
            )
        }
        ["reconcile", ..] => {
            let config = Config::load(&state)?;
            let ledger = Ledger::open(&state.join("ledger"))?;
            let transport = client::Live::new(&config.api_url);
            let tokens = client::Tokens::from_environment(config.app_id)?;
            for repo in config.repositories.iter().filter(|repo| {
                repo.active && args.get(1).is_none_or(|name| *name == repo.full_name)
            }) {
                for line in worker::reconcile(&transport, &tokens, &ledger, repo, "reconcile")? {
                    println!("{line}");
                }
            }
            Ok(())
        }
        ["ruleset", "check", name, ..] => {
            require_human("crane app ruleset check")?;
            let args = parse(&args[3..], &["branch"], &[])?;
            let branch = args.value("branch").ok_or(USAGE)?;
            let mut config = Config::load(&state)?;
            let transport = client::Live::new(&config.api_url);
            let tokens = client::Tokens::from_environment(config.app_id)?;
            let repo = config
                .repositories
                .iter()
                .find(|repo| repo.full_name == *name)
                .cloned()
                .ok_or_else(|| format!("{name} is not enabled"))?;
            let (required, found) =
                worker::ruleset_check(&transport, &tokens, &repo, config.app_id, &branch)?;
            for item in config
                .repositories
                .iter_mut()
                .filter(|item| item.full_name == *name)
            {
                item.ruleset_verified_at = required.then(crate::platform::now_unix);
            }
            config.save(&state)?;
            println!(
                "{}: {found}",
                if required {
                    "RULESET_VERIFIED"
                } else {
                    "RULESET_NOT_REQUIRED"
                }
            );
            Ok(())
        }
        ["manifest", ..] => {
            let args = parse(&args[1..], &["url"], &[])?;
            println!(
                "{}",
                serde_json::to_string_pretty(&github::manifest(&args.value("url").ok_or(USAGE)?))
                    .map_err(|error| error.to_string())?
            );
            Ok(())
        }
        #[cfg(feature = "github-app")]
        ["serve", ..] => {
            let args = parse(&args[1..], &["listen"], &[])?;
            github::serve::serve(
                &args
                    .value("listen")
                    .unwrap_or_else(|| "0.0.0.0:8090".into()),
            )
        }
        #[cfg(not(feature = "github-app"))]
        ["serve", ..] => Err(
            "UNAVAILABLE: this build has no webhook receiver; build with --features github-app"
                .into(),
        ),
        _ => Err(USAGE.into()),
    }
}

/** Process queued jobs, retries and timeouts once
 * Input
    - config, ledger, state - App state
    - publish: &str - github, or artifact:DIR
    - phase: &str - all, evaluate (no publication; needs no secret), or publish
 * Output
    - Result<(), String>
*/
fn run_worker(
    config: &Config,
    ledger: &Ledger,
    state: &Path,
    publish: &str,
    phase: &str,
) -> Result<(), String> {
    let crane = std::env::current_exe().map_err(|error| error.to_string())?;
    let work = |worker: &worker::Worker| -> Result<Vec<String>, String> {
        Ok(match phase {
            "all" => worker
                .drain(100)
                .into_iter()
                .chain(worker.retry())
                .chain(worker.sweep())
                .collect(),
            "evaluate" => worker.evaluate_phase(100),
            "publish" => worker
                .publish_phase()
                .into_iter()
                .chain(worker.retry())
                .chain(worker.sweep())
                .collect(),
            _ => return Err("--phase must be all, evaluate or publish".into()),
        })
    };
    let lines = if phase == "evaluate" || publish.starts_with("artifact:") {
        let dir = publish
            .strip_prefix("artifact:")
            .map_or_else(|| state.join("artifacts"), PathBuf::from);
        work(&worker::Worker {
            config,
            ledger,
            target: Target::Artifact { dir },
            crane,
            state: state.to_path_buf(),
        })?
    } else if publish == "github" {
        let transport = client::Live::new(&config.api_url);
        let tokens = client::Tokens::from_environment(config.app_id)?;
        work(&worker::Worker {
            config,
            ledger,
            target: Target::GitHub {
                transport: &transport,
                auth: &tokens,
            },
            crane,
            state: state.to_path_buf(),
        })?
    } else {
        return Err("--publish must be github or artifact:DIR".into());
    };
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

/** 'crane app replay': feed redacted event fixtures through the same verification path as live
 * deliveries ({event, delivery, payload} files, signed here with a test secret)
 * Input
    - state: &Path - state directory
    - args: &[String] - arguments
 * Output
    - Result<(), String>
*/
fn replay(state: &Path, args: &[String]) -> Result<(), String> {
    let args = parse(args, &["secret-file", "publish"], &["no-work"])?;
    let files = args
        .positional
        .first()
        .map(|text| list(Some(text.clone())))
        .ok_or(USAGE)?;
    let secret = std::fs::read_to_string(
        args.value("secret-file")
            .ok_or("--secret-file is required (a test secret; never a real one)")?,
    )
    .map_err(|error| error.to_string())?
    .trim()
    .as_bytes()
    .to_vec();
    let config = Config::load(state)?;
    let ledger = Ledger::open(&state.join("ledger"))?;
    let publish = args
        .value("publish")
        .unwrap_or_else(|| format!("artifact:{}", state.join("artifacts").display()));
    for file in files {
        let fixture: Value = serde_json::from_slice(
            &std::fs::read(&file).map_err(|error| format!("{file}: {error}"))?,
        )
        .map_err(|error| format!("{file}: {error}"))?;
        let body = serde_json::to_vec(&fixture["payload"]).map_err(|error| error.to_string())?;
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &secret);
        let signature = format!(
            "sha256={}",
            crate::trust::crypto::hex(ring::hmac::sign(&key, &body).as_ref())
        );
        let headers = vec![
            (
                "X-GitHub-Event".to_string(),
                fixture["event"].as_str().unwrap_or("").to_string(),
            ),
            (
                "X-GitHub-Delivery".to_string(),
                fixture["delivery"].as_str().unwrap_or("").to_string(),
            ),
            (
                "X-Hub-Signature-256".to_string(),
                fixture["signature"]
                    .as_str()
                    .map_or(signature, str::to_string),
            ),
        ];
        let handled = github::handle(&config, &ledger, &secret, &headers, &body);
        let crane = std::env::current_exe().map_err(|error| error.to_string())?;
        let target =
            match publish.strip_prefix("artifact:") {
                Some(dir) => Target::Artifact {
                    dir: PathBuf::from(dir),
                },
                None => return Err(
                    "replay publishes only to artifact:DIR; live publication is 'crane app serve'"
                        .into(),
                ),
            };
        let worker = worker::Worker {
            config: &config,
            ledger: &ledger,
            target,
            crane,
            state: state.to_path_buf(),
        };
        println!(
            "{} {} → {} {}",
            fixture["event"].as_str().unwrap_or(""),
            fixture["delivery"].as_str().unwrap_or(""),
            handled.status,
            handled.message
        );
        for line in worker.schedule(&handled) {
            println!("  {line}");
        }
        for name in &handled.backfill {
            println!("  backfill requested for {name}: listing its open pull requests needs the live API ('crane app reconcile {name}')");
        }
        if !args.flag("no-work") {
            for line in worker.drain(100).into_iter().chain(worker.retry()) {
                println!("  {line}");
            }
        }
    }
    Ok(())
}

/** 'crane app status': records, pending publications, failures, and lost access (for
 * administrators)
 * Input
    - state: &Path - state directory
    - args: &[String] - arguments
 * Output
    - Result<(), String>
*/
fn status(state: &Path, args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let config = Config::load(state)?;
    let ledger = Ledger::open(&state.join("ledger"))?;
    let records = ledger.records();
    let lost =
        crate::platform::files::read_lines(&state.join("access-lost.jsonl")).unwrap_or_default();
    let rows = records.iter().map(|record| {
        let visible = record.visible();
        json!({"key": record.key, "open": record.open, "attempts": record.attempts.len(), "verdict": visible.and_then(|attempt| attempt.verdict.clone()), "gate": visible.and_then(|attempt| attempt.gate.clone()),
            "state": visible.map(|attempt| attempt.state.clone()), "publication": visible.map(|attempt| attempt.publication.state.clone()), "error": visible.and_then(|attempt| attempt.publication.last_error.clone())})
    }).collect::<Vec<_>>();
    let failures = rows
        .iter()
        .filter(|row| row["publication"] == "failed")
        .count();
    let value = json!({"app_id": config.app_id, "repositories": config.repositories.iter().map(|repo| json!({"name": repo.full_name, "mode": repo.mode, "enforced": repo.enforced(), "active": repo.active})).collect::<Vec<_>>(),
        "queued": ledger.queued(), "records": rows, "publication_failures": failures, "access_lost": lost});
    if crate::cli::protocol::wants_json(&args)? {
        println!(
            "{}",
            serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
        );
    } else {
        println!(
            "Landscape verification App {} · {} queued · {failures} publication failure(s)",
            config.app_id,
            ledger.queued()
        );
        for repo in &config.repositories {
            println!(
                "  {} {} {}",
                repo.full_name,
                repo.mode,
                if repo.enforced() {
                    "(blocking: ruleset verified)"
                } else {
                    "(report only)"
                }
            );
        }
        for row in &rows {
            println!(
                "  {:<40} {:<18} {:<10} {}{}",
                row["key"].as_str().unwrap_or(""),
                row["verdict"].as_str().unwrap_or("-"),
                row["state"].as_str().unwrap_or("-"),
                row["publication"].as_str().unwrap_or("-"),
                row["error"]
                    .as_str()
                    .map(|error| format!(" ({error})"))
                    .unwrap_or_default()
            );
        }
        for item in &lost {
            println!(
                "  ACCESS LOST: {}",
                item["repository"].as_str().unwrap_or("")
            );
        }
    }
    Ok(())
}

/** 'crane app history KEY': every attempt of a record, oldest first
 * Input
    - state: &Path - state directory
    - key: &str - record key ("OWNER/NAME#N")
    - args: &[String] - arguments
 * Output
    - Result<(), String>
*/
fn history(state: &Path, key: &str, args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let ledger = Ledger::open(&state.join("ledger"))?;
    let record = ledger
        .record(key)?
        .ok_or_else(|| format!("no record {key}"))?;
    if crate::cli::protocol::wants_json(&args)? {
        println!(
            "{}",
            serde_json::to_string_pretty(&record).map_err(|error| error.to_string())?
        );
        return Ok(());
    }
    println!(
        "{} ({}) · generation {} · current {}",
        record.key,
        if record.open { "open" } else { "closed" },
        record.generation,
        record.current.as_deref().unwrap_or("-")
    );
    for attempt in &record.attempts {
        println!(
            "  {} #{} {:<11} head {} base {} · {} · gate {} · {} [{}]",
            attempt.subject_key,
            attempt.attempt,
            attempt.state,
            &attempt.head[..7.min(attempt.head.len())],
            &attempt.target_base[..7.min(attempt.target_base.len())],
            attempt.verdict.as_deref().unwrap_or("-"),
            attempt.gate.as_deref().unwrap_or("-"),
            attempt.publication.state,
            attempt.reason
        );
    }
    Ok(())
}
