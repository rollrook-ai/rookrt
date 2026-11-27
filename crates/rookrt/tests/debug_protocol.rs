#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use rookrt_debug::{Codec, Message};
use serde_json::{Value as Json, json};
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::Duration;

const RELEASE: &str = "task release\n  let version = \"2.4\"\n  do \"Cut tmp-release and build it.\"\n  if ask \"Do the tests pass?\"\n    do \"Tag version {version}.\"\nstart release\n";

fn request(rt: &Rt, session: &str, command: &str, arguments: Json) -> Json {
    let message = json!({"seq": 1, "type": "request", "command": command, "arguments": arguments});
    rt.json(&[
        "debug-request",
        "--session",
        session,
        "--json",
        &message.to_string(),
    ])
}

fn events_named<'a>(exchange: &'a Json, name: &str) -> Vec<&'a Json> {
    exchange["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["event"] == name)
        .collect()
}

#[test]
fn a_request_at_a_time_stops_shows_changes_and_moves_a_run_on() {
    let rt = Rt::new("dap-request");
    let run = rt.start(RELEASE, "s1", &["--mode", "debug", "--no-stop-on-entry"]);
    let set = request(
        &rt,
        "s1",
        "setBreakpoints",
        json!({"breakpoints": [{"line": 4}, {"line": 99}]}),
    );
    assert_eq!(set["response"]["success"], true);
    assert_eq!(set["response"]["body"]["breakpoints"][0]["verified"], true);
    assert_eq!(
        set["response"]["body"]["breakpoints"][1]["message"],
        "no statement is on line 99"
    );
    assert_eq!(events_named(&set, "breakpoint").len(), 1);
    assert_has(&rt.stop("claude", "s1"), "Cut tmp-release");
    assert_eq!(rt.stop("claude", "s1"), None);
    let events = request(&rt, "s1", "events", json!({"afterSeq": 0}));
    let list_events = events["response"]["body"]["events"].as_array().unwrap();
    let stopped = list_events
        .iter()
        .find(|event| event["event"] == "stopped")
        .unwrap();
    assert_eq!(stopped["body"]["reason"], "breakpoint");
    assert_eq!(stopped["body"]["line"], 4);
    assert_eq!(
        stopped["body"]["lineText"],
        "  if ask \"Do the tests pass?\""
    );
    let trace = request(&rt, "s1", "stackTrace", json!({"threadId": 1}));
    let frame = &trace["response"]["body"]["stackFrames"][0];
    assert_eq!(
        (frame["name"].clone(), frame["line"].clone()),
        (json!("release"), json!(4))
    );
    let frame_id = frame["id"].as_u64().unwrap();
    let scopes = request(&rt, "s1", "scopes", json!({"frameId": frame_id}));
    let list_scopes = scopes["response"]["body"]["scopes"].as_array().unwrap();
    let names: Vec<&str> = list_scopes
        .iter()
        .map(|scope| scope["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Locals", "Run", "Agent", "Globals"]);
    assert_eq!(list_scopes[2]["expensive"], true);
    let locals = list_scopes[0]["variablesReference"].as_u64().unwrap();
    let variables = request(
        &rt,
        "s1",
        "variables",
        json!({"variablesReference": locals}),
    );
    assert_eq!(
        variables["response"]["body"]["variables"][0],
        json!({"name": "version", "value": "\"2.4\"", "type": "text", "variablesReference": 0, "evaluateName": "version"})
    );
    let changed = request(
        &rt,
        "s1",
        "setVariable",
        json!({"variablesReference": locals, "name": "version", "value": "\"2.4.1\""}),
    );
    assert_eq!(changed["response"]["body"]["value"], "\"2.4.1\"");
    let printed = request(&rt, "s1", "evaluate", json!({"expression": "version"}));
    assert_eq!(printed["response"]["body"]["result"], "\"2.4.1\"");
    let missing = request(&rt, "s1", "evaluate", json!({"expression": "nothing"}));
    assert_eq!(missing["response"]["success"], false);
    let continued = request(&rt, "s1", "continue", json!({"threadId": 1}));
    assert!(
        continued["response"]["body"]["instruction"]["text"]
            .as_str()
            .unwrap()
            .contains("Do the tests pass?")
    );
    assert_eq!(events_named(&continued, "continued").len(), 1);
    let answered = request(&rt, "s1", "answer", json!({"value": true, "why": "green"}));
    assert_eq!(
        answered["response"]["body"]["pending"]["answer"]["value"],
        true
    );
    assert_has(&rt.stop("claude", "s1"), "Tag version 2.4.1.");
    let inspected = request(&rt, "s1", "inspect", Json::Null);
    assert_eq!(inspected["response"]["body"]["run"]["run_id"], run);
    assert_eq!(
        inspected["response"]["body"]["lines"]["4"],
        "  if ask \"Do the tests pass?\""
    );
}

