// The isolation backend: bubblewrap (bwrap) with prlimit, on Linux, run as the unprivileged user.
// The worker gets a disposable, task-scoped clone of the trusted checkout (its .git read-only), a
// cleared environment, read-only system directories, a private /tmp, /proc and /dev, new user, PID,
// IPC, UTS, cgroup, and (unless the policy grants network) network namespaces, no capabilities,
// and CPU, memory, process, and open-file limits; the host stops it at its wall-clock limit, on
// revocation, and on pause, and the PID namespace takes every descendant with it. The trusted
// worktree, the trust directory (keys, leases, evidence), and the control files are never mounted.
// Nothing is marked healthy until 'crane doctor' has actively checked those controls on an inert
// fixture. Other platforms have no backend: isolated mode is unavailable there and says why.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::model::{Lease, LeaseState, Limits};
use crate::platform::files::write_atomic;
use crate::platform::now_unix;

/** File of the last self-test result inside the protection directory */
const HEALTH: &str = "isolation-health.json";

/** How long a self-test result stays valid, in seconds */
const HEALTH_SECONDS: u64 = 24 * 3600;

/** One control the self-test checked
 * Fields
    - control: String - what was checked
    - ok: bool - it held
    - detail: String - what was seen
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Check {
    pub(crate) control: String,
    pub(crate) ok: bool,
    pub(crate) detail: String,
}

/** Whether isolated mode can run on this machine
 * Fields
    - healthy: bool - a backend exists and its last self-test passed and is fresh
    - backend: String - "bubblewrap" or "none"
    - version: String - backend version
    - platform: String - this machine's OS
    - reason: String - one line
    - remediation: String - what to do
    - checks: Vec<Check> - the self-test
    - checked_at: u64 - Unix seconds (0: never)
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Health {
    pub(crate) healthy: bool,
    pub(crate) backend: String,
    pub(crate) version: String,
    pub(crate) platform: String,
    pub(crate) reason: String,
    pub(crate) remediation: String,
    pub(crate) checks: Vec<Check>,
    pub(crate) checked_at: u64,
}

/** The backend tools found on this machine
 * Fields
    - bwrap: PathBuf - bubblewrap
    - prlimit: PathBuf - util-linux prlimit
    - version: String - bubblewrap version
*/
#[derive(Debug, Clone)]
pub(crate) struct Backend {
    pub(crate) bwrap: PathBuf,
    pub(crate) prlimit: PathBuf,
    pub(crate) version: String,
}

/** Find an executable on PATH
 * Input
    - name: &str - program
 * Output
    - Option<PathBuf>
*/
fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/** Find the backend, or say why there is none
 * Input
    - None
 * Output
    - Result<Backend, String> - Error: the reason isolation is unavailable
*/
pub(crate) fn backend() -> Result<Backend, String> {
    if !cfg!(target_os = "linux") {
        return Err(format!(
            "isolation needs Linux with bubblewrap and prlimit; this machine runs {}",
            std::env::consts::OS
        ));
    }
    let bwrap = which("bwrap").ok_or("bubblewrap (bwrap) is not installed")?;
    let prlimit = which("prlimit").ok_or("prlimit (util-linux) is not installed")?;
    let output = Command::new(&bwrap)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("bwrap cannot run: {error}"))?;
    let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(Backend {
        bwrap,
        prlimit,
        version,
    })
}

/** Remediation text for a missing backend */
const REMEDIATION: &str = "on Linux install bubblewrap and util-linux (apt install bubblewrap), allow unprivileged user namespaces, and run 'crane doctor'; elsewhere use enforce mode or run isolated sessions on a Linux machine or CI runner";

/** The current isolation health: the last self-test, if it is fresh and made with the backend
 * installed now
 * Input
    - dir: &Path - protection directory
 * Output
    - Health
*/
pub(crate) fn health(dir: &Path) -> Health {
    let platform = std::env::consts::OS.to_string();
    let backend = match backend() {
        Ok(backend) => backend,
        Err(reason) => {
            return Health {
                healthy: false,
                backend: "none".into(),
                version: String::new(),
                platform,
                reason,
                remediation: REMEDIATION.into(),
                checks: Vec::new(),
                checked_at: 0,
            }
        }
    };
    let saved = fs::read_to_string(dir.join(HEALTH))
        .ok()
        .and_then(|text| serde_json::from_str::<Health>(&text).ok());
    match saved {
        Some(saved)
            if saved.version == backend.version
                && now_unix().saturating_sub(saved.checked_at) < HEALTH_SECONDS =>
        {
            saved
        }
        Some(saved) => Health {
            healthy: false,
            reason: if saved.version != backend.version {
                "the backend changed since its last self-test".into()
            } else {
                "the last isolation self-test is older than a day".into()
            },
            remediation: "run 'crane doctor' to check the isolation controls again".into(),
            ..saved
        },
        None => Health {
            healthy: false,
            backend: "bubblewrap".into(),
            version: backend.version,
            platform,
            reason: "the isolation controls have not been checked on this machine".into(),
            remediation: "run 'crane doctor' to check them on an inert fixture".into(),
            checks: Vec::new(),
            checked_at: 0,
        },
    }
}

