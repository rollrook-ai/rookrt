#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_rt_core::{
    DataFlow, Env, EventBody, ForkChange, ForkRequest, Input, Pending, RunError, RunStatus,
    ScriptedShell, TimerStatus,
};

const SLEEPS: &str = r#"from runa import Do, Sleep, Start

def main():
    Do("Build it.")
    Sleep(30)
    Do("Check the deploy.")

Start(main)
"#;

#[test]
fn a_sleep_waits_on_the_clock_without_a_turn() {
    let mut run = Driver::new(SLEEPS);
    assert_step(run.stop_at(2000), "Build it.");
    assert_eq!(run.stop_at(3000), None);
    assert_eq!(run.machine.due_at(0), Some(33_000));
    assert_eq!(
        run.machine.state().status,
        RunStatus::Sleeping { until_ms: 33_000 }
    );
    assert_eq!(run.tick_at(20_000), None);
    assert_eq!(run.count("woke"), 0);
    assert_step(run.tick_at(33_000), "Check the deploy.");
    assert_eq!(run.count("sleeping"), 1);
    assert_eq!(run.count("woke"), 1);
    assert_eq!(run.machine.state().status, RunStatus::Waiting);
}

#[test]
fn a_turn_ending_after_the_sleep_is_over_goes_on() {
    let mut run = Driver::new(SLEEPS);
    assert_step(run.stop_at(2000), "Build it.");
    assert_eq!(run.stop_at(3000), None);
    assert_step(run.stop_at(40_000), "Check the deploy.");
}

#[test]
fn a_long_sleep_is_held_by_the_agent() {
    let mut run = Driver::new(SLEEPS);
    assert_step(run.stop_at(2000), "Build it.");
    assert_eq!(run.stop_at(3000), None);
    let held = run
        .apply_at(3500, Input::Hold { job: None })
        .unwrap()
        .text
        .unwrap();
    assert!(held.contains("[cookbook pb, line 5]"), "{held}");
    assert!(held.contains("runa-rt wait"), "{held}");
    assert!(held.contains("00:00:33 UTC, 30 seconds from now"), "{held}");
    assert!(matches!(
        run.machine.state().list_threads[0].pending,
        Some(Pending::Sleep {
            until_ms: 33_000,
            line: 5,
            ..
        })
    ));
    assert_eq!(
        run.machine.state().status,
        RunStatus::Sleeping { until_ms: 33_000 }
    );
    assert_eq!(run.stop_at(20_000), None);
    assert_eq!(run.machine.due_at(0), Some(33_000));
    assert_step(run.stop_at(34_000), "Check the deploy.");
    assert!(matches!(
        run.apply_at(35_000, Input::Hold { job: None }),
        Err(RunError::NotSleeping)
    ));
}

const AFTER: &str = r#"from runa import After, Do, Start

def main():
    After(10, remind, "the release notes")
    Do("Cut the release.")

def remind(what: str):
    Do(f"Write {what}.")

Start(main)
"#;

#[test]
fn an_after_runs_its_task_once_between_turns_then_the_run_ends() {
    let mut run = Driver::new(AFTER);
    assert_step(run.stop_at(2000), "Cut the release.");
    assert_eq!(run.machine.state().map_timers["t1"].due_ms, 12_000);
    assert_step(run.stop_at(20_000), "Write the release notes.");
    assert_eq!(run.count("timer_fired"), 1);
    assert_eq!(
        run.machine.state().map_timers["t1"].status,
        TimerStatus::Done
    );
    assert_eq!(run.stop_at(21_000), None);
    assert_eq!(run.machine.state().status, RunStatus::Done);
    assert_eq!(run.count("finished"), 1);
    let fired = run
        .list_log
        .iter()
        .find_map(|event| match &event.body {
            EventBody::TimerFired { line, due_ms, .. } => Some((*line, *due_ms)),
            _ => None,
        })
        .unwrap();
    assert_eq!(fired, (4, 12_000));
}

#[test]
fn the_run_stays_alive_while_a_timer_is_pending_and_its_task_runs_at_once() {
    let mut run = Driver::new(AFTER);
    assert_step(run.stop_at(2000), "Cut the release.");
    assert_eq!(run.stop_at(3000), None);
    assert_eq!(
        run.machine.state().status,
        RunStatus::Sleeping { until_ms: 12_000 }
    );
    assert_eq!(run.count("finished"), 0);
    assert_eq!(run.machine.due_at(0), Some(12_000));
    assert_step(run.tick_at(12_000), "Write the release notes.");
}

