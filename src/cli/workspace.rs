// Workspace shortcuts use the same connection, trust prompts, signed writes
// and hook checks as the individual Crane commands.
use super::{agent, governance};
use crate::github::{self, Connection, Method};
use crate::governance::{rebind, workspace::Workspace};
use crate::platform::git;
use crate::trust::require_human;

const HELP: &str = "Run inside a Git clone with a GitHub origin.
  crane workspace setup [--profile PROFILE]  Connect, initialize or join, validate and optionally install hooks.
                                            Only a new repository gets a baseline at HEAD.
  crane workspace init                      Connect and initialize or join without adding a baseline or hooks.
  crane workspace delete [--profile PROFILE] Disconnect locally and optionally remove that profile's hooks.
                                            Keeps .crane, signing keys, history and Git remotes.
  crane workspace rebind OLD_REMOTE          After changing origin, prove the move, reconnect and validate.
Profiles: claude, codex, copilot, gemini.";

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let Some((action, rest)) = args.split_first() else {
        return Err(HELP.into());
    };
    let action = action.as_str();
    if matches!(action, "help" | "--help" | "-h")
        || matches!(rest, [flag] if flag == "--help" || flag == "-h")
    {
        println!("{HELP}");
        return Ok(());
    }
    // Reject mistakes before connecting, creating keys or changing hooks.
    let profile = match (action, rest) {
        ("setup" | "init" | "delete", []) => None,
        ("setup" | "delete", [flag, _]) if flag == "--profile" => Some(agent::profile(rest)?),
        ("rebind", [old]) if !old.starts_with('-') && !old.trim().is_empty() => None,
        _ => return Err(HELP.into()),
    };
    require_human("crane workspace")?;
    let workspace = Workspace::discover()?;
    if action == "delete" {
        if let Some(kind) = profile {
            agent::uninstall_hooks(&kind)?;
        }
        if github::disconnect(&workspace)? {
            println!("Disconnected this workspace. Signed rules and keys were kept.");
        } else {
            println!("Already disconnected.");
        }
        return Ok(());
    }

    let connection = destination(&workspace)?;
    if action == "rebind" {
        let moved = rebind::rebind(&workspace, &rest[0])?;
        println!("Rebound {} -> {}", moved.from, moved.to);
        if moved.resigned.is_some() {
            println!("Review and commit .crane, then have teammates pull and rebind.");
        }
    }
    // Rebind carries local trust files over, potentially including an old
    // connection. Always store the checked destination after that transfer.
    github::save_connection(&workspace, &connection)?;
    let created = governance::initialize(workspace, &connection)?;
    if created && action == "setup" {
        governance::checkpoint(&["baseline".into()]).map_err(|e| {
            format!("Initialized without a baseline: {e}. After reviewing HEAD, run 'crane checkpoint baseline'.")
        })?;
    }
    governance::validate(&[])?;
    if let Some(kind) = profile {
        agent::install_hooks(&kind)?;
        agent::validate_hooks(&kind)?;
    }
    if created {
        println!("Review and commit .crane to share the signed rules.");
    }
    Ok(())
}

/// Preserve an explicit connection (including gh and optional privileges).
/// A new destination gets no extra privileges, even after a transfer.
fn destination(workspace: &Workspace) -> Result<Connection, String> {
    let origin = git::origin_url(&workspace.root).ok_or("this repository has no origin remote")?;
    if let Some(saved) = github::load(workspace)? {
        if Some(&saved.normalized) == workspace.remote.as_ref() {
            return github::require_connected(workspace);
        }
    }
    let method = origin_method(&origin)?;
    github::prepare_connection(workspace, method, &origin, Vec::new())
}

fn origin_method(origin: &str) -> Result<Method, String> {
    // Never copy credentials from an automatically discovered Git URL into
    // connection.json, command output or an error reported by Git.
    if let Some(url) = origin.strip_prefix("https://") {
        if url.split('/').next().unwrap_or_default().contains('@') || url.contains(['?', '#']) {
            return Err("use a credential-free HTTPS origin and Git's credential manager".into());
        }
        return Ok(Method::Https);
    }
    if let Some(url) = origin.strip_prefix("ssh://") {
        if url
            .split('/')
            .next()
            .unwrap_or_default()
            .split_once('@')
            .is_some_and(|(user, _)| user.contains(':'))
        {
            return Err("remove the password from the SSH origin".into());
        }
        return Ok(Method::Ssh);
    }
    if origin
        .split_once(':')
        .is_some_and(|(host, _)| host.contains('@') && !host.contains('/'))
    {
        return Ok(Method::Ssh);
    }
    if git::normalize_remote(origin).is_some_and(|name| name.starts_with("local:")) {
        // github::interpret applies the existing local mirror opt-in.
        return Ok(Method::Https);
    }
    Err("use an HTTPS or SSH origin, or connect first with 'crane repo --gh-cli OWNER/REPO'".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_origin_transport_without_persisting_credentials() {
        assert_eq!(
            origin_method("git@github.com:org/repo.git"),
            Ok(Method::Ssh)
        );
        assert_eq!(
            origin_method("ssh://git@github.com/org/repo"),
            Ok(Method::Ssh)
        );
        assert_eq!(
            origin_method("https://github.com/org/repo"),
            Ok(Method::Https)
        );
        for url in [
            "https://token@github.com/org/repo",
            "ssh://git:secret@github.com/org/repo",
            "http://github.com/org/repo",
        ] {
            assert!(origin_method(url).is_err());
        }
    }
}
