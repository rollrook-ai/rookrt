#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use runa_bin::RunaBin;
use runa_cc::compiler::Compiler;
use runa_cc::cookbook::Cookbook;
use runa_cc::source::SourceFile;
use runa_rt_core::{
    AnswerValue, AnsweredBy, DebugCommand, Env, Event, EventBody, GivenAnswer, Input, Machine,
    Mode, Replay, Reply, RunError, RunOptions, RunState, ScriptedShell, SubagentTurn,
};
use std::collections::BTreeMap;

pub const SESSION: &str = "s-1";

/// Compile a program with runa-cc.
pub fn compile(source: &str) -> RunaBin {
    let build = Compiler::build(&SourceFile::new(Some("t.runa".to_string()), source));
    match build.runa_bin {
        Some(runa_bin) => runa_bin,
        None => panic!(
            "{source:?} does not compile: {:#?}",
            build.analysis.list_diagnostics
        ),
    }
}

/// A cookbook of three files: an entry that imports a module of a package by name and a module
/// whole; the package's module has a global, a rule, and a task that runs another of its own.
pub const COOKBOOK_MANIFEST: &str = "[cookbook]\nname = \"multi\"\nversion = \"0.1.0\"\ndescription = \"A cookbook of three files.\"\nentry = \"main.runa\"\n";
pub const COOKBOOK_MAIN: &str = "from runa import Do, Rule, Start
from optimize.diagnose import diagnose
import notes

