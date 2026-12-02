#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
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
