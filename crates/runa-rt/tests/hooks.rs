#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use serde_json::json;

const ISSUES: &str = r#"from runa import Ask, AskList, Do, Rule, Start

Rule("be brief, and leave \\cite{} empty")

def fix():
    issues = AskList("Which issues are open?")
    for issue in issues:
        Do(f"Reproduce {issue}.")
        if Ask(f"Did {issue} reproduce?"):
            Do(f"Fix {issue}.")
        else:
            Do(f"Note the versions for {issue}.")

Start(fix)
"#;

#[test]
fn rules_come_with_a_prompt_and_the_steps_with_each_stop() {
    let rt = Rt::new("rules");
    let run = rt.start(ISSUES, "s1", &[]);
    let output = rt
        .hook(
            "claude",
            "s1",
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "go"}),
        )
        .unwrap();
    assert_eq!(
        output["hookSpecificOutput"]["hookEventName"],
        "UserPromptSubmit"
    );
    assert!(
        output["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("- be brief, and leave \\cite{} empty")
    );
    assert_eq!(
        rt.hook(
            "claude",
            "s1",
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "again"})
        ),
        None
    );
    let output = rt
        .hook(
            "claude",
            "s1",
            json!({"hook_event_name": "SessionStart", "source": "compact"}),
        )
        .unwrap();
    assert!(
        output["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("- be brief")
    );
    let step = rt.stop("claude", "s1");
    assert_has(&step, "Which issues are open?");
    assert_has(&step, "runa-rt answer --item");
    let answered = rt.ok(&[
        "answer",
        "--session",
        "s1",
        "--item",
        "#7",
        "--why",
        "listed",
    ]);
    assert_eq!(
        answered.stdout,
        "Answer recorded. End your turn; rook moves the cookbook on.\n"
    );
    assert_has(&rt.stop("claude", "s1"), "Reproduce #7.");
    assert_has(&rt.stop("claude", "s1"), "Did #7 reproduce?");
    let wrong = rt.run(
        &["answer", "--session", "s1", "--text", "x", "--why", "y"],
        "",
    );
    assert!(!wrong.is_ok);
    assert!(wrong.stderr.contains("this question wants yes or no"));
    rt.ok(&["answer", "--session", "s1", "no", "--why", "works here"]);
    assert_has(&rt.stop("claude", "s1"), "Note the versions for #7.");
    assert_eq!(rt.stop("claude", "s1"), None);
    let status = rt.ok(&["status", "--session", "s1"]).stdout;
    assert!(status.starts_with(&format!("run {run}, cookbook pb, use mode, done")));
    let replay = rt.json(&["replay", "--run", &run]);
    assert_eq!(replay["matches_snapshot"], true);
    let kinds = rt.kinds(&run);
    assert_eq!(&kinds[..2], &["input", "frame_pushed"]);
    assert!(kinds.contains(&"finished".to_string()));
}

const SHIP: &str = r#"from runa import Ask, Async, Do, Rule, Start, Wait

Rule("be brief")

def ship():
    def check():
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
fn a_subagent_running_a_job_is_kept_going_with_its_steps() {
    let rt = Rt::new("subagent");
    rt.start(SHIP, "s2", &[]);
    let step = rt.stop("claude", "s2");
    assert_has(&step, "[rook job j1 of cookbook pb]");
    let transcript = rt.path("agent-j1.jsonl");
    write(
        &transcript,
        &format!(
            "{}\n",
            json!({"type": "user", "message": {"content": "[rook job j1 of cookbook pb] You carry out task ship.check"}})
        ),
    );
    let subagent_stop = |message: &str| {
        rt.hook(
            "claude",
            "s2",
            json!({
                "hook_event_name": "SubagentStop",
                "agent_id": "agent-1",
                "agent_type": "general-purpose",
                "agent_transcript_path": transcript.to_string_lossy(),
                "last_assistant_message": message,
            }),
        )
    };
    let output = subagent_stop("ready").unwrap();
    assert_eq!(output["decision"], "block");
    let reason = output["reason"].as_str().unwrap();
    assert!(reason.contains("Is the build clean?"));
    assert!(reason.contains("runa-rt answer --job j1"));
    assert!(reason.contains("Standing rules of the cookbook:\n- be brief"));
    assert_has(&rt.stop("claude", "s2"), "Write the changelog.");
    assert_has(
        &rt.stop("claude", "s2"),
        "Wait for the subagents running ship.check",
    );
    assert_eq!(rt.stop("claude", "s2"), None);
    rt.ok(&[
        "answer",
        "--session",
        "s2",
        "--job",
        "j1",
        "yes",
        "--why",
        "it built",
    ]);
    let output = subagent_stop("").unwrap();
    assert!(
        output["reason"]
            .as_str()
            .unwrap()
            .contains("Run the tests.")
    );
    assert_eq!(subagent_stop("tests ran"), None);
    assert_has(&rt.stop("claude", "s2"), "Check said: all pass []");
    assert_eq!(rt.stop("claude", "s2"), None);
}

