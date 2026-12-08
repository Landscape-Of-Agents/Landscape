// Child processes with a time limit, so a hung network tool or test command cannot hang Crane.

use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/** What a finished child process produced
 * Fields
    - success: bool - exit status was success
    - code: Option<i32> - exit code, None when killed by a signal or the time limit
    - stdout: String - standard output (lossy UTF-8)
    - stderr: String - standard error (lossy UTF-8)
    - timed_out: bool - the time limit was reached and the process was killed
    - duration_ms: u64 - wall-clock run time
*/
#[derive(Debug, Clone)]
pub(crate) struct Output {
    pub(crate) success: bool,
    pub(crate) code: Option<i32>,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    pub(crate) timed_out: bool,
    pub(crate) duration_ms: u64,
}

/** Windows process creation flag: run a console program with a hidden console of its own */
#[cfg(windows)]
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/** Keep a non-interactive child (git, curl, gh, test commands) from opening a console window. On
 * Windows a console program started by a process without a console (an editor, an agent host, or
 * the background sync) otherwise gets a new visible console that flashes open and closed; its
 * output is captured or discarded, so the window is never needed. Nothing changes elsewhere.
 * Input
    - command: &mut Command - command to configure
 * Output
    - &mut Command, for chaining
*/
pub(crate) fn hidden(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/** Run a command with captured output and a time limit; output is read on helper threads so a
 * chatty child cannot block on a full pipe
 * Input
    - command: &mut Command - configured command (stdin is set to null)
    - timeout: Duration - time limit
 * Output
    - Result<Output, String>
    - Error if the command cannot be started
*/
pub(crate) fn run(command: &mut Command, timeout: Duration) -> Result<Output, String> {
    run_with_input(command, None, timeout)
}

/** A file holding a child's standard input, readable only by this user, removed when dropped.
 * A file rather than a pipe: a child that exits without reading its input (an agent that fails
 * early, a one-line command) can never break a pipe Crane is writing to, which on Unix raises
 * SIGPIPE, and Crane keeps the default SIGPIPE action (main.rs), so that ended Crane without a
 * word (CI found it)
 * Fields
    - path: PathBuf - the file
*/
struct InputFile {
    path: PathBuf,
}

impl InputFile {
    /** Write bytes to a new private file in the temporary folder
     * Input
        - bytes: &[u8] - the input
     * Output
        - Result<InputFile, String>
    */
    fn write(bytes: &[u8]) -> Result<Self, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default();
        let path = std::env::temp_dir().join(format!("crane-input-{}-{nanos}", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let failed =
            |error: std::io::Error| format!("could not write the input of a command: {error}");
        let mut file = options.open(&path).map_err(failed)?;
        let input = Self { path };
        std::io::Write::write_all(&mut file, bytes).map_err(failed)?;
        Ok(input)
    }

    /** Open the file for the child to read
     * Input
        - None (uses self)
     * Output
        - Result<Stdio, String>
    */
    fn stdin(&self) -> Result<Stdio, String> {
        fs::File::open(&self.path)
            .map(Stdio::from)
            .map_err(|error| format!("could not read the input of a command: {error}"))
    }
}

impl Drop for InputFile {
    /** Remove the file once the child is done with it
     * Input
        - None (uses self)
     * Output
        - None
    */
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/** Run a command like run, with the given bytes as its standard input (from a private temporary
 * file, see InputFile)
 * Input
    - command: &mut Command - configured command
    - input: Option<Vec<u8>> - standard input (none: stdin is null)
    - timeout: Duration - time limit
 * Output
    - Result<Output, String>
    - Error if the input cannot be written or the command cannot be started
*/
pub(crate) fn run_with_input(
    command: &mut Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
) -> Result<Output, String> {
    let started = Instant::now();
    // Kept until the child has finished, then removed
    let input = input.map(|bytes| InputFile::write(&bytes)).transpose()?;
    let stdin = match &input {
        Some(file) => file.stdin()?,
        None => Stdio::null(),
    };
    let mut child = hidden(command)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("could not start {:?}: {error}", command.get_program()))?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out = thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(stream) = stdout.as_mut() {
            let _ = stream.read_to_end(&mut text);
        }
        text
    });
    let err = thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(stream) = stderr.as_mut() {
            let _ = stream.read_to_end(&mut text);
        }
        text
    });
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break Some(status);
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            timed_out = true;
            break None;
        }
        thread::sleep(Duration::from_millis(20));
    };
    let stdout = String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
    // The child is done with its input
    drop(input);
    Ok(Output {
        success: status.is_some_and(|status| status.success()),
        code: status.and_then(|status| status.code()),
        stdout,
        stderr,
        timed_out,
        duration_ms: started.elapsed().as_millis() as u64,
    })
}

/** Build a command that runs a shell command line: cmd /C on Windows, sh -c elsewhere
 * Input
    - line: &str - shell command line
 * Output
    - Command
*/
pub(crate) fn shell(line: &str) -> Command {
    if cfg!(windows) {
        let mut command = Command::new("cmd");
        command.args(["/C", line]);
        command
    } else {
        let mut command = Command::new("sh");
        command.args(["-c", line]);
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /** The two tests count this process's input files, so they take turns */
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /** The input files of this process still in the temporary folder
     * Input
        - None
     * Output
        - usize
    */
    fn leftover_inputs() -> usize {
        let prefix = format!("crane-input-{}-", std::process::id());
        fs::read_dir(std::env::temp_dir())
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
                    .count()
            })
            .unwrap_or_default()
    }

    /** Check that a child reads the input it is given
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn a_child_reads_its_input() {
        let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut command = if cfg!(windows) {
            shell("more")
        } else {
            shell("cat")
        };
        let ran = run_with_input(
            &mut command,
            Some(
                b"alpha
beta
"
                .to_vec(),
            ),
            Duration::from_secs(30),
        )
        .unwrap();
        assert!(ran.success, "{ran:?}");
        assert!(
            ran.stdout.contains("alpha") && ran.stdout.contains("beta"),
            "{ran:?}"
        );
        assert_eq!(leftover_inputs(), 0, "the input file is removed");
    }

    /** Check that a child that exits without reading a large input leaves Crane running (on Unix
     * with the default SIGPIPE action, as Crane's main sets it: a pipe broken by the child used to
     * end Crane without a word) and leaves no input file behind
     * Input
        - None
     * Output
        - None (panics on failure, or the test process ends)
    */
    #[test]
    fn a_child_that_does_not_read_its_input_is_harmless() {
        let _turn = TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        #[cfg(unix)]
        extern "C" {
            /** Set the action of a signal (POSIX) */
            fn signal(signal: i32, handler: usize) -> usize;
        }
        // SAFETY: SIGPIPE (13) is set to its default action (0) as main.rs does, and back to
        // ignored (1, the test runner's own setting) at the end; both are valid handler values
        #[cfg(unix)]
        unsafe {
            signal(13, 0);
        }
        let input = vec![b'x'; 8 * 1024 * 1024];
        for _ in 0..5 {
            let mut command = if cfg!(windows) {
                shell("exit 0")
            } else {
                shell("true")
            };
            let ran =
                run_with_input(&mut command, Some(input.clone()), Duration::from_secs(30)).unwrap();
            assert!(ran.success, "{ran:?}");
        }
        #[cfg(unix)]
        unsafe {
            signal(13, 1);
        }
        assert_eq!(leftover_inputs(), 0, "the input files are removed");
    }
}
