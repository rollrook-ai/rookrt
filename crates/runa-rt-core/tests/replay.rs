#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_rt_core::{
    AnswerValue, Constant, EventBody, Mode, Replay, ReplayError, RunStore, ScriptedShell,
    StoreError, Window,
};

const RELEASE: &str = r#"from runa import Ask, Defer, Do, Fail, Sh, Start

stage = "rc1"

def release():
    Defer(Do, "Delete tmp.")
    tests = Sh("make test")
    if not Ask("Do the tests pass?"):
        Fail(f"the tests failed on {stage}")
    Do(f"Tag it: {tests.out}")

Start(release)
"#;

fn release_run() -> Driver {
    let shell = ScriptedShell::new().on("make test", true, "ok 12\n");
    let mut run = Driver::with(RELEASE, Some("claude"), Mode::Use, shell);
    run.stop();
    run.yes(true);
    run.stop();
    run
}

#[test]
fn a_run_rebuilt_from_its_log_runs_no_command_and_equals_the_live_run() {
    let run = release_run();
    let rebuilt = Replay::new(run.machine.program(), &run.list_log)
        .rebuild()
        .unwrap();
    assert_eq!(rebuilt.state(), run.machine.state());
    assert_eq!(run.shell.list_commands.len(), 1);
}

#[test]
fn a_run_that_fails_through_its_defer_replays_to_the_same_failure() {
    let shell = ScriptedShell::new().on("make test", false, "3 failed\n");
    let mut run = Driver::with(RELEASE, Some("claude"), Mode::Use, shell);
    run.stop();
    run.yes(false);
    assert_step(run.stop(), "Delete tmp.");
    assert_eq!(run.stop(), None);
    assert_eq!(
        run.machine.state().status,
        runa_rt_core::RunStatus::Failed {
            error: "the tests failed on rc1".to_string()
        }
    );
    assert_eq!(run.count("raised"), 1);
    let rebuilt = Replay::new(run.machine.program(), &run.list_log)
        .rebuild()
        .unwrap();
    assert_eq!(rebuilt.state(), run.machine.state());
}

#[test]
fn a_log_whose_effects_were_changed_does_not_replay() {
    let run = release_run();
    let mut list_log = run.list_log.clone();
    let written = list_log
        .iter_mut()
        .find(|event| matches!(event.body, EventBody::SlotWritten { .. }))
        .unwrap();
    if let EventBody::SlotWritten { value, .. } = &mut written.body {
        *value = Constant::Str {
            value: "forged".to_string(),
        };
    }
    let error = Replay::new(run.machine.program(), &list_log)
        .rebuild()
        .err()
        .unwrap();
    assert!(matches!(error, ReplayError::Diverged { .. }), "{error}");
}

#[test]
fn a_log_replays_only_against_its_own_program() {
    let run = release_run();
    let other = compile(
        "from runa import Do, Start\n\ndef release():\n    Do(\"Other.\")\n\nStart(release)\n",
    );
    assert!(Replay::new(&other, &run.list_log).rebuild().is_err());
    let error = Replay::new(&other, &[])
        .resume(run.machine.state().clone())
        .err()
        .unwrap();
    assert!(matches!(error, ReplayError::Refused { .. }));
    assert!(matches!(
        Replay::new(&other, &[]).rebuild().err().unwrap(),
        ReplayError::NoStart
    ));
}

#[test]
fn a_replay_to_a_point_stops_just_after_the_event() {
    let run = release_run();
    let answered = run
        .list_log
        .iter()
        .find(|event| matches!(event.body, EventBody::Answered { .. }))
        .unwrap()
        .seq;
    let at = Replay::new(run.machine.program(), &run.list_log)
        .rebuild_to(Some(answered))
        .unwrap();
    assert_eq!(at.state().seq, answered);
    let sh = run
        .list_log
        .iter()
        .find(|event| matches!(event.body, EventBody::Sh { .. }))
        .unwrap()
        .seq;
    let at_sh = Replay::new(run.machine.program(), &run.list_log)
        .rebuild_to(Some(sh))
        .unwrap();
    let frame = &at_sh.state().list_threads[0].list_stack[0];
    assert!(
        frame
            .memory
            .list_slots
            .iter()
            .any(|slot| matches!(slot, Some(runa_eval::Value::ShResult { .. })))
    );
    assert!(at_sh.state().list_threads[0].pending.is_none());
}