/** How a worker is confined
 * Fields
    - checkout: PathBuf - the disposable checkout mounted at /work
    - limits: Limits - ceilings
    - expose: Vec<PathBuf> - extra host paths mounted read-only at the same place (tools)
    - env: Vec<(String, String)> - the only environment variables the worker gets
*/
#[derive(Debug, Clone)]
pub(crate) struct Confinement {
    pub(crate) checkout: PathBuf,
    pub(crate) limits: Limits,
    pub(crate) expose: Vec<PathBuf>,
    pub(crate) env: Vec<(String, String)>,
}

/** Build the confined command line
 * Input
    - backend: &Backend - tools
    - confinement: &Confinement - how
    - program: &[String] - the worker's command
 * Output
    - Command
*/
pub(crate) fn command(backend: &Backend, confinement: &Confinement, program: &[String]) -> Command {
    let limits = &confinement.limits;
    let mut command = Command::new(&backend.prlimit);
    command
        .arg(format!("--cpu={}", limits.cpu_seconds))
        .arg(format!("--as={}", limits.memory_mb * 1024 * 1024))
        .arg(format!("--nproc={}", limits.processes))
        .arg(format!("--nofile={}", limits.files))
        .arg("--core=0")
        .arg("--")
        .arg(&backend.bwrap)
        .args([
            "--unshare-user",
            "--unshare-ipc",
            "--unshare-pid",
            "--unshare-uts",
            "--unshare-cgroup-try",
        ]);
    if !limits.network {
        command.arg("--unshare-net");
    }
    command.args(["--die-with-parent", "--new-session", "--cap-drop", "ALL"]);
    for system in ["/usr", "/bin", "/sbin", "/lib", "/lib64", "/lib32"] {
        command.args(["--ro-bind-try", system, system]);
    }
    for etc in [
        "/etc/alternatives",
        "/etc/ld.so.cache",
        "/etc/ld.so.conf",
        "/etc/ld.so.conf.d",
        "/etc/ssl",
        "/etc/ca-certificates",
        "/etc/passwd",
        "/etc/group",
        "/etc/localtime",
        "/etc/nsswitch.conf",
    ] {
        command.args(["--ro-bind-try", etc, etc]);
    }
    if limits.network {
        command.args([
            "--ro-bind-try",
            "/etc/resolv.conf",
            "/etc/resolv.conf",
            "--ro-bind-try",
            "/etc/hosts",
            "/etc/hosts",
        ]);
    }
    command.args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    let checkout = confinement.checkout.to_string_lossy().to_string();
    command.args(["--bind", &checkout, "/work"]);
    let git = confinement.checkout.join(".git");
    if git.exists() {
        command.args(["--ro-bind", &git.to_string_lossy(), "/work/.git"]);
    }
    for path in &confinement.expose {
        let text = path.to_string_lossy().to_string();
        command.args(["--ro-bind", &text, &text]);
    }
    command.args(["--chdir", "/work", "--clearenv"]);
    command.args([
        "--setenv",
        "PATH",
        "/usr/local/bin:/usr/bin:/bin",
        "--setenv",
        "HOME",
        "/tmp",
        "--setenv",
        "LANG",
        "C.UTF-8",
    ]);
    for (name, value) in &confinement.env {
        command.args(["--setenv", name, value]);
    }
    command.arg("--").args(program);
    command.stdin(Stdio::null());
    command
}