#[test]
fn a_codex_subagent_takes_the_job_its_task_is_named_for() {
    let rt = Rt::new("codex");
    rt.start(SHIP, "s3", &[]);
    let output = rt
        .hook(
            "codex",
            "s3",
            json!({"hook_event_name": "SessionStart", "model": "gpt-5-codex"}),
        )
        .unwrap();
    assert!(
        output["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("- be brief")
    );
    let step = rt.stop("codex", "s3");
    assert_has(&step, "spawn_agent tool, with task_name \"j1\"");
    assert_has(&step, "[rook job j1 of cookbook pb]");
    let rollout = |name: &str, agent_path: &str| {
        let path = rt.path(name);
        write(
            &path,
            &format!(
                "{}\n{}\n",
                json!({"type": "session_meta", "payload": {"id": "01a2354a", "agent_path": agent_path,
                       "base_instructions": {"text": "[rook job j9 of cookbook pb] from the parent's history"}}}),
                json!({"type": "response_item", "payload": {"type": "agent_message", "content": [
                    {"type": "input_text", "text": "Message Type: NEW_TASK"},
                    {"type": "encrypted_content", "encrypted_content": "gAAAA"}]}})
            ),
        );
        path
    };
    let helper = rollout("rollout-helper.jsonl", "/root/helper");
    let job = rollout("rollout-j1.jsonl", "/root/j1");
    let subagent_stop = |agent_id: &str, transcript: &std::path::Path, message: &str| {
        rt.hook(
            "codex",
            "s3",
            json!({
                "hook_event_name": "SubagentStop",
                "agent_id": agent_id,
                "agent_type": "default",
                "agent_transcript_path": transcript.to_string_lossy(),
                "last_assistant_message": message,
                "stop_hook_active": false,
            }),
        )
    };
    assert_eq!(subagent_stop("helper-1", &helper, "done"), None);
    let output = subagent_stop("agent-1", &job, "ready").unwrap();
    assert_eq!(output["decision"], "block");
    assert_has(
        &output["reason"].as_str().map(str::to_string),
        "Is the build clean?",
    );
    assert_has(
        &output["reason"].as_str().map(str::to_string),
        "runa-rt answer --job j1",
    );
    assert_has(&rt.stop("codex", "s3"), "Write the changelog.");
    assert_has(
        &rt.stop("codex", "s3"),
        "Wait for the subagents running ship.check",
    );
    rt.ok(&[
        "answer",
        "--session",
        "s3",
        "--job",
        "j1",
        "no",
        "--why",
        "warnings",
    ]);
    assert_eq!(subagent_stop("agent-1", &job, "warnings"), None);
    assert_has(&rt.stop("codex", "s3"), "Check said: all pass []");
    let printed = rt.json(&["debug", "--session", "s3", "print", "agent.model"]);
    assert_eq!(printed["value"]["value"], "gpt-5-codex");
}

#[test]
fn tool_calls_set_off_handlers_whose_commands_run_in_the_project() {
    let rt = Rt::new("tools");
    rt.start(
        r#"from runa import Do, OnCommand, OnEdit, Sh, Warn

@OnEdit("src/**", when=Sh("test -f marker"))
def on_src():
    check = Sh("echo checked; exit 3")
    if not check.ok:
        Do(f"The check said {check.out} with {check.code}.")

@OnCommand("cargo *")
def on_cargo():
    Warn(f"cargo ran: {subject}")
"#,
        "s4",
        &[],
    );
    let edit = |path: &str| {
        rt.hook(
            "claude",
            "s4",
            json!({
                "hook_event_name": "PostToolUse",
                "tool_name": "Edit",
                "tool_input": {"file_path": rt.path(path).to_string_lossy()},
            }),
        )
    };
    assert_eq!(edit("src/a/b.py"), None);
    assert_eq!(rt.stop("claude", "s4"), None);
    write(&rt.path("marker"), "");
    edit("docs/x.md");
    assert_eq!(rt.stop("claude", "s4"), None);
    edit("src/a/b.py");
    assert_has(&rt.stop("claude", "s4"), "The check said checked\n with 3.");
    rt.hook(
        "claude",
        "s4",
        json!({"hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": {"command": "cargo test"}}),
    );
    let output = rt
        .hook("claude", "s4", json!({"hook_event_name": "Stop"}))
        .unwrap();
    assert_eq!(
        output,
        json!({"systemMessage": "cookbook warning: cargo ran: cargo test"})
    );
}

const ONE_STEP: &str = "from runa import Do, Start\n\ndef t():\n    Do(\"x\")\n\nStart(t)\n";

#[test]
fn a_hook_for_no_run_or_with_a_bad_payload_prints_nothing_and_never_fails() {
    let rt = Rt::new("quiet");
    assert_eq!(rt.stop("claude", "nobody"), None);
    let ran = rt.run(&["hook", "claude", "Stop"], "not json");
    assert!(ran.is_ok);
    assert_eq!(ran.stdout, "");
    rt.start(ONE_STEP, "s5", &[]);
    std::fs::write(
        rt.state
            .path
            .join("runs")
            .join(rt.ok(&["run", "list"]).stdout.split('"').nth(3).unwrap())
            .join("program.runabin"),
        "{}",
    )
    .unwrap();
    let ran = rt.run(
        &["hook", "claude", "Stop"],
        &json!({"session_id": "s5"}).to_string(),
    );
    assert!(ran.is_ok);
    assert_eq!(ran.stdout, "");
    assert!(rt.log().contains("hook claude failed"));
}

#[test]
fn context_fork_and_diff_work_from_the_command_line() {
    let rt = Rt::new("fork");
    let run = rt.start(
        r#"from runa import Ask, Do, Start

def t():
    version = "2.4"
    if Ask("Do the tests pass?"):
        Do(f"Tag {version}.")
    else:
        Do("Fix the tests.")

Start(t)
"#,
        "s6",
        &[],
    );
    rt.stop("claude", "s6");
    rt.ok(&["answer", "--session", "s6", "yes", "--why", "green"]);
    assert_has(&rt.stop("claude", "s6"), "Tag 2.4.");
    let context = rt.json(&["context", "--run", &run]);
    assert_eq!(context["answers"][0]["answer"]["why"], "green");
    assert_eq!(context["told"].as_array().unwrap().len(), 2);
    let events = rt.ok(&["events", "--run", &run]).stdout;
    let answer_seq = events
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|event| event["input"]["type"] == "answer")
        .unwrap()["seq"]
        .as_u64()
        .unwrap()
        .to_string();
    let at_ask = rt.json(&["context", "--run", &run, "--at", "t:1"]);
    assert_eq!(
        at_ask["threads"][0]["frames"][0]["variables"]["version"]["value"],
        "2.4"
    );
    let forked = rt.json(&[
        "fork",
        "--run",
        &run,
        "--seq",
        &answer_seq,
        "--answer",
        "false",
        "--why",
        "what if",
        "--session",
        "s7",
    ]);
    let fork_run = forked["run"].as_str().unwrap().to_string();
    assert_eq!(forked["parent"], run.as_str());
    assert_has(&rt.stop("claude", "s7"), "Fix the tests.");
    let diff = rt.json(&["diff", &run, &fork_run]);
    assert_eq!(
        diff["divergence"]["a"]["seq"].as_u64().unwrap().to_string(),
        answer_seq
    );
    assert!(
        diff["told"]["b"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Fix the tests.")
    );
    let written = events
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|event| event["kind"] == "slot_written" && event["name"] == "version")
        .unwrap()["seq"]
        .as_u64()
        .unwrap()
        .to_string();
    let set = rt.json(&[
        "fork",
        "--run",
        &run,
        "--seq",
        &written,
        "--set",
        "version=\"9.9\"",
    ]);
    assert!(
        set["instruction"]
            .as_str()
            .unwrap()
            .contains("Do the tests pass?")
    );
    let replay = rt.json(&["replay", "--run", set["run"].as_str().unwrap()]);
    assert_eq!(replay["matches_snapshot"], true);
}