#[test]
fn a_request_refused_says_why_and_a_message_that_is_no_request_fails() {
    let rt = Rt::new("dap-refused");
    rt.start(RELEASE, "s2", &[]);
    let refused = request(&rt, "s2", "next", json!({"threadId": 1}));
    assert_eq!(refused["response"]["success"], false);
    assert!(
        refused["response"]["message"]
            .as_str()
            .unwrap()
            .contains("use mode")
    );
    let unknown = request(&rt, "s2", "restartFrame", Json::Null);
    assert!(
        unknown["response"]["message"]
            .as_str()
            .unwrap()
            .contains("not a request rookrt takes")
    );
    let bad = rt.run(
        &["debug-request", "--session", "s2", "--json", "{\"seq\": 1}"],
        "",
    );
    assert!(!bad.is_ok);
    assert!(bad.stderr.contains("--json is not a request"));
}

#[test]
fn context_fork_and_diff_go_through_the_protocol() {
    let rt = Rt::new("dap-flow");
    let run = rt.start(RELEASE, "s3", &["--mode", "debug", "--no-stop-on-entry"]);
    rt.stop("claude", "s3");
    assert_has(&rt.stop("claude", "s3"), "Do the tests pass?");
    rt.ok(&["answer", "--session", "s3", "yes", "--why", "green"]);
    assert_has(&rt.stop("claude", "s3"), "Tag version 2.4.");
    let context = request(&rt, "s3", "context", json!({"at": "release:2"}));
    assert_eq!(
        context["response"]["body"]["told"][1]["text"],
        "Do the tests pass?"
    );
    let answer_seq = rt
        .ok(&["events", "--run", &run])
        .stdout
        .lines()
        .map(|line| serde_json::from_str::<Json>(line).unwrap())
        .find(|event| event["input"]["type"] == "answer")
        .unwrap()["seq"]
        .as_u64()
        .unwrap();
    let forked = request(
        &rt,
        "s3",
        "fork",
        json!({"seq": answer_seq, "change": {"type": "answer", "value": false, "why": "red"}, "runId": "other"}),
    );
    assert_eq!(forked["response"]["body"]["run"], "other");
    assert_eq!(forked["response"]["body"]["parent"], run);
    let diff = request(&rt, "s3", "diff", json!({"other": "other"}));
    assert!(diff["response"]["body"]["common_events"].as_u64().unwrap() > 0);
    let bad = request(&rt, "s3", "context", json!({"at": "nowhere"}));
    assert_eq!(bad["response"]["success"], false);
}