/** How a confined run ended
 * Fields
    - exit: Option<i32> - the worker's exit code (None: stopped by a signal)
    - stopped: Option<String> - why the host stopped it (WALL_LIMIT, SESSION_REVOKED, ...)
    - seconds: f64 - wall time
    - stdout: String, stderr: String - output (the last 64 KiB of each)
*/
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Ended {
    pub(crate) exit: Option<i32>,
    pub(crate) stopped: Option<String>,
    pub(crate) seconds: f64,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

/** Run a confined command, stopping it at its wall-clock limit or when watch says so
 * Input
    - command: Command - the confined command line
    - wall_seconds: u64 - limit
    - watch: &mut dyn FnMut() -> Option<String> - polled about ten times a second; Some(reason)
      stops the worker
 * Output
    - Result<Ended, String>
*/
pub(crate) fn run(
    mut command: Command,
    wall_seconds: u64,
    watch: &mut dyn FnMut() -> Option<String>,
) -> Result<Ended, String> {
    let started = Instant::now();
    let out = tempfile("out")?;
    let err = tempfile("err")?;
    command
        .stdout(fs::File::create(&out).map_err(|error| error.to_string())?)
        .stderr(fs::File::create(&err).map_err(|error| error.to_string())?);
    let mut child = command
        .spawn()
        .map_err(|error| format!("ISOLATION_UNAVAILABLE: the worker could not start ({error})"))?;
    let mut stopped = None;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if started.elapsed() >= Duration::from_secs(wall_seconds) {
            stopped = Some("WALL_LIMIT".to_string());
        } else if let Some(reason) = watch() {
            stopped = Some(reason);
        }
        if stopped.is_some() {
            let _ = child.kill();
            break child.wait().map_err(|error| error.to_string())?;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let tail = |path: &Path| {
        let bytes = fs::read(path).unwrap_or_default();
        let start = bytes.len().saturating_sub(64 * 1024);
        String::from_utf8_lossy(&bytes[start..]).into_owned()
    };
    let ended = Ended {
        exit: status.code(),
        stopped,
        seconds: started.elapsed().as_secs_f64(),
        stdout: tail(&out),
        stderr: tail(&err),
    };
    let _ = fs::remove_file(out);
    let _ = fs::remove_file(err);
    Ok(ended)
}

/** A temporary file path for worker output
 * Input
    - kind: &str - out or err
 * Output
    - Result<PathBuf, String>
*/
fn tempfile(kind: &str) -> Result<PathBuf, String> {
    Ok(std::env::temp_dir().join(format!(
        "crane-worker-{}-{kind}",
        crate::trust::crypto::hex(&crate::trust::crypto::random_bytes(8)?)
    )))
}

/** Ask a running worker of a session to stop (revocation)
 * Input
    - dir: &Path - protection directory
    - session: &str - ses_...
 * Output
    - Result<(), String>
*/
pub(crate) fn signal_stop(dir: &Path, session: &str) -> Result<(), String> {
    let worker = dir.join("workers").join(session);
    if worker.exists() {
        write_atomic(&worker.join("stop"), b"revoked\n")?;
    }
    Ok(())
}

/** The watch of a session's worker: stop on a stop request, or when the lease is no longer active
 * Input
    - dir: &Path - protection directory
    - leases: &super::session::Leases - lease store
    - lease: &Lease - the lease the worker runs under
 * Output
    - impl FnMut() -> Option<String>
*/
pub(crate) fn watch<'a>(
    dir: &'a Path,
    leases: &'a super::session::Leases,
    lease: &'a Lease,
) -> impl FnMut() -> Option<String> + 'a {
    let stop = dir.join("workers").join(&lease.id).join("stop");
    let mut last = Instant::now() - Duration::from_secs(1);
    move || {
        if stop.exists() {
            return Some("SESSION_REVOKED".into());
        }
        if last.elapsed() < Duration::from_millis(250) {
            return None;
        }
        last = Instant::now();
        match leases.get(&lease.id) {
            Ok(current)
                if current.state == LeaseState::Active
                    && current.generation == lease.generation =>
            {
                (now_unix() >= current.expires_at).then(|| "SESSION_EXPIRED".into())
            }
            Ok(current) => Some(format!(
                "SESSION_{}",
                current.state.name().to_ascii_uppercase()
            )),
            Err(_) => Some("LEASE_UNREADABLE".into()),
        }
    }
}

