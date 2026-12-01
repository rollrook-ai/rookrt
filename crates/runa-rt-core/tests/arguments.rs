#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_rt_core::{
    Constant, DataFlow, Env, EventBody, ForkChange, ForkRequest, Input, Machine, RunError,
    ScriptedShell,
};
use std::collections::BTreeMap;

const RELEASE: &str = r#"from runa import Do, Start

def release(version, files: list[str], signed: bool, retries: int = 2):
    Do(f"Release {version}.")
    for file in files:
        Do(f"Ship {file}.")
    if signed:
        Do(f"Sign {version}, retrying {retries + 1} times.")

Start(release)
"#;

fn release_args() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("version".to_string(), "2.4".to_string()),
        ("files".to_string(), "[\"a.tar\", \"b.tar\"]".to_string()),
        ("signed".to_string(), "true".to_string()),
    ])
}

fn text(value: &str) -> Constant {
    Constant::Str {
        value: value.to_string(),
    }
}

#[test]
fn the_start_task_takes_the_runs_arguments_in_its_parameters() {
    let mut run = Driver::launched(RELEASE, release_args()).unwrap();
    assert_step(run.stop(), "Release 2.4.");
    assert_step(run.stop(), "Ship a.tar.");
    assert_step(run.stop(), "Ship b.tar.");
    assert_step(run.stop(), "Sign 2.4, retrying 3 times.");
    assert_eq!(run.stop(), None);
    let mut map_args = release_args();
    map_args.insert("retries".to_string(), "4".to_string());
    map_args.insert("files".to_string(), "[]".to_string());
    let mut run = Driver::launched(RELEASE, map_args).unwrap();
    assert_step(run.stop(), "Release 2.4.");
    assert_step(run.stop(), "Sign 2.4, retrying 5 times.");
}

#[test]
fn each_argument_is_parsed_by_its_parameters_annotation_and_defaults_fill_the_rest() {
    let program = compile(RELEASE);
    let list_args = Machine::start_arguments(&program, &release_args()).unwrap();
    assert_eq!(
        list_args,
        vec![
            text("2.4"),
            Constant::List {
                list_items: vec![text("a.tar"), text("b.tar")],
            },
            Constant::Bool { value: true },
            Constant::Int { value: 2 },
        ]
    );
    let mut map_args = release_args();
    map_args.insert("version".to_string(), "3".to_string());
    let list_args = Machine::start_arguments(&program, &map_args).unwrap();
    assert_eq!(list_args[0], text("3"));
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
    map_args.insert("notes".to_string(), "x".to_string());
    assert_eq!(
        Driver::launched(RELEASE, map_args).unwrap_err(),
        RunError::UnknownArgument {
            task: "release".to_string(),
            name: "notes".to_string(),
            takes: "version, files, signed, retries".to_string(),
        }
    );
    let lone = "from runa import Do, Start\n\ndef a():\n    Do(\"x\")\n\nStart(a)\n";
    let map_args = BTreeMap::from([("x".to_string(), "false".to_string())]);
    assert_eq!(
        Driver::launched(lone, map_args.clone()).unwrap_err(),
        RunError::UnknownArgument {
            task: "a".to_string(),
            name: "x".to_string(),
            takes: "none".to_string(),
        }
    );
    assert_eq!(
        Driver::launched(
            "from runa import Do, OnIdle\n\n@OnIdle\ndef idle():\n    Do(\"x\")\n",
            map_args
        )
        .unwrap_err(),
        RunError::ArgumentsWithoutStart
    );
    assert!(Driver::launched(lone, BTreeMap::new()).is_ok());
}

#[test]
fn an_argument_that_does_not_parse_as_its_parameters_type_refuses_the_launch() {
    for (parameter, wrong) in [
        ("signed", "maybe"),
        ("files", "a.tar"),
        ("files", "[1, 2]"),
        ("retries", "two"),
    ] {
        let mut map_args = release_args();
        map_args.insert(parameter.to_string(), wrong.to_string());
        let error = Driver::launched(RELEASE, map_args).unwrap_err();
        assert!(
            matches!(
                &error,
                RunError::BadArgument { task, parameter: refused, .. }
                    if task == "release" && refused == parameter
            ),
            "{parameter} = {wrong}: {error:?}"
        );
    }
}

#[test]
fn arguments_read_from_json_are_text_as_is_and_any_other_value_as_its_json() {
    let value =
        serde_json::json!({"version": "2.4", "files": ["a.tar"], "signed": false, "retries": 3});
    let map_args = Machine::arguments_from_json(value.as_object().unwrap());
    assert_eq!(map_args["version"], "2.4");
    assert_eq!(map_args["files"], "[\"a.tar\"]");
    assert_eq!(map_args["signed"], "false");
    assert_eq!(map_args["retries"], "3");
    let list_args = Machine::start_arguments(&compile(RELEASE), &map_args).unwrap();
    assert_eq!(
        list_args,
        vec![
            text("2.4"),
            Constant::List {
                list_items: vec![text("a.tar")],
            },
            Constant::Bool { value: false },
            Constant::Int { value: 3 },
        ]
    );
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
