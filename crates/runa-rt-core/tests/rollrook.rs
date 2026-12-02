#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_rt_core::{Constant, EventBody, Mode, Replay, RollRookClient, ScriptedShell};

const MORNING: &str = r#"from runa import Do, Failure, Start
from rollrook import AskUser, ListMail, Notify, ReadMail

def morning():
    unread = ListMail(unread=True)
    first = ReadMail(unread[0]["id"])
    tone = AskUser(f"Reply to {first['from']} how?", choices=["short", "warm"])
    Notify("Drafting", tone)
    Do(f"Draft a {tone} reply to: {first['body']}")

Start(morning)
"#;

fn record(list_entries: &[(&str, &str)]) -> Constant {
    Constant::Dict {
        list_entries: list_entries
            .iter()
            .map(|(key, value)| (Constant::str(*key), Constant::str(*value)))
            .collect(),
    }
}

fn morning_run() -> Driver {
    let shell = ScriptedShell::new().with_rollrook(vec![
        Ok(Constant::List {
            list_items: vec![record(&[("id", "42"), ("from", "Ada <ada@example.com>")])],
        }),
        Ok(record(&[
            ("id", "42"),
            ("from", "Ada <ada@example.com>"),
            ("body", "Lunch?"),
        ])),
        Ok(Constant::str("warm")),
        Ok(Constant::None),
    ]);
    Driver::with(MORNING, Some("claude"), Mode::Use, shell)
}

#[test]
fn calls_to_rollrook_give_their_answers_and_are_each_logged() {
    let mut run = morning_run();
    assert_step(run.stop(), "Draft a warm reply to: Lunch?");
    assert_eq!(run.count("rollrook_called"), 4);
    let ask = run
        .bodies()
        .into_iter()
        .find_map(|body| match body {
            EventBody::RollRookCalled {
                call,
                map_args,
                answer,
                ..
            } if call.as_str() == "AskUser" => Some((map_args.clone(), answer.clone())),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        ask.0.get("question"),
        Some(&Constant::str("Reply to Ada <ada@example.com> how?"))
    );
    assert_eq!(ask.1, Some(Constant::str("warm")));
}

#[test]
fn a_run_that_called_rollrook_replays_with_the_answers_it_had() {
    let mut run = morning_run();
    run.stop();
    let rebuilt = Replay::new(run.machine.program(), &run.list_log)
        .rebuild()
        .unwrap();
    assert_eq!(rebuilt.state(), run.machine.state());
}

#[test]
fn without_rollrook_a_call_raises_a_failure_a_try_catches() {
    let source = r#"from runa import Do, Failure, Start
from rollrook import AskUser

def main():
    try:
        answer = AskUser("Ready?")
    except Failure as failure:
        answer = str(failure)
    Do(f"Go on: {answer}")

Start(main)
"#;
    let mut run = Driver::new(source);
    assert_step(run.stop(), RollRookClient::ROLLROOK_NO_HOST);
    let failed = run.bodies().into_iter().any(|body| {
        matches!(body, EventBody::RollRookCalled { failure: Some(failure), answer: None, .. } if failure == RollRookClient::ROLLROOK_NO_HOST)
    });
    assert!(failed);
    let rebuilt = Replay::new(run.machine.program(), &run.list_log)
        .rebuild()
        .unwrap();
    assert_eq!(rebuilt.state(), run.machine.state());
}

#[test]
fn a_declined_question_raises_the_users_refusal() {
    let source = r#"from runa import Do, Failure, Start
from rollrook import AskUser

def main():
    try:
        AskUser("Ready?")
        Do("Go on.")
    except Failure as failure:
        Do(f"Stop: {failure}")

Start(main)
"#;
    let shell =
        ScriptedShell::new().with_rollrook(vec![Err("the user declined to answer".to_string())]);
    let mut run = Driver::with(source, Some("claude"), Mode::Use, shell);
    assert_step(run.stop(), "Stop: the user declined to answer");
}

#[test]
fn arguments_out_of_range_raise_value_error_before_asking() {
    let source = r#"from runa import Do, Start
from rollrook import ListEvents

def main():
    try:
        ListEvents(days=0)
    except ValueError as failure:
        Do(f"Bad: {failure}")

Start(main)
"#;
    let shell = ScriptedShell::new().with_rollrook(Vec::new());
    let mut run = Driver::with(source, Some("claude"), Mode::Use, shell);
    assert_step(run.stop(), "Bad: ListEvents's days is from 1 to 366, not 0");
    assert_eq!(run.count("rollrook_called"), 0);
}