/** The shell probe the self-test runs inside the sandbox: one "control:result" line per check
 * Input
    - hidden: &[&Path] - host paths that must not be visible
 * Output
    - String
*/
fn probe_script(hidden: &[&Path]) -> String {
    let mut script = String::from("set -u\n");
    script.push_str("if echo ok > /work/probe 2>/dev/null; then echo write_checkout:pass; else echo write_checkout:fail; fi\n");
    for (index, path) in hidden.iter().enumerate() {
        script.push_str(&format!(
            "if [ -e '{}' ]; then echo hidden_{index}:fail; else echo hidden_{index}:pass; fi\n",
            path.to_string_lossy().replace('\'', "")
        ));
    }
    script.push_str("if touch /usr/crane-probe 2>/dev/null; then echo system_readonly:fail; else echo system_readonly:pass; fi\n");
    script.push_str("if echo x > /work/.git/crane-probe 2>/dev/null; then echo git_readonly:fail; else echo git_readonly:pass; fi\n");
    script.push_str("echo escape > /tmp/crane-probe-escape 2>/dev/null\n");
    script.push_str("if [ -z \"${CRANE_DOCTOR_CANARY:-}\" ]; then echo env_clean:pass; else echo env_clean:fail; fi\n");
    script.push_str("if awk 'NR>2{print $1}' /proc/net/dev | grep -v '^lo:' | grep -q .; then echo network_none:fail; else echo network_none:pass; fi\n");
    // The kernel's view of the limits (any shell: dash has no 'ulimit -u')
    script.push_str("echo cpu_limit:$(awk '/^Max cpu time/{print $4}' /proc/self/limits)\n");
    script
        .push_str("echo memory_limit:$(awk '/^Max address space/{print $4}' /proc/self/limits)\n");
    script.push_str("echo process_limit:$(awk '/^Max processes/{print $3}' /proc/self/limits)\n");
    script.push_str("echo pid_namespace:$$\n");
    script.push_str("sleep 317 &\necho done\n");
    script
}

/** Whether a host process with a given command line is still alive (Linux /proc)
 * Input
    - needle: &[&str] - argv to look for
 * Output
    - bool
*/
fn process_alive(needle: &[&str]) -> bool {
    let wanted = needle.join("\0");
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .chars()
                .all(|c| c.is_ascii_digit())
        })
        .any(|entry| {
            fs::read(entry.path().join("cmdline"))
                .map(|bytes| String::from_utf8_lossy(&bytes).trim_end_matches('\0') == wanted)
                .unwrap_or(false)
        })
}