#[test]
fn the_server_streams_every_event_to_an_attached_connection() {
    let rt = Rt::new("dap-serve");
    rt.start(RELEASE, "s4", &["--mode", "debug", "--no-stop-on-entry"]);
    let socket = format!("/tmp/rrt-{}.sock", std::process::id());
    let mut child = Command::new(env!("CARGO_BIN_EXE_rookrt"))
        .arg("--state-dir")
        .arg(&rt.state.path)
        .args([
            "debug-serve",
            "--session",
            "s4",
            "--once",
            "--socket",
            &socket,
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut listening = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut listening)
        .unwrap();
    let listening: Json = serde_json::from_str(&listening).unwrap();
    assert_eq!(listening["socket"], socket);
    let stream = UnixStream::connect(&socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let mut writer = stream.try_clone().unwrap();
    let mut reader = BufReader::new(stream);
    let mut send = |seq: u64, command: &str, arguments: Json| {
        Codec::write(
            &mut writer,
            &json!({"seq": seq, "type": "request", "command": command, "arguments": arguments}),
        )
        .unwrap();
    };
    send(1, "initialize", json!({"adapterID": "test"}));
    send(2, "attach", json!({}));
    send(3, "setExceptionBreakpoints", json!({"filters": ["ask"]}));
    let mut list_seen: Vec<Json> = Vec::new();
    let mut next = |list_seen: &mut Vec<Json>| {
        let message: Json = Codec::read(&mut reader).unwrap().unwrap();
        serde_json::from_value::<Message>(message.clone()).unwrap();
        list_seen.push(message.clone());
        message
    };
    while list_seen.iter().all(|message| message["request_seq"] != 3) {
        next(&mut list_seen);
    }
    assert_eq!(list_seen[0]["command"], "initialize");
    assert_eq!(list_seen[1]["event"], "initialized");
    rt.stop("claude", "s4");
    rt.stop("claude", "s4");
    let stopped = loop {
        let message = next(&mut list_seen);
        if message["event"] == "stopped" {
            break message;
        }
    };
    assert_eq!(stopped["body"]["description"], "breakpoint 1");
    assert!(
        list_seen
            .iter()
            .any(|message| message["body"]["output"] == "step: Cut tmp-release and build it.\n")
    );
    let list_numbers: Vec<u64> = list_seen
        .iter()
        .map(|message| message["seq"].as_u64().unwrap())
        .collect();
    assert!(list_numbers.windows(2).all(|pair| pair[0] < pair[1]));
    send(4, "disconnect", json!({}));
    while next(&mut list_seen)["request_seq"] != 4 {}
    assert!(child.wait().unwrap().success());
    assert!(!std::path::Path::new(&socket).exists());
}

#[test]
fn a_debugged_run_stops_at_entry_and_attach_without_stop_on_entry_moves_it_on() {
    let rt = Rt::new("dap-entry");
    rt.start(RELEASE, "s5", &["--mode", "debug"]);
    assert_eq!(rt.stop("claude", "s5"), None);
    let events = request(&rt, "s5", "events", json!({"afterSeq": 0}));
    let stopped = events["response"]["body"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["event"] == "stopped")
        .unwrap()
        .clone();
    assert_eq!(stopped["body"]["reason"], "entry");
    assert_eq!(stopped["body"]["description"], "entry");
    let kept = request(&rt, "s5", "attach", json!({}));
    assert_eq!(kept["response"]["body"], Json::Null);
    let moved = request(&rt, "s5", "attach", json!({"stopOnEntry": false}));
    assert_eq!(moved["response"]["success"], true);
    assert!(
        moved["response"]["body"]["instruction"]["text"]
            .as_str()
            .unwrap()
            .contains("Cut tmp-release")
    );
    assert_eq!(events_named(&moved, "continued").len(), 1);
    let again = request(&rt, "s5", "attach", json!({"stopOnEntry": false}));
    assert_eq!(again["response"]["body"], Json::Null);
}

#[test]
fn answer_at_an_ask_breakpoint_says_the_run_takes_it_as_it_goes_on() {
    let rt = Rt::new("dap-answer");
    rt.start(RELEASE, "s6", &["--mode", "debug"]);
    request(
        &rt,
        "s6",
        "setExceptionBreakpoints",
        json!({"filters": ["ask"]}),
    );
    request(&rt, "s6", "continue", json!({"threadId": 1}));
    assert_eq!(rt.stop("claude", "s6"), None);
    let answered = request(
        &rt,
        "s6",
        "answer",
        json!({"value": false, "why": "they fail on CI"}),
    );
    assert_eq!(answered["response"]["success"], true);
    assert_eq!(answered["response"]["body"]["stopped"], true);
    assert_eq!(answered["response"]["body"]["pending"]["kind"], "ask");
    assert_eq!(
        answered["response"]["body"]["pending"]["answer"]["by"],
        "debugger"
    );
    let output = events_named(&answered, "output");
    assert!(
        output[0]["body"]["output"]
            .as_str()
            .unwrap()
            .contains("Do the tests pass?")
    );
    let continued = request(&rt, "s6", "continue", json!({"threadId": 1}));
    assert_eq!(continued["response"]["body"]["instruction"], Json::Null);
    let context = request(&rt, "s6", "context", json!({}));
    let list_told = context["response"]["body"]["told"].as_array().unwrap();
    assert!(list_told.iter().all(|told| told["what"] != "question"));
}

#[test]
fn the_agents_context_and_memory_go_through_the_protocol_and_its_scope() {
    let mut rt = Rt::new("dap-agent");
    let config = rt.path("codex-home");
    std::fs::create_dir_all(&config).unwrap();
    write(&config.join("AGENTS.md"), "user agents");
    rt.list_env.push((
        "CODEX_HOME".to_string(),
        config.to_string_lossy().into_owned(),
    ));
    rt.start(RELEASE, "s7", &[]);
    let transcript = rt.path("rollout.jsonl");
    let lines = [
        json!({"timestamp": "2020-01-01T00:00:00Z", "type": "turn_context", "payload": {"model": "gpt-5-codex"}}),
        json!({"timestamp": "2020-01-01T00:00:01Z", "type": "response_item", "payload": {"type": "message",
               "role": "user", "content": [{"type": "input_text", "text": "release it"}]}}),
        json!({"timestamp": "2020-01-01T00:00:02Z", "type": "response_item", "payload": {"type": "message",
               "role": "assistant", "content": [{"type": "output_text", "text": "On it."}]}}),
        json!({"timestamp": "2020-01-01T00:00:03Z", "type": "event_msg", "payload": {"type": "token_count",
               "info": {"last_token_usage": {"input_tokens": 40, "output_tokens": 2}}}}),
    ];
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    write(&transcript, &text);
    rt.hook(
        "codex",
        "s7",
        json!({"hook_event_name": "Stop", "transcript_path": transcript.to_string_lossy()}),
    );
    let body = request(&rt, "s7", "agentContext", json!({"limit": 10}));
    assert_eq!(body["response"]["success"], true);
    let context = &body["response"]["body"];
    assert_eq!(context["harness"], "codex");
    assert_eq!(context["model"], "gpt-5-codex");
    assert_eq!(context["contextTokens"], 42);
    assert_eq!(context["entries"][1]["text"], "On it.");
    assert_eq!(context["memory"][0]["text"], "user agents");
    assert_eq!(context["memory"][0]["scope"], "user");
    let bad = request(&rt, "s7", "agentContext", json!({"job": "j3"}));
    assert_eq!(bad["response"]["success"], false);
    let trace = request(&rt, "s7", "stackTrace", json!({"threadId": 1}));
    let frame_id = trace["response"]["body"]["stackFrames"][0]["id"]
        .as_u64()
        .unwrap();
    let scopes = request(&rt, "s7", "scopes", json!({"frameId": frame_id}));
    let agent = scopes["response"]["body"]["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|scope| scope["name"] == "Agent")
        .unwrap()
        .clone();
    assert_eq!(agent["namedVariables"], 3);
    let variables = request(
        &rt,
        "s7",
        "variables",
        json!({"variablesReference": agent["variablesReference"]}),
    );
    let list_variables = variables["response"]["body"]["variables"]
        .as_array()
        .unwrap()
        .clone();
    let shown: Vec<(&str, &str)> = list_variables
        .iter()
        .map(|variable| {
            (
                variable["name"].as_str().unwrap(),
                variable["value"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("model", "\"gpt-5-codex\""),
            ("context", "2 entries · 42 tokens"),
            ("memory", "1 file"),
        ]
    );
    let entries = request(
        &rt,
        "s7",
        "variables",
        json!({"variablesReference": list_variables[1]["variablesReference"]}),
    );
    assert_eq!(
        entries["response"]["body"]["variables"][1]["name"],
        "[1] assistant"
    );
    assert_eq!(
        entries["response"]["body"]["variables"][1]["value"],
        "\"On it.\""
    );
    let memory = request(
        &rt,
        "s7",
        "variables",
        json!({"variablesReference": list_variables[2]["variablesReference"]}),
    );
    assert!(
        memory["response"]["body"]["variables"][0]["name"]
            .as_str()
            .unwrap()
            .ends_with("AGENTS.md")
    );
    assert_eq!(list_variables[0]["variablesReference"], 0);
}
