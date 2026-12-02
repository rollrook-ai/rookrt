#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use serde_json::json;
use std::time::{Duration, Instant};

const SHORT_SLEEP: &str = r#"from runa import Do, Sleep, Start

def main():
    Do("Build it.")
    Sleep(1)
    Do("Check the deploy.")

Start(main)
"#;

#[test]
fn a_short_sleep_is_waited_out_in_the_hook_with_no_turn() {
    let rt = Rt::new("short-sleep");
    let run = rt.start(SHORT_SLEEP, "s1", &[]);
    assert_has(&rt.stop("claude", "s1"), "Build it.");
    let started = Instant::now();
    assert_has(&rt.stop("claude", "s1"), "Check the deploy.");
    assert!(started.elapsed() >= Duration::from_millis(900));
    let list_kinds = rt.kinds(&run);
    assert!(list_kinds.contains(&"sleeping".to_string()));
    assert!(list_kinds.contains(&"woke".to_string()));
    let events = rt.ok(&["events", "--run", &run]).stdout;
    assert!(!events.contains("\"what\":\"sleep\""), "{events}");
    assert!(
        rt.ok(&["replay", "--run", &run])
            .stdout
            .contains("\"matches_snapshot\": true")
    );
}

const LONG_SLEEP: &str = r#"from runa import Do, Sleep, Start

def main():
    Do("Build it.")
    Sleep(2)
    Do("Check the deploy.")

Start(main)
"#;

#[test]
fn a_sleep_longer_than_a_hook_waits_is_held_by_the_agent_with_runa_rt_wait() {
    let mut rt = Rt::new("long-sleep");
    rt.list_env
        .push(("RUNA_RT_HOOK_WAIT".to_string(), "0".to_string()));
    let run = rt.start(LONG_SLEEP, "s1", &[]);
    assert_has(&rt.stop("claude", "s1"), "Build it.");
    let held = rt.stop("claude", "s1");
    assert_has(&held, "[cookbook pb, line 5] The cookbook waits until");
    assert_has(&held, "runa-rt wait");
    let status = rt.ok(&["status", "--session", "s1"]).stdout;
    assert!(status.contains("sleeping"), "{status}");
    let started = Instant::now();
    let waited = rt.ok(&["wait", "--session", "s1"]).stdout;
    assert!(waited.contains("The time has come"), "{waited}");
    assert!(started.elapsed() >= Duration::from_millis(500));
    assert_has(&rt.stop("claude", "s1"), "Check the deploy.");
    assert!(
        rt.ok(&["replay", "--run", &run])
            .stdout
            .contains("\"matches_snapshot\": true")
    );
}

const FOREVER: &str = r#"from runa import Do, Every, Start

def main():
    Every(3600, check)
    Do("Watch the PR.")

def check():
    Do("Check CI.")

Start(main)
"#;

