use crate::event::ShResult;
use crate::windows::{RecordedWindows, RollRookWindows, Window, WindowHost};
use std::collections::VecDeque;
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// What a program reaches outside itself without the agent: where its `sh` commands run, and the
/// window host its window queries ask. The runtime reaches both through this, so a test gives
/// scripted results and a replay gives the results the log recorded, and neither spawns a process.
pub trait Shell {
    /// Run a command in the project and say what it gave. A command that cannot start, or runs
    /// past its time, gives a result that is not `ok`, with code -1: failing is a result here.
    fn run(&mut self, command: &str, project: &str) -> ShResult;

    /// The window host on this machine, if there is one: RollRook's, where it runs. None by
    /// default, where a window query raises `Failure("no window host here")`.
    fn window_host(&mut self) -> Option<&mut dyn WindowHost> {
        None
    }
}

/// Runs commands with `/bin/sh -c` in the project, ten minutes at most, keeping the last
/// [`SystemShell::SHELL_OUTPUT_MAX_CHARS`] characters of what they print.
#[derive(Debug, Clone)]
pub struct SystemShell {
    timeout: Duration,
    /// RollRook's window host, where RollRook runs.
    windows: Option<RollRookWindows>,
}

/// Gives back, in order, the results a run's log recorded, for a replay.
#[derive(Debug, Clone, Default)]
pub struct RecordedShell {
    list_results: VecDeque<ShResult>,
    windows: RecordedWindows,
    /// The commands asked for that the log held no result for.
    pub list_missing: Vec<String>,
}

/// Gives the results a test scripts, by the command's text, and notes every command asked for.
#[derive(Debug, Clone, Default)]
pub struct ScriptedShell {
    list_rules: Vec<(String, ShResult)>,
    /// The windows its window host finds, query by query; no host when none.
    windows: Option<RecordedWindows>,
    /// The commands asked for, in order.
    pub list_commands: Vec<String>,
}

impl SystemShell {
    /// The longest a command runs.
    pub const SHELL_TIMEOUT: Duration = Duration::from_secs(600);
    /// How much of what a command prints is kept, its last characters.
    pub const SHELL_OUTPUT_MAX_CHARS: usize = 20_000;
    /// The shell commands run in.
    pub const SHELL_PROGRAM: &'static str = "/bin/sh";
    const SHELL_POLL: Duration = Duration::from_millis(20);

    /// A shell with the ten-minute limit.
    pub fn new() -> SystemShell {
        SystemShell {
            timeout: SystemShell::SHELL_TIMEOUT,
            windows: RollRookWindows::find(),
        }
    }

    /// A shell with another time limit.
    pub fn with_timeout(timeout: Duration) -> SystemShell {
        SystemShell {
            timeout,
            windows: RollRookWindows::find(),
        }
    }

    /// The last characters of a command's output, at most the limit.
    pub fn tail(text: &str) -> String {
        let count = text.chars().count();
        if count <= SystemShell::SHELL_OUTPUT_MAX_CHARS {
            return text.to_string();
        }
        text.chars()
            .skip(count - SystemShell::SHELL_OUTPUT_MAX_CHARS)
            .collect()
    }

    pub(crate) fn reader(stream: Option<impl Read + Send + 'static>) -> JoinHandle<String> {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut stream) = stream {
                // A stream that breaks mid-read keeps what came before it.
                let _ = stream.read_to_end(&mut bytes);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        })
    }
}

impl Default for SystemShell {
    fn default() -> SystemShell {
        SystemShell::new()
    }
}

impl Shell for SystemShell {
    fn window_host(&mut self) -> Option<&mut dyn WindowHost> {
        self.windows
            .as_mut()
            .map(|windows| windows as &mut dyn WindowHost)
    }

    fn run(&mut self, command: &str, project: &str) -> ShResult {
        let started = Instant::now();
        let failed = |out: String, started: Instant| ShResult {
            ok: false,
            out,
            code: -1,
            duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        };
        let spawned = Command::new(SystemShell::SHELL_PROGRAM)
            .arg("-c")
            .arg(command)
            .current_dir(project)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => return failed(error.to_string(), started),
        };
        let stdout = SystemShell::reader(child.stdout.take());
        let stderr = SystemShell::reader(child.stderr.take());
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if started.elapsed() >= self.timeout => {
                    // A child that will not die is left; the result says it timed out either way.
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                Ok(None) => std::thread::sleep(SystemShell::SHELL_POLL),
                Err(error) => return failed(error.to_string(), started),
            }
        };
        let out = format!(
            "{}{}",
            stdout.join().unwrap_or_default(),
            stderr.join().unwrap_or_default()
        );
        match status {
            Some(status) => ShResult {
                ok: status.success(),
                out: SystemShell::tail(&out),
                code: status.code().unwrap_or(-1),
                duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            },
            None => failed(
                format!("timed out after {} seconds", self.timeout.as_secs()),
                started,
            ),
        }
    }
}

impl RecordedShell {
    /// A shell giving these results, in order.
    pub fn new(list_results: Vec<ShResult>) -> RecordedShell {
        RecordedShell {
            list_results: list_results.into(),
            windows: RecordedWindows::default(),
            list_missing: Vec::new(),
        }
    }

