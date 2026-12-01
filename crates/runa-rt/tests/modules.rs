#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_bin::RunaBin;
use serde_json::{Value as Json, json};
use std::path::Path;

const MANIFEST: &str = "[cookbook]\nname = \"multi\"\nversion = \"0.1.0\"\ndescription = \"A cookbook of two files.\"\nentry = \"main.runa\"\n";
const MAIN: &str = r#"from runa import Do, Start
from optimize.diagnose import diagnose

def main():
    Do("Prepare.")
    diagnose("memory")
    Do("Deliver.")

Start(main)
"#;
const DIAGNOSE: &str = r#"from runa import Do

threshold = "0.8"

def diagnose(signal: str):
    found = signal
    Do(f"Diagnose {signal} above {threshold}.")
    Do("Done diagnosing.")
"#;
const DIAGNOSE_FILE: &str = "optimize/diagnose.runa";
/// The environment variable naming cookbook directories, joined by `:`, for the smoke test.
const SMOKE_COOKBOOKS: &str = "RUNA_RT_SMOKE_COOKBOOKS";
/// How many turns the fake agent takes at most before a smoke run must have stopped.
const SMOKE_TURNS: usize = 60;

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

fn body(exchange: &Json) -> &Json {
    assert_eq!(
        exchange["response"]["success"], true,
        "the request failed: {exchange}"
    );
    &exchange["response"]["body"]
}

fn line_with(text: &str, fragment: &str) -> usize {
    text.lines()
        .position(|line| line.contains(fragment))
        .unwrap()
        + 1
}

fn start_multi(rt: &Rt, session: &str) {
    let program = compile_cookbook(&[
        ("cookbook.toml", MANIFEST),
        ("main.runa", MAIN),
        (DIAGNOSE_FILE, DIAGNOSE),
    ]);
    let path = rt.compiled(&program, session);
    rt.start_compiled(&path, session, &["--mode", "debug", "--no-stop-on-entry"]);
}

