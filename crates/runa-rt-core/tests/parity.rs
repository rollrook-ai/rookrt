#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The scenarios of MuxShots' `rook/tests/test_rook_caw.py` (`CawRunTest`), run on runa-rt. Each
//! test is named as its Python original; where runa-rt decides otherwise, the test says how, and
//! docs/hooks.md says why. The hook scenarios (`CawHookTest`) are in the runa-rt crate's
//! `tests/hooks.rs`, the debugger ones (`CawDebuggerTest`) in `tests/debugger.rs`.

mod common;
use common::*;
use runa_rt_core::{AnswerValue, Constant, Glob, JobStatus, Mode, RunStatus, ScriptedShell};

fn text(value: &str) -> Constant {
    Constant::Str {
        value: value.to_string(),
    }
}

/// A plain string's braces are literal, so the rule's `{}` needs no escape now.
const ISSUES: &str = r#"from runa import Ask, AskList, Do, Rule, Start

Rule("be brief, and leave \\cite{} empty")

def fix():
    issues = AskList("Which issues are open?")
    for issue in issues:
        Do(f"Reproduce {issue}.")
        if Ask(f"Did {issue} reproduce?"):
            Do(f"Fix {issue}.")
        else:
            Do(f"Note the versions for {issue}.")

Start(fix)
"#;

#[test]
fn test_a_task_loops_branches_and_asks_as_it_goes() {
    let mut run = Driver::new(ISSUES);
    assert_step(run.stop(), "Which issues are open?");
    assert_step(run.stop(), "runa-rt answer --item");
    run.answer(AnswerValue::List(vec!["#1".to_string(), "#2".to_string()]))
        .unwrap();
    assert_step(run.stop(), "Reproduce #1.");
    assert_step(run.stop(), "Did #1 reproduce?");
    run.yes(true);
    assert_step(run.stop(), "Fix #1.");
    assert_step(run.stop(), "Reproduce #2.");
    assert_step(run.stop(), "Did #2 reproduce?");
    assert!(
        run.answer(AnswerValue::List(vec!["wrong".to_string()]))
            .is_err()
    );
    run.yes(false);
    assert_step(run.stop(), "Note the versions for #2.");
    assert_eq!(run.stop(), None);
    assert_eq!(run.machine.state().status, RunStatus::Done);
    let kinds = run.kinds();
    let questions: Vec<&String> = kinds
        .iter()
        .filter(|kind| ["told", "answered", "slot_written"].contains(&kind.as_str()))
        .take(4)
        .collect();
    assert_eq!(questions, ["told", "told", "answered", "slot_written"]);
    assert!(kinds.contains(&"finished".to_string()));
    assert_eq!(
        run.session_start().unwrap(),
        "Standing rules of cookbook pb:\n- be brief, and leave \\cite{} empty"
    );
}

/// A question given up on now raises a failure; uncaught in the start task, it fails the run
/// where rook-caw ended it done.
#[test]
fn test_a_question_left_unanswered_is_asked_again_then_given_up() {
    let mut run = Driver::new(
        "from runa import Ask, Do, Start\n\ndef t():\n    if Ask(\"Ready?\"):\n        Do(\"Go.\")\n\nStart(t)\n",
    );
    assert_step(run.stop(), "Ready?");
    for _ in 0..runa_rt_core::Machine::MACHINE_REMINDERS_MAX {
        assert_step(run.stop(), "You have not answered yet");
    }
    assert_eq!(run.stop(), None);
    assert_eq!(
        run.machine.state().status,
        RunStatus::Failed {
            error: "the question on line 4 went unanswered".to_string()
        }
    );
    assert_eq!(run.count("unanswered"), 1);
}

#[test]
fn test_a_task_brings_its_rules_and_its_inner_tasks_for_as_long_as_it_runs() {
    let mut run = Driver::new(
        r#"from runa import Do, Rule, Start

Rule("top")

def release():
    Rule("no dirty tags")
    def check():
        Rule("slow tests too")
        Do("Run the tests.")
    check()
    Do("Tag it.")

Start(release)
"#,
    );
    let step = assert_step(run.stop(), "Run the tests.");
    assert!(step.contains("Task release begins; until it ends, also keep to:\n- no dirty tags"));
    assert!(
        step.contains("Task release.check begins; until it ends, also keep to:\n- slow tests too")
    );
    let in_force = run.session_start().unwrap();
    assert!(in_force.contains("- top"));
    assert!(in_force.contains("While task release runs:\n- no dirty tags"));
    assert!(in_force.contains("While task release.check runs:\n- slow tests too"));
    let step = assert_step(run.stop(), "Tag it.");
    assert!(
        step.contains(
            "Task release.check has ended; these rules no longer apply:\n- slow tests too"
        )
    );
    assert!(!run.session_start().unwrap().contains("slow tests too"));
    assert_eq!(run.stop(), None);
    assert!(
        run.prompt("next")
            .unwrap()
            .contains("Task release has ended")
    );
    assert_eq!(
        run.session_start().unwrap(),
        "Standing rules of cookbook pb:\n- top"
    );
}

