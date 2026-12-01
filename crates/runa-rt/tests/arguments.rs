#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;

const RELEASE: &str = r#"from runa import Do, Start

def release(version: str, signed: bool):
    Do(f"Release {version}.")
    if signed:
        Do(f"Sign {version}.")

Start(release)
"#;

const BATCH: &str = r#"from runa import Do, Start

def batch(count: int):
    Do(f"Make {count * 2} halves.")

Start(batch)
"#;

#[test]
fn run_start_gives_the_start_task_the_arguments_from_args_or_the_environment() {
    let rt = Rt::new("args-flag");
    rt.start(
        RELEASE,
        "s1",
        &["--args", r#"{"version": "2.4", "signed": true}"#],
    );
    assert_has(&rt.stop("claude", "s1"), "Release 2.4.");
    assert_has(&rt.stop("claude", "s1"), "Sign 2.4.");
    let mut rt = Rt::new("args-env");
    rt.list_env.push((
        "RUNA_RT_ARGS".to_string(),
        r#"{"version": "3.0", "signed": false}"#.to_string(),
    ));
    rt.start(RELEASE, "s2", &[]);
    assert_has(&rt.stop("claude", "s2"), "Release 3.0.");
    assert_eq!(rt.stop("claude", "s2"), None);
}

#[test]
fn run_start_parses_each_argument_by_its_parameter_s_annotation() {
    let rt = Rt::new("args-typed");
    rt.start(BATCH, "s1", &["--args", r#"{"count": "3"}"#]);
    assert_has(&rt.stop("claude", "s1"), "Make 6 halves.");
    let program = rt.program(BATCH, "s2");
    let ran = rt.run(
        &[
            "run",
            "start",
            "--program",
            &program,
            "--session",
            "s2",
            "--args",
            r#"{"count": "three"}"#,
        ],
        "",
    );
    assert!(!ran.is_ok, "\"three\" started a run");
    assert!(
        ran.stderr
            .contains("task batch takes count, and the value given does not do"),
        "{}",
        ran.stderr
    );
    assert_eq!(rt.stop("claude", "s2"), None);
}

#[test]
fn run_start_refuses_arguments_that_do_not_fit_and_creates_no_run() {
    let rt = Rt::new("args-refused");
    let program = rt.program(RELEASE, "s1");
    for (args, error) in [
        (
            r#"{"signed": true}"#,
            "task release takes version; give it a value",
        ),
        (
            r#"{"version": "2.4", "signed": true, "notes": "x"}"#,
            "task release takes no parameter notes; it takes version, signed",
        ),
        (
            r#"{"version": "2.4", "signed": "maybe"}"#,
            "task release takes signed, and the value given does not do",
        ),
        (
            r#"["2.4"]"#,
            "an object mapping each parameter to its value",
        ),
        ("{", "not JSON"),
    ] {
        let ran = rt.run(
            &[
                "run",
                "start",
                "--program",
                &program,
                "--session",
                "s1",
                "--args",
                args,
            ],
            "",
        );
        assert!(!ran.is_ok, "{args} started a run");
        assert!(ran.stderr.contains(error), "{args}: {}", ran.stderr);
    }
    let ran = rt.run(
        &["run", "start", "--program", &program, "--session", "s1"],
        "",
    );
    assert!(
        ran.stderr
            .contains("task release takes version; give it a value")
    );
    assert_eq!(rt.stop("claude", "s1"), None);
}

#[test]
fn run_params_names_the_start_task_and_the_parameters_it_takes() {
    let rt = Rt::new("args-params");
    let program = rt.program(RELEASE, "s1");
    assert_eq!(
        rt.json(&["run", "params", "--program", &program]),
        serde_json::json!({
            "task": "release",
            "params": ["version", "signed"],
            "parameters": [
                {"name": "version", "type": "str", "default": null},
                {"name": "signed", "type": "bool", "default": null},
            ],
        })
    );
    let program = rt.program(
        "from runa import Do, Start\n\ndef batch(files: list[str], count: int = 2, note=\"none\"):\n    Do(f\"{count}\")\n\nStart(batch)\n",
        "s3",
    );
    assert_eq!(
        rt.json(&["run", "params", "--program", &program])["parameters"],
        serde_json::json!([
            {"name": "files", "type": "list[str]", "default": null},
            {"name": "count", "type": "int", "default": "2"},
            {"name": "note", "type": null, "default": "'none'"},
        ])
    );
    let program = rt.program(
        "from runa import Do, OnIdle\n\n@OnIdle\ndef idle():\n    Do(\"x\")\n",
        "s2",
    );
    assert_eq!(
        rt.json(&["run", "params", "--program", &program]),
        serde_json::json!({"task": null, "params": [], "parameters": []})
    );
}
