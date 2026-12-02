#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_rt_debug::{Codec, Message};
use serde_json::{Value as Json, json};
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::Duration;

const RELEASE: &str = r#"from runa import Ask, Do, Start
def release():
    version = "2.4"
    Do("Cut tmp-release and build it.")
    if Ask("Do the tests pass?"):
        Do(f"Tag version {version}.")
Start(release)
"#;
/// The line of `RELEASE` that asks whether the tests pass.
const ASK_LINE: u64 = 5;
/// That line's text.
const ASK_TEXT: &str = "    if Ask(\"Do the tests pass?\"):";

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
        json!({"breakpoints": [{"line": ASK_LINE}, {"line": 99}]}),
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
    assert_eq!(stopped["body"]["line"], ASK_LINE);
    assert_eq!(stopped["body"]["lineText"], ASK_TEXT);
    let trace = request(&rt, "s1", "stackTrace", json!({"threadId": 1}));
    let frame = &trace["response"]["body"]["stackFrames"][0];
    assert_eq!(
        (frame["name"].clone(), frame["line"].clone()),
        (json!("release"), json!(ASK_LINE))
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
        json!({"name": "version", "value": "'2.4'", "type": "str", "variablesReference": 0, "evaluateName": "version"})
    );
    let changed = request(
        &rt,
        "s1",
        "setVariable",
        json!({"variablesReference": locals, "name": "version", "value": "\"2.4.1\""}),
    );
    assert_eq!(changed["response"]["body"]["value"], "'2.4.1'");
    let printed = request(&rt, "s1", "evaluate", json!({"expression": "version"}));
    assert_eq!(printed["response"]["body"]["result"], "'2.4.1'");
    let computed = request(
        &rt,
        "s1",
        "evaluate",
        json!({"expression": "version.split(\".\") + [str(len(version) * 2)]"}),
    );
    assert_eq!(
        computed["response"]["body"]["result"],
        "['2', '4', '1', '10']"
    );
    assert_eq!(computed["response"]["body"]["type"], "list");
    let unchanged = request(&rt, "s1", "evaluate", json!({"expression": "version"}));
    assert_eq!(unchanged["response"]["body"]["result"], "'2.4.1'");
    let refused = request(
        &rt,
        "s1",
        "setVariable",
        json!({"variablesReference": locals, "name": "version", "value": "2.4.1"}),
    );
    assert_eq!(refused["response"]["success"], false);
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
        inspected["response"]["body"]["lines"][ASK_LINE.to_string()],
        ASK_TEXT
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
            .contains("not a request runa-rt takes")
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
    let mut child = Command::new(env!("CARGO_BIN_EXE_runa-rt"))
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

const FAKE_CLAUDE: &str = r#"#!/bin/sh
n=$(($(cat "$FAKE_CLAUDE_DIR/count" 2>/dev/null || echo 0) + 1))
echo "$n" > "$FAKE_CLAUDE_DIR/count"
for argument in "$@"; do printf '%s\n' "$argument"; done > "$FAKE_CLAUDE_DIR/args-$n"
env > "$FAKE_CLAUDE_DIR/env-$n"
pwd -P > "$FAKE_CLAUDE_DIR/cwd-$n"
if [ -n "${FAKE_CLAUDE_FAIL:-}" ]; then
  echo "partial output" >&2
  echo "boom: no such session" >&2
  exit 1
fi
printf '{"type":"result","subtype":"success","is_error":false,"result":"I was never told the version.","session_id":"fork-%s"}\n' "$n"
"#;

/// A fake `claude` on PATH that notes its argv, environment and directory in a folder of its own.
fn fake_claude(rt: &mut Rt) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = rt.path("fake-bin");
    let notes = rt.path("fake-notes");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&notes).unwrap();
    let claude = bin.join("claude");
    write(&claude, FAKE_CLAUDE);
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.to_string_lossy(),
        std::env::var("PATH").unwrap_or_default()
    );
    rt.list_env.push(("PATH".to_string(), path));
    rt.list_env.push((
        "FAKE_CLAUDE_DIR".to_string(),
        notes.to_string_lossy().into_owned(),
    ));
    notes
}