#[test]
fn the_debugger_stops_at_entry_steps_and_changes_a_run_from_the_command_line() {
    let mut rt = Rt::new("debug");
    rt.list_env
        .push(("ROOK_CAW_MODE".to_string(), "debug".to_string()));
    rt.start(
        "from runa import Do, Start\ndef t():\n    n = \"1\"\n    Do(f\"One {n}.\")\n    Do(\"Two.\")\nStart(t)\n",
        "s8",
        &[],
    );
    rt.list_env.clear();
    let shown = rt.json(&["debug", "--session", "s8", "break", "4"]);
    assert_eq!(shown["state"]["mode"], "debug");
    assert_eq!(shown["state"]["breakpoints"][0]["target"]["line"], 4);
    assert_eq!(rt.stop("claude", "s8"), None);
    let at_entry = rt.json(&["debug", "--session", "s8", "inspect"]);
    assert_eq!(at_entry["state"]["status"]["status"], "paused");
    assert_eq!(at_entry["state"]["paused"]["reason"]["type"], "entry");
    let continued = rt.json(&["debug", "--session", "s8", "continue"]);
    assert_eq!(continued["instruction"], "");
    let inspected = rt.json(&["debug", "--session", "s8", "inspect"]);
    assert_eq!(inspected["state"]["status"]["status"], "paused");
    assert_eq!(inspected["state"]["paused"]["reason"]["type"], "breakpoint");
    assert_eq!(inspected["state"]["threads"][0]["frames"][0]["line"], 4);
    rt.json(&["debug", "--session", "s8", "set", "n", "\"9\""]);
    assert_eq!(
        rt.json(&["debug", "--session", "s8", "print", "n"])["value"]["value"],
        "9"
    );
    let stepped = rt.json(&["debug", "--session", "s8", "step"]);
    assert!(stepped["instruction"].as_str().unwrap().contains("One 9."));
    assert_eq!(rt.stop("claude", "s8"), None);
    let backtrace = rt.json(&["debug", "--session", "s8", "backtrace"]);
    assert_eq!(backtrace["frames"][0]["line"], 5);
    rt.json(&["debug", "--session", "s8", "clear", "4"]);
    let info = rt.json(&["debug", "--session", "s8", "info"]);
    assert_eq!(info["breakpoints"], json!([]));
    let continued = rt.json(&["debug", "--session", "s8", "continue"]);
    assert!(continued["instruction"].as_str().unwrap().contains("Two."));
    rt.json(&["debug", "--session", "s8", "break", "on", "edit", "*.md"]);
    rt.json(&["debug", "--session", "s8", "watch", "n"]);
    let bad = rt.run(&["debug", "--session", "s8", "break", "99"], "");
    assert!(!bad.is_ok);
    assert!(bad.stderr.contains("no statement is on line 99"));
}

