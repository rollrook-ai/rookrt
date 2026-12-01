#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_rt_core::{
    AnsweredBy, Constant, DataFlow, Env, EventBody, FlowError, ForkChange, ForkRequest, Input,
    Place, Point, Replay, RunDiff, RunStatus, ScriptedShell, ToldKind,
};

const RELEASE: &str = "from runa import Ask, AskText, Do, Sh, Start, Warn

repo = \"web\"


def release():
    version = AskText(\"Which version?\")
    tests = Sh(\"make test\")
    if Ask(\"Do the tests pass?\"):
        Do(f\"Tag {repo} {version}.\")
    else:
        Warn(f\"tests failed on {version}\")
        Do(\"Fix the tests.\")


Start(release)
";

fn release() -> Driver {
    let shell = ScriptedShell::new().on("make test", true, "12 passed\n");
    let mut run = Driver::with(RELEASE, Some("claude"), runa_rt_core::Mode::Use, shell);
    run.stop();
    run.answer(runa_rt_core::AnswerValue::Text("2.4".to_string()))
        .unwrap();
    run.stop();
    run.yes(true);
    run.stop();
    run
}

fn seq_of(run: &Driver, test: impl Fn(&EventBody) -> bool) -> u64 {
    run.list_log
        .iter()
        .find(|event| test(&event.body))
        .unwrap()
        .seq
}

fn fork(run: &Driver, request: &ForkRequest) -> runa_rt_core::Forked {
    let mut shell = ScriptedShell::new().on("make test", false, "3 failed\n");
    let mut env = Env {
        shell: &mut shell,
        now_ms: 99_000,
    };
    DataFlow::new(run.machine.program(), &run.list_log)
        .fork(request, &mut env)
        .unwrap()
}

#[test]
fn the_context_at_a_point_holds_variables_globals_steps_answers_and_commands() {
    let run = release();
    let flow = DataFlow::new(run.machine.program(), &run.list_log);
    let tests_written = seq_of(
        &run,
        |body| matches!(body, EventBody::SlotWritten { name: Some(name), .. } if name == "tests"),
    );
    let context = flow.context_at(Point::Seq { seq: tests_written }).unwrap();
    let frame = &context.list_threads[0].list_frames[0];
    assert_eq!(frame.map_variables["version"], Constant::str("2.4"));
    assert!(matches!(
        frame.map_variables["tests"],
        Constant::ShResult { ok: true, .. }
    ));
    assert_eq!(context.map_globals["repo"], Constant::str("web"));
    assert_eq!(context.list_told.len(), 1);
    assert_eq!(context.list_told[0].what, ToldKind::Question);
    assert_eq!(context.list_answers.len(), 1);
    assert_eq!(context.list_answers[0].answer.why, "because");
    assert_eq!(context.list_commands[0].result.out, "12 passed\n");
    assert_eq!(context.line, Some(line_with(RELEASE, "Sh(")));
    let end = flow.context_at(Point::End).unwrap();
    assert_eq!(end.list_told.len(), 3);
    assert!(end.list_told[2].text.contains("Tag web 2.4."));
    assert_eq!(end.list_answers.len(), 2);
    let earlier = flow.context_at(Point::Seq { seq: 2 }).unwrap();
    assert!(
        earlier.list_threads[0].list_frames[0]
            .map_variables
            .is_empty()
    );
    assert!(flow.context_at(Point::Seq { seq: 10_000 }).is_err());
}

#[test]
fn a_point_can_be_named_by_the_instruction_and_the_time_the_run_was_there() {
    let mut run = Driver::new(
        "from runa import Do, Start


def t():
    for x in [\"a\", \"b\"]:
        Do(f\"{x}\")


Start(t)
",
    );
    run.stop();
    run.stop();
    run.stop();
    let flow = DataFlow::new(run.machine.program(), &run.list_log);
    let do_place = run
        .list_log
        .iter()
        .find(|event| matches!(event.body, EventBody::Told { .. }))
        .unwrap()
        .location
        .clone()
        .unwrap();
    let place = Place {
        function: do_place.function,
        pc: do_place.pc,
    };
    let second = flow.context_at(Point::Place { place, hit: 2 }).unwrap();
    let first = flow.context_at(Point::Place { place, hit: 1 }).unwrap();
    assert_eq!(
        first.list_threads[0].list_frames[0].map_variables["x"],
        Constant::str("a")
    );
    assert!(second.seq > first.seq);
    assert!(matches!(
        flow.resolve(Point::Place { place, hit: 99 }),
        Err(FlowError::NoPoint(_))
    ));
}

#[test]
fn a_fork_with_another_answer_replays_to_it_then_goes_its_own_way() {
    let run = release();
    let answer = seq_of(
        &run,
        |body| matches!(body, EventBody::Input { input: Input::Answer { answer, .. } } if answer.value == runa_rt_core::AnswerValue::Yes(true)),
    );
    let mut forked = fork(
        &run,
        &ForkRequest {
            run_id: "r2".to_string(),
            session_id: Some("s-2".to_string()),
            at_seq: answer,
            change: ForkChange::Answer {
                value: serde_json::json!(false),
                why: "what if they failed".to_string(),
            },
        },
    );
    assert_eq!(forked.reply.text, None);
    assert_eq!(forked.machine.state().status, RunStatus::Waiting);
    let mut shell = ScriptedShell::new();
    let mut env = Env {
        shell: &mut shell,
        now_ms: 100_000,
    };
    let reply = forked
        .machine
        .apply(Input::TurnEnded { tokens: Some(50) }, &mut env)
        .unwrap();
    assert!(reply.text.unwrap().contains("Fix the tests."));
    assert_eq!(reply.list_warnings, vec!["tests failed on 2.4".to_string()]);
    assert!(shell.list_commands.is_empty());
    let list_fork_log = forked.machine.take_events();
    let rebuilt = Replay::new(forked.machine.program(), &list_fork_log)
        .rebuild()
        .unwrap();
    assert_eq!(rebuilt.state(), forked.machine.state());
    assert_eq!(forked.machine.state().run_id, "r2");
    assert_eq!(forked.machine.state().session_id.as_deref(), Some("s-2"));

    let diff = RunDiff::between(
        &DataFlow::new(run.machine.program(), &run.list_log),
        &DataFlow::new(forked.machine.program(), &list_fork_log),
    )
    .unwrap();
    let divergence = diff.divergence.clone().unwrap();
    assert_eq!(divergence.a.unwrap().seq, answer);
    assert!(matches!(
        divergence.b.unwrap().body,
        EventBody::Input { input: Input::Answer { answer, .. } } if answer.by == AnsweredBy::Fork
    ));
    assert!(
        diff.told
            .a
            .iter()
            .any(|told| told.text.contains("Tag web 2.4."))
    );
    assert!(
        diff.told
            .b
            .iter()
            .any(|told| told.text.contains("Fix the tests."))
    );
    assert_eq!(diff.answers.b[0].answer.why, "what if they failed");
    assert_eq!(diff.tokens.a, None);
    assert_eq!(diff.tokens.b, Some(50));
    assert_eq!((diff.time_ms.a, diff.time_ms.b), (1000, 1000));
    assert!(diff.total_ms.b > diff.total_ms.a);
    assert_eq!((diff.run_a.as_str(), diff.run_b.as_str()), ("r1", "r2"));
}

#[test]
fn a_fork_that_changes_a_variable_stops_just_after_the_point_and_goes_on_from_there() {
    let run = release();
    let set_version = seq_of(
        &run,
        |body| matches!(body, EventBody::SlotWritten { name: Some(name), .. } if name == "version"),
    );
    let mut forked = fork(
        &run,
        &ForkRequest {
            run_id: "r3".to_string(),
            session_id: None,
            at_seq: set_version,
            change: ForkChange::Variable {
                name: "version".to_string(),
                value: "\"9.9\"".to_string(),
                job: None,
            },
        },
    );
    let text = forked.reply.text.clone().unwrap();
    assert!(text.contains("Do the tests pass?"));
    assert!(text.contains("runa-rt answer --run r3 yes"));
    let list_fork_log = forked.machine.take_events();
    assert!(list_fork_log.iter().any(|event| matches!(
        &event.body,
        EventBody::Sh { result, .. } if result.out == "3 failed\n"
    )));
    let rebuilt = Replay::new(forked.machine.program(), &list_fork_log)
        .rebuild()
        .unwrap();
    assert_eq!(rebuilt.state(), forked.machine.state());
    let diff = RunDiff::between(
        &DataFlow::new(run.machine.program(), &run.list_log),
        &DataFlow::new(forked.machine.program(), &list_fork_log),
    )
    .unwrap();
    assert_eq!(
        diff.common_events,
        usize::try_from(set_version).unwrap() - 1
    );
    assert!(
        diff.list_variables
            .iter()
            .any(|variable| variable.name == "version"
                && variable.a == Some(Constant::str("2.4"))
                && variable.b == Some(Constant::str("9.9")))
    );
}

#[test]
fn a_fork_changing_nothing_is_a_copy_and_compares_equal_to_its_parent() {
    let run = release();
    let last = run.machine.state().seq;
    let forked = fork(
        &run,
        &ForkRequest {
            run_id: "r4".to_string(),
            session_id: Some(SESSION.to_string()),
            at_seq: last,
            change: ForkChange::Nothing,
        },
    );
    let list_fork_log: Vec<_> = forked.machine.events().to_vec();
    let flow_a = DataFlow::new(run.machine.program(), &run.list_log);
    let flow_b = DataFlow::new(forked.machine.program(), &list_fork_log);
    let diff = RunDiff::between(&flow_a, &flow_b).unwrap();
    assert_eq!(diff.common_events, run.list_log.len() - 1);
    assert!(diff.list_variables.is_empty());
    let same = RunDiff::between(&flow_a, &flow_a).unwrap();
    assert_eq!(same.divergence, None);
}

#[test]
fn a_fork_with_an_answer_must_be_made_at_an_answer() {
    let run = release();
    let mut shell = ScriptedShell::new();
    let mut env = Env {
        shell: &mut shell,
        now_ms: 1,
    };
    let error = DataFlow::new(run.machine.program(), &run.list_log)
        .fork(
            &ForkRequest {
                run_id: "r5".to_string(),
                session_id: None,
                at_seq: 2,
                change: ForkChange::Answer {
                    value: serde_json::json!(true),
                    why: String::new(),
                },
            },
            &mut env,
        )
        .err()
        .unwrap();
    assert_eq!(error, FlowError::NotAnAnswer { seq: 2 });
}

const ASKED_AT_A_STOP: &str = "from runa import Ask, Do, Start


def t():
    ok = Ask(\"Ready to ship?\")
    if ok:
        Do(\"Ship.\")
    Do(\"Done.\")


Start(t)
";

fn debugger_answer(run: &mut Driver, yes: bool) {
    run.command(runa_rt_core::DebugCommand::Answer {
        value: serde_json::json!(yes),
        why: "from the debugger".to_string(),
        job: None,
    })
    .unwrap();
}

fn debugger_answer_seq(run: &Driver) -> u64 {
    seq_of(run, |body| {
        matches!(
            body,
            EventBody::Input {
                input: Input::Debug {
                    command: runa_rt_core::DebugCommand::Answer { .. }
                }
            }
        )
    })
}

fn fork_with_no(run: &Driver, at_seq: u64) -> runa_rt_core::Forked {
    fork(
        run,
        &ForkRequest {
            run_id: "r2".to_string(),
            session_id: None,
            at_seq,
            change: ForkChange::Answer {
                value: serde_json::json!(false),
                why: "what if not".to_string(),
            },
        },
    )
}

#[test]
fn a_fork_at_an_answer_the_debugger_gave_at_a_stop_goes_on_with_the_new_one() {
    let mut run = Driver::debug(ASKED_AT_A_STOP);
    run.command(runa_rt_core::DebugCommand::Break {
        target: runa_rt_core::BreakTarget::Ask,
    })
    .unwrap();
    assert_eq!(run.stop(), None);
    debugger_answer(&mut run, true);
    assert_step(
        run.command(runa_rt_core::DebugCommand::Continue)
            .unwrap()
            .text,
        "Ship.",
    );
    let mut forked = fork_with_no(&run, debugger_answer_seq(&run));
    assert_step(forked.reply.text.clone(), "Done.");
    let list_fork_log = forked.machine.take_events();
    let answer = list_fork_log
        .iter()
        .find_map(|event| match &event.body {
            EventBody::Answered { answer, .. } => Some(answer.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(answer.by, AnsweredBy::Fork);
    assert!(!list_fork_log.iter().any(|event| matches!(
        &event.body,
        EventBody::Told {
            what: ToldKind::Question,
            ..
        }
    )));
    let rebuilt = Replay::new(forked.machine.program(), &list_fork_log)
        .rebuild()
        .unwrap();
    assert_eq!(rebuilt.state(), forked.machine.state());
}

#[test]
fn a_fork_at_an_answer_the_debugger_gave_to_a_question_put_to_the_agent_waits_for_its_turn() {
    let mut run = Driver::debug(ASKED_AT_A_STOP);
    assert!(run.stop().unwrap().contains("Ready to ship?"));
    debugger_answer(&mut run, true);
    assert_step(run.stop(), "Ship.");
    let forked = fork_with_no(&run, debugger_answer_seq(&run));
    assert_eq!(forked.reply.text, None);
    assert_eq!(forked.machine.state().status, RunStatus::Waiting);
}
