#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_rt_core::{
    DataFlow, Env, EventBody, ForkChange, ForkRequest, Input, Machine, RunArgument, RunError,
    ScriptedShell,
};
use std::collections::BTreeMap;

const RELEASE: &str = "task release(version, files, signed)\n  do \"Release {version}.\"\n  for file in files\n    do \"Ship {file}.\"\n  if signed\n    do \"Sign {version}.\"\nstart release\n";

fn release_args() -> BTreeMap<String, RunArgument> {
    BTreeMap::from([
        ("version".to_string(), RunArgument::Text("2.4".to_string())),
        (
            "files".to_string(),
            RunArgument::List(vec!["a.tar".to_string(), "b.tar".to_string()]),
        ),
        ("signed".to_string(), RunArgument::Answer(true)),
    ])
}

#[test]
fn the_start_task_takes_the_runs_arguments_in_its_parameters() {
    let mut run = Driver::launched(RELEASE, release_args()).unwrap();
    assert_step(run.stop(), "Release 2.4.");
    assert_step(run.stop(), "Ship a.tar.");
    assert_step(run.stop(), "Ship b.tar.");
    assert_step(run.stop(), "Sign 2.4.");
    assert_eq!(run.stop(), None);
}

#[test]
fn a_run_does_not_start_without_a_value_for_each_parameter_and_no_other() {
    let mut map_args = release_args();
    map_args.remove("version");
    assert_eq!(
        Driver::launched(RELEASE, map_args).unwrap_err().to_string(),
        "task release takes version; give it a value"
    );
    let mut map_args = release_args();
    map_args.insert("notes".to_string(), RunArgument::Text("x".to_string()));
    assert_eq!(
        Driver::launched(RELEASE, map_args).unwrap_err(),
        RunError::UnknownArgument {
            task: "release".to_string(),
            name: "notes".to_string(),
            takes: "version, files, signed".to_string(),
        }
    );
    let map_args = BTreeMap::from([("x".to_string(), RunArgument::Answer(false))]);
    assert_eq!(
        Driver::launched("task a\n  do \"x\"\nstart a\n", map_args.clone()).unwrap_err(),
        RunError::UnknownArgument {
            task: "a".to_string(),
            name: "x".to_string(),
            takes: "none".to_string(),
        }
    );
    assert_eq!(
        Driver::launched("on idle\n  do \"x\"\n", map_args).unwrap_err(),
        RunError::ArgumentsWithoutStart
    );
    assert!(Driver::launched("task a\n  do \"x\"\nstart a\n", BTreeMap::new()).is_ok());
}

#[test]
fn arguments_read_from_json_are_text_lists_or_answers_only() {
    let program = compile(RELEASE);
    let value = serde_json::json!({"version": "2.4", "files": ["a.tar"], "signed": false});
    let map_args = Machine::arguments_from_json(&program, value.as_object().unwrap()).unwrap();
    assert_eq!(
        map_args["files"],
        RunArgument::List(vec!["a.tar".to_string()])
    );
    assert_eq!(map_args["signed"], RunArgument::Answer(false));
    for wrong in [
        serde_json::json!({"version": 2}),
        serde_json::json!({"version": null}),
        serde_json::json!({"version": [1]}),
        serde_json::json!({"version": {"a": "b"}}),
    ] {
        assert_eq!(
            Machine::arguments_from_json(&program, wrong.as_object().unwrap()).unwrap_err(),
            RunError::WrongArgumentKind {
                task: "release".to_string(),
                parameter: "version".to_string(),
            }
        );
    }
}

#[test]
fn the_arguments_are_kept_in_the_log_so_a_replay_and_a_fork_take_them_again() {
    let mut run = Driver::launched(RELEASE, release_args()).unwrap();
    run.stop();
    run.stop();
    let started = run
        .list_log
        .iter()
        .find_map(|event| match &event.body {
            EventBody::Input {
                input: Input::Start { options },
            } => Some(options.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(started.map_args, release_args());
    let at_seq = run.list_log.last().unwrap().seq;
    let mut shell = ScriptedShell::new();
    let mut env = Env {
        shell: &mut shell,
        now_ms: 99_000,
    };
    let mut forked = DataFlow::new(run.machine.program(), &run.list_log)
        .fork(
            &ForkRequest {
                run_id: "r2".to_string(),
                session_id: Some("s-2".to_string()),
                at_seq,
                change: ForkChange::Nothing,
            },
            &mut env,
        )
        .unwrap();
    let list_fork_log = forked.machine.take_events();
    assert!(list_fork_log.iter().any(|event| matches!(
        &event.body,
        EventBody::Input { input: Input::Start { options } } if options.map_args == release_args()
    )));
    let reply = forked
        .machine
        .apply(Input::TurnEnded { tokens: None }, &mut env)
        .unwrap();
    assert!(reply.text.unwrap().contains("Ship b.tar."));
}

#[test]
fn a_log_written_before_there_were_arguments_still_reads() {
    let options: runa_rt_core::RunOptions = serde_json::from_value(serde_json::json!({
        "run_id": "r1",
        "session_id": "s-1",
        "cookbook": "pb",
        "project": "/project",
        "mode": "use",
        "harness": null,
        "model": null,
        "fork": null,
    }))
    .unwrap();
    assert!(options.map_args.is_empty());
    let value = serde_json::to_value(&options).unwrap();
    assert!(value.get("args").is_none());
}
