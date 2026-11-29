#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_bin::Event as HandlerEvent;
use runa_rt_core::{
    BreakTarget, DebugCommand, Mode, PauseReason, RunError, RunStatus, ScriptedShell, Value,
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

#[test]
fn a_line_breakpoint_stops_before_its_statement_and_step_and_continue_move_on() {
    let mut run =
        Driver::debug("task t\n  let n = \"1\"\n  do \"One {n}.\"\n  do \"Two.\"\nstart t\n");
    break_line(&mut run, 3);
    assert_eq!(run.stop(), None);
    assert_eq!(pause_reason(&run), PauseReason::Breakpoint { id: 1 });
    let inspection = run.machine.inspect(&run.list_log);
    let frame = &inspection.list_threads[0].list_frames[0];
    assert_eq!(
        (frame.line, frame.map_variables["n"].clone()),
        (3, Value::text("1"))
    );
    run.command(DebugCommand::Assign {
        name: "n".to_string(),
        value: serde_json::json!("9"),
        job: None,
    })
    .unwrap();
    let reply = run.command(DebugCommand::Step).unwrap();
    assert!(reply.text.unwrap().contains("One 9."));
    assert_eq!(run.stop(), None);
    assert_eq!(
        (pause_reason(&run), paused_line(&run)),
        (PauseReason::Step, 4)
    );
    run.command(DebugCommand::Clear {
        line: 3,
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

#[test]
fn a_statement_that_asks_stops_at_its_breakpoint_once() {
    let mut run = Driver::debug("task t\n  if ask \"Ready?\"\n    do \"Go.\"\nstart t\n");
    break_line(&mut run, 2);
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
    let mut run = Driver::debug(
        "task t\n  do \"Start.\"\n  if ask \"Ready?\"\n    do \"Go.\"\n  let who = ask text \"Who?\"\n  do \"Bye {who}.\"\nstart t\n",
    );
    run.command(DebugCommand::Break {
        target: BreakTarget::Ask,
    })
    .unwrap();
    assert_step(run.stop(), "Start.");
    assert_eq!(run.stop(), None);
    assert_eq!(paused_line(&run), 3);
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
            hint: "give it as JSON: true or false, [\"a\", \"b\"], \"text\"".to_string(),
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
    assert_eq!(paused_line(&run), 5);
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

const STEPPING: &str = "task release\n  run build\n  run test\n  do \"Tag the release.\"\ntask build\n  do \"Build the app.\"\n  do \"Package it.\"\ntask test\n  do \"Run the tests.\"\nstart release\n";

#[test]
fn step_goes_into_a_call_finish_out_of_it_and_next_over_the_next() {
    let mut run = Driver::debug(STEPPING);
    break_line(&mut run, 2);
    assert_eq!(run.stop(), None);
    assert_eq!(paused_line(&run), 2);
    assert_eq!(run.command(DebugCommand::Step).unwrap().text, None);
    assert_eq!(
        (pause_reason(&run), paused_line(&run)),
        (PauseReason::Step, 6)
    );
    assert_eq!(run.machine.backtrace(None).unwrap().len(), 2);
    assert_eq!(run.machine.backtrace(None).unwrap()[0].name, "build");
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
        (PauseReason::Finish, 3)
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
        (PauseReason::Next, 4)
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
    let mut run = Driver::debug("task t\n  do \"One.\"\n  do \"Two.\"\nstart t\n");
    assert_step(run.stop(), "One.");
    run.command(DebugCommand::Pause).unwrap();
    assert_eq!(run.stop(), None);
    assert_eq!(
        (pause_reason(&run), paused_line(&run)),
        (PauseReason::Pause, 3)
    );
}

#[test]
fn an_event_breakpoint_stops_before_the_handler_it_matches() {
    let mut run = Driver::debug("on edit \"**\"\n  do \"Edited {subject}.\"\n");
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
        Value::text("CHANGELOG.md")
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
    let mut run = Driver::debug(
        "task t\n  let version = \"2.4\"\n  do \"Build {version}.\"\n  let version = ask text \"Which version?\"\n  do \"Tag {version}.\"\nstart t\n",
    );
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
    assert_eq!(paused_line(&run), 3);
    assert_eq!(
        run.machine.print("version", None).unwrap(),
        Value::text("2.4")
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
    assert_eq!(paused_line(&run), 5);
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
        "let repo = \"web\"\ntask t(v)\n  do \"x\"\ntask main\n  run t(\"2\")\nstart main\n",
    );
    assert_step(run.stop(), "x");
    assert_eq!(run.machine.print("v", None).unwrap(), Value::text("2"));
    assert_eq!(run.machine.print("repo", None).unwrap(), Value::text("web"));
    assert_eq!(
        run.machine.print("agent.model", None).unwrap(),
        Value::text("claude-test")
    );
    assert_eq!(run.machine.print("error", None).unwrap(), Value::text(""));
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
    let mut run = Driver::debug("task t\n  do \"x\"\nstart t\n");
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
            line: 2,
            file: None
        }),
        Err(RunError::NoBreakpoint { .. })
    ));
    assert!(matches!(
        run.command(DebugCommand::Assign {
            name: "x".to_string(),
            value: serde_json::json!(1),
            job: None
        }),
        Err(RunError::NothingRunning | RunError::NoVariable { .. })
    ));
    assert_eq!(run.machine.state().seq, seq);
}

#[test]
fn a_run_in_use_mode_refuses_changes_but_shows_itself() {
    let mut run = Driver::with(
        "task t\n  do \"x\"\nstart t\n",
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
    assert!(run.machine.inspect(&run.list_log).list_trace.len() <= 40);
}

#[test]
fn breakpoints_inside_a_subagents_job_stop_its_thread() {
    let mut run = Driver::with(
        "task t\n  async run w\n  do \"Main.\"\ntask w\n  do \"W1.\"\n  do \"W2.\"\nstart t\n",
        Some("claude"),
        Mode::Debug,
        ScriptedShell::new(),
    );
    break_line(&mut run, 6);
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
fn a_frame_that_ran_another_shows_at_its_run() {
    let mut run = Driver::debug(
        "task t\n  let v = \"1\"\n  run inner(v)\n  do \"After.\"\n\ntask inner(v)\n  do \"In {v}.\"\n\nstart t\n",
    );
    break_line(&mut run, 7);
    assert_eq!(run.stop(), None);
    let list_frames = run.machine.backtrace(None).unwrap();
    let list_lines: Vec<usize> = list_frames.iter().map(|frame| frame.line).collect();
    assert_eq!(list_lines, [7, 3]);
    assert_eq!(list_frames[1].map_variables["v"], Value::text("1"));
}

const ENTRY: &str =
    "on start\n  do \"Greet.\"\n\ntask t\n  do \"One.\"\n  do \"Two.\"\n\nstart t\n";

#[test]
fn a_run_that_stops_on_entry_runs_nothing_until_the_debugger_goes_on() {
    let mut run = Driver::debug_from_entry(ENTRY);
    assert_eq!(pause_reason(&run), PauseReason::Entry);
    assert_eq!(paused_line(&run), 0);
    assert_eq!(run.stop(), None);
    assert_eq!(run.stop(), None);
    assert_eq!(run.count("told"), 0);
    break_line(&mut run, 5);
    assert_step(run.command(DebugCommand::Continue).unwrap().text, "Greet.");
    assert_eq!(run.stop(), None);
    assert_eq!(pause_reason(&run), PauseReason::Breakpoint { id: 1 });
    assert_eq!(paused_line(&run), 5);
    assert_step(run.command(DebugCommand::Continue).unwrap().text, "One.");
    assert_step(run.stop(), "Two.");
}

#[test]
fn step_from_entry_stops_at_the_first_statement_and_a_breakpoint_there_still_hits() {
    let mut run = Driver::debug_from_entry(ENTRY);
    assert_eq!(run.command(DebugCommand::Step).unwrap().text, None);
    assert_eq!(pause_reason(&run), PauseReason::Step);
    assert_eq!(paused_line(&run), 2);
    let mut plain = Driver::debug_from_entry("task t\n  do \"One.\"\nstart t\n");
    break_line(&mut plain, 2);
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

const ASKING: &str = "let who = \"web\"\ntask t\n  let ok = ask \"Ready to ship {who}?\"\n  if ok\n    do \"Ship.\"\n  do \"Done.\"\n\nstart t\n";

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
            hint: "give it as JSON: true or false, [\"a\", \"b\"], \"text\"".to_string(),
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
    assert_eq!(paused_line(&run), 4);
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
    break_line(&mut elsewhere, 6);
    elsewhere.stop();
    elsewhere.yes(false);
    assert_eq!(elsewhere.stop(), None);
    assert_eq!(paused_line(&elsewhere), 6);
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