fn noted(notes: &std::path::Path, name: &str) -> Vec<String> {
    std::fs::read_to_string(notes.join(name))
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn a_copy_of_the_agent_is_asked_apart_from_the_run_and_the_agent() {
    let mut rt = Rt::new("dap-ask");
    let config = rt.path("claude-config");
    std::fs::create_dir_all(&config).unwrap();
    rt.list_env.push((
        "CLAUDE_CONFIG_DIR".to_string(),
        config.to_string_lossy().into_owned(),
    ));
    let notes = fake_claude(&mut rt);
    let run = rt.start(RELEASE, "s30", &["--mode", "debug"]);
    let early = request(&rt, "s30", "agentAsk", json!({"question": "what now?"}));
    assert_eq!(early["response"]["success"], false);
    let transcript = rt.path("3f2a-session.jsonl");
    rt.hook(
        "claude",
        "s30",
        json!({"hook_event_name": "SessionStart", "model": "claude-opus-5-5",
               "transcript_path": transcript.to_string_lossy()}),
    );
    let list_kinds = rt.kinds(&run);
    let list_session_envs = [
        ("TMUX", "/tmp/tmux-1/default,1,0"),
        ("TMUX_PANE", "%3"),
        ("RUNA_RT_SESSION", "s30"),
        ("ROOK_AGENT_ID", "s30"),
        ("ROOK_SESSION", "1"),
    ];
    for (name, value) in list_session_envs {
        rt.list_env.push((name.to_string(), value.to_string()));
    }
    let first = request(
        &rt,
        "s30",
        "agentAsk",
        json!({"question": "-what do you not know?"}),
    );
    assert_eq!(first["response"]["success"], true, "{first}");
    assert_eq!(
        first["response"]["body"],
        json!({"answer": "I was never told the version.", "fork": "fork-1", "harness": "claude"})
    );
    let list_args = noted(&notes, "args-1");
    assert_eq!(
        list_args[..4],
        ["-p", "--resume", "3f2a-session", "--fork-session"]
    );
    let after = |flag: &str| {
        let index = list_args
            .iter()
            .position(|argument| argument == flag)
            .unwrap();
        list_args[index + 1].clone()
    };
    assert_eq!(after("--output-format"), "json");
    assert_eq!(after("--allowedTools"), "Read,Grep,Glob,LS");
    assert!(after("--disallowedTools").contains("Bash"));
    assert!(after("--append-system-prompt").contains("debugging"));
    assert_eq!(after("--model"), "claude-opus-5-5");
    assert_eq!(
        list_args[list_args.len() - 2..],
        ["--", "-what do you not know?"]
    );
    let list_env = noted(&notes, "env-1");
    for (name, _) in list_session_envs {
        let prefix = format!("{name}=");
        assert!(
            !list_env.iter().any(|line| line.starts_with(&prefix)),
            "{name} reached the copy"
        );
    }
    assert!(list_env.contains(&"ROOK_AGENT_COPY=1".to_string()));
    assert!(list_env.contains(&format!("CLAUDE_CONFIG_DIR={}", config.to_string_lossy())));
    let project = rt.project.path.canonicalize().unwrap();
    assert_eq!(noted(&notes, "cwd-1"), [project.to_string_lossy()]);
    let follow_up = request(
        &rt,
        "s30",
        "agentAsk",
        json!({"question": "and the tag?", "fork": "fork-1"}),
    );
    assert_eq!(follow_up["response"]["body"]["fork"], "fork-2");
    let list_args = noted(&notes, "args-2");
    assert_eq!(list_args[..3], ["-p", "--resume", "fork-1"]);
    assert!(!list_args.contains(&"--fork-session".to_string()));
    rt.list_env
        .push(("FAKE_CLAUDE_FAIL".to_string(), "1".to_string()));
    let failed = request(&rt, "s30", "agentAsk", json!({"question": "again?"}));
    assert_eq!(failed["response"]["success"], false);
    let message = failed["response"]["message"].as_str().unwrap();
    assert!(message.contains("boom: no such session"), "{message}");
    rt.list_env.retain(|(name, _)| {
        !list_session_envs.iter().any(|(bound, _)| bound == name) && name != "FAKE_CLAUDE_FAIL"
    });
    rt.list_env
        .push(("ROOK_AGENT_COPY".to_string(), "1".to_string()));
    assert_eq!(
        rt.hook(
            "claude",
            "s30",
            json!({"hook_event_name": "Stop", "transcript_path": transcript.to_string_lossy()}),
        ),
        None
    );
    assert_eq!(rt.kinds(&run), list_kinds);
}

const FAKE_CODEX: &str = r#"#!/bin/sh
n=$(($(cat "$FAKE_CLAUDE_DIR/count" 2>/dev/null || echo 0) + 1))
echo "$n" > "$FAKE_CLAUDE_DIR/count"
for argument in "$@"; do printf '%s\n' "$argument"; done > "$FAKE_CLAUDE_DIR/args-$n"
env > "$FAKE_CLAUDE_DIR/env-$n"
if [ -n "${FAKE_CLAUDE_FAIL:-}" ]; then
  printf '{"type":"thread.started","thread_id":"copy-%s"}\n' "$n"
  printf '{"type":"turn.failed","error":{"message":"boom: no such session"}}\n'
  exit 1
fi
printf '{"type":"thread.started","thread_id":"copy-%s"}\n' "$n"
printf '{"type":"item.completed","item":{"id":"item_0","type":"error","message":"Codex is ignoring 3 unrecognized configuration settings."}}\n'
printf '{"type":"turn.started"}\n'
printf '{"type":"item.completed","item":{"id":"item_1","type":"agent_message","text":"Looking."}}\n'
printf '{"type":"item.completed","item":{"id":"item_2","type":"agent_message","text":"I was never told the version."}}\n'
printf '{"type":"turn.completed","usage":{"input_tokens":7,"output_tokens":3}}\n'
"#;

const FAKE_AGY: &str = r#"#!/bin/sh
n=$(($(cat "$FAKE_CLAUDE_DIR/count" 2>/dev/null || echo 0) + 1))
echo "$n" > "$FAKE_CLAUDE_DIR/count"
for argument in "$@"; do printf '%s\n' "$argument"; done > "$FAKE_CLAUDE_DIR/args-$n"
env > "$FAKE_CLAUDE_DIR/env-$n"
printf '{"conversation_id":"%s","status":"SUCCESS","response":"I was never told the version.\\n","num_turns":1}\n' "$2"
"#;

/// A fake harness on PATH under a name, noting its argv and environment as `fake_claude`'s does.
fn fake_harness(rt: &mut Rt, name: &str, script: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let notes = fake_claude(rt);
    let program = rt.path("fake-bin").join(name);
    write(&program, script);
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    notes
}

#[test]
fn a_copy_of_a_codex_agent_is_its_session_forked_read_only_then_resumed() {
    let mut rt = Rt::new("dap-ask-codex");
    let codex_home = rt.path("codex-home");
    std::fs::create_dir_all(&codex_home).unwrap();
    rt.list_env.push((
        "CODEX_HOME".to_string(),
        codex_home.to_string_lossy().into_owned(),
    ));
    let notes = fake_harness(&mut rt, "codex", FAKE_CODEX);
    rt.start(RELEASE, "s31", &[]);
    let session = "01a23549-d41c-7f42-934d-b895cfcb4c9a";
    let rollout = rt.path(&format!("rollout-2026-12-02T13-46-05-{session}.jsonl"));
    rt.hook(
        "codex",
        "s31",
        json!({"hook_event_name": "SessionStart", "transcript_path": rollout.to_string_lossy()}),
    );
    rt.list_env
        .push(("TMUX_PANE".to_string(), "%3".to_string()));
    let first = request(&rt, "s31", "agentAsk", json!({"question": "-why?"}));
    assert_eq!(first["response"]["success"], true, "{first}");
    assert_eq!(
        first["response"]["body"],
        json!({"answer": "I was never told the version.", "fork": "copy-1", "harness": "codex"})
    );
    let list_args = noted(&notes, "args-1");
    assert_eq!(list_args[..4], ["exec", "fork", session, "--json"]);
    for (flag, value) in [
        ("-c", "sandbox_mode=\"read-only\""),
        ("-c", "approval_policy=\"never\""),
        ("--disable", "hooks"),
    ] {
        assert!(
            list_args
                .windows(2)
                .any(|pair| pair[0] == flag && pair[1] == value),
            "{flag} {value} missing from {list_args:?}"
        );
    }
    let at = list_args
        .iter()
        .position(|argument| argument == "--")
        .unwrap();
    let prompt = list_args[at + 1..].join("\n");
    assert!(prompt.starts_with("The author of the cookbook"), "{prompt}");
    assert!(prompt.ends_with("The author asks:\n\n-why?"), "{prompt}");
    let list_env = noted(&notes, "env-1");
    assert!(list_env.contains(&"ROOK_AGENT_COPY=1".to_string()));
    assert!(list_env.contains(&format!("CODEX_HOME={}", codex_home.to_string_lossy())));
    assert!(!list_env.iter().any(|line| line.starts_with("TMUX_PANE=")));
    let follow_up = request(
        &rt,
        "s31",
        "agentAsk",
        json!({"question": "and the tag?", "fork": "copy-1"}),
    );
    assert_eq!(follow_up["response"]["body"]["fork"], "copy-2");
    let list_args = noted(&notes, "args-2");
    assert_eq!(list_args[..3], ["exec", "resume", "copy-1"]);
    assert_eq!(list_args[list_args.len() - 2..], ["--", "and the tag?"]);
    rt.list_env
        .push(("FAKE_CLAUDE_FAIL".to_string(), "1".to_string()));
    let failed = request(&rt, "s31", "agentAsk", json!({"question": "again?"}));
    assert_eq!(failed["response"]["success"], false);
    let message = failed["response"]["message"].as_str().unwrap();
    assert!(
        message.contains("codex failed: boom: no such session"),
        "{message}"
    );
}

/// Run `sqlite3` on a database, as the test sets it up.
fn sqlite(database: &std::path::Path, sql: &str) -> String {
    let output = Command::new("sqlite3")
        .arg(database)
        .arg(sql)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[test]
fn a_copy_of_an_agy_agent_is_a_copy_of_its_conversation_under_new_ids() {
    if Command::new("sqlite3").arg("-version").output().is_err() {
        eprintln!("sqlite3 is not installed; the copy of an Antigravity conversation is not tried");
        return;
    }
    let mut rt = Rt::new("dap-ask-agy");
    let home = rt.path("home");
    let data = home.join(".gemini/antigravity-cli");
    let conversations = data.join("conversations");
    std::fs::create_dir_all(&conversations).unwrap();
    rt.list_env
        .push(("HOME".to_string(), home.to_string_lossy().into_owned()));
    let notes = fake_harness(&mut rt, "agy", FAKE_AGY);
    let conversation = "4200d2ce-d3ad-4c46-ace6-d34d32af2ba9";
    let trajectory = "a2d6a3ad-fee7-46e1-9f1e-b400a863be6e";
    let original = conversations.join(format!("{conversation}.db"));
    sqlite(
        &original,
        &format!(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE trajectory_meta (trajectory_id text, cascade_id text, PRIMARY KEY (trajectory_id));
             CREATE TABLE trajectory_metadata_blob (id text DEFAULT 'main', data blob, PRIMARY KEY (id));
             CREATE TABLE steps (idx integer, step_payload blob, PRIMARY KEY (idx));
             INSERT INTO trajectory_meta VALUES ('{trajectory}', '{conversation}');
             INSERT INTO trajectory_metadata_blob VALUES ('main', CAST(X'0a24' || CAST('{conversation}' AS BLOB) || X'1224' || CAST('{trajectory}' AS BLOB) AS BLOB));
             INSERT INTO steps VALUES (0, CAST('the user asked in {conversation}' AS BLOB));"
        ),
    );
    let before = std::fs::read(&original).unwrap();
    let transcript = data
        .join("brain")
        .join(conversation)
        .join(".system_generated/logs/transcript_full.jsonl");
    rt.start(RELEASE, conversation, &[]);
    rt.run(
        &["hook", "agy", "SessionStart"],
        &json!({"conversationId": conversation, "hookEventName": "SessionStart",
                "transcriptPath": transcript.to_string_lossy(), "cwd": rt.project.path.to_string_lossy()})
        .to_string(),
    );
    let first = request(&rt, conversation, "agentAsk", json!({"question": "-why?"}));
    assert_eq!(first["response"]["success"], true, "{first}");
    let copy = first["response"]["body"]["fork"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(copy, conversation);
    assert_eq!(copy.len(), conversation.len());
    assert_eq!(
        first["response"]["body"],
        json!({"answer": "I was never told the version.", "fork": copy, "harness": "agy"})
    );
    assert_eq!(std::fs::read(&original).unwrap(), before);
    let copied = conversations.join(format!("{copy}.db"));
    assert_eq!(sqlite(&copied, "PRAGMA integrity_check"), "ok");
    let meta = sqlite(
        &copied,
        "SELECT trajectory_id || ' ' || cascade_id FROM trajectory_meta",
    );
    let (new_trajectory, cascade) = meta.split_once(' ').unwrap();
    assert_eq!(cascade, copy);
    assert_ne!(new_trajectory, trajectory);
    assert_eq!(
        sqlite(
            &copied,
            &format!(
                "SELECT instr(data, CAST('{conversation}' AS BLOB)) FROM trajectory_metadata_blob"
            )
        ),
        "0"
    );
    assert_eq!(
        sqlite(&copied, "SELECT CAST(step_payload AS TEXT) FROM steps"),
        format!("the user asked in {copy}")
    );
    let list_args = noted(&notes, "args-1");
    assert_eq!(list_args[..2], ["--conversation".to_string(), copy.clone()]);
    let settings = &list_args[list_args
        .iter()
        .position(|argument| argument == "--settings")
        .unwrap()
        + 1];
    assert!(
        settings.contains("\"toolPermission\":\"request-review\""),
        "{settings}"
    );
    let print = list_args
        .iter()
        .find(|argument| argument.starts_with("--print="))
        .unwrap();
    assert!(
        print.starts_with("--print=The author of the cookbook"),
        "{print}"
    );
    assert!(noted(&notes, "env-1").contains(&"ROOK_AGENT_COPY=1".to_string()));
    let follow_up = request(
        &rt,
        conversation,
        "agentAsk",
        json!({"question": "and the tag?", "fork": copy}),
    );
    assert_eq!(follow_up["response"]["body"]["fork"], json!(copy));
    let list_args = noted(&notes, "args-2");
    assert_eq!(list_args[..2], ["--conversation".to_string(), copy.clone()]);
    assert_eq!(list_args.last().unwrap(), "--print=and the tag?");
    let list_copies: Vec<String> = std::fs::read_dir(&conversations)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".db"))
        .collect();
    assert_eq!(list_copies.len(), 2, "{list_copies:?}");
    let missing = request(
        &rt,
        conversation,
        "agentAsk",
        json!({"question": "why?", "job": "j1"}),
    );
    assert_eq!(missing["response"]["success"], false);
}

#[test]
fn the_prompt_is_set_before_the_run_begins_and_shown_in_the_run_scope() {
    let rt = Rt::new("dap-prompt");
    rt.start(
        "from runa import Do, Start\n\ndef main():\n    Do(f\"Plan how to {prompt}.\")\n\nStart(main)\n",
        "s1",
        &["--mode", "debug"],
    );
    let set = request(
        &rt,
        "s1",
        "setPrompt",
        json!({"prompt": "try the new parser"}),
    );
    assert_eq!(set["response"]["success"], true, "{set}");
    assert_eq!(set["response"]["body"]["prompt"], "try the new parser");
    assert!(
        events_named(&set, "output")
            .iter()
            .any(|event| event["body"]["output"] == "prompt, by debugger: try the new parser\n")
    );
    let inspect = request(&rt, "s1", "inspect", json!({}));
    assert_eq!(
        inspect["response"]["body"]["run"]["prompt"],
        "try the new parser"
    );
    assert_eq!(inspect["response"]["body"]["run"]["prompt_by"], "debugger");
    let trace = request(&rt, "s1", "stackTrace", json!({"threadId": 1}));
    let frame_id = trace["response"]["body"]["stackFrames"][0]["id"]
        .as_u64()
        .unwrap();
    let scopes = request(&rt, "s1", "scopes", json!({"frameId": frame_id}));
    let run_scope = scopes["response"]["body"]["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|scope| scope["name"] == "Run")
        .unwrap()["variablesReference"]
        .as_u64()
        .unwrap();
    let variables = request(
        &rt,
        "s1",
        "variables",
        json!({"variablesReference": run_scope}),
    );
    assert!(
        variables["response"]["body"]["variables"]
            .as_array()
            .unwrap()
            .iter()
            .any(|variable| variable["name"] == "prompt"
                && variable["value"] == "'try the new parser'")
    );
    let evaluated = request(&rt, "s1", "evaluate", json!({"expression": "prompt"}));
    assert_eq!(
        evaluated["response"]["body"]["result"],
        "'try the new parser'"
    );
    let continued = request(&rt, "s1", "continue", json!({"threadId": 1}));
    assert!(
        continued["response"]["body"]["instruction"]["text"]
            .as_str()
            .unwrap()
            .contains("Plan how to try the new parser.")
    );
    let late = request(&rt, "s1", "setPrompt", json!({"prompt": "too late"}));
    assert_eq!(late["response"]["success"], false);
}