/// A failure now propagates, so the caller catches it where it read `error` before.
const DEFERS: &str = r#"from runa import Ask, Defer, Do, Fail, Start

stage = "rc1"

def release():
    Defer(Do, "Delete tmp.")
    @Defer
    def report():
        if error:
            Do(f"Report: {error}")
    if not Ask("Do the tests pass?"):
        Fail(f"the tests failed on {stage}")
    Do("Tag it.")

def main():
    try:
        release()
    except Failure as failure:
        Do(f"The release failed: {failure}")
    Do("Done.")

Start(main)
"#;

#[test]
fn test_defers_run_last_first_as_a_task_ends_and_its_caller_catches_the_failure() {
    let mut run = Driver::new(DEFERS);
    assert_step(run.stop(), "Do the tests pass?");
    run.yes(false);
    assert_step(run.stop(), "Report: the tests failed on rc1");
    assert_step(run.stop(), "Delete tmp.");
    assert_step(run.stop(), "The release failed: the tests failed on rc1");
    assert_step(run.stop(), "Done.");
    assert_eq!(run.stop(), None);
    let mut run = Driver::new(DEFERS);
    run.stop();
    run.yes(true);
    assert_step(run.stop(), "Tag it.");
    assert_step(run.stop(), "Delete tmp.");
    assert_step(run.stop(), "Done.");
    assert_eq!(run.stop(), None);
}

/// runa-cc refuses `for` over a value it can see is not iterable (RL0112), so the runtime error
/// comes from a parameter; `stop` is now `return`. The error now propagates, so `main` catches it,
/// and `error` is read only in a block defer.
#[test]
fn test_an_error_or_a_stop_ends_its_task_through_its_defers() {
    let mut run = Driver::new(
        r#"from runa import Defer, Do, Start

def broken(items):
    @Defer
    def tidy():
        Do(f"Clean up after {error}.")
    for item in items:
        Do(f"{item}")
    Do("Never.")

def stopping():
    @Defer
    def tidy():
        Do(f"Clean up the stop [{error}].")
    if True:
        return
    Do("Never either.")

def main():
    try:
        broken(3)
    except TypeError:
        pass
    stopping()
    Do("Main goes on.")

Start(main)
"#,
    );
    assert_step(run.stop(), "Clean up after 'int' object is not iterable.");
    assert_step(run.stop(), "Clean up the stop [].");
    assert_step(run.stop(), "Main goes on.");
    assert_eq!(run.stop(), None);
    assert_eq!(run.machine.state().status, RunStatus::Done);
}

const SHIP: &str = r#"from runa import Ask, Async, Do, Rule, Start, Wait

Rule("be brief")

def ship():
    def check() -> str:
        Rule("run the slow tests too")
        if Ask("Is the build clean?"):
            Do("Run the tests.")
        return "all pass"
    job = Async(check)
    Do("Write the changelog.")
    Wait(job)
    Do(f"Check said: {job.result} [{job.error}]")

Start(ship)
"#;

#[test]
fn test_an_async_task_runs_in_a_subagent_rook_drives_and_wait_takes_its_return() {
    let mut run = Driver::on("claude", SHIP);
    let step = assert_step(run.stop(), "Start a subagent in the background");
    assert!(step.contains("[rook job j1 of cookbook pb]"));
    assert_step(run.stop(), "Write the changelog.");
    assert_step(
        run.stop(),
        "Wait for the subagents running ship.check to finish",
    );
    assert_eq!(run.stop(), None);
    let first = run.subagent("agent-7", Some("j1"), "ready").text.unwrap();
    assert!(first.contains("Standing rules of the cookbook:\n- be brief"));
    assert!(first.contains("- run the slow tests too"));
    assert!(first.contains("runa-rt answer --job j1 yes"));
    run.answer_job(Some("j1"), AnswerValue::Yes(true)).unwrap();
    assert!(
        run.subagent("agent-7", None, "")
            .text
            .unwrap()
            .contains("Run the tests.")
    );
    assert_eq!(run.subagent("agent-7", None, "").text, None);
    let job = &run.machine.state().map_jobs["j1"];
    assert_eq!(
        (job.status, job.result.clone()),
        (JobStatus::Done, Some(text("all pass")))
    );
    assert_eq!(
        run.machine.state().map_jobs["j1"].agent_id.as_deref(),
        Some("agent-7")
    );
    assert_step(run.stop(), "Check said: all pass []");
    assert_eq!(run.stop(), None);
}

#[test]
fn test_without_subagents_an_async_task_runs_in_turn() {
    let mut run = Driver::on("other", SHIP);
    assert_step(run.stop(), "Is the build clean?");
    run.yes(false);
    assert_step(run.stop(), "Write the changelog.");
    assert_step(run.stop(), "Check said: all pass []");
}

