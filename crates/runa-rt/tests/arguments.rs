#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;

const RELEASE: &str = "task release(version, signed)\n  do \"Release {version}.\"\n  if signed\n    do \"Sign {version}.\"\nstart release\n";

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
            r#"{"version": 2, "signed": true}"#,
            "task release takes version as text",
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
        serde_json::json!({"task": "release", "params": ["version", "signed"]})
    );
    let program = rt.program("on idle\n  do \"x\"\n", "s2");
    assert_eq!(
        rt.json(&["run", "params", "--program", &program]),
        serde_json::json!({"task": null, "params": []})
    );
}