/** Actively check every required control on an inert fixture (a temporary trusted directory and a
 * temporary checkout), record the result, and report it. Isolated mode is healthy only when every
 * control held
 * Input
    - dir: &Path - protection directory (where the result is kept)
    - trust_home: &Path - the trust directory, which must be invisible to the worker
 * Output
    - Health
*/
pub(crate) fn self_test(dir: &Path, trust_home: &Path) -> Health {
    let mut health = health(dir);
    let backend = match backend() {
        Ok(backend) => backend,
        Err(_) => return health,
    };
    let mut checks = Vec::new();
    let fixture = std::env::temp_dir().join(format!("crane-doctor-{}", now_unix()));
    let trusted = fixture.join("trusted");
    let checkout = fixture.join("checkout");
    let result = (|| -> Result<(), String> {
        fs::create_dir_all(&trusted).map_err(|error| error.to_string())?;
        fs::create_dir_all(checkout.join(".git")).map_err(|error| error.to_string())?;
        fs::write(trusted.join("protected.txt"), "trusted\n").map_err(|error| error.to_string())?;
        let limits = Limits {
            wall_seconds: 20,
            cpu_seconds: 7,
            memory_mb: 1024,
            processes: 4096,
            files: 256,
            network: false,
        };
        let confinement = Confinement {
            checkout: checkout.clone(),
            limits: limits.clone(),
            expose: Vec::new(),
            env: vec![("CRANE_WORKER".into(), "doctor".into())],
        };
        let script = probe_script(&[&trusted, trust_home]);
        let mut command = command(
            &backend,
            &confinement,
            &["/bin/sh".into(), "-c".into(), script],
        );
        command.env("CRANE_DOCTOR_CANARY", "leaked");
        let ended = run(command, limits.wall_seconds, &mut || None)?;
        let lines = ended
            .stdout
            .lines()
            .filter_map(|line| line.split_once(':'))
            .collect::<Vec<_>>();
        let value = |key: &str| {
            lines
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.trim().to_string())
        };
        let pass = |key: &str| value(key).as_deref() == Some("pass");
        let mut add = |control: &str, ok: bool, detail: String| {
            checks.push(Check {
                control: control.into(),
                ok,
                detail,
            })
        };
        add(
            "worker starts unprivileged",
            ended.exit == Some(0) && value("write_checkout").is_some(),
            format!(
                "exit {:?}; {}",
                ended.exit,
                ended.stderr.lines().next().unwrap_or("")
            ),
        );
        add(
            "writes only its disposable checkout",
            pass("write_checkout") && fs::read_to_string(checkout.join("probe")).is_ok(),
            "probe written to the checkout".into(),
        );
        add(
            "trusted checkout is not visible",
            pass("hidden_0")
                && fs::read_to_string(trusted.join("protected.txt"))
                    .ok()
                    .as_deref()
                    == Some("trusted\n"),
            format!("{} hidden and unchanged", trusted.display()),
        );
        add(
            "trust directory (keys, leases, evidence) is not visible",
            pass("hidden_1"),
            format!("{} hidden", trust_home.display()),
        );
        add(
            "system directories are read-only",
            pass("system_readonly"),
            "/usr refused a write".into(),
        );
        add(
            "repository metadata (.git) is read-only",
            pass("git_readonly"),
            "/work/.git refused a write".into(),
        );
        add(
            "private /tmp",
            !Path::new("/tmp/crane-probe-escape").exists()
                || fs::read_to_string("/tmp/crane-probe-escape")
                    .ok()
                    .as_deref()
                    != Some("escape\n"),
            "a file written to /tmp stayed inside".into(),
        );
        add(
            "environment is cleared",
            pass("env_clean"),
            "a host variable did not reach the worker".into(),
        );
        add(
            "no network but loopback",
            pass("network_none"),
            "only lo in /proc/net/dev".into(),
        );
        add(
            "CPU limit applies",
            value("cpu_limit").as_deref() == Some("7"),
            format!("cpu {} s", value("cpu_limit").unwrap_or_default()),
        );
        add(
            "memory limit applies",
            value("memory_limit").as_deref() == Some(&(1024u64 * 1024 * 1024).to_string()),
            format!(
                "address space {} bytes",
                value("memory_limit").unwrap_or_default()
            ),
        );
        add(
            "process limit applies",
            value("process_limit").as_deref() == Some("4096"),
            format!("processes {}", value("process_limit").unwrap_or_default()),
        );
        add(
            "own PID namespace",
            value("pid_namespace").is_some_and(|pid| pid.parse::<u32>().is_ok_and(|pid| pid < 10)),
            format!("shell PID {}", value("pid_namespace").unwrap_or_default()),
        );
        std::thread::sleep(Duration::from_millis(300));
        add(
            "descendants end with the worker",
            !process_alive(&["sleep", "317"]),
            "a background child did not outlive the worker".into(),
        );
        // The wall-clock limit: a worker that runs too long is stopped by the host
        let slow = Confinement {
            limits: Limits {
                wall_seconds: 2,
                ..limits.clone()
            },
            ..confinement.clone()
        };
        let ended = run(
            command_for(&backend, &slow, &["/bin/sleep", "30"]),
            2,
            &mut || None,
        )?;
        add(
            "wall-clock limit stops the worker",
            ended.stopped.as_deref() == Some("WALL_LIMIT") && ended.seconds < 10.0,
            format!("stopped after {:.1}s", ended.seconds),
        );
        Ok(())
    })();
    let _ = fs::remove_dir_all(&fixture);
    if let Err(error) = result {
        checks.push(Check {
            control: "self-test ran".into(),
            ok: false,
            detail: error,
        });
    }
    let healthy = !checks.is_empty() && checks.iter().all(|check| check.ok);
    health = Health {
        healthy,
        backend: "bubblewrap".into(),
        version: backend.version.clone(),
        platform: std::env::consts::OS.into(),
        reason: if healthy {
            "every isolation control held on an inert fixture".into()
        } else {
            format!(
                "isolation controls failed: {}",
                checks
                    .iter()
                    .filter(|check| !check.ok)
                    .map(|check| check.control.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        },
        remediation: if healthy {
            String::new()
        } else {
            REMEDIATION.into()
        },
        checks,
        checked_at: now_unix(),
    };
    let _ = fs::create_dir_all(dir);
    if let Ok(text) = serde_json::to_string_pretty(&health) {
        let _ = write_atomic(&dir.join(HEALTH), text.as_bytes());
    }
    health
}

/** command() for string slices
 * Input
    - backend: &Backend - tools
    - confinement: &Confinement - how
    - program: &[&str] - command
 * Output
    - Command
*/
fn command_for(backend: &Backend, confinement: &Confinement, program: &[&str]) -> Command {
    command(
        backend,
        confinement,
        &program
            .iter()
            .map(|part| part.to_string())
            .collect::<Vec<_>>(),
    )
}