#[test]
fn a_run_in_use_mode_refuses_the_debugger_but_shows_itself() {
    let rt = Rt::new("usemode");
    rt.start(ONE_STEP, "s9", &[]);
    let inspected = rt.json(&["debug", "--session", "s9", "inspect"]);
    assert_eq!(inspected["state"]["mode"], "use");
    let refused = rt.run(&["debug", "--session", "s9", "break", "2"], "");
    assert!(!refused.is_ok);
    assert!(refused.stderr.contains("use mode"));
}

const READY: &str = r#"from runa import Ask, Do, Start

def t():
    if Ask("Ready?"):
        Do("Go.")

Start(t)
"#;

#[test]
fn an_agent_answers_from_its_pane_without_naming_its_session() {
    let mut rt = Rt::new("pane");
    rt.list_env = vec![
        (
            "TMUX".to_string(),
            "/tmp/runa-rt-test/t.sock,1,0".to_string(),
        ),
        ("TMUX_PANE".to_string(), "%4".to_string()),
    ];
    rt.start(READY, "s10", &[]);
    assert_has(&rt.stop("claude", "s10"), "runa-rt answer yes --why");
    rt.ok(&["answer", "yes", "--why", "green"]);
    assert_has(&rt.stop("claude", "s10"), "Go.");
    rt.list_env[1].1 = "%5".to_string();
    let elsewhere = rt.run(&["answer", "yes", "--why", "x"], "");
    assert!(!elsewhere.is_ok);
    assert!(elsewhere.stderr.contains("no session runs in this pane"));
    rt.list_env = vec![("RUNA_RT_SESSION".to_string(), "s10".to_string())];
    assert!(rt.ok(&["status"]).stdout.contains("cookbook pb"));
}

const WARN: &str = r#"from runa import Do, Start, Warn

def check():
    Warn("the slow tests were skipped")
    Do("Ship it.")

Start(check)
"#;

#[test]
fn codex_is_shown_warnings_as_claude_code_is() {
    let rt = Rt::new("warn");
    rt.start(WARN, "s11", &[]);
    let output = rt
        .hook("codex", "s11", json!({"hook_event_name": "Stop"}))
        .unwrap();
    assert_eq!(
        output["systemMessage"],
        "cookbook warning: the slow tests were skipped"
    );
    assert!(output["reason"].as_str().unwrap().contains("Ship it."));
}

#[test]
fn a_turn_counts_the_tokens_its_transcript_records_since_the_last() {
    let rt = Rt::new("tokens");
    let run = rt.start(SHIP, "s12", &[]);
    let claude = rt.path("claude.jsonl");
    let assistant = |id: &str, input: u64, output: u64| {
        json!({"type": "assistant", "message": {"id": id, "usage": {
            "input_tokens": input, "cache_read_input_tokens": 100, "output_tokens": output}}})
        .to_string()
            + "\n"
    };
    write(&claude, &assistant("m0", 1000, 1000));
    let payload = |event: &str, path: &std::path::Path| json!({"hook_event_name": event, "transcript_path": path.to_string_lossy()});
    rt.hook("claude", "s12", payload("UserPromptSubmit", &claude));
    let mut text = std::fs::read_to_string(&claude).unwrap();
    text += &assistant("m1", 10, 5);
    text += &assistant("m1", 10, 7);
    text += &assistant("m2", 1, 2);
    write(&claude, &text);
    rt.hook("claude", "s12", payload("Stop", &claude));
    let codex = rt.path("codex.jsonl");
    let count = |total: u64| {
        json!({"type": "event_msg", "payload": {"type": "token_count",
            "info": {"total_token_usage": {"total_tokens": total}}}})
        .to_string()
            + "\n"
    };
    write(&codex, &count(5000));
    rt.hook("codex", "s12", payload("Stop", &codex));
    write(&codex, &(count(5000) + &count(5600) + &count(5750)));
    rt.hook("codex", "s12", payload("Stop", &codex));
    let list_tokens: Vec<serde_json::Value> = rt
        .ok(&["events", "--run", &run])
        .stdout
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|event| event["input"]["type"] == "turn_ended")
        .map(|event| event["input"]["tokens"].clone())
        .collect();
    assert_eq!(list_tokens, vec![json!(220), json!(null), json!(750)]);
}

