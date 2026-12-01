#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_bin::Event as HandlerEvent;
use runa_rt_core::{
    BreakTarget, Constant, DebugCommand, Machine, Mode, PauseReason, RunError, RunStatus,
    ScriptedShell,
};

fn pause_reason(run: &Driver) -> PauseReason {
    assert_eq!(run.machine.state().status, RunStatus::Paused);
    run.machine.state().debug.paused.clone().unwrap().reason
}

fn paused_line(run: &Driver) -> usize {
    run.machine.state().debug.paused.clone().unwrap().line
}

fn break_line(run: &mut Driver, line: usize) {
    run.command(DebugCommand::Break {
        target: BreakTarget::Line { line, file: None },
    })
    .unwrap();
}

fn assign(run: &mut Driver, name: &str, literal: &str) -> Result<(), RunError> {
    run.command(DebugCommand::Assign {
        name: name.to_string(),
        value: literal.to_string(),
        job: None,
    })
    .map(|_| ())
}

fn int(value: i64) -> Constant {
    Constant::Int { value }
}

fn str_list(list_items: &[&str]) -> Constant {
    Constant::List {
        list_items: list_items.iter().map(|item| Constant::str(*item)).collect(),
    }
}

const COUNTING: &str = "from runa import Do, Start


def t():
    n = \"1\"
    Do(f\"One {n}.\")
    Do(\"Two.\")


Start(t)
";

#[test]
fn a_line_breakpoint_stops_before_its_statement_and_step_and_continue_move_on() {
    let mut run = Driver::debug(COUNTING);
    let one = line_with(COUNTING, "One {n}");
    break_line(&mut run, one);
    assert_eq!(run.stop(), None);
    assert_eq!(pause_reason(&run), PauseReason::Breakpoint { id: 1 });
    let inspection = run.machine.inspect(&run.list_log);
    let frame = &inspection.list_threads[0].list_frames[0];
    assert_eq!(
        (frame.line, frame.map_variables["n"].clone()),
        (one, Constant::str("1"))
    );
    assign(&mut run, "n", "\"9\"").unwrap();
    let reply = run.command(DebugCommand::Step).unwrap();
    assert!(reply.text.unwrap().contains("One 9."));
    assert_eq!(run.stop(), None);
    assert_eq!(
        (pause_reason(&run), paused_line(&run)),
        (PauseReason::Step, line_with(COUNTING, "Two."))
    );
    run.command(DebugCommand::Clear {
        line: one,
        file: None,
    })
    .unwrap();
    assert!(
        run.command(DebugCommand::Continue)
            .unwrap()
            .text
            .unwrap()
            .contains("Two.")
    );
    assert_eq!(run.stop(), None);
    assert_eq!(run.machine.state().status, RunStatus::Done);
}

const COLLECTING: &str = "from runa import AskList, Do, Start


def t():
    files = AskList(\"Which files?\")
    counts = {\"a\": 1}
    Do(f\"Review {len(files)} files: {files}, {counts}.\")


Start(t)
";

fn stopped_after_the_list() -> Driver {
    let mut run = Driver::debug(COLLECTING);
    break_line(&mut run, line_with(COLLECTING, "Review"));
    assert_step(run.stop(), "Which files?");
    run.answer(runa_rt_core::AnswerValue::List(vec![
        "a.rs".to_string(),
        "b.rs".to_string(),
    ]))
    .unwrap();
    assert_eq!(run.stop(), None);
    assert_eq!(pause_reason(&run), PauseReason::Breakpoint { id: 1 });
    run
}

#[test]
fn the_debugger_sets_a_variable_from_a_python_list_or_dict_literal() {
    let mut run = stopped_after_the_list();
    assert_eq!(
        run.machine.print("files", None).unwrap(),
        str_list(&["a.rs", "b.rs"])
    );
    assign(&mut run, "files", "['x.py', \"y.py\", 'z.py']").unwrap();
    assign(&mut run, "counts", "{'a': 2, 'b': None, 'c': (1, True)}").unwrap();
    assert_eq!(
        run.machine.print("files", None).unwrap(),
        str_list(&["x.py", "y.py", "z.py"])
    );
    assert_eq!(
        run.machine.print("counts", None).unwrap(),
        Constant::Dict {
            list_entries: vec![
                (Constant::str("a"), int(2)),
                (Constant::str("b"), Constant::None),
                (
                    Constant::str("c"),
                    Constant::Tuple {
                        list_items: vec![int(1), Constant::Bool { value: true }]
                    }
                ),
            ]
        }
    );
    assert!(matches!(
        assign(&mut run, "files", "len(files)"),
        Err(RunError::BadExpression { .. })
    ));
    assert_step(
        run.command(DebugCommand::Continue).unwrap().text,
        "Review 3 files: ['x.py', 'y.py', 'z.py'], {'a': 2, 'b': None, 'c': (1, True)}.",
    );
}

#[test]
fn the_debugger_evaluates_an_expression_against_the_frame_without_changing_it() {
    let run = stopped_after_the_list();
    assert_eq!(
        run.machine.evaluate_text("len(files) + 1", None).unwrap(),
        int(3)
    );
    assert_eq!(
        run.machine.evaluate_text("files[0].upper()", None).unwrap(),
        Constant::str("A.RS")
    );
    assert_eq!(
        run.machine
            .evaluate_text("files[-1][:1] if 'b.rs' in files else None", None)
            .unwrap(),
        Constant::str("b")
    );
    assert_eq!(
        run.machine.evaluate_text("files.pop()", None).unwrap(),
        Constant::str("b.rs")
    );
    assert_eq!(
        run.machine.print("files", None).unwrap(),
        str_list(&["a.rs", "b.rs"])
    );
    assert!(matches!(
        run.machine.evaluate_text("counts['missing']", None),
        Err(RunError::Evaluation { kind, .. }) if kind == "KeyError"
    ));
    assert!(matches!(
        run.machine.evaluate_text("files[", None),
        Err(RunError::BadExpression { .. })
    ));
    assert_eq!(
        Machine::parse_literal("[1, 'two', None]").unwrap(),
        Constant::List {
            list_items: vec![int(1), Constant::str("two"), Constant::None]
        }
    );
}

#[test]
fn a_statement_that_asks_stops_at_its_breakpoint_once() {
    let source = "from runa import Ask, Do, Start


def t():
    if Ask(\"Ready?\"):
        Do(\"Go.\")


Start(t)
";
    let mut run = Driver::debug(source);
    break_line(&mut run, line_with(source, "Ready?"));
    assert_eq!(run.stop(), None);
    assert!(
        run.command(DebugCommand::Continue)
            .unwrap()
            .text
            .unwrap()
            .contains("Ready?")
    );
    run.yes(true);
    assert_step(run.stop(), "Go.");
}

#[test]
fn an_ask_breakpoint_stops_before_every_question_and_the_debugger_can_answer() {
    let source = "from runa import Ask, AskText, Do, Start


def t():
    Do(\"Start.\")
    if Ask(\"Ready?\"):
        Do(\"Go.\")
    who = AskText(\"Who?\")
    Do(f\"Bye {who}.\")


Start(t)
";
    let mut run = Driver::debug(source);
    run.command(DebugCommand::Break {
        target: BreakTarget::Ask,
    })
    .unwrap();
    assert_step(run.stop(), "Start.");
    assert_eq!(run.stop(), None);
    assert_eq!(paused_line(&run), line_with(source, "Ready?"));
    assert!(
        run.command(DebugCommand::Continue)
            .unwrap()
            .text
            .unwrap()
            .contains("Ready?")
    );
    assert_eq!(
        run.command(DebugCommand::Answer {
            value: serde_json::json!("maybe"),
            why: String::new(),
            job: None,
        })
        .unwrap_err(),
        RunError::WrongForm {
            wanted: "yes or no".to_string(),
            hint: Machine::MACHINE_ANSWER_JSON_HINT.to_string(),
        }
    );
    run.command(DebugCommand::Answer {
        value: serde_json::json!(true),
        why: String::new(),
        job: None,
    })
    .unwrap();
    assert_step(run.stop(), "Go.");
    assert_eq!(run.stop(), None);
    assert_eq!(paused_line(&run), line_with(source, "Who?"));
    run.command(DebugCommand::Continue).unwrap();
    run.command(DebugCommand::Answer {
        value: serde_json::json!("ann"),
        why: "the user said".to_string(),
        job: None,
    })
    .unwrap();
    assert_step(run.stop(), "Bye ann.");
    let answers: Vec<String> = run
        .bodies()
        .iter()
        .filter_map(|body| match body {
            runa_rt_core::EventBody::Answered { answer, .. } => Some(answer.why.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        answers,
        vec![
            "answered from the debugger".to_string(),
            "the user said".to_string()
        ]
    );
}

const STEPPING: &str = "from runa import Do, Start


def release():
    build()
    test()
    Do(\"Tag the release.\")


def build():
    Do(\"Build the app.\")
    Do(\"Package it.\")


def test():
    Do(\"Run the tests.\")


Start(release)
";

#[test]
fn step_goes_into_a_call_finish_out_of_it_and_next_over_the_next() {
    let mut run = Driver::debug(STEPPING);
    let call_build = line_with(STEPPING, "    build()");
    break_line(&mut run, call_build);
    assert_eq!(run.stop(), None);
    assert_eq!(paused_line(&run), call_build);
    assert_eq!(run.command(DebugCommand::Step).unwrap().text, None);
    assert_eq!(
        (pause_reason(&run), paused_line(&run)),
        (PauseReason::Step, line_with(STEPPING, "Build the app."))
    );
    let backtrace = run.machine.backtrace(None).unwrap();
    assert_eq!(backtrace.len(), 2);
    assert_eq!(backtrace[0].name, "build");
    assert_eq!(backtrace[1].line, call_build);
    assert!(
        run.command(DebugCommand::Finish)
            .unwrap()
            .text
            .unwrap()
            .contains("Build the app.")
    );
    assert_step(run.stop(), "Package it.");
    assert_eq!(run.stop(), None);
    assert_eq!(
        (pause_reason(&run), paused_line(&run)),
        (PauseReason::Finish, line_with(STEPPING, "    test()"))
    );
    assert_eq!(run.machine.backtrace(None).unwrap().len(), 1);
    assert!(
        run.command(DebugCommand::Next)
            .unwrap()
            .text
            .unwrap()
            .contains("Run the tests.")
    );
    assert_eq!(run.stop(), None);
    assert_eq!(
        (pause_reason(&run), paused_line(&run)),
        (PauseReason::Next, line_with(STEPPING, "Tag the release."))
    );
    assert!(
        run.command(DebugCommand::Continue)
            .unwrap()
            .text
            .unwrap()
            .contains("Tag the release.")
    );
}

#[test]
fn pause_stops_at_the_next_statement_once_the_step_in_hand_is_done() {
    let source = "from runa import Do, Start


def t():
    Do(\"One.\")
    Do(\"Two.\")


Start(t)
";
    let mut run = Driver::debug(source);
    assert_step(run.stop(), "One.");
    run.command(DebugCommand::Pause).unwrap();
    assert_eq!(run.stop(), None);
    assert_eq!(
        (pause_reason(&run), paused_line(&run)),
        (PauseReason::Pause, line_with(source, "Two."))
    );
}

#[test]
fn an_event_breakpoint_stops_before_the_handler_it_matches() {
    let mut run = Driver::debug(
        "from runa import Do, OnEdit


@OnEdit(\"**\")
def on_edit():
    Do(f\"Edited {subject}.\")
",
    );
    run.command(DebugCommand::Break {
        target: BreakTarget::Event {
            event: HandlerEvent::Edit,
            pattern: Some("CHANGELOG.md".to_string()),
        },
    })
    .unwrap();
    run.tool(
        "Edit",
        serde_json::json!({"file_path": "/project/src/a.rs"}),
    );
    assert_step(run.stop(), "Edited src/a.rs.");
    run.tool(
        "Edit",
        serde_json::json!({"file_path": "/project/CHANGELOG.md"}),
    );
    assert_eq!(run.stop(), None);
    assert_eq!(pause_reason(&run), PauseReason::Breakpoint { id: 1 });
    assert_eq!(
        run.machine.print("subject", None).unwrap(),
        Constant::str("CHANGELOG.md")
    );
    assert!(
        run.command(DebugCommand::Continue)
            .unwrap()
            .text
            .unwrap()
            .contains("Edited CHANGELOG.md.")
    );
}

#[test]
fn a_watch_stops_after_the_variable_is_written() {
    let source = "from runa import AskText, Do, Start


def t():
    version = \"2.4\"
    Do(f\"Build {version}.\")
    version = AskText(\"Which version?\")
    Do(f\"Tag {version}.\")


Start(t)
";
    let mut run = Driver::debug(source);
    run.command(DebugCommand::Break {
        target: BreakTarget::Watch {
            name: "version".to_string(),
        },
    })
    .unwrap();
    assert_eq!(run.stop(), None);
    assert_eq!(
        pause_reason(&run),
        PauseReason::Watch {
            id: 1,
            name: "version".to_string()
        }
    );
    assert_eq!(paused_line(&run), line_with(source, "Build {version}"));
    assert_eq!(
        run.machine.print("version", None).unwrap(),
        Constant::str("2.4")
    );
    assert!(
        run.command(DebugCommand::Continue)
            .unwrap()
            .text
            .unwrap()
            .contains("Build 2.4.")
    );
    assert_step(run.stop(), "Which version?");
    run.answer(runa_rt_core::AnswerValue::Text("2.5".to_string()))
        .unwrap();
    assert_eq!(run.stop(), None);
    assert_eq!(paused_line(&run), line_with(source, "Tag {version}"));
    run.command(DebugCommand::Delete { id: 1 }).unwrap();
    assert!(run.machine.state().debug.list_breakpoints.is_empty());
    assert!(
        run.command(DebugCommand::Continue)
            .unwrap()
            .text
            .unwrap()
            .contains("Tag 2.5.")
    );
}

#[test]
fn print_reads_variables_globals_and_the_built_in_names() {
    let mut run = Driver::debug(
        "from runa import Do, Start

repo = \"web\"


def t(v):
    Do(\"x\")


def main():
    t(\"2\")


Start(main)
",
    );
    assert_step(run.stop(), "x");
    assert_eq!(run.machine.print("v", None).unwrap(), Constant::str("2"));
    assert_eq!(
        run.machine.print("repo", None).unwrap(),
        Constant::str("web")
    );
    assert_eq!(
        run.machine.print("agent.model", None).unwrap(),
        Constant::str("claude-test")
    );
    assert_eq!(run.machine.print("error", None).unwrap(), Constant::str(""));
    assert!(matches!(
        run.machine.print("nope", None),
        Err(RunError::NoVariable { .. })
    ));
    assert!(matches!(
        run.machine.print("v", Some("j9")),
        Err(RunError::NoSuchJob { .. })
    ));
}

#[test]
fn bad_commands_are_refused_and_written_nowhere() {
    let source = "from runa import Do, Start


def t():
    Do(\"x\")


Start(t)
";
    let mut run = Driver::debug(source);
    let seq = run.machine.state().seq;
    assert_eq!(
        run.command(DebugCommand::Break {
            target: BreakTarget::Line {
                line: 40,
                file: None
            }
        })
        .unwrap_err(),
        RunError::NoStatementOnLine {
            line: 40,
            file: None
        }
    );
    assert!(matches!(
        run.command(DebugCommand::Delete { id: 3 }),
        Err(RunError::NoBreakpoint { .. })
    ));
    assert!(matches!(
        run.command(DebugCommand::Clear {
            line: line_with(source, "Do(\"x\")"),
            file: None
        }),
        Err(RunError::NoBreakpoint { .. })
    ));
    assert!(matches!(
        assign(&mut run, "x", "1"),
        Err(RunError::NothingRunning | RunError::NoVariable { .. })
    ));
    assert!(matches!(
        assign(&mut run, "x", "[1,"),
        Err(RunError::BadExpression { .. })
    ));
    assert_eq!(run.machine.state().seq, seq);
}

#[test]
fn a_run_in_use_mode_refuses_changes_but_shows_itself() {
    let mut run = Driver::with(
        "from runa import Do, Start


def t():
    Do(\"x\")


Start(t)
",
        None,
        Mode::Use,
        ScriptedShell::new(),
    );
    assert_eq!(
        run.command(DebugCommand::Break {
            target: BreakTarget::Ask
        })
        .unwrap_err(),
        RunError::NotDebugMode
    );
    assert_eq!(run.machine.inspect(&run.list_log).mode, Mode::Use);
    assert!(run.machine.inspect(&run.list_log).list_trace.len() <= Machine::MACHINE_TRACE_SHOWN);
}

#[test]
fn breakpoints_inside_a_subagents_job_stop_its_thread() {
    let source = "from runa import Async, Do, Start


def t():
    job = Async(w)
    Do(\"Main.\")


def w():
    Do(\"W1.\")
    Do(\"W2.\")


Start(t)
";
    let mut run = Driver::with(source, Some("claude"), Mode::Debug, ScriptedShell::new());
    break_line(&mut run, line_with(source, "W2."));
    run.stop();
    assert!(
        run.subagent("a1", Some("j1"), "")
            .text
            .unwrap()
            .contains("W1.")
    );
    assert_eq!(run.subagent("a1", None, "").text, None);
    assert_eq!(run.machine.state().debug.paused.clone().unwrap().thread, 1);
    assert_eq!(
        run.machine.state().map_jobs["j1"].status,
        runa_rt_core::JobStatus::Running
    );
    let reply = run.command(DebugCommand::Continue).unwrap();
    assert_eq!((reply.thread, reply.job.as_deref()), (1, Some("j1")));
    assert!(reply.text.unwrap().contains("W2."));
}

#[test]
fn a_frame_that_ran_another_shows_at_its_call() {
    let source = "from runa import Do, Start


def t():
    v = \"1\"
    inner(v)
    Do(\"After.\")


def inner(v):
    Do(f\"In {v}.\")


Start(t)
";
    let mut run = Driver::debug(source);
    break_line(&mut run, line_with(source, "In {v}"));
    assert_eq!(run.stop(), None);
    let list_frames = run.machine.backtrace(None).unwrap();
    let list_lines: Vec<usize> = list_frames.iter().map(|frame| frame.line).collect();
    assert_eq!(
        list_lines,
        [line_with(source, "In {v}"), line_with(source, "inner(v)")]
    );
    assert_eq!(list_frames[1].map_variables["v"], Constant::str("1"));
}

#[test]
fn a_breakpoint_where_a_body_ends_on_the_line_of_the_next_statement_stops_at_that_statement() {
    let source = "from runa import Ask, Do, Start


def t():
    if Ask(\"Ready?\"):
        Do(\"Go.\")
    Do(\"Done.\")


Start(t)
";
    for is_ready in [false, true] {
        let mut run = Driver::debug(source);
        break_line(&mut run, line_with(source, "Done."));
        assert_step(run.stop(), "Ready?");
        run.yes(is_ready);
        if is_ready {
            assert_step(run.stop(), "Go.");
        }
        assert_eq!(run.stop(), None);
        assert_eq!(pause_reason(&run), PauseReason::Breakpoint { id: 1 });
        assert_eq!(paused_line(&run), line_with(source, "Done."));
        assert_step(run.command(DebugCommand::Continue).unwrap().text, "Done.");
        assert_eq!(run.stop(), None);
        assert_eq!(run.machine.state().status, RunStatus::Done);
        assert_eq!(run.machine.state().debug.list_breakpoints[0].hits, 1);
    }
}

const ENTRY: &str = "from runa import Do, OnStart, Start


@OnStart
def greet():
    Do(\"Greet.\")


def t():
    Do(\"One.\")
    Do(\"Two.\")


Start(t)
";

#[test]
fn a_run_that_stops_on_entry_runs_nothing_until_the_debugger_goes_on() {
    let mut run = Driver::debug_from_entry(ENTRY);
    assert_eq!(pause_reason(&run), PauseReason::Entry);
    assert_eq!(paused_line(&run), 0);
    assert_eq!(run.stop(), None);
    assert_eq!(run.stop(), None);
    assert_eq!(run.count("told"), 0);
    let one = line_with(ENTRY, "One.");
    break_line(&mut run, one);
    assert_step(run.command(DebugCommand::Continue).unwrap().text, "Greet.");
    assert_eq!(run.stop(), None);
    assert_eq!(pause_reason(&run), PauseReason::Breakpoint { id: 1 });
    assert_eq!(paused_line(&run), one);
    assert_step(run.command(DebugCommand::Continue).unwrap().text, "One.");
    assert_step(run.stop(), "Two.");
}

#[test]
fn step_from_entry_stops_at_the_first_statement_and_a_breakpoint_there_still_hits() {
    let mut run = Driver::debug_from_entry(ENTRY);
    assert_eq!(run.command(DebugCommand::Step).unwrap().text, None);
    assert_eq!(pause_reason(&run), PauseReason::Step);
    assert_eq!(paused_line(&run), line_with(ENTRY, "Greet."));
    let source = "from runa import Do, Start


def t():
    Do(\"One.\")


Start(t)
";
    let mut plain = Driver::debug_from_entry(source);
    break_line(&mut plain, line_with(source, "One."));
    assert_eq!(plain.command(DebugCommand::Continue).unwrap().text, None);
    assert_eq!(pause_reason(&plain), PauseReason::Breakpoint { id: 1 });
    assert_step(plain.command(DebugCommand::Continue).unwrap().text, "One.");
}

#[test]
fn a_run_in_use_mode_or_started_without_it_does_not_stop_on_entry() {
    let mut run = Driver::debug(ENTRY);
    assert_eq!(run.machine.state().debug.paused, None);
    assert_step(run.stop(), "Greet.");
}

const ASKING: &str = "from runa import Ask, Do, Start

who = \"web\"


def t():
    ok = Ask(f\"Ready to ship {who}?\")
    if ok:
        Do(\"Ship.\")
    Do(\"Done.\")


Start(t)
";

fn stopped_at_ask() -> Driver {
    let mut run = Driver::debug(ASKING);
    run.command(DebugCommand::Break {
        target: BreakTarget::Ask,
    })
    .unwrap();
    assert_eq!(run.stop(), None);
    assert_eq!(pause_reason(&run), PauseReason::Breakpoint { id: 1 });
    run
}

#[test]
fn the_debugger_answers_a_question_the_run_is_stopped_before_and_the_agent_is_never_asked() {
    let mut run = stopped_at_ask();
    assert_eq!(
        run.command(DebugCommand::Answer {
            value: serde_json::json!("soon"),
            why: String::new(),
            job: None,
        })
        .unwrap_err(),
        RunError::WrongForm {
            wanted: "yes or no".to_string(),
            hint: Machine::MACHINE_ANSWER_JSON_HINT.to_string(),
        }
    );
    let reply = run
        .command(DebugCommand::Answer {
            value: serde_json::json!(true),
            why: "checked by hand".to_string(),
            job: None,
        })
        .unwrap();
    assert_eq!(reply.text, None);
    assert_eq!(pause_reason(&run), PauseReason::Breakpoint { id: 1 });
    let answered = run.bodies().into_iter().find_map(|body| match body {
        runa_rt_core::EventBody::Answered {
            question, answer, ..
        } => Some((question.clone(), answer.clone())),
        _ => None,
    });
    let (question, answer) = answered.unwrap();
    assert_eq!(question, "Ready to ship web?");
    assert_eq!(answer.by, runa_rt_core::AnsweredBy::Debugger);
    assert_eq!(answer.why, "checked by hand");
    assert_step(run.command(DebugCommand::Continue).unwrap().text, "Ship.");
    assert_eq!(run.count("told"), 1);
    assert_step(run.stop(), "Done.");
}

#[test]
fn step_after_an_answer_at_a_stop_stops_at_the_next_statement() {
    let mut run = stopped_at_ask();
    run.command(DebugCommand::Answer {
        value: serde_json::json!(false),
        why: String::new(),
        job: None,
    })
    .unwrap();
    assert_eq!(run.command(DebugCommand::Step).unwrap().text, None);
    assert_eq!(pause_reason(&run), PauseReason::Step);
    assert_eq!(paused_line(&run), line_with(ASKING, "if ok:"));
    assert_step(run.command(DebugCommand::Continue).unwrap().text, "Done.");
    assert_eq!(run.count("told"), 1);
}

#[test]
fn only_the_debugger_answers_at_a_stop_and_only_before_a_question() {
    let mut run = stopped_at_ask();
    assert_eq!(
        run.answer(runa_rt_core::AnswerValue::Yes(true))
            .unwrap_err(),
        RunError::NotWaitingOnAnswer
    );
    let mut elsewhere = Driver::debug(ASKING);
    let done = line_with(ASKING, "Done.");
    break_line(&mut elsewhere, done);
    elsewhere.stop();
    elsewhere.yes(false);
    assert_eq!(elsewhere.stop(), None);
    assert_eq!(paused_line(&elsewhere), done);
    assert_eq!(
        elsewhere
            .command(DebugCommand::Answer {
                value: serde_json::json!(true),
                why: String::new(),
                job: None,
            })
            .unwrap_err(),
        RunError::NotWaitingOnAnswer
    );
}

#[test]
fn a_turn_ending_while_stopped_after_an_answer_takes_it() {
    let mut run = stopped_at_ask();
    run.command(DebugCommand::Answer {
        value: serde_json::json!(true),
        why: String::new(),
        job: None,
    })
    .unwrap();
    assert_eq!(run.stop(), None);
    assert_eq!(run.machine.state().list_threads[0].pending, None);
    assert_step(run.command(DebugCommand::Continue).unwrap().text, "Ship.");
}

#[test]
fn a_value_that_is_not_a_literal_is_refused_with_how_to_write_text() {
    assert_eq!(
        Machine::parse_literal("two").unwrap_err().to_string(),
        "two is not a Python literal: write text in quotes, as 'two'"
    );
    assert_eq!(
        Machine::parse_literal("[1,").unwrap_err().to_string(),
        "[1, is not a Python literal: the expression ends too soon"
    );
    assert_eq!(
        Machine::parse_literal("len('abc') * 2")
            .unwrap_err()
            .to_string(),
        "len('abc') * 2 is not a Python literal: it computes; give the value itself"
    );
    assert_eq!(
        Machine::parse_literal("[-1, (2.5, None), {'k': True}]").unwrap(),
        Constant::List {
            list_items: vec![
                Constant::Int { value: -1 },
                Constant::Tuple {
                    list_items: vec![Constant::Float { value: 2.5 }, Constant::None],
                },
                Constant::Dict {
                    list_entries: vec![(Constant::str("k"), Constant::Bool { value: true })],
                },
            ],
        }
    );
}
