//! The run's prompt from the command line: `run start --prompt`, `--prompt-file` (a file or
//! standard input) and `RUNA_RT_PROMPT`, the session's first prompt taken by the
//! `UserPromptSubmit` hook, and the debugger's `prompt` before the run begins.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Rt, assert_has, write};
use serde_json::{Value as Json, json};

const READS: &str = r#"from runa import Do, Start

def main():
    Do(f"Plan how to {prompt}.")
    Do("Report.")

Start(main)
"#;

fn state(rt: &Rt, run: &str) -> Json {
    let text =
        std::fs::read_to_string(rt.state.path.join("runs").join(run).join("state.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

#[test]
fn a_prompt_given_at_start_is_kept_in_the_state_and_read_by_the_program() {
    let rt = Rt::new("prompt-start");
    let run = rt.start(READS, "s1", &["--prompt", "fix issue 42"]);
    let kept = state(&rt, &run);
    assert_eq!(kept["prompt"], "fix issue 42");
    assert_eq!(kept["prompt_by"], "launch");
    let status = rt.ok(&["status", "--session", "s1"]).stdout;
    assert!(status.contains("prompt: \"fix issue 42\""), "{status}");
    let shown = rt.json(&["status", "--session", "s1", "--json"]);
    assert_eq!(shown["prompt"], "fix issue 42");
    assert_has(&rt.stop("claude", "s1"), "Plan how to fix issue 42.");
}

#[test]
fn a_long_prompt_comes_from_a_file_or_standard_input() {
    let rt = Rt::new("prompt-file");
    let long = format!("{}\nand then some", "word ".repeat(2000));
    let file = rt.path("prompt.txt");
    write(&file, &long);
    let program = rt.program(READS, "s1");
    let file_text = file.to_string_lossy().into_owned();
    let run = rt.start_compiled(&program, "s1", &["--prompt-file", &file_text]);
    assert_eq!(state(&rt, &run)["prompt"], long.as_str());
    let program = rt.program(READS, "s2");
    let project = rt.project.path.to_string_lossy().into_owned();
    let ran = rt.run(
        &[
            "run",
            "start",
            "--program",
            &program,
            "--session",
            "s2",
            "--project",
            &project,
            "--prompt-file",
            "-",
        ],
        "from standard input\n",
    );
    assert!(ran.is_ok, "{}", ran.stderr);
    let started: Json = serde_json::from_str(&ran.stdout).unwrap();
    let run = started["run"].as_str().unwrap();
    assert_eq!(state(&rt, run)["prompt"], "from standard input\n");
    let both = rt.run(
        &[
            "run",
            "start",
            "--program",
            &program,
            "--session",
            "s3",
            "--prompt",
            "a",
            "--prompt-file",
            "-",
        ],
        "",
    );
    assert!(!both.is_ok);
}

#[test]
fn the_prompt_comes_from_the_environment_when_none_is_given() {
    let mut rt = Rt::new("prompt-env");
    rt.list_env
        .push(("RUNA_RT_PROMPT".to_string(), "ship it".to_string()));
    let run = rt.start(READS, "s1", &[]);
    assert_eq!(state(&rt, &run)["prompt"], "ship it");
    let run = rt.start(READS, "s2", &["--prompt", "given wins"]);
    assert_eq!(state(&rt, &run)["prompt"], "given wins");
}

#[test]
fn the_session_s_first_prompt_becomes_the_run_s_prompt_in_the_prompt_hook() {
    let rt = Rt::new("prompt-hook");
    let run = rt.start(READS, "s1", &[]);
    assert_eq!(state(&rt, &run)["prompt"], Json::Null);
    let status = rt.ok(&["status", "--session", "s1"]).stdout;
    assert!(
        status.contains("waiting for the session's first prompt"),
        "{status}"
    );
    let output = rt
        .hook(
            "claude",
            "s1",
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "tidy the README"}),
        )
        .unwrap();
    let context = output["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(
        context.contains("Cookbook pb takes this prompt"),
        "{context}"
    );
    let kept = state(&rt, &run);
    assert_eq!(kept["prompt"], "tidy the README");
    assert_eq!(kept["prompt_by"], "first_prompt");
    assert_has(&rt.stop("claude", "s1"), "Plan how to tidy the README.");
    assert!(rt.kinds(&run).contains(&"prompt_set".to_string()));
    rt.hook(
        "codex",
        "s1",
        json!({"hook_event_name": "UserPromptSubmit", "prompt": "something else"}),
    );
    assert_eq!(state(&rt, &run)["prompt"], "tidy the README");
}

#[test]
fn the_debugger_gives_the_prompt_while_the_run_is_stopped_at_entry() {
    let mut rt = Rt::new("prompt-debug");
    rt.list_env
        .push(("RUNA_RT_MODE".to_string(), "debug".to_string()));
    let run = rt.start(READS, "s1", &[]);
    rt.list_env.clear();
    let shown = rt.json(&["debug", "--session", "s1", "prompt", "try the new parser"]);
    assert_eq!(shown["state"]["prompt"], "try the new parser");
    assert_eq!(shown["state"]["prompt_by"], "debugger");
    assert_eq!(
        rt.json(&["debug", "--session", "s1", "print", "prompt"])["value"]["value"],
        "try the new parser"
    );
    let continued = rt.json(&["debug", "--session", "s1", "continue"]);
    assert!(
        continued["instruction"]
            .as_str()
            .unwrap()
            .contains("Plan how to try the new parser.")
    );
    let late = rt.run(&["debug", "--session", "s1", "prompt", "too late"], "");
    assert!(!late.is_ok);
    assert!(
        late.stderr.contains("its prompt is fixed"),
        "{}",
        late.stderr
    );
    assert_eq!(state(&rt, &run)["prompt"], "try the new parser");
}
