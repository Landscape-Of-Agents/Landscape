// The webhook receiver ('crane app serve', cargo feature "github-app"). It answers each delivery
// quickly: the signature over the raw body is verified, the event is checked and scheduled into the
// durable ledger, and a 202 goes back; evaluation and publication run in a background loop that
// also retries pending publications, finishes timed-out attempts, and reconciles open pull requests
// every hour (missed deliveries). TLS is terminated in front of the receiver by the hosting
// platform, as for the DataSea service.

use std::io::Read;
use std::time::{Duration, Instant};

use tiny_http::{Header, Response, Server};

use super::client::{Live, Tokens};
use super::publish::Target;
use super::worker::{reconcile, Worker};
use super::{handle, state_dir, webhook_secret, Config, MAX_BODY};
use crate::prverify::ledger::Ledger;

/** Seconds between background passes */
const PASS_SECONDS: u64 = 5;

/** Seconds between reconciliations */
const RECONCILE_SECONDS: u64 = 3600;

/** Run the receiver until stopped
 * Input
    - listen: &str - address ("0.0.0.0:8090")
 * Output
    - Result<(), String>
*/
pub(crate) fn serve(listen: &str) -> Result<(), String> {
    let state = state_dir()?;
    let config = Config::load(&state)?;
    let secret = webhook_secret()?;
    let tokens = Tokens::from_environment(config.app_id)?;
    let ledger = Ledger::open(&state.join("ledger"))?;
    let crane = std::env::current_exe().map_err(|error| error.to_string())?;
    let server =
        Server::http(listen).map_err(|error| format!("could not listen on {listen}: {error}"))?;
    eprintln!(
        "Landscape verification receiver on {listen} (App {}, {} repositories)",
        config.app_id,
        config.repositories.len()
    );
    let background = {
        let (config, ledger, crane, state) =
            (config.clone(), ledger.clone(), crane.clone(), state.clone());
        std::thread::spawn(move || {
            let transport = Live::new(&config.api_url);
            let tokens = match Tokens::from_environment(config.app_id) {
                Ok(tokens) => tokens,
                Err(error) => return eprintln!("{error}"),
            };
            let worker = Worker {
                config: &config,
                ledger: &ledger,
                target: Target::GitHub {
                    transport: &transport,
                    auth: &tokens,
                },
                crane,
                state,
            };
            let mut reconciled = Instant::now() - Duration::from_secs(RECONCILE_SECONDS);
            loop {
                for line in worker
                    .drain(20)
                    .into_iter()
                    .chain(worker.retry())
                    .chain(worker.sweep())
                {
                    eprintln!("{line}");
                }
                if reconciled.elapsed() >= Duration::from_secs(RECONCILE_SECONDS) {
                    for repo in config.repositories.iter().filter(|repo| repo.active) {
                        match reconcile(&transport, &tokens, &ledger, repo, "reconcile") {
                            Ok(lines) => lines.iter().for_each(|line| eprintln!("{line}")),
                            Err(error) => eprintln!("reconcile {}: {error}", repo.full_name),
                        }
                    }
                    reconciled = Instant::now();
                }
                std::thread::sleep(Duration::from_secs(PASS_SECONDS));
            }
        })
    };
    let transport = Live::new(&config.api_url);
    for mut request in server.incoming_requests() {
        let url = request.url().to_string();
        if request.method().as_str() == "GET" && url == "/healthz" {
            let _ = request.respond(Response::from_string(format!(
                "ok; {} queued",
                ledger.queued()
            )));
            continue;
        }
        if request.method().as_str() != "POST" || url != "/github/webhook" {
            let _ = request.respond(Response::from_string("not found").with_status_code(404));
            continue;
        }
        let headers = request
            .headers()
            .iter()
            .map(|header| {
                (
                    header.field.as_str().to_string(),
                    header.value.as_str().to_string(),
                )
            })
            .collect::<Vec<_>>();
        let mut body = Vec::new();
        if request
            .as_reader()
            .take(MAX_BODY as u64 + 1)
            .read_to_end(&mut body)
            .is_err()
        {
            let _ = request.respond(Response::from_string("unreadable body").with_status_code(400));
            continue;
        }
        let handled = handle(&config, &ledger, &secret, &headers, &body);
        let worker = Worker {
            config: &config,
            ledger: &ledger,
            target: Target::GitHub {
                transport: &transport,
                auth: &tokens,
            },
            crane: crane.clone(),
            state: state.clone(),
        };
        let mut lines = worker.schedule(&handled);
        for name in &handled.backfill {
            if let Some(repo) = config
                .repositories
                .iter()
                .find(|repo| &repo.full_name == name)
            {
                match reconcile(&transport, &tokens, &ledger, repo, "backfill") {
                    Ok(more) => lines.extend(more),
                    Err(error) => lines.push(format!("backfill {name}: {error}")),
                }
            }
        }
        eprintln!(
            "{} → {} {}",
            handled.message,
            handled.status,
            lines.join("; ")
        );
        let json = Header::from_bytes("Content-Type", "application/json")
            .map_err(|_| "header".to_string())?;
        let _ = request.respond(Response::from_string(serde_json::json!({"status": handled.status, "message": handled.message, "scheduled": lines}).to_string()).with_status_code(handled.status).with_header(json));
    }
    drop(background);
    Ok(())
}