Rule(\"Work in the project.\")


def main():
    Do(\"Prepare.\")
    diagnose(\"memory\")
    notes.write()
    Do(\"Deliver.\")


Start(main)
";
pub const COOKBOOK_DIAGNOSE: &str = "from runa import Do, Rule

threshold = \"0.8\"

Rule(\"Save every report as pre_*.\")


def diagnose(signal):
    found = signal
    Do(f\"Diagnose {signal} above {threshold}.\")
    detail(found)
    Do(\"Done diagnosing.\")


def detail(found):
    Do(f\"Look closer at {found}.\")
";
pub const COOKBOOK_NOTES: &str = "from runa import Ask, Do


def write():
    written = Ask(\"Is the report written?\")
    Do(\"Note it.\")
";

/// Compile a cookbook of files with runa-cc.
pub fn compile_cookbook(list_files: &[(&str, &str)]) -> RunaBin {
    let map_files: BTreeMap<&str, &str> = list_files.iter().copied().collect();
    let json = serde_json::json!({ "files": map_files }).to_string();
    let build = Compiler::build_cookbook(&Cookbook::from_json(&json).unwrap());
    match build.runa_bin {
        Some(runa_bin) => runa_bin,
        None => panic!(
            "the cookbook does not compile: {:#?}",
            build.unit.list_diagnostics
        ),
    }
}

/// The three-file cookbook, compiled.
pub fn multi_file_program() -> RunaBin {
    compile_cookbook(&[
        ("cookbook.toml", COOKBOOK_MANIFEST),
        ("main.runa", COOKBOOK_MAIN),
        ("optimize/diagnose.runa", COOKBOOK_DIAGNOSE),
        ("notes.runa", COOKBOOK_NOTES),
    ])
}

/// The line of a file's text a fragment is first on, from 1.
pub fn line_with(text: &str, fragment: &str) -> usize {
    text.lines()
        .position(|line| line.contains(fragment))
        .map(|index| index + 1)
        .unwrap_or_else(|| panic!("{fragment:?} is on no line"))
}

/// A run driven as hooks would drive it, every event it writes kept.
#[derive(Debug)]
pub struct Driver {
    pub machine: Machine,
    pub shell: ScriptedShell,
    pub list_log: Vec<Event>,
    pub now_ms: u64,
}

impl Driver {
    pub fn new(source: &str) -> Driver {
        Driver::with(source, None, Mode::Use, ScriptedShell::new())
    }

    pub fn on(harness: &str, source: &str) -> Driver {
        Driver::with(source, Some(harness), Mode::Use, ScriptedShell::new())
    }

    pub fn debug(source: &str) -> Driver {
        Driver::with(source, None, Mode::Debug, ScriptedShell::new())
    }

    /// A run in debug mode that stops at entry, as runa-gdb starts one.
    pub fn debug_from_entry(source: &str) -> Driver {
        Driver::started(source, None, Mode::Debug, ScriptedShell::new(), true)
    }

    /// A run of a program whose start task is given arguments at launch, or why it does not start.
    pub fn launched(source: &str, map_args: BTreeMap<String, String>) -> Result<Driver, RunError> {
        let mut shell = ScriptedShell::new();
        let options = RunOptions {
            run_id: "r1".to_string(),
            session_id: Some(SESSION.to_string()),
            cookbook: "pb".to_string(),
            project: "/project".to_string(),
            mode: Mode::Use,
            harness: None,
            model: None,
            fork: None,
            stops_on_entry: false,
            map_args,
            prompt: None,
        };
        let mut env = Env {
            shell: &mut shell,
            now_ms: 1000,
        };
        let mut machine = Machine::start(compile(source), options, &mut env)?;
        let list_log = machine.take_events();
        Ok(Driver {
            machine,
            shell,
            list_log,
            now_ms: 1000,
        })
    }

    pub fn with(source: &str, harness: Option<&str>, mode: Mode, shell: ScriptedShell) -> Driver {
        Driver::started(source, harness, mode, shell, false)
    }

    fn started(
        source: &str,
        harness: Option<&str>,
        mode: Mode,
        shell: ScriptedShell,
        stops_on_entry: bool,
    ) -> Driver {
        Driver::of_program(compile(source), harness, mode, shell, stops_on_entry)
    }

    /// A run of a compiled program, in use or debug mode.
    pub fn of_program(
        program: RunaBin,
        harness: Option<&str>,
        mode: Mode,
        shell: ScriptedShell,
        stops_on_entry: bool,
    ) -> Driver {
        let options = RunOptions {
            run_id: "r1".to_string(),
            session_id: Some(SESSION.to_string()),
            cookbook: "pb".to_string(),
            project: "/project".to_string(),
            mode,
            harness: harness.map(str::to_string),
            model: Some("claude-test".to_string()),
            fork: None,
            stops_on_entry,
            map_args: Default::default(),
            prompt: None,
        };
        Driver::of_options(program, options, shell)
    }

    /// A run of a program launched with a prompt, in use or debug mode.
    pub fn prompted(source: &str, prompt: &str, mode: Mode, stops_on_entry: bool) -> Driver {
        let options = RunOptions {
            run_id: "r1".to_string(),
            session_id: Some(SESSION.to_string()),
            cookbook: "pb".to_string(),
            project: "/project".to_string(),
            mode,
            harness: Some("claude".to_string()),
            model: None,
            fork: None,
            stops_on_entry,
            map_args: Default::default(),
            prompt: Some(prompt.to_string()),
        };
        Driver::of_options(compile(source), options, ScriptedShell::new())
    }

    fn of_options(program: RunaBin, options: RunOptions, shell: ScriptedShell) -> Driver {
        let mut shell = shell;
        let mut env = Env {
            shell: &mut shell,
            now_ms: 1000,
        };
        let mut machine = Machine::start(program, options, &mut env).unwrap();
        let list_log = machine.take_events();
        Driver {
            machine,
            shell,
            list_log,
            now_ms: 1000,
        }
    }

    pub fn apply(&mut self, input: Input) -> Result<Reply, RunError> {
        self.now_ms += 1000;
        let before = self.machine.state().clone();
        let seq = before.seq;
        let mut env = Env {
            shell: &mut self.shell,
            now_ms: self.now_ms,
        };
        let reply = self.machine.apply(input, &mut env);
        self.list_log.extend(self.machine.take_events());
        self.assert_replays(before, seq);
        reply
    }

    /// Apply an input arriving at a time, in milliseconds since the Unix epoch.
    pub fn apply_at(&mut self, now_ms: u64, input: Input) -> Result<Reply, RunError> {
        self.now_ms = now_ms - 1000;
        self.apply(input)
    }

    /// The agent ends its turn at a time; what it is handed next.
    pub fn stop_at(&mut self, now_ms: u64) -> Option<String> {
        self.apply_at(now_ms, Input::TurnEnded { tokens: None })
            .unwrap()
            .text
    }

    /// Time passes to a time; what the session's agent is handed, if anything.
    pub fn tick_at(&mut self, now_ms: u64) -> Option<String> {
        self.apply_at(now_ms, Input::Tick { job: None })
            .unwrap()
            .text
    }

    /// The run rebuilt from its whole log, and from the snapshot before the last input with the log
    /// past it, is the run as it is.
    pub fn assert_replays(&self, before: RunState, seq: u64) {
        let program = self.machine.program();
        let rebuilt = Replay::new(program, &self.list_log).rebuild().unwrap();
        assert_eq!(
            rebuilt.state(),
            self.machine.state(),
            "rebuilt from the log"
        );
        let list_tail: Vec<Event> = self
            .list_log
            .iter()
            .filter(|event| event.seq > seq)
            .cloned()
            .collect();
        let resumed = Replay::new(program, &list_tail).resume(before).unwrap();
        assert_eq!(
            resumed.state(),
            self.machine.state(),
            "resumed from a snapshot"
        );
    }

    /// The agent ends its turn; what it is handed next.
    pub fn stop(&mut self) -> Option<String> {
        self.apply(Input::TurnEnded { tokens: None }).unwrap().text
    }

    pub fn answer(&mut self, value: AnswerValue) -> Result<Reply, RunError> {
        self.answer_job(None, value)
    }

    pub fn answer_job(&mut self, job: Option<&str>, value: AnswerValue) -> Result<Reply, RunError> {
        self.apply(Input::Answer {
            job: job.map(str::to_string),
            answer: GivenAnswer {
                value,
                why: "because".to_string(),
                by: AnsweredBy::Agent,
            },
        })
    }

    pub fn yes(&mut self, yes: bool) {
        self.answer(AnswerValue::Yes(yes)).unwrap();
    }

    pub fn tool(&mut self, tool_name: &str, tool_input: serde_json::Value) {
        self.apply(Input::Tool {
            tool_name: tool_name.to_string(),
            tool_input,
            agent_id: None,
        })
        .unwrap();
    }

    pub fn prompt(&mut self, prompt: &str) -> Option<String> {
        self.apply(Input::Context {
            is_session_start: false,
            prompt: Some(prompt.to_string()),
        })
        .unwrap()
        .context
    }

    pub fn session_start(&mut self) -> Option<String> {
        self.apply(Input::Context {
            is_session_start: true,
            prompt: None,
        })
        .unwrap()
        .context
    }

    pub fn subagent(&mut self, agent_id: &str, job: Option<&str>, last_message: &str) -> Reply {
        self.apply(Input::SubagentTurnEnded(SubagentTurn {
            agent_id: agent_id.to_string(),
            job: job.map(str::to_string),
            last_message: last_message.to_string(),
        }))
        .unwrap()
    }

    pub fn command(&mut self, command: DebugCommand) -> Result<Reply, RunError> {
        self.apply(Input::Debug { command })
    }

    /// The kinds of the events written, in order.
    pub fn kinds(&self) -> Vec<String> {
        self.list_log
            .iter()
            .map(|event| {
                serde_json::to_value(&event.body).unwrap()["kind"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect()
    }

    pub fn count(&self, kind: &str) -> usize {
        self.kinds().iter().filter(|seen| *seen == kind).count()
    }

    pub fn bodies(&self) -> Vec<&EventBody> {
        self.list_log.iter().map(|event| &event.body).collect()
    }
}

/// Assert a step holds a text.
#[track_caller]
pub fn assert_step(step: Option<String>, fragment: &str) -> String {
    match step {
        Some(text) if text.contains(fragment) => text,
        other => panic!("expected a step with {fragment:?}, got {other:?}"),
    }
}

/// A directory of its own under the system's temporary directory, removed when dropped.
pub struct TempDir {
    pub path: std::path::PathBuf,
}

impl TempDir {
    pub fn new(name: &str) -> TempDir {
        let unique = format!(
            "runa-rt-test-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let path = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&path).unwrap();
        TempDir { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// A run just started, its first events not yet taken, as the command line keeps it.
pub fn started(source: &str, harness: Option<&str>) -> Machine {
    let options = RunOptions {
        run_id: "r1".to_string(),
        session_id: Some(SESSION.to_string()),
        cookbook: "pb".to_string(),
        project: "/project".to_string(),
        mode: Mode::Use,
        harness: harness.map(str::to_string),
        model: None,
        fork: None,
        stops_on_entry: false,
        map_args: Default::default(),
        prompt: None,
    };
    let mut shell = ScriptedShell::new();
    let mut env = Env {
        shell: &mut shell,
        now_ms: 1,
    };
    Machine::start(compile(source), options, &mut env).unwrap()
}

/// Apply an input to an opened run and commit it.
pub fn drive(run: &mut runa_rt_core::OpenRun, input: Input, shell: &mut ScriptedShell) -> Reply {
    let mut env = Env { shell, now_ms: 7 };
    let reply = run.machine.apply(input, &mut env).unwrap();
    run.commit().unwrap();
    reply
}
