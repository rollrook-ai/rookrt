#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_rt_core::{
    AnswerValue, EventBody, JobStatus, Mode, RunError, RunStatus, ScriptedShell, ToldKind, Value,
};

#[test]
fn do_hands_one_step_per_turn_with_its_line_and_variables_filled() {
    let mut run = Driver::new(
        "let repo = \"web\"\ntask t\n  let v = \"2.4\"\n  do \"Tag {repo} as {v}.\"\n  do \"Push.\"\nstart t\n",
    );
    let step = assert_step(run.stop(), "[cookbook pb, line 4] Tag web as 2.4.");
    assert!(
        step.ends_with(
            "When this is done, end your turn; rook hands you the cookbook's next step."
        )
    );
    assert_eq!(run.machine.state().status, RunStatus::Waiting);
    assert_step(run.stop(), "Push.");
    assert_eq!(run.stop(), None);
    assert_eq!(run.machine.state().status, RunStatus::Done);
    assert_eq!(run.count("step_done"), 2);
}

#[test]
fn ask_takes_yes_list_and_text_answers_of_its_form_only() {
    let mut run = Driver::new(
        "task t\n  let ok = ask \"Ready?\"\n  let files = ask list \"Which files?\"\n  let name = ask text \"Name?\"\n  do \"{ok} {files} {name}\"\nstart t\n",
    );
    let question = assert_step(
        run.stop(),
        "Judge this, from what you know and can check now: Ready?",
    );
    assert!(question.contains("runa-rt answer yes --why"));
    assert_eq!(
        run.answer(AnswerValue::Text("x".to_string())).unwrap_err(),
        RunError::WrongForm {
            wanted: "yes or no".to_string(),
            hint: "runa-rt answer yes --why \"<your reason>\"  (or: runa-rt answer no --why \"<your reason>\")".to_string(),
        }
    );
    run.yes(false);
    let list = assert_step(run.stop(), "runa-rt answer --item");
    assert!(list.contains("List these, from what you know and can check now: Which files?"));
    run.answer(AnswerValue::List(vec![
        "a.rs".to_string(),
        "b.rs".to_string(),
    ]))
    .unwrap();
    let text = assert_step(run.stop(), "--text");
    assert!(text.contains("Answer this, from what you know and can check now: Name?"));
    run.answer(AnswerValue::Text("rook".to_string())).unwrap();
    assert_step(run.stop(), "no a.rs, b.rs rook");
    assert_eq!(
        run.answer(AnswerValue::Yes(true)).unwrap_err(),
        RunError::NotWaitingOnAnswer
    );
}

#[test]
fn a_later_answer_before_the_turn_ends_replaces_an_earlier_one() {
    let mut run = Driver::new("task t\n  if ask \"Ready?\"\n    do \"Go.\"\nstart t\n");
    run.stop();
    run.yes(false);
    run.yes(true);
    assert_step(run.stop(), "Go.");
}

#[test]
fn an_unanswered_question_is_asked_three_times_more_then_its_frame_ends_through_its_defers() {
    let mut run = Driver::new(
        "task t\n  defer do \"Clean up after {error}.\"\n  if ask \"Ready?\"\n    do \"Go.\"\nstart t\n",
    );
    assert_step(run.stop(), "Ready?");
    for _ in 0..3 {
        assert_step(run.stop(), "You have not answered yet. ");
    }
    assert_step(
        run.stop(),
        "Clean up after the question on line 3 went unanswered.",
    );
    assert_eq!(run.stop(), None);
    assert_eq!(run.count("unanswered"), 1);
    assert_eq!(run.machine.state().status, RunStatus::Done);
}

#[test]
fn sh_runs_without_the_agent_and_keeps_ok_out_and_code() {
    let shell = ScriptedShell::new().on("make test", false, "2 failed\n");
    let mut run = Driver::with(
        "task t\n  let tests = sh \"make test\"\n  if not tests.ok\n    do \"Fix: {tests.out} ({tests.code}) {tests}\"\nstart t\n",
        None,
        Mode::Use,
        shell,
    );
    assert_step(run.stop(), "Fix: 2 failed\n (1) 2 failed\n");
    assert_eq!(run.shell.list_commands, vec!["make test".to_string()]);
    assert!(run.bodies().iter().any(|body| matches!(body, EventBody::Sh { command, result } if command == "make test" && !result.ok)));
}

