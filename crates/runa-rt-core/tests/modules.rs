#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_rt_core::{
    AnswerValue, BreakTarget, Constant, DataFlow, DebugCommand, Event, EventBody, Mode,
    PauseReason, Pending, Point, RunError, RunStatus, ScriptedShell, ToldKind,
};

const DIAGNOSE: &str = "optimize/diagnose.runa";

fn multi(mode: Mode) -> Driver {
    Driver::of_program(
        multi_file_program(),
        None,
        mode,
        ScriptedShell::new(),
        false,
    )
}

fn told(run: &Driver, fragment: &str) -> Event {
    run.list_log
        .iter()
        .find(
            |event| matches!(&event.body, EventBody::Told { text, .. } if text.contains(fragment)),
        )
        .cloned()
        .unwrap_or_else(|| panic!("nothing told with {fragment:?}"))
}

fn break_at(run: &mut Driver, file: Option<&str>, line: usize) -> Result<(), RunError> {
    run.command(DebugCommand::Break {
        target: BreakTarget::Line {
            line,
            file: file.map(str::to_string),
        },
    })
    .map(|_| ())
}

#[test]
fn a_step_of_another_file_names_its_file_and_one_of_the_entry_does_not() {
    let mut run = multi(Mode::Use);
    let prepare = assert_step(run.stop(), "Prepare.");
    let prepare_line = line_with(COOKBOOK_MAIN, "Prepare.");
    assert!(
        prepare.starts_with(&format!("[cookbook pb, line {prepare_line}] Prepare.")),
        "{prepare}"
    );
    let diagnose = assert_step(run.stop(), "Diagnose memory above 0.8.");
    let diagnose_line = line_with(COOKBOOK_DIAGNOSE, "Diagnose");
    assert!(
        diagnose.contains(&format!(
            "[cookbook pb, {DIAGNOSE} line {diagnose_line}] Diagnose memory above 0.8."
        )),
        "{diagnose}"
    );
    let event = told(&run, "Diagnose memory");
    assert_eq!(event.file(), Some(DIAGNOSE));
    assert_eq!(event.line(), Some(diagnose_line));
    assert_eq!(told(&run, "Prepare.").file(), Some("main.runa"));
    let json = serde_json::to_value(&event).unwrap();
    assert_eq!(json["location"]["file"], DIAGNOSE);
    assert_eq!(json["location"]["span"]["start"]["line"], diagnose_line);
}

#[test]
fn a_modules_rules_are_told_as_its_task_begins_once_and_lifted_as_the_last_of_its_tasks_ends() {
    let mut run = multi(Mode::Use);
    run.stop();
    let diagnose = assert_step(run.stop(), "Diagnose memory");
    assert!(
        diagnose.contains(
            "Task optimize.diagnose.diagnose begins; until it ends, also keep to:\n- Save every report as pre_*."
        ),
        "{diagnose}"
    );
    let detail = assert_step(run.stop(), "Look closer at memory.");
    assert!(!detail.contains("Save every report"), "{detail}");
    let done = assert_step(run.stop(), "Done diagnosing.");
    assert!(!done.contains("no longer apply"), "{done}");
    let question = run.stop().unwrap();
    assert!(
        question.contains(
            "Task optimize.diagnose.diagnose has ended; these rules no longer apply:\n- Save every report as pre_*."
        ),
        "{question}"
    );
    let notes_line = line_with(COOKBOOK_NOTES, "Is the report written?");
    assert!(
        question.contains(&format!("[cookbook pb, notes.runa line {notes_line}]")),
        "{question}"
    );
}

#[test]
fn the_rules_in_force_as_a_session_starts_name_a_modules_rules_once() {
    let mut run = multi(Mode::Use);
    run.stop();
    run.stop();
    run.stop();
    let rules = run.session_start().unwrap();
    assert!(rules.contains("- Work in the project."), "{rules}");
    assert_eq!(
        rules.matches("Save every report as pre_*.").count(),
        1,
        "{rules}"
    );
    assert!(
        rules.contains("While task optimize.diagnose.diagnose runs:\n- Save every report"),
        "{rules}"
    );
}

#[test]
fn a_breakpoint_on_a_line_of_another_file_stops_there_and_steps_on() {
    let mut run = multi(Mode::Debug);
    let line = line_with(COOKBOOK_DIAGNOSE, "Diagnose");
    break_at(&mut run, Some(DIAGNOSE), line).unwrap();
    let breakpoint = run.machine.state().debug.list_breakpoints[0].clone();
    assert_eq!(
        breakpoint.target,
        BreakTarget::Line {
            line,
            file: Some(DIAGNOSE.to_string())
        }
    );
    run.stop();
    assert_eq!(run.stop(), None);
    let paused = run.machine.state().debug.paused.clone().unwrap();
    assert_eq!(paused.reason, PauseReason::Breakpoint { id: 1 });
    assert_eq!(
        (paused.file.as_deref(), paused.line),
        (Some(DIAGNOSE), line)
    );
    let inspection = run.machine.inspect(&run.list_log);
    let list_frames = &inspection.list_threads[0].list_frames;
    assert_eq!(list_frames[0].file.as_deref(), Some("main.runa"));
    assert_eq!(list_frames[1].file.as_deref(), Some(DIAGNOSE));
    assert_eq!(
        list_frames[1].map_variables["found"],
        Constant::str("memory")
    );
    assert_eq!(
        run.machine.print("threshold", None).unwrap(),
        Constant::str("0.8")
    );
    let reply = run.command(DebugCommand::Step).unwrap();
    assert!(reply.text.unwrap().contains("Diagnose memory above 0.8."));
    assert_eq!(run.stop(), None);
    let stepped = run.machine.state().debug.paused.clone().unwrap();
    assert_eq!(
        (stepped.file.as_deref(), stepped.line),
        (
            Some(DIAGNOSE),
            line_with(COOKBOOK_DIAGNOSE, "detail(found)")
        )
    );
    let backtrace = run.machine.backtrace(None).unwrap();
    assert_eq!(backtrace[0].name, "optimize.diagnose.diagnose");
    assert_eq!(backtrace[0].file.as_deref(), Some(DIAGNOSE));
    let reply = run.command(DebugCommand::Step).unwrap();
    assert_eq!(reply.text, None);
    let entered = run.machine.state().debug.paused.clone().unwrap();
    assert_eq!(
        (entered.file.as_deref(), entered.line),
        (Some(DIAGNOSE), line_with(COOKBOOK_DIAGNOSE, "Look closer"))
    );
}