#[test]
fn test_a_task_waits_for_its_subagents_before_its_defers() {
    let mut run = Driver::on(
        "claude",
        r#"from runa import Async, Defer, Do, Start

def ship():
    Defer(Do, "Clean up.")
    job = Async(lint)
    Do("Write the changelog.")

def lint():
    Do("Lint.")

Start(ship)
"#,
    );
    run.stop();
    assert_step(run.stop(), "Write the changelog.");
    assert_step(run.stop(), "Wait for the subagents running lint");
    assert_eq!(run.stop(), None);
    assert!(
        run.subagent("agent-8", Some("j1"), "")
            .text
            .unwrap()
            .contains("Lint.")
    );
    assert_eq!(run.subagent("agent-8", None, "").text, None);
    assert_step(run.stop(), "Clean up.");
}

/// rook-caw failed a job whose subagent ended a turn with no step for it before the task ended,
/// which its test forced with a mock. runa-rt always has a step, a question or a reminder for a
/// subagent whose task has not ended, so the job ends the way a task does: here a question goes
/// unanswered past its reminders, the task fails, and the job takes the failure. A failed job has
/// no result, the subagent's last reply included: reading its result raises the failure.
#[test]
fn test_a_subagent_that_stops_early_fails_its_job() {
    let mut run = Driver::on(
        "claude",
        r#"from runa import Ask, Async, Do, Start, Wait

def ship():
    job = Async(check)
    Wait()

def check():
    if Ask("Is the build clean?"):
        Do("x")

Start(ship)
"#,
    );
    run.stop();
    assert!(
        run.subagent("agent-9", Some("j1"), "")
            .text
            .unwrap()
            .contains("Is the build clean?")
    );
    for _ in 0..3 {
        assert!(
            run.subagent("agent-9", None, "")
                .text
                .unwrap()
                .contains("You have not answered yet")
        );
    }
    assert_eq!(run.subagent("agent-9", None, "gave up").text, None);
    let job = &run.machine.state().map_jobs["j1"];
    assert_eq!(job.error, "the question on line 8 went unanswered");
    assert_eq!(job.result, None);
    assert_eq!(
        job.failure.as_ref().map(|failure| failure.message.as_str()),
        Some("the question on line 8 went unanswered")
    );
}

#[test]
fn test_commands_decide_and_an_edit_sets_a_handler_off() {
    let source = r#"from runa import Do, MaxRounds, OnEdit, Sh, Start

@OnEdit("src/**", when=Sh("test -f marker"))
def checked():
    check = Sh("echo checked; exit 3")
    if not check.ok:
        Do(f"The check said {check.out} with {check.code}.")

def t():
    while MaxRounds(2) and Sh("test ! -f done"):
        Do("Work.")
        break
    other()
    Do("Back from the run.")

def other():
    return

Start(t)
"#;
    let shell =
        ScriptedShell::new()
            .on("test -f marker", false, "")
            .on("echo checked", false, "checked\n");
    let mut run = Driver::with(source, None, Mode::Use, shell);
    assert_step(run.stop(), "Work.");
    assert_step(run.stop(), "Back from the run.");
    assert_eq!(run.stop(), None);
    run.tool(
        "Edit",
        serde_json::json!({"file_path": "/project/src/a/b.py"}),
    );
    assert_eq!(run.stop(), None);
    run.shell = ScriptedShell::new().on("echo checked", false, "checked\n");
    run.tool(
        "Write",
        serde_json::json!({"file_path": "/project/docs/x.md"}),
    );
    assert_eq!(run.stop(), None);
    run.tool(
        "Edit",
        serde_json::json!({"file_path": "/project/src/a/b.py"}),
    );
    assert_step(run.stop(), "The check said checked\n with 1.");
    assert_eq!(run.stop(), None);
}

#[test]
fn test_globs_match_within_and_across_directories() {
    assert!(Glob::matches("src/**", "src/a/b.py", true));
    assert!(Glob::matches("src/*.py", "src/a.py", true));
    assert!(!Glob::matches("src/*.py", "src/a/b.py", true));
    assert!(Glob::matches("python3 *", "python3 scripts/x.py", false));
}

#[test]
fn test_a_breakpoint_pauses_a_debug_run() {
    let mut run = Driver::debug(
        "from runa import Do, Start\n\ndef t():\n    Do(\"One.\")\n    Do(\"Two.\")\n\nStart(t)\n",
    );
    run.command(runa_rt_core::DebugCommand::Break {
        target: runa_rt_core::BreakTarget::Line {
            line: 5,
            file: None,
        },
    })
    .unwrap();
    assert_step(run.stop(), "One.");
    assert_eq!(run.stop(), None);
    assert_eq!(run.machine.state().status, RunStatus::Paused);
}
