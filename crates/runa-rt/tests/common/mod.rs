#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use runa_bin::RunaBin;
use runa_cc::compiler::Compiler;
use runa_cc::cookbook::{Cookbook, DependencyPaths};
use runa_cc::source::SourceFile;
use serde_json::{Value as Json, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A directory of its own, removed when dropped.
pub struct TempDir {
    pub path: PathBuf,
}

impl TempDir {
    pub fn new(name: &str) -> TempDir {
        let unique = format!(
            "runa-rt-cli-{name}-{}-{}",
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

/// What a command printed and how it exited.
pub struct Ran {
    pub stdout: String,
    pub stderr: String,
    pub is_ok: bool,
}

/// runa-rt run against a state directory and a project of a test's own.
pub struct Rt {
    pub state: TempDir,
    pub project: TempDir,
    pub list_env: Vec<(String, String)>,
}

impl Rt {
    pub fn new(name: &str) -> Rt {
        Rt {
            state: TempDir::new(&format!("{name}-state")),
            project: TempDir::new(&format!("{name}-project")),
            list_env: Vec::new(),
        }
    }

    /// Compile a program into the project, for a session, and give the runa-bin's path.
    pub fn program(&self, source: &str, session: &str) -> String {
        let build = Compiler::build(&SourceFile::new(Some("pb.runa".to_string()), source));
        let runa_bin = build
            .runa_bin
            .unwrap_or_else(|| panic!("does not compile: {:#?}", build.analysis.list_diagnostics));
        let path = self.project.path.join(format!("{session}.runabin"));
        std::fs::write(&path, runa_bin.to_json().unwrap()).unwrap();
        path.to_string_lossy().into_owned()
    }

    /// Write a compiled program into the project, for a session, and give the runa-bin's path.
    pub fn compiled(&self, runa_bin: &RunaBin, session: &str) -> String {
        let path = self.project.path.join(format!("{session}.runabin"));
        std::fs::write(&path, runa_bin.to_json().unwrap()).unwrap();
        path.to_string_lossy().into_owned()
    }

    /// Compile a program into the project and start a run of it for a session.
    pub fn start(&self, source: &str, session: &str, list_extra: &[&str]) -> String {
        let program = self.program(source, session);
        self.start_compiled(&program, session, list_extra)
    }

    /// Start a run of a runa-bin for a session.
    pub fn start_compiled(&self, program: &str, session: &str, list_extra: &[&str]) -> String {
        let program = program.to_string();
        let project = self.project.path.to_string_lossy().into_owned();
        let mut list_args = vec![
            "run",
            "start",
            "--program",
            &program,
            "--session",
            session,
            "--cookbook",
            "pb",
            "--project",
            &project,
        ];
        list_args.extend_from_slice(list_extra);
        let ran = self.ok(&list_args);
        let started: Json = serde_json::from_str(&ran.stdout).unwrap();
        started["run"].as_str().unwrap().to_string()
    }

    pub fn run(&self, list_args: &[&str], stdin: &str) -> Ran {
        let mut command = Command::new(env!("CARGO_BIN_EXE_runa-rt"));
        command
            .arg("--state-dir")
            .arg(&self.state.path)
            .args(list_args)
            .env_remove("RUNA_RT_MODE")
            .env_remove("ROOK_CAW_MODE")
            .env_remove("RUNA_RT_STOP_ON_ENTRY")
            .env_remove("RUNA_RT_ARGS")
            .env_remove("RUNA_RT_PROMPT")
            .env_remove("RUNA_RT_STATE_DIR")
            .env_remove("RUNA_RT_SESSION")
            .env_remove("RUNA_RT_HOOK_WAIT")
            .env_remove("ROOK_AGENT_ID")
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, value) in &self.list_env {
            command.env(name, value);
        }
        let mut child = command.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        Ran {
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            is_ok: output.status.success(),
        }
    }

    #[track_caller]
    pub fn ok(&self, list_args: &[&str]) -> Ran {
        let ran = self.run(list_args, "");
        assert!(ran.is_ok, "runa-rt {list_args:?} failed: {}", ran.stderr);
        ran
    }

    pub fn json(&self, list_args: &[&str]) -> Json {
        serde_json::from_str(&self.ok(list_args).stdout).unwrap()
    }

    /// Fire a hook; what it printed, as JSON, or `None` for nothing.
    #[track_caller]
    pub fn hook(&self, harness: &str, session: &str, payload: Json) -> Option<Json> {
        let mut payload = payload;
        payload["session_id"] = json!(session);
        payload["cwd"] = json!(self.project.path.to_string_lossy());
        let event = payload["hook_event_name"].as_str().unwrap().to_string();
        let ran = self.run(&["hook", harness, &event], &payload.to_string());
        assert!(ran.is_ok, "the hook failed: {}", ran.stderr);
        assert_eq!(ran.stderr, "");
        if ran.stdout.is_empty() {
            None
        } else {
            Some(serde_json::from_str(&ran.stdout).unwrap())
        }
    }

    /// Fire Stop; the step it hands the agent, or `None`.
    #[track_caller]
    pub fn stop(&self, harness: &str, session: &str) -> Option<String> {
        let output = self.hook(harness, session, json!({"hook_event_name": "Stop"}))?;
        output.get("decision")?;
        assert_eq!(output["decision"], "block");
        Some(output["reason"].as_str().unwrap().to_string())
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.project.path.join(name)
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(self.state.path.join("runa-rt.log")).unwrap_or_default()
    }

    pub fn kinds(&self, run: &str) -> Vec<String> {
        self.ok(&["events", "--run", run])
            .stdout
            .lines()
            .map(|line| {
                let event: Json = serde_json::from_str(line).unwrap();
                event["kind"].as_str().unwrap().to_string()
            })
            .collect()
    }
}

#[track_caller]
pub fn assert_has(text: &Option<String>, fragment: &str) {
    match text {
        Some(text) if text.contains(fragment) => {}
        other => panic!("expected {fragment:?} in {other:?}"),
    }
}

pub fn write(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
}

/// Compile a cookbook of files held in memory.
pub fn compile_cookbook(list_files: &[(&str, &str)]) -> RunaBin {
    let map_files: std::collections::BTreeMap<&str, &str> = list_files.iter().copied().collect();
    let json = json!({ "files": map_files }).to_string();
    let build = Compiler::build_cookbook(&Cookbook::from_json(&json).unwrap());
    build.runa_bin.unwrap_or_else(|| {
        panic!(
            "the cookbook does not compile: {:#?}",
            build.unit.list_diagnostics
        )
    })
}

/// Compile a cookbook directory, its dependencies found as `runa-cc build` finds them.
pub fn compile_cookbook_dir(root: &Path) -> RunaBin {
    let paths = DependencyPaths {
        map_given: Default::default(),
        home: None,
    };
    let build = Compiler::build_cookbook(&Cookbook::from_directory(root, &paths).unwrap());
    build.runa_bin.unwrap_or_else(|| {
        panic!(
            "{} does not compile: {:#?}",
            root.display(),
            build.unit.list_diagnostics
        )
    })
}
