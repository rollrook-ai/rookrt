#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use rookbin::Rookbin;
use rookcc::compiler::Compiler;
use rookcc::source::SourceFile;
use rookrt_core::{
    AnswerValue, AnsweredBy, DebugCommand, Env, Event, EventBody, GivenAnswer, Input, Machine,
    Mode, Reply, RunError, RunOptions, ScriptedShell, SubagentTurn,
};

pub const SESSION: &str = "s-1";

/// Compile a program with rookcc.
pub fn compile(source: &str) -> Rookbin {
    let build = Compiler::build(&SourceFile::new(Some("t.rook".to_string()), source));
    match build.rookbin {
        Some(rookbin) => rookbin,
        None => panic!(
            "{source:?} does not compile: {:#?}",
            build.analysis.list_diagnostics
        ),
    }
}

/// A run driven as hooks would drive it, every event it writes kept.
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

    pub fn with(source: &str, harness: Option<&str>, mode: Mode, shell: ScriptedShell) -> Driver {
        let mut shell = shell;
        let options = RunOptions {
            run_id: "r1".to_string(),
            session_id: Some(SESSION.to_string()),
            playbook: "pb".to_string(),
            project: "/project".to_string(),
            mode,
            harness: harness.map(str::to_string),
            model: Some("claude-test".to_string()),
            fork: None,
        };
        let mut env = Env {
            shell: &mut shell,
            now_ms: 1000,
        };
        let mut machine = Machine::start(compile(source), options, &mut env).unwrap();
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
        let mut env = Env {
            shell: &mut self.shell,
            now_ms: self.now_ms,
        };
        let reply = self.machine.apply(input, &mut env);
        self.list_log.extend(self.machine.take_events());
        reply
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