#[test]
fn the_store_keeps_a_run_and_opens_it_from_its_snapshot_or_its_log_alone() {
    let dir = TempDir::new("store");
    let store = RunStore::new(&dir.path);
    drop(store.create(started(RELEASE, Some("claude"))).unwrap());
    assert_eq!(
        store.run_of_session(SESSION).unwrap(),
        Some("r1".to_string())
    );
    let mut shell = ScriptedShell::new().on("make test", true, "ok\n");
    for input in [
        runa_rt_core::Input::TurnEnded { tokens: None },
        runa_rt_core::Input::Answer {
            job: None,
            answer: runa_rt_core::GivenAnswer {
                value: AnswerValue::Yes(true),
                why: "green".to_string(),
                by: runa_rt_core::AnsweredBy::Agent,
            },
        },
        runa_rt_core::Input::TurnEnded { tokens: None },
    ] {
        let mut opened = store.open("r1").unwrap();
        drive(&mut opened, input, &mut shell);
    }
    let opened = store.open("r1").unwrap();
    let list_log = store.events("r1").unwrap();
    assert_eq!(opened.list_log, list_log);
    let rebuilt = Replay::new(opened.machine.program(), &list_log)
        .rebuild()
        .unwrap();
    assert_eq!(opened.machine.state(), rebuilt.state());
    assert_eq!(shell.list_commands.len(), 1);
    drop(opened);
    std::fs::remove_file(store.run_dir("r1").join(RunStore::STORE_STATE_FILE)).unwrap();
    assert_eq!(store.open("r1").unwrap().machine.state(), rebuilt.state());
    assert_eq!(store.list_runs().unwrap(), vec!["r1".to_string()]);
    assert!(matches!(
        store.open("nope").err().unwrap(),
        StoreError::NoRun { .. }
    ));
    assert_eq!(store.fresh_run_id("r1"), "r1-2");
    assert_eq!(RunStore::key_of("a/b c"), "a_b_c");
}

#[test]
fn a_snapshot_behind_the_log_is_brought_up_to_it_and_a_torn_last_line_is_left_out() {
    let dir = TempDir::new("tail");
    let store = RunStore::new(&dir.path);
    drop(store.create(started(RELEASE, Some("claude"))).unwrap());
    let state_path = store.run_dir("r1").join(RunStore::STORE_STATE_FILE);
    let early_state = std::fs::read_to_string(&state_path).unwrap();
    let mut shell = ScriptedShell::new();
    let mut opened = store.open("r1").unwrap();
    drive(
        &mut opened,
        runa_rt_core::Input::TurnEnded { tokens: None },
        &mut shell,
    );
    let live = opened.machine.state().clone();
    drop(opened);
    let log_path = store.run_dir("r1").join(RunStore::STORE_LOG_FILE);
    let text = std::fs::read_to_string(&log_path).unwrap();
    std::fs::write(&log_path, format!("{text}{{\"seq\": 99, \"at_ms")).unwrap();
    std::fs::write(&state_path, early_state).unwrap();
    let mut opened = store.open("r1").unwrap();
    assert_eq!(opened.machine.state(), &live);
    assert_eq!(opened.list_log.last().unwrap().seq, live.seq);
    assert_eq!(std::fs::read_to_string(&log_path).unwrap(), text);
    drive(
        &mut opened,
        runa_rt_core::Input::TurnEnded { tokens: None },
        &mut shell,
    );
    drop(opened);
    assert!(store.open("r1").is_ok());
}

#[test]
fn a_run_that_found_windows_replays_with_the_windows_it_found() {
    let source = "from runa import Do, GetWindows, Start\n\ndef main():\n    windows = GetWindows(\"Safari\")\n    Do(f\"Read {windows[0].title}\")\n\nStart(main)\n";
    let shell = ScriptedShell::new().with_windows(vec![vec![Window {
        id: "7".to_string(),
        app: "Safari".to_string(),
        title: "Docs".to_string(),
    }]]);
    let mut run = Driver::with(source, Some("claude"), Mode::Use, shell);
    assert_step(run.stop(), "Read Docs");
    assert_eq!(run.count("windows_found"), 1);
    let rebuilt = Replay::new(run.machine.program(), &run.list_log)
        .rebuild()
        .unwrap();
    assert_eq!(rebuilt.state(), run.machine.state());
}