#[test]
fn the_protocol_breaks_in_another_file_and_names_the_file_of_every_place() {
    let rt = Rt::new("dap-modules");
    start_multi(&rt, "m1");
    let line = line_with(DIAGNOSE, "Diagnose");
    let set = request(
        &rt,
        "m1",
        "setBreakpoints",
        json!({"source": {"path": format!("/work/multi/{DIAGNOSE_FILE}")}, "breakpoints": [{"line": line}]}),
    );
    assert_eq!(
        body(&set)["breakpoints"][0],
        json!({"id": 1, "verified": true, "line": line, "file": DIAGNOSE_FILE})
    );
    let entry_line = line_with(MAIN, "Deliver.");
    let set_entry = request(
        &rt,
        "m1",
        "setBreakpoints",
        json!({"breakpoints": [{"line": entry_line}]}),
    );
    assert_eq!(body(&set_entry)["breakpoints"][0]["file"], "main.runa");
    let listed = request(&rt, "m1", "breakpoints", json!({}));
    assert_eq!(body(&listed)["breakpoints"].as_array().unwrap().len(), 2);
    assert_eq!(body(&listed)["entry"], "main.runa");
    assert_eq!(
        body(&listed)["files"][DIAGNOSE_FILE][line.to_string()],
        "    Do(f\"Diagnose {signal} above {threshold}.\")"
    );
    assert_eq!(
        body(&listed)["lines"][entry_line.to_string()],
        "    Do(\"Deliver.\")"
    );
    assert_has(
        &rt.stop("claude", "m1"),
        &format!(
            "[cookbook pb, line {}] Prepare.",
            line_with(MAIN, "Prepare.")
        ),
    );
    assert_eq!(rt.stop("claude", "m1"), None);
    let events = request(&rt, "m1", "events", json!({"afterSeq": 0}));
    let stopped = body(&events)["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["event"] == "stopped")
        .unwrap()
        .clone();
    assert_eq!(stopped["body"]["file"], DIAGNOSE_FILE);
    assert_eq!(stopped["body"]["entry"], "main.runa");
    assert_eq!(stopped["body"]["line"], line);
    assert_eq!(
        stopped["body"]["lineText"],
        "    Do(f\"Diagnose {signal} above {threshold}.\")"
    );
    assert_eq!(stopped["body"]["function"], "optimize.diagnose.diagnose");
    let trace = request(&rt, "m1", "stackTrace", json!({"threadId": 1}));
    let frames = body(&trace)["stackFrames"].as_array().unwrap().clone();
    assert_eq!(frames[0]["file"], DIAGNOSE_FILE);
    assert_eq!(
        frames[0]["source"],
        json!({"name": DIAGNOSE_FILE, "sourceReference": 2})
    );
    assert_eq!(frames[1]["file"], "main.runa");
    assert_eq!(frames[1]["source"]["sourceReference"], 1);
    let source = request(&rt, "m1", "source", json!({"sourceReference": 2}));
    assert_eq!(body(&source)["content"], DIAGNOSE);
    let by_name = request(
        &rt,
        "m1",
        "source",
        json!({"source": {"name": "diagnose.runa"}}),
    );
    assert_eq!(body(&by_name)["content"], DIAGNOSE);
    let threshold = request(&rt, "m1", "evaluate", json!({"expression": "threshold"}));
    assert_eq!(body(&threshold)["result"], "'0.8'");
    let inspect = request(&rt, "m1", "inspect", json!({}));
    assert_eq!(body(&inspect)["run"]["paused"]["file"], DIAGNOSE_FILE);
    assert_eq!(body(&inspect)["run"]["entry"], "main.runa");
    assert_eq!(
        body(&inspect)["files"][DIAGNOSE_FILE][line.to_string()],
        "    Do(f\"Diagnose {signal} above {threshold}.\")"
    );
    let removed = request(
        &rt,
        "m1",
        "removeBreakpoint",
        json!({"line": line, "file": "diagnose.runa"}),
    );
    assert_eq!(body(&removed)["breakpoints"].as_array().unwrap().len(), 1);
    let stepped = request(&rt, "m1", "stepIn", json!({"threadId": 1}));
    assert_has(
        &body(&stepped)["instruction"]["text"]
            .as_str()
            .map(str::to_string),
        &format!("[cookbook pb, {DIAGNOSE_FILE} line {line}] Diagnose memory above 0.8."),
    );
}

#[test]
fn the_command_line_breaks_on_file_and_line_and_shows_the_file() {
    let rt = Rt::new("cli-modules");
    start_multi(&rt, "m2");
    let line = line_with(DIAGNOSE, "Done diagnosing.");
    let shown = rt.json(&[
        "debug",
        "--session",
        "m2",
        "break",
        &format!("{DIAGNOSE_FILE}:{line}"),
    ]);
    assert_eq!(
        shown["state"]["breakpoints"][0]["target"],
        json!({"type": "line", "line": line, "file": DIAGNOSE_FILE})
    );
    rt.stop("claude", "m2");
    rt.stop("claude", "m2");
    assert_eq!(rt.stop("claude", "m2"), None);
    let status = rt.ok(&["status", "--session", "m2"]).stdout;
    assert!(
        status.contains(&format!("at {DIAGNOSE_FILE} line {line}")),
        "{status}"
    );
    let backtrace = rt.json(&["debug", "--session", "m2", "backtrace"]);
    assert_eq!(backtrace["frames"][0]["file"], DIAGNOSE_FILE);
    rt.json(&[
        "debug",
        "--session",
        "m2",
        "clear",
        &format!("diagnose.runa:{line}"),
    ]);
    let info = rt.json(&["debug", "--session", "m2", "info"]);
    assert_eq!(info["breakpoints"], json!([]));
}

/// The first statement of each top-level task of a module other than the entry, as a file and
/// line to break on.
fn module_task_starts(program: &RunaBin) -> Vec<(String, usize)> {
    program
        .list_functions
        .iter()
        .filter(|function| !function.module.is_empty() && function.parent.is_none())
        .filter_map(|function| {
            let map = program.source_map.function(function.id)?;
            let statement = map.list_statements.first()?;
            let file = program.list_sources.get(function.file)?.name.clone()?;
            Some((file, statement.span.start.line))
        })
        .collect()
}

/// Run a cookbook under the debugger with a fake agent that does every step and answers every
/// question, until it stops in a module other than the entry; then step and inspect there.
fn smoke(root: &Path) {
    let rt = Rt::new("smoke");
    let program = compile_cookbook_dir(root);
    assert!(
        program.list_sources.len() > 1,
        "{} has one file",
        root.display()
    );
    let path = rt.compiled(&program, "k1");
    rt.start_compiled(&path, "k1", &["--mode", "debug", "--no-stop-on-entry"]);
    for (file, line) in module_task_starts(&program) {
        rt.json(&[
            "debug",
            "--session",
            "k1",
            "break",
            &format!("{file}:{line}"),
        ]);
    }
    let mut is_stopped = false;
    for _ in 0..SMOKE_TURNS {
        rt.stop("claude", "k1");
        let inspect = request(&rt, "k1", "inspect", json!({}));
        let run = &body(&inspect)["run"];
        if run["status"]["status"] == "paused" {
            is_stopped = true;
            break;
        }
        let pending = &run["threads"][0]["pending"];
        if pending["kind"] == "ask" {
            let first_option = pending["options"][0].as_str().unwrap_or("").to_string();
            let list_answer: Vec<&str> = match pending["form"].as_str().unwrap() {
                "yes" => vec!["yes"],
                "list" => vec!["--item", "one"],
                "choice" => vec!["--choice", &first_option],
                "window" | "windows" => vec!["--none"],
                _ => vec!["--text", "/tmp/smoke"],
            };
            let mut list_args = vec!["answer", "--session", "k1"];
            list_args.extend(list_answer);
            list_args.extend(["--why", "smoke test"]);
            rt.ok(&list_args);
        }
    }
    assert!(is_stopped, "{} never stopped in a module", root.display());
    let inspect = request(&rt, "k1", "inspect", json!({}));
    let paused = body(&inspect)["run"]["paused"].clone();
    let file = paused["file"].as_str().unwrap().to_string();
    assert_ne!(file, "main.runa");
    let line = paused["line"].as_u64().unwrap();
    let text = program
        .list_sources
        .iter()
        .find(|source| source.name.as_deref() == Some(file.as_str()))
        .unwrap()
        .text
        .lines()
        .nth(usize::try_from(line).unwrap() - 1)
        .unwrap()
        .to_string();
    assert_eq!(body(&inspect)["files"][&file][line.to_string()], text);
    let trace = request(&rt, "k1", "stackTrace", json!({"threadId": 1}));
    let top = body(&trace)["stackFrames"][0].clone();
    assert_eq!(
        (top["file"].as_str(), top["line"].as_u64()),
        (Some(file.as_str()), Some(line))
    );
    assert_eq!(top["lineText"], text);
    assert_eq!(top["source"]["name"], file);
    let scopes = request(&rt, "k1", "scopes", json!({"frameId": top["id"]}));
    assert!(!body(&scopes)["scopes"].as_array().unwrap().is_empty());
    let stepped = request(&rt, "k1", "stepIn", json!({"threadId": 1}));
    body(&stepped);
    let backtrace = rt.json(&["debug", "--session", "k1", "backtrace"]);
    assert!(backtrace["frames"][0]["file"].is_string());
}

#[test]
fn real_cookbooks_stop_step_and_inspect_in_their_modules() {
    let Ok(list_roots) = std::env::var(SMOKE_COOKBOOKS) else {
        return;
    };
    for root in list_roots.split(':').filter(|root| !root.is_empty()) {
        smoke(Path::new(root));
    }
}

/// Start the two-file cookbook under the debugger, stopped before its first statement.
fn start_multi_at_entry(rt: &Rt, session: &str) {
    let program = compile_cookbook(&[
        ("cookbook.toml", MANIFEST),
        ("main.runa", MAIN),
        (DIAGNOSE_FILE, DIAGNOSE),
    ]);
    let path = rt.compiled(&program, session);
    rt.start_compiled(&path, session, &["--mode", "debug"]);
}

/// Continue once from a stop, then let the fake agent end its turns until the run rests; where it
/// stopped, as `paused`, and the steps it was handed on the way.
fn continue_to_rest(rt: &Rt, session: &str) -> (Json, Vec<String>) {
    let went = rt.json(&["debug", "--session", session, "continue"]);
    let mut list_handed: Vec<String> = went["instruction"]
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .into_iter()
        .collect();
    for _ in 0..SMOKE_TURNS {
        let inspect = request(rt, session, "inspect", json!({}));
        if body(&inspect)["run"]["status"]["status"] == "paused" {
            return (body(&inspect)["run"]["paused"].clone(), list_handed);
        }
        list_handed.extend(rt.stop("claude", session));
    }
    panic!("the run never came to rest");
}

#[test]
fn one_continue_from_entry_reaches_a_breakpoint_in_another_file() {
    let rt = Rt::new("entry-modules");
    start_multi_at_entry(&rt, "m3");
    let line = line_with(DIAGNOSE, "Done diagnosing.");
    rt.json(&[
        "debug",
        "--session",
        "m3",
        "break",
        &format!("{DIAGNOSE_FILE}:{line}"),
    ]);
    let (paused, list_handed) = continue_to_rest(&rt, "m3");
    assert_eq!(paused["file"], DIAGNOSE_FILE);
    assert_eq!(paused["line"], line);
    assert_eq!(paused["reason"]["type"], "breakpoint");
    assert_eq!(list_handed.len(), 2, "{list_handed:?}");
}

#[test]
fn a_breakpoint_on_a_task_line_stops_as_the_task_begins() {
    let rt = Rt::new("task-line");
    start_multi_at_entry(&rt, "m4");
    let header = line_with(DIAGNOSE, "def diagnose");
    let shown = rt.json(&[
        "debug",
        "--session",
        "m4",
        "break",
        &format!("{DIAGNOSE_FILE}:{header}"),
    ]);
    assert_eq!(
        shown["state"]["breakpoints"][0]["target"],
        json!({"type": "line", "line": header, "file": DIAGNOSE_FILE})
    );
    let (paused, list_handed) = continue_to_rest(&rt, "m4");
    assert_eq!(paused["file"], DIAGNOSE_FILE);
    assert_eq!(paused["line"], line_with(DIAGNOSE, "found = signal"));
    assert_eq!(list_handed.len(), 1, "{list_handed:?}");
    let refused = rt.run(
        &[
            "debug",
            "--session",
            "m4",
            "break",
            &format!("{DIAGNOSE_FILE}:2"),
        ],
        "",
    );
    assert!(
        refused.stderr.contains("no statement is on line 2"),
        "{}",
        refused.stderr
    );
}