    /// A shell giving these results, and these windows to the window queries, each in order.
    pub fn with_windows(list_results: Vec<ShResult>, list_found: Vec<Vec<Window>>) -> RecordedShell {
        RecordedShell {
            windows: RecordedWindows::new(list_found),
            ..RecordedShell::new(list_results)
        }
    }

    /// How many recorded results are left.
    pub fn remaining(&self) -> usize {
        self.list_results.len()
    }
}

impl Shell for RecordedShell {
    fn window_host(&mut self) -> Option<&mut dyn WindowHost> {
        Some(&mut self.windows)
    }

    fn run(&mut self, command: &str, _project: &str) -> ShResult {
        match self.list_results.pop_front() {
            Some(result) => result,
            None => {
                self.list_missing.push(command.to_string());
                ShResult {
                    ok: false,
                    out: format!("the log holds no result for {command}"),
                    code: -1,
                    duration_ms: 0,
                }
            }
        }
    }
}

impl ScriptedShell {
    /// A shell where every command exits 0, printing nothing, until a rule says otherwise.
    pub fn new() -> ScriptedShell {
        ScriptedShell::default()
    }

    /// Give the shell a window host finding these windows, query by query.
    pub fn with_windows(mut self, list_found: Vec<Vec<Window>>) -> ScriptedShell {
        self.windows = Some(RecordedWindows::new(list_found));
        self
    }

    /// Give a result to every command containing a text; the rule given last wins.
    pub fn on(mut self, fragment: &str, ok: bool, out: &str) -> ScriptedShell {
        self.list_rules.push((
            fragment.to_string(),
            ShResult {
                ok,
                out: out.to_string(),
                code: if ok { 0 } else { 1 },
                duration_ms: 0,
            },
        ));
        self
    }
}

impl Shell for ScriptedShell {
    fn window_host(&mut self) -> Option<&mut dyn WindowHost> {
        self.windows
            .as_mut()
            .map(|windows| windows as &mut dyn WindowHost)
    }

    fn run(&mut self, command: &str, _project: &str) -> ShResult {
        self.list_commands.push(command.to_string());
        self.list_rules
            .iter()
            .rev()
            .find(|(fragment, _)| command.contains(fragment.as_str()))
            .map(|(_, result)| result.clone())
            .unwrap_or(ShResult {
                ok: true,
                out: String::new(),
                code: 0,
                duration_ms: 0,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn rollrooks_host_asks_over_its_socket_and_reads_the_windows_found() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;
        let dir = std::env::temp_dir().join(format!("runa-rt-windows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("c.sock");
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let mut stream = stream;
            writeln!(
                stream,
                r#"{{"windows":{{"listWindows":[{{"id":"7","app":"Safari","title":"Docs"}}]}}}}"#
            )
            .unwrap();
            line
        });
        let mut host = RollRookWindows::at(socket.clone());
        let found = host.app_windows("Safari").unwrap();
        assert_eq!(
            found,
            vec![Window {
                id: "7".to_string(),
                app: "Safari".to_string(),
                title: "Docs".to_string(),
            }]
        );
        let request: serde_json::Value = serde_json::from_str(&server.join().unwrap()).unwrap();
        assert_eq!(request, serde_json::json!({"windows": {"query": {"app": {"name": "Safari"}}}}));
        std::fs::remove_file(&socket).unwrap();
        assert_eq!(
            host.stage_windows(),
            Err(Window::WINDOW_NO_HOST.to_string())
        );
        assert_eq!(
            RollRookWindows::read_answer(r#"{"failure":{"message":"no stage"}}"#),
            Err("no stage".to_string())
        );
    }

    #[test]
    fn a_command_runs_in_the_project_and_keeps_its_output_and_status() {
        let project = std::env::temp_dir();
        let mut shell = SystemShell::new();
        let result = shell.run("echo out; echo err >&2; exit 3", &project.to_string_lossy());
        assert_eq!((result.ok, result.code), (false, 3));
        assert_eq!(result.out, "out\nerr\n");
        assert!(shell.run("true", &project.to_string_lossy()).ok);
    }

    #[test]
    fn a_command_past_its_limit_is_killed() {
        let mut shell = SystemShell::with_timeout(Duration::from_millis(100));
        let result = shell.run("sleep 5", &std::env::temp_dir().to_string_lossy());
        assert_eq!((result.ok, result.code), (false, -1));
        assert!(result.out.contains("timed out"));
    }

    #[test]
    fn a_missing_project_fails_without_running() {
        let result = SystemShell::new().run("true", "/nonexistent/runa-rt/project");
        assert_eq!((result.ok, result.code), (false, -1));
    }

    #[test]
    fn output_keeps_its_last_characters() {
        let long = "x".repeat(SystemShell::SHELL_OUTPUT_MAX_CHARS) + "end";
        let tail = SystemShell::tail(&long);
        assert_eq!(tail.chars().count(), SystemShell::SHELL_OUTPUT_MAX_CHARS);
        assert!(tail.ends_with("end"));
    }

    #[test]
    fn recorded_results_come_back_in_order_and_a_missing_one_is_noted() {
        let mut shell = RecordedShell::new(vec![ShResult {
            ok: true,
            out: "a".to_string(),
            code: 0,
            duration_ms: 1,
        }]);
        assert_eq!(shell.run("x", "/").out, "a");
        assert!(!shell.run("y", "/").ok);
        assert_eq!(shell.list_missing, vec!["y".to_string()]);
    }
}