const EVERY: &str = r#"from runa import After, Cancel, Do, Every, Start, Timer

def main():
    poll = Every(5, check)
    After(12, stop_polling, poll)

def check():
    Do("Check CI.")

def stop_polling(poll: Timer):
    Cancel(poll)
    Cancel(poll)

Start(main)
"#;

#[test]
fn an_every_runs_until_cancelled() {
    let mut run = Driver::new(EVERY);
    assert_eq!(run.stop_at(2000), None);
    assert_eq!(run.machine.due_at(0), Some(7000));
    assert_step(run.tick_at(7000), "Check CI.");
    assert_eq!(run.stop_at(9000), None);
    assert_eq!(run.machine.due_at(0), Some(12_000));
    assert_step(run.tick_at(12_500), "Check CI.");
    assert_eq!(run.stop_at(15_000), None);
    assert_eq!(run.count("timer_fired"), 3);
    assert_eq!(run.count("timer_cancelled"), 1);
    assert_eq!(
        run.machine.state().map_timers["t1"].status,
        TimerStatus::Cancelled
    );
    assert_eq!(run.machine.state().status, RunStatus::Done);
}

const OVERLAP: &str = r#"from runa import Do, Every, Start

def main():
    Every(1, check)

def check():
    Do("Check CI.")

Start(main)
"#;

#[test]
fn a_firing_due_while_the_last_still_runs_is_skipped() {
    let mut run = Driver::new(OVERLAP);
    assert_eq!(run.stop_at(2000), None);
    assert_step(run.tick_at(3000), "Check CI.");
    run.apply_at(
        7500,
        Input::Tool {
            tool_name: "Bash".to_string(),
            tool_input: serde_json::json!({"command": "ls"}),
            agent_id: None,
        },
    )
    .unwrap();
    assert_eq!(run.count("timer_skipped"), 1);
    let timer = &run.machine.state().map_timers["t1"];
    assert_eq!((timer.firings, timer.due_ms), (1, 8000));
    assert_eq!(run.stop_at(7800), None);
    assert_step(run.tick_at(8000), "Check CI.");
    assert_eq!(run.machine.state().map_timers["t1"].firings, 2);
}

const SLEEP_AND_TIMER: &str = r#"from runa import Do, Every, Sleep, Start

def main():
    Every(2, check)
    Sleep(5)
    Do("Ship it.")

def check():
    Do("Check CI.")

Start(main)
"#;

#[test]
fn a_timer_runs_while_a_task_sleeps() {
    let mut run = Driver::new(SLEEP_AND_TIMER);
    assert_eq!(run.stop_at(2000), None);
    assert_eq!(run.machine.due_at(0), Some(4000));
    assert_step(run.tick_at(4000), "Check CI.");
    assert_eq!(run.stop_at(5000), None);
    assert_eq!(run.machine.due_at(0), Some(6000));
    assert_step(run.tick_at(7000), "Check CI.");
    assert_step(run.stop_at(7500), "Ship it.");
    assert_eq!(run.count("woke"), 1);
}

const FAILING: &str = r#"from runa import After, Fail, Start

def main():
    After(1, boom)

def boom():
    Fail("the check broke")

Start(main)
"#;

#[test]
fn a_failure_in_a_timer_task_fails_the_run() {
    let mut run = Driver::new(FAILING);
    assert_eq!(run.stop_at(2000), None);
    assert_eq!(run.tick_at(3000), None);
    assert_eq!(
        run.machine.state().status,
        RunStatus::Failed {
            error: "the check broke".to_string()
        }
    );
    assert_eq!(run.machine.due_at(0), None);
}

const BAD_SECONDS: &str = r#"from runa import Do, Every, Sleep, Start

def main(seconds: float):
    try:
        Every(seconds, check)
    except ValueError as failure:
        Do(f"every: {failure}")
    try:
        Sleep(0 - seconds)
    except ValueError as failure:
        Do(f"sleep: {failure}")

def check():
    Do("x")

Start(main)
"#;