#[test]
fn a_file_is_named_by_its_path_the_end_of_it_or_its_module_and_a_bare_line_is_the_entrys() {
    let mut run = multi(Mode::Debug);
    let line = line_with(COOKBOOK_DIAGNOSE, "Diagnose");
    for name in [
        "diagnose.runa",
        "optimize.diagnose",
        "/home/me/multi/optimize/diagnose.runa",
    ] {
        break_at(&mut run, Some(name), line).unwrap();
    }
    let list_breakpoints = run.machine.state().debug.list_breakpoints.clone();
    assert!(list_breakpoints.iter().all(|breakpoint| breakpoint.target
        == BreakTarget::Line {
            line,
            file: Some(DIAGNOSE.to_string())
        }));
    let entry_line = line_with(COOKBOOK_MAIN, "Deliver.");
    break_at(&mut run, None, entry_line).unwrap();
    assert_eq!(
        run.machine.state().debug.list_breakpoints[3].target,
        BreakTarget::Line {
            line: entry_line,
            file: Some("main.runa".to_string())
        }
    );
    assert_eq!(
        break_at(&mut run, None, 40),
        Err(RunError::NoStatementOnLine {
            line: 40,
            file: None
        })
    );
    assert_eq!(
        break_at(&mut run, Some(DIAGNOSE), 40)
            .unwrap_err()
            .to_string(),
        format!("no statement is on line 40 of {DIAGNOSE}")
    );
    assert_eq!(
        break_at(&mut run, Some("release.runa"), 1)
            .unwrap_err()
            .to_string(),
        "the program has no file release.runa; its files are main.runa, optimize/diagnose.runa, notes.runa"
    );
    run.command(DebugCommand::Clear {
        line,
        file: Some("diagnose.runa".to_string()),
    })
    .unwrap();
    assert_eq!(run.machine.state().debug.list_breakpoints.len(), 1);
    assert_eq!(
        run.command(DebugCommand::Clear { line, file: None })
            .unwrap_err()
            .to_string(),
        format!("no breakpoint on line {line}")
    );
}

#[test]
fn what_waits_and_what_went_unanswered_name_the_file() {
    let mut run = multi(Mode::Use);
    for _ in 0..5 {
        run.stop();
    }
    let line = line_with(COOKBOOK_NOTES, "Is the report written?");
    match run.machine.state().list_threads[0].pending.clone() {
        Some(Pending::Ask { line: at, file, .. }) => {
            assert_eq!((at, file.as_deref()), (line, Some("notes.runa")));
        }
        other => panic!("not asked: {other:?}"),
    }
    for _ in 0..4 {
        run.stop();
    }
    let message = format!("the question on notes.runa line {line} went unanswered");
    let raised = run
        .bodies()
        .into_iter()
        .find_map(|body| match body {
            EventBody::Raised { failure } => Some(failure.message.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(raised, message);
    let failed = run
        .bodies()
        .into_iter()
        .find_map(|body| match body {
            EventBody::RunFailed { error } => Some(error.clone()),
            _ => None,
        })
        .unwrap();
    assert!(failed.contains(&message), "{failed}");
    assert!(matches!(
        &run.machine.state().status,
        RunStatus::Failed { error } if error.contains(&message)
    ));
}

#[test]
fn the_context_at_a_point_names_the_file_and_a_modules_globals_by_module() {
    let mut run = multi(Mode::Use);
    for _ in 0..5 {
        run.stop();
    }
    run.answer(AnswerValue::Yes(true)).unwrap();
    let flow = DataFlow::new(run.machine.program(), &run.list_log);
    let seq = told(&run, "Diagnose memory").seq;
    let context = flow.context_at(Point::Seq { seq }).unwrap();
    assert_eq!(context.file.as_deref(), Some(DIAGNOSE));
    assert_eq!(context.entry.as_deref(), Some("main.runa"));
    assert_eq!(
        context.map_globals["optimize.diagnose.threshold"],
        Constant::str("0.8")
    );
    let end = flow.context_at(Point::End).unwrap();
    let list_files: Vec<(ToldKind, Option<&str>)> = end
        .list_told
        .iter()
        .map(|record| (record.what, record.file.as_deref()))
        .collect();
    assert_eq!(list_files[0], (ToldKind::Step, Some("main.runa")));
    assert_eq!(list_files[1], (ToldKind::Step, Some(DIAGNOSE)));
    assert_eq!(end.list_answers[0].file.as_deref(), Some("notes.runa"));
}

#[test]
fn an_event_logged_before_programs_had_many_files_reads_with_no_file() {
    let line = r#"{"seq":3,"at_ms":1,"thread":0,"location":{"frame":1,"function":0,"pc":0,"span":null},"kind":"warned","text":"careful"}"#;
    let event: Event = serde_json::from_str(line).unwrap();
    assert_eq!(event.file(), None);
    assert_eq!(event.location.unwrap().file, None);
}
