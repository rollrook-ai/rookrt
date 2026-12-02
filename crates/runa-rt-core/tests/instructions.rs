#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_rt_core::{
    AnswerValue, Constant, EventBody, JobStatus, Mode, RunError, RunStatus, ScriptedShell, ToldKind,
};

fn text(value: &str) -> Constant {
    Constant::Str {
        value: value.to_string(),
    }
}

#[test]
fn do_hands_one_step_per_turn_with_its_line_and_variables_filled() {
    let mut run = Driver::new(
        r#"from runa import Do, Start

repo = "web"

def t():
    v = "2.4"
    Do(f"Tag {repo} as {v}.")
    Do("Push.")

Start(t)
"#,
    );
    let step = assert_step(run.stop(), "[cookbook pb, line 7] Tag web as 2.4.");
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
        r#"from runa import Ask, AskList, AskText, Do, Start

def t():
    ok = Ask("Ready?")
    files = AskList("Which files?")
    name = AskText("Name?")
    Do(f"{ok} {files} {name}")

Start(t)
"#,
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
    let asked = assert_step(run.stop(), "--text");
    assert!(asked.contains("Answer this, from what you know and can check now: Name?"));
    run.answer(AnswerValue::Text("rook".to_string())).unwrap();
    assert_step(run.stop(), "False ['a.rs', 'b.rs'] rook");
    assert_eq!(
        run.answer(AnswerValue::Yes(true)).unwrap_err(),
        RunError::NotWaitingOnAnswer
    );
    let map_written: std::collections::BTreeMap<String, Constant> = run
        .bodies()
        .iter()
        .filter_map(|body| match body {
            EventBody::SlotWritten {
                name: Some(name),
                value,
                ..
            } => Some((name.clone(), value.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(map_written["ok"], Constant::Bool { value: false });
    assert_eq!(
        map_written["files"],
        Constant::List {
            list_items: vec![text("a.rs"), text("b.rs")],
        }
    );
    assert_eq!(map_written["name"], text("rook"));
}

#[test]
fn a_choice_is_answered_with_one_of_its_options_and_asked_again_otherwise() {
    let mut run = Driver::new(
        r#"from runa import AskChoice, Do, Start

KINDS = ["patch", "minor"]

def t():
    kind = AskChoice("Which release?", KINDS)
    Do(f"Cut a {kind} release.")

Start(t)
"#,
    );
    let question = assert_step(run.stop(), "Choose one option for this");
    assert!(
        question.contains("The options: \"patch\", \"minor\""),
        "{question}"
    );
    assert!(question.contains("--choice"), "{question}");
    run.answer(AnswerValue::Text("major".to_string())).unwrap();
    let again = assert_step(run.stop(), "\"major\" is not one of the options");
    assert!(again.contains("Which release?"), "{again}");
    run.answer(AnswerValue::Text("minor".to_string())).unwrap();
    assert_step(run.stop(), "Cut a minor release.");
}

#[test]
fn a_later_answer_before_the_turn_ends_replaces_an_earlier_one() {
    let mut run = Driver::new(
        r#"from runa import Ask, Do, Start

def t():
    if Ask("Ready?"):
        Do("Go.")

Start(t)
"#,
    );
    run.stop();
    run.yes(false);
    run.yes(true);
    assert_step(run.stop(), "Go.");
}

#[test]
fn an_unanswered_question_is_asked_three_times_more_then_fails_its_task_through_its_defers() {
    let mut run = Driver::new(
        r#"from runa import Ask, Defer, Do, Start

def t():
    @Defer
    def tidy():
        Do(f"Clean up after {error}.")
    if Ask("Ready?"):
        Do("Go.")

Start(t)
"#,
    );
    assert_step(run.stop(), "Ready?");
    for _ in 0..3 {
        assert_step(run.stop(), "You have not answered yet. ");
    }
    assert_step(
        run.stop(),
        "Clean up after the question on line 7 went unanswered.",
    );
    assert_eq!(run.stop(), None);
    assert_eq!(run.count("unanswered"), 1);
    assert_eq!(
        run.machine.state().status,
        RunStatus::Failed {
            error: "the question on line 7 went unanswered".to_string()
        }
    );
    assert_eq!(run.count("run_failed"), 1);
}

#[test]
fn an_unanswered_question_is_a_failure_its_caller_can_catch() {
    let mut run = Driver::new(
        r#"from runa import Ask, Do, Start

def t():
    try:
        ready = Ask("Ready?")
    except Failure as failure:
        Do(f"Caught: {failure}")

Start(t)
"#,
    );
    for _ in 0..4 {
        run.stop();
    }
    assert_step(run.stop(), "Caught: the question on line 5 went unanswered");
    assert_eq!(run.stop(), None);
    assert_eq!(run.machine.state().status, RunStatus::Done);
}

#[test]
fn sh_runs_without_the_agent_and_keeps_ok_out_and_code() {
    let shell = ScriptedShell::new().on("make test", false, "2 failed\n");
    let mut run = Driver::with(
        r#"from runa import Do, Sh, Start

def t():
    tests = Sh("make test")
    if not tests.ok:
        Do(f"Fix: {tests.out} ({tests.code}) {bool(tests)}")

Start(t)
"#,
        None,
        Mode::Use,
        shell,
    );
    assert_step(run.stop(), "Fix: 2 failed\n (1) False");
    assert_eq!(run.shell.list_commands, vec!["make test".to_string()]);
    assert!(run.bodies().iter().any(|body| matches!(body, EventBody::Sh { command, result } if command == "make test" && !result.ok)));
}

#[test]
fn sh_conditions_and_in_test_what_a_command_printed() {
    let shell = ScriptedShell::new().on("git status", true, "On branch main\n");
    let mut run = Driver::with(
        r#"from runa import Do, Sh, Start

def t():
    if "main" in Sh("git status").out:
        Do("On main.")
    if Sh("false-ish"):
        Do("Exited 0.")

Start(t)
"#,
        None,
        Mode::Use,
        shell,
    );
    assert_step(run.stop(), "On main.");
    assert_step(run.stop(), "Exited 0.");
}

#[test]
fn if_elif_else_takes_the_first_branch_that_holds() {
    let source = r#"from runa import Do, Start

def t(v):
    if v == "a":
        Do("A")
    elif "b" in v:
        Do("B")
    else:
        Do("C")

def main():
    t("a")
    t("xbx")
    t("z")

Start(main)
"#;
    let mut run = Driver::new(source);
    assert_step(run.stop(), "] A\n");
    assert_step(run.stop(), "] B\n");
    assert_step(run.stop(), "] C\n");
    assert!(run.count("branch") >= 4);
}

#[test]
fn emptiness_not_and_or_combine_conditions() {
    let mut run = Driver::new(
        r#"from runa import Do, Start

def t():
    nothing = []
    some = ["x"]
    if not nothing and some:
        Do("One.")
    if False or some:
        Do("Two.")
    if True and False:
        Do("Never.")

Start(t)
"#,
    );
    assert_step(run.stop(), "One.");
    assert_step(run.stop(), "Two.");
    assert_eq!(run.stop(), None);
}

#[test]
fn for_walks_a_list_with_each_item_and_records_its_rounds() {
    let mut run = Driver::new(
        r#"from runa import Do, Start

def t():
    for branch in ["api", "web"]:
        Do(f"Review {branch}.")
    Do("Done.")

Start(t)
"#,
    );
    assert_step(run.stop(), "Review api.");
    assert_step(run.stop(), "Review web.");
    assert_step(run.stop(), "Done.");
    let list_rounds: Vec<(usize, Option<Constant>)> = run
        .bodies()
        .iter()
        .filter_map(|body| match body {
            EventBody::LoopRound { round, item } => Some((*round, item.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        list_rounds,
        vec![(1, Some(text("api"))), (2, Some(text("web"))), (0, None)]
    );
}

#[test]
fn for_over_a_value_that_is_not_iterable_fails_the_task_and_its_caller_catches_it() {
    let mut run = Driver::new(
        r#"from runa import Do, Start

def walk(items):
    for item in items:
        Do(f"{item}")

def main():
    try:
        walk(3)
    except TypeError as failure:
        Do(f"Error: {failure}")

Start(main)
"#,
    );
    assert_step(run.stop(), "Error: 'int' object is not iterable");
}

#[test]
fn while_runs_while_its_condition_holds_up_to_its_max() {
    let mut run = Driver::new(
        r#"from runa import Ask, Do, MaxRounds, Start

def t():
    while MaxRounds(2) and Ask("Failing?"):
        Do("Fix one.")
    Do("Out.")

Start(t)
"#,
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
        r#"from runa import Do, Start

def t():
    for x in ["a", "skip", "b", "stop", "c"]:
        if x == "skip":
            continue
        if x == "stop":
            break
        Do(f"{x}")
    Do("end")

Start(t)
"#,
    );
    assert_step(run.stop(), "] a\n");
    assert_step(run.stop(), "] b\n");
    assert_step(run.stop(), "] end\n");
}

#[test]
fn a_call_passes_arguments_and_brings_back_any_kind_of_value() {
    let mut run = Driver::new(
        r#"from runa import AskText, Do, Start

def release():
    notes = changelog("2.4")
    files = names()
    count = len(files) + 1
    nothing = empty()
    Do(f"Tag with {notes}; {', '.join(files)}; {count}; [{nothing}]")

def changelog(version: str) -> str:
    notes = AskText(f"What changed in {version}?")
    return notes

def names() -> list[str]:
    return ["a", "b"]

def empty():
    return

Start(release)
"#,
    );
    assert_step(run.stop(), "What changed in 2.4?");
    run.answer(AnswerValue::Text("fixes".to_string())).unwrap();
    assert_step(run.stop(), "Tag with fixes; a, b; 3; []");
    assert!(run.bodies().iter().any(|body| matches!(
        body,
        EventBody::SlotWritten { name: Some(name), value: Constant::List { .. }, .. } if name == "files"
    )));
    assert!(run.bodies().iter().any(|body| matches!(
        body,
        EventBody::SlotWritten { name: Some(name), value: Constant::Int { value: 3 }, .. } if name == "count"
    )));
    assert!(run.bodies().iter().any(|body| matches!(
        body,
        EventBody::SlotWritten { name: Some(name), value: Constant::None, .. } if name == "nothing"
    )));
}

#[test]
fn fail_ends_its_task_and_its_caller_catches_the_failure_and_goes_on() {
    let mut run = Driver::new(
        r#"from runa import Do, Fail, Start

def check():
    Fail("tests broke")

def main():
    try:
        check()
    except Failure as failure:
        Do(f"Failed: {failure}")
    fine()
    Do("Now on.")

def fine():
    Do("Fine.")

Start(main)
"#,
    );
    assert_step(run.stop(), "Failed: tests broke");
    assert_step(run.stop(), "Fine.");
    assert_step(run.stop(), "Now on.");
    assert_eq!(run.count("caught"), 1);
}

#[test]
fn an_uncaught_failure_fails_every_caller_up_to_the_run() {
    let mut run = Driver::new(
        r#"from runa import Do, Fail, Start

def check():
    Fail("tests broke")

def main():
    check()
    Do("Never.")

Start(main)
"#,
    );
    assert_eq!(run.stop(), None);
    assert_eq!(
        run.machine.state().status,
        RunStatus::Failed {
            error: "tests broke".to_string()
        }
    );
    assert_eq!(run.count("run_failed"), 1);
}

#[test]
fn warn_notes_a_warning_for_the_user_and_carries_on() {
    let mut run = Driver::new(
        r#"from runa import Do, Start, Warn

def t():
    Warn("tests were skipped")
    Do("Tag.")

Start(t)
"#,
    );
    let reply = run
        .apply(runa_rt_core::Input::TurnEnded { tokens: None })
        .unwrap();
    assert_eq!(reply.list_warnings, vec!["tests were skipped".to_string()]);
    assert!(reply.text.unwrap().contains("Tag."));
    assert_eq!(run.count("warned"), 1);
}

#[test]
fn print_writes_to_the_trace_only() {
    let mut run = Driver::new(
        r#"from runa import Do, Start

def t():
    files = ["a", "b"]
    print("kept", len(files))
    Do("Tag.")

Start(t)
"#,
    );
    let step = assert_step(run.stop(), "Tag.");
    assert!(!step.contains("kept"), "{step}");
    assert!(
        run.bodies()
            .iter()
            .any(|body| matches!(body, EventBody::Printed { text } if text == "kept 2"))
    );
}

#[test]
fn defers_run_last_kept_first_with_their_captured_values_however_the_task_ends() {
    let mut run = Driver::new(
        r#"from runa import Ask, Defer, Do, Start

def t():
    Defer(Do, "Tell the user.")
    for b in ["x", "y"]:
        Defer(Do, f"Delete {b}.")
    if Ask("Go on?"):
        return
    Do("Never.")

Start(t)
"#,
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
fn a_defer_that_fails_is_recorded_and_the_next_one_runs() {
    let mut run = Driver::new(
        r#"from runa import Defer, Do, Start

def walk(items):
    Defer(Do, "Second.")
    @Defer
    def each():
        for x in items:
            Do(f"{x}")
        Do("Never.")
    Do("Body.")

def main():
    walk(3)

Start(main)
"#,
    );
    assert_step(run.stop(), "Body.");
    assert_step(run.stop(), "Second.");
    assert_eq!(run.stop(), None);
    assert_eq!(run.count("defer_failed"), 1);
    assert_eq!(run.machine.state().status, RunStatus::Done);
}

#[test]
fn a_task_brings_its_rules_for_as_long_as_it_runs() {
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
        r#"from runa import Do, Rule, Start

who = "brief"
Rule(f"be {who}, model {agent.model}")

def t():
    Do("x")

Start(t)
"#,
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
        r#"from runa import Do, OnCommand, OnEdit, Sh

@OnEdit("src/**", when=Sh("test -f marker"))
def edited():
    Do(f"Edited {subject}.")

@OnCommand("cargo *")
def ran():
    Do(f"Ran {subject}.")
"#,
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
fn a_handler_condition_reads_its_subject() {
    let mut run = Driver::new(
        r#"from runa import Do, OnEdit

@OnEdit("src/**", when="test" not in subject)
def edited():
    Do(f"Edited {subject}.")
"#,
    );
    run.tool(
        "Edit",
        serde_json::json!({"file_path": "/project/src/test_a.rs"}),
    );
    assert_eq!(run.stop(), None);
    assert_eq!(run.count("handler_declined"), 1);
    run.tool(
        "Edit",
        serde_json::json!({"file_path": "/project/src/a.rs"}),
    );
    assert_step(run.stop(), "Edited src/a.rs.");
}

#[test]
fn an_apply_patch_sets_off_a_handler_for_each_file_it_touches() {
    let mut run = Driver::new(
        r#"from runa import Do, OnEdit

@OnEdit("*.md")
def docs():
    Do(f"Docs changed: {subject}.")
"#,
    );
    run.tool(
        "apply_patch",
        serde_json::json!({"input": "*** Begin Patch\n*** Update File: README.md\n@@\n-a\n+b\n*** End Patch"}),
    );
    assert_step(run.stop(), "Docs changed: README.md.");
}

#[test]
fn a_patch_of_two_files_runs_the_handler_once_for_each_in_order() {
    let mut run = Driver::new(
        r#"from runa import Do, OnEdit

@OnEdit("src/*.py")
def edited():
    Do(f"Edited {subject}.")
"#,
    );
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
    let mut run = Driver::new(
        r#"from runa import Do, OnEdit

@OnEdit("*.rs")
def check():
    Do(f"Check {subject}.")
"#,
    );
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
        r#"from runa import Do, OnCommand, OnEdit

@OnEdit("src/**")
def edited():
    Do(f"Edited {subject}.")

@OnCommand("*")
def ran():
    Do("Ran a command.")
"#,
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
        r#"from runa import Do, OnEdit, Start

@OnEdit("*.rs")
def check():
    Do(f"Check {subject}.")

def t():
    Do("One.")
    Do("Two.")

Start(t)
"#,
    );
    assert_step(run.stop(), "One.");
    run.tool("Edit", serde_json::json!({"file_path": "/project/a.rs"}));
    assert_step(run.stop(), "Check a.rs.");
    assert_step(run.stop(), "Two.");
}

#[test]
fn prompt_start_and_idle_handlers_fire_as_their_events_happen() {
    let mut run = Driver::new(
        r#"from runa import Do, OnIdle, OnPrompt, OnStart, Start

@OnStart
def started():
    Do("Started.")

@OnPrompt("deploy")
def deploying():
    Do(f"Deploying: {subject}")

@OnIdle
def idle():
    Do("Idle.")

def t():
    Do("Task.")

Start(t)
"#,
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
    let mut run = Driver::new(
        r#"from runa import Do, OnCommand

@OnCommand("*")
def ran():
    Do(f"Ran {subject}.")
"#,
    );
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
        r#"from runa import Do, OnStart, Start

@OnStart
def first():
    Do("First.")

@OnStart
def second():
    Do("Second.")

def t():
    Do("Task.")

Start(t)
"#,
    );
    assert_step(run.stop(), "First.");
    assert_step(run.stop(), "Second.");
    assert_step(run.stop(), "Task.");
}

#[test]
fn agent_facts_come_from_the_harness() {
    let mut run = Driver::on(
        "codex",
        r#"from runa import Do, Start

def t():
    if "claude" in agent.model:
        Do(f"Claude on {agent.harness}.")
    Do(f"Model [{agent.model}].")

Start(t)
"#,
    );
    assert_step(run.stop(), "Claude on codex.");
}

#[test]
fn computing_too_long_without_a_step_fails_the_run() {
    let mut run = Driver::new(
        r#"from runa import Start

def t():
    x = 0
    while True:
        x += 1

Start(t)
"#,
    );
    assert_eq!(run.stop(), None);
    assert_eq!(
        run.machine.state().status,
        RunStatus::Failed {
            error: "the program computed too long without a step".to_string()
        }
    );
    assert_eq!(run.count("run_failed"), 1);
    assert_eq!(run.stop(), None);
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
        (JobStatus::Done, Some(text("all pass")))
    );
    assert_step(run.stop(), "Check said: all pass []");
    assert_eq!(run.stop(), None);
}

#[test]
fn codex_and_antigravity_start_a_subagent_with_their_own_tool() {
    let mut run = Driver::on("codex", SHIP);
    let step = assert_step(run.stop(), "Start a subagent in the background");
    assert!(
        step.contains("(the spawn_agent tool, with task_name \"j1\" and fork_turns \"none\")"),
        "{step}"
    );
    assert!(step.contains("[rook job j1 of cookbook pb]"));
    assert_eq!(
        run.machine.state().map_jobs["j1"].status,
        JobStatus::Starting
    );
    assert_step(run.stop(), "Write the changelog.");
    let wait = assert_step(
        run.stop(),
        "Wait for the subagents running ship.check to finish.",
    );
    assert!(
        wait.contains("Wait for them with the wait_agent tool"),
        "{wait}"
    );
    let mut run = Driver::on("agy", SHIP);
    let step = assert_step(run.stop(), "Start a subagent in the background");
    assert!(step.contains("(the invoke_subagent tool)"), "{step}");
    assert_eq!(
        runa_rt_core::Machine::job_in_prompt(&step),
        Some("j1".to_string())
    );
    assert_step(run.stop(), "Write the changelog.");
    let wait = assert_step(
        run.stop(),
        "Wait for the subagents running ship.check to finish.",
    );
    assert!(wait.contains("end your turn now"), "{wait}");
    let first = run.subagent("sub-1", Some("j1"), "ready").text.unwrap();
    assert!(first.contains("runa-rt answer --job j1 yes"));
}

#[test]
fn without_subagents_an_async_task_runs_in_turn() {
    let mut run = Driver::on("other", SHIP);
    assert_step(run.stop(), "Is the build clean?");
    run.yes(false);
    assert_step(run.stop(), "Write the changelog.");
    assert_step(run.stop(), "Check said: all pass []");
}

#[test]
fn a_task_waits_for_its_subagents_before_its_defers() {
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
        run.subagent("a8", Some("j1"), "")
            .text
            .unwrap()
            .contains("Lint.")
    );
    assert_eq!(run.subagent("a8", None, "linted").text, None);
    assert_eq!(
        run.machine.state().map_jobs["j1"].result,
        Some(text("linted"))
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
    assert_eq!(job.error, "the question on line 8 went unanswered");
}

#[test]
fn a_subagent_keeps_its_job_while_the_job_has_a_step_for_it() {
    let mut run = Driver::on(
        "claude",
        r#"from runa import Async, Do, Start, Wait

def t():
    job = Async(w)
    Wait()

def w():
    Wait()
    Do("W.")

Start(t)
"#,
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
        r#"from runa import Async, Do, OnEdit, Start

@OnEdit("*.rs")
def check():
    Do(f"Check {subject}.")

def t():
    job = Async(w)
    Do("Main.")

def w():
    Do("W1.")
    Do("W2.")

Start(t)
"#,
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
fn a_failed_job_does_not_fail_its_starter_and_reading_its_result_raises_its_failure() {
    let mut run = Driver::on(
        "other",
        r#"from runa import Async, Do, Fail, Start, Wait

def t():
    j = Async(bad)
    Wait(j)
    if j.error:
        Do(f"Bad: {j.error}; done {j.done}")
    try:
        value = j.result
    except Failure as failure:
        Do(f"Result raised: {failure}")

def bad() -> str:
    Fail("nope")
    return "never"

Start(t)
"#,
    );
    assert_step(run.stop(), "Bad: nope; done True");
    assert_step(run.stop(), "Result raised: nope");
    assert_eq!(run.stop(), None);
    assert_eq!(run.machine.state().status, RunStatus::Done);
}

#[test]
fn every_event_carries_its_place_and_a_gapless_sequence() {
    let mut run = Driver::new(
        r#"from runa import Do, Start

def t():
    v = "1"
    Do(f"{v}")

Start(t)
"#,
    );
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
    assert_eq!(told.line(), Some(5));
    assert_eq!(told.location.as_ref().unwrap().pc.0, 1);
}