#[test]
fn sh_conditions_and_contains_test_what_a_command_printed() {
    let shell = ScriptedShell::new().on("git status", true, "On branch main\n");
    let mut run = Driver::with(
        "task t\n  if sh \"git status\" contains \"main\"\n    do \"On main.\"\n  if sh \"false-ish\"\n    do \"Exited 0.\"\nstart t\n",
        None,
        Mode::Use,
        shell,
    );
    assert_step(run.stop(), "On main.");
    assert_step(run.stop(), "Exited 0.");
}

#[test]
fn if_elif_else_takes_the_first_branch_that_holds() {
    let source = "task t(v)\n  if v == \"a\"\n    do \"A\"\n  elif v contains \"b\"\n    do \"B\"\n  else\n    do \"C\"\ntask main\n  run t(\"a\")\n  run t(\"xbx\")\n  run t(\"z\")\nstart main\n";
    let mut run = Driver::new(source);
    assert_step(run.stop(), "] A\n");
    assert_step(run.stop(), "] B\n");
    assert_step(run.stop(), "] C\n");
    assert!(run.count("branch") >= 4);
}

#[test]
fn is_empty_not_and_or_combine_conditions() {
    let mut run = Driver::new(
        "task t\n  let none = []\n  let some = [\"x\"]\n  if none is empty and not some is empty\n    do \"One.\"\n  if false or some\n    do \"Two.\"\n  if true and false\n    do \"Never.\"\nstart t\n",
    );
    assert_step(run.stop(), "One.");
    assert_step(run.stop(), "Two.");
    assert_eq!(run.stop(), None);
}