#[test]
fn stopping_a_run_ends_its_wait_and_its_timers() {
    let mut rt = Rt::new("stop-wait");
    rt.list_env
        .push(("RUNA_RT_HOOK_WAIT".to_string(), "0".to_string()));
    let run = rt.start(FOREVER, "s1", &[]);
    assert_has(&rt.stop("claude", "s1"), "Watch the PR.");
    assert_has(&rt.stop("claude", "s1"), "runa-rt wait");
    let ticked = rt.json(&["tick", "--session", "s1"]);
    assert!(ticked["text"].is_null());
    assert!(ticked["due_ms"].as_u64().is_some());
    let state_dir = rt.state.path.clone();
    let waiter = std::thread::spawn(move || {
        let started = Instant::now();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_runa-rt"))
            .arg("--state-dir")
            .arg(&state_dir)
            .args(["wait", "--session", "s1"])
            .env_remove("TMUX")
            .env_remove("RUNA_RT_SESSION")
            .output()
            .unwrap();
        (
            started.elapsed(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
        )
    });
    std::thread::sleep(Duration::from_millis(500));
    let stopped = rt.json(&["run", "stop", "--session", "s1"]);
    assert_eq!(stopped["status"], "stopped");
    let (elapsed, said) = waiter.join().unwrap();
    assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
    assert!(said.contains("not waiting on the clock"), "{said}");
    assert_eq!(rt.stop("claude", "s1"), None);
    let list_kinds = rt.kinds(&run);
    assert!(list_kinds.contains(&"run_stopped".to_string()));
    assert!(!list_kinds.contains(&"timer_fired".to_string()));
}

const IDLE_TIMER: &str = r#"from runa import After, Do, Start

def main():
    After(1, remind, "the notes")

def remind(what: str):
    Do(f"Write {what}.")

Start(main)
"#;

#[test]
fn an_idle_program_with_a_timer_stays_alive_and_runs_its_task_when_due() {
    let rt = Rt::new("idle-timer");
    let run = rt.start(IDLE_TIMER, "s1", &[]);
    let started = Instant::now();
    assert_has(&rt.stop("claude", "s1"), "Write the notes.");
    assert!(started.elapsed() >= Duration::from_millis(900));
    assert_eq!(rt.stop("claude", "s1"), None);
    let list_kinds = rt.kinds(&run);
    for kind in ["timer_set", "timer_fired", "finished"] {
        assert!(
            list_kinds.contains(&kind.to_string()),
            "{kind}: {list_kinds:?}"
        );
    }
    let status = rt.ok(&["status", "--session", "s1"]).stdout;
    assert!(status.contains(", done"), "{status}");
}

const WAKE: &str = "[rook] a cookbook timer is due";

/// Fire the prompt hook rook-link's wake sets off, in a harness; the context it gives the agent.
#[track_caller]
fn wake(rt: &Rt, harness: &str, session: &str) -> Option<String> {
    let payload = match harness {
        "agy" => json!({
            "hook_event_name": "PreInvocation",
            "invocationNum": 0,
            "lastUserInput": WAKE,
        }),
        _ => json!({"hook_event_name": "UserPromptSubmit", "prompt": WAKE}),
    };
    let output = rt.hook(harness, session, payload)?;
    let context = match harness {
        "agy" => &output["injectSteps"][0]["systemMessage"]["systemMessage"],
        _ => &output["hookSpecificOutput"]["additionalContext"],
    };
    Some(context.as_str().unwrap().to_string())
}

/// End the agent's turn with a Stop hook the harness kills while it waits on the clock, which
/// leaves the agent idle at its prompt with the run sleeping.
fn stop_killed_in_its_wait(rt: &Rt, session: &str) {
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_runa-rt"))
        .arg("--state-dir")
        .arg(&rt.state.path)
        .args(["hook", "claude", "Stop"])
        .env_remove("TMUX")
        .env_remove("RUNA_RT_HOOK_WAIT")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let payload = json!({"hook_event_name": "Stop", "session_id": session});
    std::io::Write::write_all(
        &mut child.stdin.take().unwrap(),
        payload.to_string().as_bytes(),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The kinds of a run's events past its start, the inputs left out.
fn kinds_past_start(rt: &Rt, run: &str) -> Vec<String> {
    rt.kinds(run)
        .into_iter()
        .filter(|kind| kind != "input")
        .skip_while(|kind| kind != "timer_set")
        .collect()
}

#[test]
fn due_lists_the_runs_waiting_on_the_clock_and_changes_nothing() {
    let rt = Rt::new("due");
    assert_eq!(rt.json(&["due"]), json!([]));
    let run = rt.start(IDLE_TIMER, "s1", &[]);
    assert_eq!(rt.json(&["due"]), json!([]));
    stop_killed_in_its_wait(&rt, "s1");
    let list_due = rt.json(&["due"]);
    assert_eq!(list_due.as_array().unwrap().len(), 1, "{list_due}");
    assert_eq!(list_due[0]["run"], run.as_str());
    assert_eq!(list_due[0]["session"], "s1");
    assert!(list_due[0]["due_ms"].as_u64().is_some());
    let before = rt.ok(&["events", "--run", &run]).stdout;
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(rt.json(&["due"]), list_due);
    assert_eq!(rt.ok(&["events", "--run", &run]).stdout, before);
    rt.ok(&["run", "stop", "--session", "s1"]);
    assert_eq!(rt.json(&["due"]), json!([]));
}

#[test]
fn the_wake_prompt_ticks_the_run_as_a_hook_waiting_would() {
    let waited = Rt::new("wake-waited");
    let waited_run = waited.start(IDLE_TIMER, "s1", &[]);
    assert_has(&waited.stop("claude", "s1"), "Write the notes.");
    for harness in ["claude", "codex", "agy"] {
        let rt = Rt::new(&format!("wake-{harness}"));
        let run = rt.start(IDLE_TIMER, "s1", &[]);
        stop_killed_in_its_wait(&rt, "s1");
        std::thread::sleep(Duration::from_millis(1000));
        let told = wake(&rt, harness, "s1");
        assert_has(&told, "Write the notes.");
        assert_eq!(
            kinds_past_start(&rt, &run),
            kinds_past_start(&waited, &waited_run),
            "{harness}"
        );
        let events = rt.ok(&["events", "--run", &run]).stdout;
        assert!(!events.contains("\"type\":\"context\""), "{events}");
        assert!(!events.contains(WAKE), "{events}");
        assert!(rt.stop(harness, "s1").is_none(), "{harness}");
        assert!(
            rt.ok(&["replay", "--run", &run])
                .stdout
                .contains("\"matches_snapshot\": true")
        );
    }
}

#[test]
fn the_wake_prompt_ends_a_held_wait_as_the_agent_ending_it_would() {
    let mut held = Rt::new("wake-held-waited");
    held.list_env
        .push(("RUNA_RT_HOOK_WAIT".to_string(), "0".to_string()));
    let held_run = held.start(IDLE_TIMER, "s1", &[]);
    assert_has(&held.stop("claude", "s1"), "runa-rt wait");
    held.ok(&["wait", "--session", "s1"]);
    assert_has(&held.stop("claude", "s1"), "Write the notes.");
    let mut rt = Rt::new("wake-held");
    rt.list_env
        .push(("RUNA_RT_HOOK_WAIT".to_string(), "0".to_string()));
    let run = rt.start(IDLE_TIMER, "s1", &[]);
    assert_has(&rt.stop("claude", "s1"), "runa-rt wait");
    assert_eq!(rt.json(&["due"])[0]["run"], run.as_str());
    std::thread::sleep(Duration::from_millis(1100));
    assert_has(&wake(&rt, "claude", "s1"), "Write the notes.");
    assert_eq!(
        kinds_past_start(&rt, &run),
        kinds_past_start(&held, &held_run)
    );
    assert!(
        rt.ok(&["replay", "--run", &run])
            .stdout
            .contains("\"matches_snapshot\": true")
    );
}

#[test]
fn a_wake_with_nothing_due_says_so_and_moves_nothing() {
    let rt = Rt::new("wake-early");
    let run = rt.start(FOREVER, "s1", &[]);
    assert_has(&rt.stop("claude", "s1"), "Watch the PR.");
    let before = rt.kinds(&run).len();
    assert_eq!(
        wake(&rt, "claude", "s1").as_deref(),
        Some("[rook] Nothing of the cookbook is for you now. End your turn.")
    );
    assert!(!rt.kinds(&run)[before..].contains(&"step_done".to_string()));
    let other = Rt::new("wake-no-run");
    assert_eq!(
        wake(&other, "codex", "s9").as_deref(),
        Some("[rook] Nothing of the cookbook is for you now. End your turn.")
    );
}

#[test]
fn a_missed_wake_is_noted_in_the_run_as_a_warning() {
    let rt = Rt::new("wake-missed");
    let run = rt.start(FOREVER, "s1", &[]);
    rt.ok(&[
        "wake-missed",
        "--run",
        &run,
        "--due-ms",
        "3600000",
        "--tries",
        "4",
    ]);
    let events = rt.ok(&["events", "--run", &run]).stdout;
    assert!(
        events.contains(
            "rook could not wake the agent for the time due at 01:00:00 UTC after 4 tries"
        ),
        "{events}"
    );
    assert!(
        rt.ok(&["replay", "--run", &run])
            .stdout
            .contains("\"matches_snapshot\": true")
    );
}
