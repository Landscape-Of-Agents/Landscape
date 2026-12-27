mod common;

use common::{git, text, Fixture};

#[test]
fn setup_records_one_baseline_and_scopes_hook_removal() {
    let f = Fixture::new();
    let setup = ["workspace", "setup", "--profile", "claude"];
    assert!(f.ok(&setup).contains("PASS"));
    let baseline = f.crane_json("checkpoints.json");
    assert_eq!(baseline["checkpoints"][0]["name"], "baseline");
    assert_eq!(
        baseline["checkpoints"][0]["commit"],
        git(&f.work, &["rev-parse", "HEAD"])
    );
    f.write("docs/extra.md", "More\n");
    f.commit("another commit");
    f.ok(&setup);
    f.ok(&["agent", "hooks", "--profile", "claude"]);
    let signed = f.crane_json("registry.json");
    f.ok(&["workspace", "delete"]);
    assert_eq!(f.ok(&["repo", "status"]).trim(), "NOT_CONNECTED");
    f.ok(&["agent", "hooks", "--profile", "claude"]);
    f.ok(&["workspace", "init"]);
    assert_eq!(f.crane_json("registry.json"), signed);
    assert_eq!(f.crane_json("checkpoints.json"), baseline);
    f.ok(&["workspace", "delete", "--profile", "claude"]);
    f.fails(&["agent", "hooks", "--profile", "claude"]);
    f.ok(&["workspace", "delete"]);
    assert_eq!(f.crane_json("registry.json"), signed);
}

#[test]
fn init_reuses_connection_and_respects_owner_confirmation() {
    let mut f = Fixture::new();
    f.ok(&["repo", "--ssh", &f.remote_url(), "rf"]);
    f.ok(&["workspace", "init"]);
    let view = f.ok(&["repo", "--view"]);
    assert!(
        view.contains("[x] rf") && view.contains("method: ssh"),
        "{view}"
    );
    assert_eq!(
        f.crane_json("checkpoints.json")["checkpoints"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let signed = f.crane_json("registry.json");
    f.home = f.root.path().join("teammate");
    let setup = ["workspace", "setup", "--profile", "claude"];
    let declined = f.with_input(&setup, "n\n");
    assert!(
        !declined.status.success() && text(&declined).contains("not trusted"),
        "{}",
        text(&declined)
    );
    assert!(!f.work.join(".claude/settings.json").exists());
    let joined = f.with_input(&setup, "y\n");
    assert!(joined.status.success(), "{}", text(&joined));
    assert_eq!(f.crane_json("registry.json"), signed);
    f.ok(&["agent", "hooks", "--profile", "claude"]);
}

#[test]
fn rebind_proves_the_move_and_reconnects_to_the_new_origin() {
    let f = Fixture::ready();
    let old = f.remote_url();
    let moved = f.root.path().join("new.git");
    std::fs::rename(&f.remote, &moved).unwrap();
    git(
        &f.work,
        &["remote", "set-url", "origin", moved.to_str().unwrap()],
    );
    let wrong = f.fails(&["workspace", "rebind", "https://github.com/org/other"]);
    assert!(wrong.contains("was not signed for"), "{wrong}");
    assert_eq!(f.ok(&["repo", "status"]).trim(), "NOT_CONNECTED");
    let rebind = ["workspace", "rebind", &old];
    assert!(f.ok(&rebind).contains("PASS"));
    assert_eq!(f.ok(&["repo", "status"]).trim(), "CONNECTED");
    assert!(f.ok(&["repo", "--view"]).contains("new.git"));
    let signed = f.crane_json("registry.json");
    f.ok(&rebind);
    assert_eq!(f.crane_json("registry.json"), signed);
}

#[test]
fn rejects_bad_inputs_before_changes() {
    let f = Fixture::new();
    for args in [
        &["workspace", "setup", "--profile", "unknown"][..],
        &["workspace", "delete", "all"],
        &["workspace", "rebind"],
    ] {
        f.fails(args);
    }
    for cmd in ["setup", "init", "delete", "rebind"] {
        assert!(!f.as_agent(&["workspace", cmd]).status.success());
    }
    assert_eq!(f.ok(&["repo", "status"]).trim(), "NOT_CONNECTED");
    git(&f.work, &["remote", "remove", "origin"]);
    assert!(f.fails(&["workspace", "setup"]).contains("no origin"));
    assert!(!f.work.join(".crane").exists());
}