#[test]
fn a_debugged_run_runs_straight_on_when_told_not_to_stop_on_entry() {
    let source = "from runa import Do, Start\n\ndef t():\n    Do(\"One.\")\n\nStart(t)\n";
    let mut rt = Rt::new("entry");
    rt.start(source, "s9", &["--mode", "debug", "--no-stop-on-entry"]);
    assert!(rt.stop("claude", "s9").unwrap().contains("One."));
    rt.list_env
        .push(("RUNA_RT_STOP_ON_ENTRY".to_string(), "0".to_string()));
    rt.start(source, "s10", &["--mode", "debug"]);
    rt.list_env.clear();
    assert!(rt.stop("claude", "s10").unwrap().contains("One."));
    rt.start(source, "s11", &["--mode", "debug"]);
    assert_eq!(rt.stop("claude", "s11"), None);
    let inspected = rt.json(&["debug", "--session", "s11", "inspect"]);
    assert_eq!(inspected["state"]["paused"]["reason"]["type"], "entry");
}

#[test]
fn hooks_record_where_the_agent_keeps_its_transcript_and_agent_context_reads_it() {
    let mut rt = Rt::new("agent-record");
    let config = rt.path("claude-config");
    std::fs::create_dir_all(&config).unwrap();
    write(&config.join("CLAUDE.md"), "user memory");
    write(&rt.path("CLAUDE.md"), "project memory");
    rt.list_env.push((
        "CLAUDE_CONFIG_DIR".to_string(),
        config.to_string_lossy().into_owned(),
    ));
    let run = rt.start(READY, "s20", &[]);
    let transcript = rt.path("session.jsonl");
    let path_text = transcript.to_string_lossy().into_owned();
    rt.hook(
        "claude",
        "s20",
        json!({"hook_event_name": "UserPromptSubmit", "prompt": "go", "transcript_path": path_text}),
    );
    let step = rt.stop("claude", "s20").unwrap();
    let subagent = rt.path("agent-a1.jsonl");
    rt.hook(
        "claude",
        "s20",
        json!({"hook_event_name": "SubagentStop", "agent_id": "a1", "transcript_path": path_text,
               "agent_transcript_path": subagent.to_string_lossy()}),
    );
    let kept: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(rt.state.path.join("runs").join(&run).join("agent.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        kept,
        json!({"harness": "claude", "transcript": path_text,
               "cwd": rt.project.path.to_string_lossy(), "config_dir": config.to_string_lossy(),
               "subagents": {"a1": subagent.to_string_lossy()}})
    );
    let lines = [
        json!({"type": "user", "timestamp": "2020-01-01T00:00:00Z",
               "message": {"role": "user", "content": "go"}}),
        json!({"type": "user", "timestamp": "2099-01-01T00:00:01Z", "isMeta": true,
               "message": {"role": "user", "content": format!("Stop hook feedback:\n{step}")}}),
        json!({"type": "assistant", "timestamp": "2099-01-01T00:00:02Z",
               "message": {"model": "claude-opus-5-5", "content": [{"type": "text", "text": "Ready."}],
                           "usage": {"input_tokens": 7, "output_tokens": 3}}}),
    ];
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    write(&transcript, &text);
    let body = rt.json(&["agent-context", "--run", &run, "--limit", "2"]);
    assert_eq!(body["problem"], json!(null));
    assert_eq!(body["model"], "claude-opus-5-5");
    assert_eq!(body["contextTokens"], 10);
    assert_eq!(body["omitted"], 1);
    assert_eq!(body["entries"][0]["fromProgram"], true);
    assert_eq!(body["entries"][1]["role"], "assistant");
    let list_texts: Vec<&str> = body["memory"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["text"].as_str().unwrap())
        .collect();
    assert_eq!(list_texts, ["user memory", "project memory"]);
    let at_start = rt.json(&["agent-context", "--run", &run, "--seq", "1"]);
    assert_eq!(at_start["entries"].as_array().unwrap().len(), 1);
    assert_eq!(at_start["entries"][0]["text"], "go");
    let job = rt.run(&["agent-context", "--run", &run, "--job", "j7"], "");
    assert!(!job.is_ok);
    assert!(job.stderr.contains("no job j7"), "{}", job.stderr);
}

const PICK: &str = r#"from runa import AskChoice, Do, Start

def pick():
    kind = AskChoice("Which kind of release?", ["patch", "minor"])
    Do(f"Cut a {kind} release.")

Start(pick)
"#;

#[test]
fn a_choice_answered_off_its_options_is_asked_again_and_one_of_them_moves_on() {
    let rt = Rt::new("choice");
    rt.start(PICK, "s21", &[]);
    let step = rt.stop("claude", "s21");
    assert_has(&step, "Choose one option for this");
    assert_has(&step, "Which kind of release?");
    assert_has(&step, "The options: \"patch\", \"minor\"");
    assert_has(&step, "runa-rt answer --choice");
    rt.ok(&[
        "answer",
        "--session",
        "s21",
        "--choice",
        "major",
        "--why",
        "big change",
    ]);
    let again = rt.stop("claude", "s21");
    assert_has(&again, "\"major\" is not one of the options");
    assert_has(&again, "Which kind of release?");
    rt.ok(&[
        "answer",
        "--session",
        "s21",
        "--choice",
        "minor",
        "--why",
        "a new flag",
    ]);
    assert_has(&rt.stop("claude", "s21"), "Cut a minor release.");
    assert_eq!(rt.stop("claude", "s21"), None);
}

/// Fire one of Antigravity's hooks with its own payload, naming the session as Antigravity does; what
/// it printed, as JSON, or `None` for nothing.
#[track_caller]
fn agy_hook(
    rt: &Rt,
    session: &str,
    event: &str,
    payload: serde_json::Value,
) -> Option<serde_json::Value> {
    let mut payload = payload;
    payload["conversationId"] = json!(session);
    payload["hookEventName"] = json!(event);
    payload["cwd"] = json!(rt.path("").to_string_lossy());
    let ran = rt.run(&["hook", "agy", event], &payload.to_string());
    assert!(ran.is_ok, "the hook failed: {}", ran.stderr);
    if ran.stdout.is_empty() {
        None
    } else {
        Some(serde_json::from_str(&ran.stdout).unwrap())
    }
}

/// The step an Antigravity session is handed as its turn ends, as the reason to go on, or `None`.
#[track_caller]
fn agy_stop(rt: &Rt, session: &str) -> Option<String> {
    let output = agy_hook(
        rt,
        session,
        "Stop",
        json!({"terminationReason": "NO_TOOL_CALL", "fullyIdle": true}),
    )?;
    assert_eq!(output["decision"], "continue");
    Some(output["reason"].as_str().unwrap().to_string())
}

/// SHIP with its check called rather than run as a job.
const SHIP_IN_TURN: &str = r#"from runa import Ask, Do, Rule, Start

Rule("be brief")

def ship():
    def check():
        Rule("run the slow tests too")
        if Ask("Is the build clean?"):
            Do("Run the tests.")
        return "all pass"
    result = check()
    Do("Write the changelog.")
    Do(f"Check said: {result}")

Start(ship)
"#;

/// An Antigravity transcript of the given steps, one JSON object per line.
fn agy_transcript(rt: &Rt, name: &str, list_steps: &[serde_json::Value]) -> std::path::PathBuf {
    let path = rt.path(name);
    let lines: Vec<String> = list_steps.iter().map(|step| step.to_string()).collect();
    write(&path, &format!("{}\n", lines.join("\n")));
    path
}

/// A hook through a host that names the session itself, as RollRook does for Raven: the payload's
/// session is the host's, and the harness's own id for it goes in `harness_session_id`.
fn hosted_hook(
    rt: &Rt,
    harness: &str,
    host_session: &str,
    harness_session: &str,
    payload: serde_json::Value,
) -> Option<serde_json::Value> {
    let mut payload = payload;
    payload["session_id"] = json!(host_session);
    payload["harness_session_id"] = json!(harness_session);
    payload["cwd"] = json!(rt.project.path.to_string_lossy());
    if harness == "agy" {
        payload["conversationId"] = json!(harness_session);
    }
    let event = payload
        .get("hook_event_name")
        .or_else(|| payload.get("hookEventName"))
        .and_then(|event| event.as_str())
        .unwrap()
        .to_string();
    let ran = rt.run(&["hook", harness, &event], &payload.to_string());
    assert!(ran.is_ok, "the hook failed: {}", ran.stderr);
    if ran.stdout.is_empty() {
        None
    } else {
        Some(serde_json::from_str(&ran.stdout).unwrap())
    }
}

#[test]
fn an_agy_subagent_of_a_session_the_host_names_runs_its_job() {
    let rt = Rt::new("hosted-agy");
    let host = "raven-c1";
    let parent = "5fb8232b-1c06-4686-916e-5e0cb8f8a612";
    let subagent = "67537f5e-2e4e-4468-b150-f1035a115d36";
    let run = rt.start(SHIP, host, &[]);
    let start = json!({"hookEventName": "SessionStart", "lastUserInput": "go"});
    hosted_hook(&rt, "agy", host, parent, start);
    let stop = || {
        hosted_hook(
            &rt,
            "agy",
            host,
            parent,
            json!({"hookEventName": "Stop", "terminationReason": "NO_TOOL_CALL"}),
        )
        .map(|output| output["reason"].as_str().unwrap().to_string())
    };
    assert_has(&stop(), "the invoke_subagent tool");
    let message = format!(
        "[Message] timestamp=2026-12-02T05:48:56Z sender={parent} priority=MESSAGE_PRIORITY_HIGH \
         content=[rook job j1 of cookbook pb] You carry out task ship.check"
    );
    let transcript = agy_transcript(
        &rt,
        "sub.jsonl",
        &[
            json!({"step_index": 0, "type": "SYSTEM_MESSAGE", "content": message}),
            json!({"type": "PLANNER_RESPONSE", "content": "ready"}),
        ],
    );
    let sub = |event: &str| {
        hosted_hook(
            &rt,
            "agy",
            host,
            subagent,
            json!({"hookEventName": event, "lastUserInput": "", "invocationNum": 0,
                   "transcriptPath": transcript.to_string_lossy()}),
        )
    };
    assert_eq!(sub("SessionStart"), None);
    assert_eq!(sub("PreInvocation"), None);
    let output = sub("Stop").unwrap();
    assert_eq!(output["decision"], "continue");
    assert_has(
        &output["reason"].as_str().map(str::to_string),
        "Is the build clean?",
    );
    assert_has(&stop(), "Write the changelog.");
    assert_has(&stop(), "Wait for the subagents running ship.check");
    rt.ok(&[
        "answer",
        "--session",
        host,
        "--job",
        "j1",
        "no",
        "--why",
        "warnings",
    ]);
    assert_eq!(sub("Stop"), None);
    assert_has(&stop(), "Check said: all pass []");
    let kept: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(rt.state.path.join("runs").join(&run).join("agent.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(kept["harness_session"], parent);
    assert_eq!(
        kept["subagents"][subagent],
        json!(transcript.to_string_lossy())
    );
}

#[test]
fn a_new_conversation_the_host_gives_its_session_takes_over_with_the_users_words() {
    let rt = Rt::new("hosted-codex");
    let host = "raven-c2";
    rt.start(SHIP, host, &[]);
    hosted_hook(
        &rt,
        "codex",
        host,
        "thread-1",
        json!({"hook_event_name": "SessionStart"}),
    );
    let stop = |thread: &str| {
        hosted_hook(
            &rt,
            "codex",
            host,
            thread,
            json!({"hook_event_name": "Stop"}),
        )
        .map(|output| output["reason"].as_str().unwrap().to_string())
    };
    assert_has(&stop("thread-1"), "the spawn_agent tool");
    assert_eq!(stop("thread-2"), None);
    hosted_hook(
        &rt,
        "codex",
        host,
        "thread-2",
        json!({"hook_event_name": "UserPromptSubmit", "prompt": "go on"}),
    );
    assert_has(&stop("thread-2"), "Write the changelog.");
    assert_eq!(stop("thread-1"), None);
}

#[test]
fn an_agy_subagent_runs_its_job_through_its_own_conversations_hooks() {
    let rt = Rt::new("agy-subagent");
    let parent = "5fb8232b-1c06-4686-916e-5e0cb8f8a612";
    let subagent = "67537f5e-2e4e-4468-b150-f1035a115d36";
    let run = rt.start(SHIP, parent, &[]);
    let step = agy_stop(&rt, parent);
    assert_has(&step, "the invoke_subagent tool");
    assert_has(&step, "[rook job j1 of cookbook pb]");
    let message = format!(
        "<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-02T05:48:56Z sender={parent} \
         priority=MESSAGE_PRIORITY_HIGH content=[rook job j1 of cookbook pb] You carry out task ship.check\n</SYSTEM_MESSAGE>"
    );
    let first =
        json!({"step_index": 0, "source": "SYSTEM", "type": "SYSTEM_MESSAGE", "content": message});
    let answer =
        |text: &str| json!({"source": "MODEL", "type": "PLANNER_RESPONSE", "content": text});
    let transcript = agy_transcript(&rt, "sub.jsonl", &[first.clone(), answer("ready")]);
    let sub_hook = |event: &str, payload: serde_json::Value| {
        let mut payload = payload;
        payload["transcriptPath"] = json!(transcript.to_string_lossy());
        agy_hook(&rt, subagent, event, payload)
    };
    assert_eq!(sub_hook("SessionStart", json!({})), None);
    assert_eq!(
        sub_hook(
            "PreInvocation",
            json!({"invocationNum": 0, "lastUserInput": ""})
        ),
        None
    );
    let output = sub_hook("Stop", json!({"terminationReason": "NO_TOOL_CALL"})).unwrap();
    assert_eq!(output["decision"], "continue");
    assert_has(
        &output["reason"].as_str().map(str::to_string),
        "Is the build clean?",
    );
    assert_has(
        &output["reason"].as_str().map(str::to_string),
        "runa-rt answer --job j1",
    );
    let kept: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(rt.state.path.join("runs").join(&run).join("agent.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        kept["subagents"],
        json!({subagent: transcript.to_string_lossy()})
    );
    assert_eq!(kept["transcript"], json!(null));
    assert_has(&agy_stop(&rt, parent), "Write the changelog.");
    assert_has(
        &agy_stop(&rt, parent),
        "Wait for the subagents running ship.check",
    );
    rt.ok(&[
        "answer",
        "--session",
        parent,
        "--job",
        "j1",
        "no",
        "--why",
        "warnings",
    ]);
    agy_transcript(
        &rt,
        "sub.jsonl",
        &[first, answer("ready"), answer("not clean")],
    );
    assert_eq!(
        sub_hook("Stop", json!({"terminationReason": "NO_TOOL_CALL"})),
        None
    );
    let woken = agy_transcript(
        &rt,
        "parent.jsonl",
        &[
            json!({"source": "USER_EXPLICIT", "type": "USER_INPUT", "content": "<USER_REQUEST>\nship it\n</USER_REQUEST>"}),
            answer("Waiting."),
            json!({"source": "SYSTEM", "type": "SYSTEM_MESSAGE", "content": "Subagent finished"}),
        ],
    );
    assert_eq!(
        agy_hook(
            &rt,
            parent,
            "PreInvocation",
            json!({"invocationNum": 0, "lastUserInput": "ship it", "transcriptPath": woken.to_string_lossy()}),
        ),
        None
    );
    assert_has(&agy_stop(&rt, parent), "Check said: all pass []");
    let state: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(rt.state.path.join("runs").join(&run).join("state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(state["jobs"]["j1"]["agent_id"], subagent);
}

#[test]
fn agy_is_told_the_rules_as_a_turn_starts_and_each_step_as_a_reason_to_go_on() {
    let rt = Rt::new("agy");
    rt.start(SHIP_IN_TURN, "s20", &[]);
    let output = agy_hook(
        &rt,
        "s20",
        "SessionStart",
        json!({"modelName": "gemini-4-hydrogen-high"}),
    )
    .unwrap();
    let context = output["injectSteps"][0]["systemMessage"]["systemMessage"]
        .as_str()
        .unwrap();
    assert!(context.contains("- be brief"), "{context}");
    let prompt = agy_hook(
        &rt,
        "s20",
        "PreInvocation",
        json!({"invocationNum": 0, "lastUserInput": "ship it"}),
    )
    .unwrap();
    assert!(
        prompt["injectSteps"][0]["systemMessage"]["systemMessage"]
            .as_str()
            .unwrap()
            .contains("takes this prompt as the words its run starts from")
    );
    assert_eq!(
        agy_hook(&rt, "s20", "PreInvocation", json!({"invocationNum": 1})),
        None
    );
    assert_has(&agy_stop(&rt, "s20"), "Is the build clean?");
    rt.ok(&["answer", "--session", "s20", "no", "--why", "warnings"]);
    assert_has(&agy_stop(&rt, "s20"), "Write the changelog.");
    assert_has(&agy_stop(&rt, "s20"), "Check said: all pass");
    assert_eq!(agy_stop(&rt, "s20"), None);
    let printed = rt.json(&["debug", "--session", "s20", "print", "agent.harness"]);
    assert_eq!(printed["value"]["value"], "agy");
    let printed = rt.json(&["debug", "--session", "s20", "print", "agent.model"]);
    assert_eq!(printed["value"]["value"], "gemini-4-hydrogen-high");
}

#[test]
fn agys_tool_calls_set_off_edit_and_command_handlers() {
    let rt = Rt::new("agy-tools");
    rt.start(
        r#"from runa import OnCommand, OnEdit, Warn

@OnEdit("src/**")
def on_src():
    Warn("edited")

@OnCommand("cargo *")
def on_cargo():
    Warn("cargo ran")
"#,
        "s21",
        &[],
    );
    let tool = |name: &str, args: serde_json::Value| {
        agy_hook(
            &rt,
            "s21",
            "PostToolUse",
            json!({"toolCall": {"id": "call_1", "name": name, "args": args}, "error": ""}),
        )
    };
    let file = rt.path("src/a.rs").to_string_lossy().into_owned();
    assert_eq!(
        tool(
            "write_to_file",
            json!({"TargetFile": file, "CodeContent": "x"})
        ),
        None
    );
    assert_eq!(
        tool("run_command", json!({"CommandLine": "cargo test"})),
        None
    );
    assert_eq!(tool("view_file", json!({"AbsolutePath": file})), None);
    let list_subjects: Vec<serde_json::Value> = rt
        .ok(&["events", "--session", "s21"])
        .stdout
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|event| event["kind"] == "handler_queued")
        .map(|event| event["subject"].clone())
        .collect();
    assert_eq!(list_subjects, vec![json!("src/a.rs"), json!("cargo test")]);
}

#[test]
fn an_agy_turn_counts_the_tokens_of_its_model_calls() {
    let rt = Rt::new("agy-tokens");
    let run = rt.start(SHIP, "s22", &[]);
    let transcript = rt.path("transcript_full.jsonl");
    let step = |input: u64, cached: u64, output: u64| {
        json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE",
            "input_tokens": input, "cache_read_tokens": cached, "output_tokens": output})
        .to_string()
            + "\n"
    };
    write(&transcript, &step(1000, 0, 1000));
    let path = json!({"transcriptPath": transcript.to_string_lossy()});
    agy_hook(&rt, "s22", "SessionStart", path.clone());
    let mut text = std::fs::read_to_string(&transcript).unwrap();
    text += &step(20, 100, 5);
    text += &format!(
        "{}\n",
        json!({"type": "USER_INPUT", "content": "<USER_REQUEST>x</USER_REQUEST>"})
    );
    text += &step(1, 0, 2);
    write(&transcript, &text);
    agy_hook(&rt, "s22", "Stop", path);
    let list_tokens: Vec<serde_json::Value> = rt
        .ok(&["events", "--run", &run])
        .stdout
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|event| event["input"]["type"] == "turn_ended")
        .map(|event| event["input"]["tokens"].clone())
        .collect();
    assert_eq!(list_tokens, vec![json!(128)]);
}