#[test]
fn for_walks_a_list_with_each_item_and_records_its_rounds() {
    let mut run = Driver::new(
        "task t\n  for branch in [\"api\", \"web\"]\n    do \"Review {branch}.\"\n  do \"Done.\"\nstart t\n",
    );
    assert_step(run.stop(), "Review api.");
    assert_step(run.stop(), "Review web.");
    assert_step(run.stop(), "Done.");
    let list_rounds: Vec<(usize, Option<String>)> = run
        .bodies()
        .iter()
        .filter_map(|body| match body {
            EventBody::LoopRound { round, item } => Some((*round, item.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        list_rounds,
        vec![
            (1, Some("api".to_string())),
            (2, Some("web".to_string())),
            (0, None)
        ]
    );
}

#[test]
fn for_over_a_parameter_that_is_not_a_list_ends_the_task_on_an_error() {
    let mut run = Driver::new(
        "task walk(items)\n  for item in items\n    do \"{item}\"\ntask main\n  run walk(\"not a list\")\n  do \"Error: {error}\"\nstart main\n",
    );
    assert_step(run.stop(), "Error: for walks a list, and this is text");
}

#[test]
fn while_runs_while_its_condition_holds_up_to_its_max() {
    let mut run = Driver::new(
        "task t\n  while ask \"Failing?\" max 2\n    do \"Fix one.\"\n  do \"Out.\"\nstart t\n",
    );
    assert_step(run.stop(), "Failing?");
    run.yes(true);
    assert_step(run.stop(), "Fix one.");
    assert_step(run.stop(), "Failing?");
    run.yes(true);
    assert_step(run.stop(), "Fix one.");
    assert_step(run.stop(), "Out.");
}

#[test]
fn break_and_continue_leave_or_restart_the_innermost_loop() {
    let mut run = Driver::new(
        "task t\n  for x in [\"a\", \"skip\", \"b\", \"stop\", \"c\"]\n    if x == \"skip\"\n      continue\n    if x == \"stop\"\n      break\n    do \"{x}\"\n  do \"end\"\nstart t\n",
    );
    assert_step(run.stop(), "] a\n");
    assert_step(run.stop(), "] b\n");
    assert_step(run.stop(), "] end\n");
}

#[test]
fn run_passes_arguments_and_brings_back_any_kind_of_value() {
    let mut run = Driver::new(
        "task release\n  let notes = run changelog(\"2.4\")\n  let files = run names()\n  let none = run nothing()\n  do \"Tag with {notes}; {files}; [{none}]\"\ntask changelog(version)\n  let notes = ask text \"What changed in {version}?\"\n  return notes\ntask names\n  return [\"a\", \"b\"]\ntask nothing\n  return\nstart release\n",
    );
    assert_step(run.stop(), "What changed in 2.4?");
    run.answer(AnswerValue::Text("fixes".to_string())).unwrap();
    assert_step(run.stop(), "Tag with fixes; a, b; []");
    assert!(run.bodies().iter().any(|body| matches!(
        body,
        EventBody::SlotWritten { name: Some(name), value: Value::List { .. }, .. } if name == "files"
    )));
}

#[test]
fn fail_ends_only_its_task_and_its_caller_reads_the_error() {
    let mut run = Driver::new(
        "task check\n  fail \"tests broke\"\ntask main\n  run check\n  if error\n    do \"Failed: {error}\"\n  run fine\n  do \"Now [{error}]\"\ntask fine\n  do \"Fine.\"\nstart main\n",
    );
    assert_step(run.stop(), "Failed: tests broke");
    assert_step(run.stop(), "Fine.");
    assert_step(run.stop(), "Now []");
}

#[test]
fn warn_notes_a_warning_for_the_user_and_carries_on() {
    let mut run = Driver::new("task t\n  warn \"tests were skipped\"\n  do \"Tag.\"\nstart t\n");
    let reply = run
        .apply(runa_rt_core::Input::TurnEnded { tokens: None })
        .unwrap();
    assert_eq!(reply.list_warnings, vec!["tests were skipped".to_string()]);
    assert!(reply.text.unwrap().contains("Tag."));
    assert_eq!(run.count("warned"), 1);
}

#[test]
fn defers_run_last_kept_first_with_their_captured_values_however_the_task_ends() {
    let mut run = Driver::new(
        "task t\n  defer do \"Tell the user.\"\n  for b in [\"x\", \"y\"]\n    defer do \"Delete {b}.\"\n  if ask \"Go on?\"\n    return\n  do \"Never.\"\nstart t\n",
    );
    assert_step(run.stop(), "Go on?");
    run.yes(true);
    assert_step(run.stop(), "Delete y.");
    assert_step(run.stop(), "Delete x.");
    assert_step(run.stop(), "Tell the user.");
    assert_eq!(run.stop(), None);
    assert_eq!(run.count("defer_kept"), 3);
    assert_eq!(run.count("defer_run"), 3);
}

#[test]
fn a_defer_that_errs_is_left_for_the_next_one() {
    let mut run = Driver::new(
        "task walk(items)\n  defer do \"Second.\"\n  defer\n    for x in items\n      do \"{x}\"\n    do \"Never.\"\n  do \"Body.\"\ntask main\n  run walk(\"text\")\nstart main\n",
    );
    assert_step(run.stop(), "Body.");
    assert_step(run.stop(), "Second.");
    assert_eq!(run.stop(), None);
    assert_eq!(run.count("runtime_error"), 1);
}

#[test]
fn a_task_brings_its_rules_for_as_long_as_it_runs() {
    let mut run = Driver::new(
        "rule \"top\"\ntask release\n  rule \"no dirty tags\"\n  task check\n    rule \"slow tests too\"\n    do \"Run the tests.\"\n  run check\n  do \"Tag it.\"\nstart release\n",
    );
    let step = assert_step(run.stop(), "Run the tests.");
    assert!(step.contains("Task release begins; until it ends, also keep to:\n- no dirty tags"));
    assert!(
        step.contains("Task release.check begins; until it ends, also keep to:\n- slow tests too")
    );
    let step = assert_step(run.stop(), "Tag it.");
    assert!(
        step.contains(
            "Task release.check has ended; these rules no longer apply:\n- slow tests too"
        )
    );
    assert_eq!(run.stop(), None);
    let context = run.session_start().unwrap();
    assert_eq!(context, "Standing rules of cookbook pb:\n- top");
}

#[test]
fn rules_come_once_with_the_first_prompt_and_again_as_the_session_starts_over() {
    let mut run = Driver::new(
        "let who = \"brief\"\nrule \"be {who}, model {agent.model}\"\ntask t\n  do \"x\"\nstart t\n",
    );
    let context = run.prompt("go").unwrap();
    assert!(
        context.starts_with("Standing rules of cookbook pb:\n- be brief, model claude-test\n\n"),
        "{context}"
    );
    assert!(
        context.contains("Cookbook pb takes this prompt"),
        "{context}"
    );
    assert_eq!(run.prompt("again"), None);
    assert!(run.session_start().unwrap().contains("- be brief"));
    assert_eq!(run.count("told"), 3);
}

#[test]
fn an_edit_sets_off_a_matching_handler_whose_condition_holds() {
    let shell = ScriptedShell::new().on("test -f marker", false, "");
    let mut run = Driver::with(
        "on edit \"src/**\" if sh \"test -f marker\"\n  do \"Edited {subject}.\"\non command \"cargo *\"\n  do \"Ran {subject}.\"\n",
        None,
        Mode::Use,
        shell,
    );
    assert_eq!(run.stop(), None);
    run.tool(
        "Edit",
        serde_json::json!({"file_path": "/project/src/a/b.rs"}),
    );
    assert_eq!(run.stop(), None);
    assert_eq!(run.count("handler_declined"), 1);
    run.shell = ScriptedShell::new();
    run.tool(
        "Write",
        serde_json::json!({"file_path": "/project/docs/x.md"}),
    );
    assert_eq!(run.stop(), None);
    run.tool(
        "Edit",
        serde_json::json!({"file_path": "/project/src/a/b.rs"}),
    );
    assert_step(run.stop(), "Edited src/a/b.rs.");
    run.tool("Bash", serde_json::json!({"command": "cargo test"}));
    assert_step(run.stop(), "Ran cargo test.");
    run.tool(
        "exec_command",
        serde_json::json!({"cmd": ["cargo", "build"]}),
    );
    assert_step(run.stop(), "Ran cargo build.");
}

#[test]
fn an_apply_patch_sets_off_a_handler_for_each_file_it_touches() {
    let mut run = Driver::new("on edit \"*.md\"\n  do \"Docs changed: {subject}.\"\n");
    run.tool(
        "apply_patch",
        serde_json::json!({"input": "*** Begin Patch\n*** Update File: README.md\n@@\n-a\n+b\n*** End Patch"}),
    );
    assert_step(run.stop(), "Docs changed: README.md.");
}

#[test]
fn a_patch_of_two_files_runs_the_handler_once_for_each_in_order() {
    let mut run = Driver::new("on edit \"src/*.py\"\n  do \"Edited {subject}.\"\n");
    run.tool(
        "apply_patch",
        serde_json::json!({"command": "*** Begin Patch\n*** Update File: src/a.py\n@@\n-x\n+y\n*** Add File: src/b.py\n+z\n*** End Patch\n"}),
    );
    assert_step(run.stop(), "Edited src/a.py.");
    assert_step(run.stop(), "Edited src/b.py.");
    assert_eq!(run.stop(), None);
}

#[test]
fn the_same_subject_waiting_already_is_not_queued_again() {
    let mut run = Driver::new("on edit \"*.rs\"\n  do \"Check {subject}.\"\n");
    run.tool("Edit", serde_json::json!({"file_path": "/project/a.rs"}));
    run.tool("Edit", serde_json::json!({"file_path": "/project/a.rs"}));
    run.tool("Edit", serde_json::json!({"file_path": "/project/b.rs"}));
    assert_step(run.stop(), "Check a.rs.");
    assert_step(run.stop(), "Check b.rs.");
    assert_eq!(run.stop(), None);
    assert_eq!(run.count("handler_queued"), 2);
}

#[test]
fn a_patch_run_through_codex_shell_is_an_edit_not_a_command() {
    let mut run = Driver::on(
        "codex",
        "on edit \"src/**\"\n  do \"Edited {subject}.\"\non command \"*\"\n  do \"Ran a command.\"\n",
    );
    run.tool(
        "shell",
        serde_json::json!({"command": ["apply_patch", "*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-a\n+b\n*** End Patch\n"], "workdir": "/project"}),
    );
    assert_step(run.stop(), "Edited src/lib.rs.");
    assert_eq!(run.stop(), None);
    run.tool(
        "exec_command",
        serde_json::json!({"cmd": "apply_patch <<'EOF'\n*** Begin Patch\n*** Delete File: /project/src/old.rs\n*** End Patch\nEOF\n"}),
    );
    assert_step(run.stop(), "Edited src/old.rs.");
    assert_eq!(run.stop(), None);
    run.tool(
        "shell",
        serde_json::json!({"command": ["bash", "-lc", "grep -n 'apply_patch' notes.txt"]}),
    );
    assert_step(run.stop(), "Ran a command.");
    assert_eq!(run.count("handler_queued"), 3);
}

#[test]
fn a_handler_runs_before_the_task_goes_on_then_the_task_goes_on() {
    let mut run = Driver::new(
        "on edit \"*.rs\"\n  do \"Check {subject}.\"\ntask t\n  do \"One.\"\n  do \"Two.\"\nstart t\n",
    );
    assert_step(run.stop(), "One.");
    run.tool("Edit", serde_json::json!({"file_path": "/project/a.rs"}));
    assert_step(run.stop(), "Check a.rs.");
    assert_step(run.stop(), "Two.");
}

#[test]
fn prompt_start_and_idle_handlers_fire_as_their_events_happen() {
    let mut run = Driver::new(
        "on start\n  do \"Started.\"\non prompt \"deploy\"\n  do \"Deploying: {subject}\"\non idle\n  do \"Idle.\"\ntask t\n  do \"Task.\"\nstart t\n",
    );
    assert_step(run.stop(), "Started.");
    assert_step(run.stop(), "Task.");
    assert_step(run.stop(), "Idle.");
    assert_eq!(run.stop(), None);
    assert_eq!(run.stop(), None);
    run.prompt("please deploy now");
    assert_step(run.stop(), "Deploying: please deploy now");
    assert_step(run.stop(), "Idle.");
    run.prompt("nothing here");
    assert_step(run.stop(), "Idle.");
}

#[test]
fn a_handler_set_off_twice_before_it_runs_runs_once_for_each() {
    let mut run = Driver::new("on command \"*\"\n  do \"Ran {subject}.\"\n");
    run.tool("Bash", serde_json::json!({"command": "ls"}));
    run.tool("Bash", serde_json::json!({"command": "pwd"}));
    run.tool("Bash", serde_json::json!({"command": "ls"}));
    assert_step(run.stop(), "Ran ls.");
    assert_step(run.stop(), "Ran pwd.");
    assert_eq!(run.stop(), None);
}

#[test]
fn handlers_due_together_run_one_after_another_in_order() {
    let mut run = Driver::new(
        "on start\n  do \"First.\"\non start\n  do \"Second.\"\ntask t\n  do \"Task.\"\nstart t\n",
    );
    assert_step(run.stop(), "First.");
    assert_step(run.stop(), "Second.");
    assert_step(run.stop(), "Task.");
}

#[test]
fn agent_facts_come_from_the_harness() {
    let mut run = Driver::on(
        "codex",
        "task t\n  if agent.model contains \"claude\"\n    do \"Claude on {agent.harness}.\"\nstart t\n",
    );
    assert_step(run.stop(), "Claude on codex.");
}

#[test]
fn too_many_instructions_without_a_step_fails_the_run() {
    let mut run = Driver::new("task t\n  while true max 5000\n    let x = \"y\"\nstart t\n");
    assert_eq!(run.stop(), None);
    assert!(matches!(
        run.machine.state().status,
        RunStatus::Failed { .. }
    ));
    assert_eq!(run.count("run_failed"), 1);
    assert_eq!(run.stop(), None);
}

const SHIP: &str = "rule \"be brief\"\ntask ship\n  task check\n    rule \"run the slow tests too\"\n    if ask \"Is the build clean?\"\n      do \"Run the tests.\"\n    return \"all pass\"\n  let job = async run check\n  do \"Write the changelog.\"\n  wait job\n  do \"Check said: {job.result} [{job.error}]\"\nstart ship\n";

#[test]
fn an_async_task_runs_in_a_subagent_and_wait_takes_its_return() {
    let mut run = Driver::on("claude", SHIP);
    let step = assert_step(run.stop(), "Start a subagent in the background");
    assert!(step.contains("[rook job j1 of cookbook pb]"));
    assert_eq!(
        runa_rt_core::Machine::job_in_prompt(&step),
        Some("j1".to_string())
    );
    assert_step(run.stop(), "Write the changelog.");
    assert_step(
        run.stop(),
        "Wait for the subagents running ship.check to finish",
    );
    assert_eq!(run.stop(), None);
    assert_eq!(run.subagent("agent-7", None, "ready").text, None);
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
    assert_eq!(run.subagent("agent-7", None, "done").text, None);
    let job = &run.machine.state().map_jobs["j1"];
    assert_eq!(
        (job.status, job.result.clone()),
        (JobStatus::Done, Some(Value::text("all pass")))
    );
    assert_step(run.stop(), "Check said: all pass []");
    assert_eq!(run.stop(), None);
}

#[test]
fn without_subagents_an_async_task_runs_in_turn() {
    let mut run = Driver::on("codex", SHIP);
    assert_step(run.stop(), "Is the build clean?");
    run.yes(false);
    assert_step(run.stop(), "Write the changelog.");
    assert_step(run.stop(), "Check said: all pass []");
}

#[test]
fn a_task_waits_for_its_subagents_before_its_defers() {
    let mut run = Driver::on(
        "claude",
        "task ship\n  defer do \"Clean up.\"\n  async run lint\n  do \"Write the changelog.\"\ntask lint\n  do \"Lint.\"\nstart ship\n",
    );
    run.stop();
    assert_step(run.stop(), "Write the changelog.");
    assert_step(run.stop(), "Wait for the subagents running lint");
    assert_eq!(run.stop(), None);
    assert!(
        run.subagent("a8", Some("j1"), "")
            .text
            .unwrap()
            .contains("Lint.")
    );
    assert_eq!(run.subagent("a8", None, "linted").text, None);
    assert_eq!(
        run.machine.state().map_jobs["j1"].result,
        Some(Value::text("linted"))
    );
    assert_step(run.stop(), "Clean up.");
}

#[test]
fn a_subagent_that_stops_before_its_task_ends_fails_its_job() {
    let mut run = Driver::on("claude", SHIP);
    run.stop();
    assert!(
        run.subagent("a9", Some("j1"), "")
            .text
            .unwrap()
            .contains("Is the build clean?")
    );
    for _ in 0..4 {
        run.subagent("a9", None, "");
    }
    let job = &run.machine.state().map_jobs["j1"];
    assert_eq!(job.status, JobStatus::Done);
    assert_eq!(job.error, "the question on line 5 went unanswered");
}

#[test]
fn a_subagent_keeps_its_job_while_the_job_has_a_step_for_it() {
    let mut run = Driver::on(
        "claude",
        "task t\n  async run w\n  wait\ntask w\n  wait\n  do \"W.\"\nstart t\n",
    );
    run.stop();
    let reply = run.subagent("a1", Some("j1"), "");
    assert!(reply.text.unwrap().contains("W."));
    assert_eq!(
        run.machine.state().map_jobs["j1"].status,
        JobStatus::Running
    );
}

#[test]
fn a_subagent_tool_call_sets_off_handlers_in_its_own_job() {
    let mut run = Driver::on(
        "claude",
        "on edit \"*.rs\"\n  do \"Check {subject}.\"\ntask t\n  async run w\n  do \"Main.\"\ntask w\n  do \"W1.\"\n  do \"W2.\"\nstart t\n",
    );
    run.stop();
    assert!(
        run.subagent("a1", Some("j1"), "")
            .text
            .unwrap()
            .contains("W1.")
    );
    run.apply(runa_rt_core::Input::Tool {
        tool_name: "Edit".to_string(),
        tool_input: serde_json::json!({"file_path": "/project/x.rs"}),
        agent_id: Some("a1".to_string()),
    })
    .unwrap();
    assert!(
        run.subagent("a1", None, "")
            .text
            .unwrap()
            .contains("Check x.rs.")
    );
    assert!(run.subagent("a1", None, "").text.unwrap().contains("W2."));
    assert_step(run.stop(), "Main.");
}

#[test]
fn a_job_read_with_no_field_is_its_result_and_its_error_is_why_it_failed() {
    let mut run = Driver::on(
        "codex",
        "task t\n  let j = async run bad()\n  wait j\n  if j.error\n    do \"Bad: {j.error}; result [{j}]\"\ntask bad\n  fail \"nope\"\nstart t\n",
    );
    assert_step(run.stop(), "Bad: nope; result []");
}

#[test]
fn every_event_carries_its_place_and_a_gapless_sequence() {
    let mut run = Driver::new("task t\n  let v = \"1\"\n  do \"{v}\"\nstart t\n");
    run.stop();
    for (index, event) in run.list_log.iter().enumerate() {
        assert_eq!(event.seq, u64::try_from(index + 1).unwrap());
    }
    let told = run
        .list_log
        .iter()
        .find(|event| {
            matches!(
                event.body,
                EventBody::Told {
                    what: ToldKind::Step,
                    ..
                }
            )
        })
        .unwrap();
    assert_eq!(told.line(), Some(3));
    assert_eq!(told.location.as_ref().unwrap().pc.0, 1);
}
