#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The scenarios of MuxShots' `rook/tests/test_rook_caw.py` (`CawRunTest`), run on runa-rt. Each
//! test is named as its Python original; where runa-rt decides otherwise, the test says how, and
//! docs/hooks.md says why. The hook scenarios (`CawHookTest`) are in the runa-rt crate's
//! `tests/hooks.rs`, the debugger ones (`CawDebuggerTest`) in `tests/debugger.rs`.

mod common;
use common::*;
use runa_rt_core::{AnswerValue, Glob, JobStatus, Mode, RunStatus, ScriptedShell, Value};

const ISSUES: &str = "rule \"be brief, and leave \\\\cite\\{\\} empty\"\ntask fix\n  let issues = ask list \"Which issues are open?\"\n  for issue in issues\n    do \"Reproduce {issue}.\"\n    if ask \"Did {issue} reproduce?\"\n      do \"Fix {issue}.\"\n    else\n      do \"Note the versions for {issue}.\"\nstart fix\n";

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

#[test]
fn test_a_question_left_unanswered_is_asked_again_then_given_up() {
    let mut run = Driver::new("task t\n  if ask \"Ready?\"\n    do \"Go.\"\nstart t\n");
    assert_step(run.stop(), "Ready?");
    for _ in 0..runa_rt_core::Machine::MACHINE_REMINDERS_MAX {
        assert_step(run.stop(), "You have not answered yet");
    }
    assert_eq!(run.stop(), None);
    assert_eq!(run.machine.state().status, RunStatus::Done);
    assert_eq!(run.count("unanswered"), 1);
}

#[test]
fn test_a_task_brings_its_rules_and_its_inner_tasks_for_as_long_as_it_runs() {
    let mut run = Driver::new(
        "rule \"top\"\ntask release\n  rule \"no dirty tags\"\n  task check\n    rule \"slow tests too\"\n    do \"Run the tests.\"\n  run check\n  do \"Tag it.\"\nstart release\n",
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

const DEFERS: &str = "let stage = \"rc1\"\ntask release\n  defer do \"Delete tmp.\"\n  defer\n    if error\n      do \"Report: {error}\"\n  if not ask \"Do the tests pass?\"\n    fail \"the tests failed on {stage}\"\n  do \"Tag it.\"\ntask main\n  run release\n  if error\n    do \"The release failed: {error}\"\n  do \"Done.\"\nstart main\n";

#[test]
fn test_defers_run_last_first_as_a_task_ends_and_its_caller_reads_the_error() {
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

/// runa-cc refuses `for` over text it can see (RL0112), so the runtime error comes from a
/// parameter; `stop` is now `return`.
#[test]
fn test_an_error_or_a_stop_ends_its_task_through_its_defers() {
    let mut run = Driver::new(
        "task broken(items)\n  defer do \"Clean up after {error}.\"\n  for item in items\n    do \"{item}\"\n  do \"Never.\"\ntask stopping\n  defer do \"Clean up the stop.\"\n  if true\n    return\n  do \"Never either.\"\ntask main\n  run broken(\"not a list\")\n  run stopping\n  do \"Error now: [{error}]\"\nstart main\n",
    );
    assert_step(run.stop(), "Clean up after for walks a list");
    assert_step(run.stop(), "Clean up the stop.");
    assert_step(run.stop(), "Error now: []");
    assert_eq!(run.stop(), None);
}

const SHIP: &str = "rule \"be brief\"\ntask ship\n  task check\n    rule \"run the slow tests too\"\n    if ask \"Is the build clean?\"\n      do \"Run the tests.\"\n    return \"all pass\"\n  let job = async run check\n  do \"Write the changelog.\"\n  wait job\n  do \"Check said: {job.result} [{job.error}]\"\nstart ship\n";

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
        (JobStatus::Done, Some(Value::text("all pass")))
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
    let mut run = Driver::on("codex", SHIP);
    assert_step(run.stop(), "Is the build clean?");
    run.yes(false);
    assert_step(run.stop(), "Write the changelog.");
    assert_step(run.stop(), "Check said: all pass []");
}

#[test]
fn test_a_task_waits_for_its_subagents_before_its_defers() {
    let mut run = Driver::on(
        "claude",
        "task ship\n  defer do \"Clean up.\"\n  async run lint\n  do \"Write the changelog.\"\ntask lint\n  do \"Lint.\"\nstart ship\n",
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
/// unanswered past its reminders, the task ends on that error, and the job takes it, with the
/// subagent's last reply as its result as it returned none.
#[test]
fn test_a_subagent_that_stops_early_fails_its_job() {
    let mut run = Driver::on(
        "claude",
        "task ship\n  async run check\n  wait\ntask check\n  if ask \"Is the build clean?\"\n    do \"x\"\nstart ship\n",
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
    assert_eq!(job.error, "the question on line 5 went unanswered");
    assert_eq!(job.result, Some(Value::text("gave up")));
}

#[test]
fn test_commands_decide_and_an_edit_sets_a_handler_off() {
    let source = "on edit \"src/**\" if sh \"test -f marker\"\n  let check = sh \"echo checked; exit 3\"\n  if not check.ok\n    do \"The check said {check.out} with {check.code}.\"\ntask t\n  while sh \"test ! -f done\" max 2\n    do \"Work.\"\n    break\n  run other\n  do \"Back from the run.\"\ntask other\n  return\nstart t\n";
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
    let mut run = Driver::debug("task t\n  do \"One.\"\n  do \"Two.\"\nstart t\n");
    run.command(runa_rt_core::DebugCommand::Break {
        target: runa_rt_core::BreakTarget::Line {
            line: 3,
            file: None,
        },
    })
    .unwrap();
    assert_step(run.stop(), "One.");
    assert_eq!(run.stop(), None);
    assert_eq!(run.machine.state().status, RunStatus::Paused);
}