#[test]
fn seconds_out_of_range_raise_value_error() {
    let mut list_args = std::collections::BTreeMap::new();
    list_args.insert("seconds".to_string(), "0.5".to_string());
    let mut run = Driver::launched(BAD_SECONDS, list_args).unwrap();
    assert_step(
        run.stop_at(2000),
        "every: Every runs its task at most once every 1 second, not every 0.5",
    );
    assert_step(
        run.stop_at(3000),
        "sleep: Sleep takes a number of seconds of 0 or more, not -0.5",
    );
}

#[test]
fn a_stopped_run_runs_nothing_more() {
    let mut run = Driver::new(EVERY);
    assert_eq!(run.stop_at(2000), None);
    run.apply_at(3000, Input::Stop).unwrap();
    assert_eq!(run.machine.state().status, RunStatus::Stopped);
    assert_eq!(run.machine.due_at(0), None);
    assert_eq!(run.tick_at(20_000), None);
    assert_eq!(run.stop_at(21_000), None);
    assert_eq!(run.count("timer_fired"), 0);
    assert_eq!(run.count("run_stopped"), 1);
    assert!(matches!(
        run.apply_at(22_000, Input::Stop),
        Err(RunError::Stopped)
    ));
}

#[test]
fn a_fork_replays_timer_firings_from_the_log() {
    let mut run = Driver::new(EVERY);
    assert_eq!(run.stop_at(2000), None);
    assert_step(run.tick_at(7000), "Check CI.");
    assert_eq!(run.stop_at(9000), None);
    let fired_seq = run
        .list_log
        .iter()
        .find(|event| matches!(event.body, EventBody::TimerFired { .. }))
        .unwrap()
        .seq;
    let program = run.machine.program().clone();
    let flow = DataFlow::new(&program, &run.list_log);
    let mut shell = ScriptedShell::new();
    let mut env = Env {
        shell: &mut shell,
        now_ms: 50_000,
    };
    let forked = flow
        .fork(
            &ForkRequest {
                at_seq: fired_seq,
                change: ForkChange::Nothing,
                run_id: "r1-fork".to_string(),
                session_id: None,
            },
            &mut env,
        )
        .unwrap();
    let state = forked.machine.state();
    assert_eq!(state.map_timers["t1"].firings, 1);
    assert_eq!(state.map_timers["t2"].due_ms, 14_000);
}

const JOB_SLEEPS: &str = r#"from runa import After, Async, Do, Sleep, Start, Wait

def main():
    job = Async(work)
    Wait(job)
    Do("All done.")

def work():
    After(60, remind)
    Sleep(30)
    Do("Finish the work.")

def remind():
    Do("Remind the user.")

Start(main)
"#;

#[test]
fn a_subagent_sleeps_without_losing_its_job_and_its_timer_runs_in_the_session_agent() {
    let mut run = Driver::on("claude", JOB_SLEEPS);
    assert_step(run.stop_at(2000), "Start a subagent in the background");
    assert_step(run.stop_at(3000), "Wait for the subagents running work");
    assert_eq!(run.stop_at(4000), None);
    let ready = run
        .apply_at(
            5000,
            Input::SubagentTurnEnded(runa_rt_core::SubagentTurn {
                agent_id: "a1".to_string(),
                job: Some("j1".to_string()),
                last_message: "ready".to_string(),
            }),
        )
        .unwrap();
    assert_eq!(ready.text, None);
    assert_eq!(ready.job.as_deref(), Some("j1"));
    let thread = run.machine.state().map_jobs["j1"].thread.unwrap();
    assert_eq!(run.machine.due_at(thread), Some(35_000));
    assert_eq!(
        run.machine.state().map_jobs["j1"].status,
        runa_rt_core::JobStatus::Running
    );
    let woke = run
        .apply_at(
            35_000,
            Input::Tick {
                job: Some("j1".to_string()),
            },
        )
        .unwrap();
    assert_step(woke.text, "Finish the work.");
    let timer = &run.machine.state().map_timers["t1"];
    assert_eq!(timer.due_ms, 65_000);
    assert_eq!(run.tick_at(66_000), None);
    assert_eq!(
        run.machine.state().list_threads[0].list_timers_due,
        vec!["t1".to_string()]
    );
}
