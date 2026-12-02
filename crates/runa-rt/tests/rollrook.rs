#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_bin::RunaBin;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;

const CHECK_IN: &str = r#"from runa import After, Do, Start
from rollrook import AskUser, Notify

def main():
    After(1, check_in)
    Do("Cut the release.")

def check_in():
    answer = AskUser("Ship it?", choices=["yes", "no"])
    Notify("Release", f"The user said {answer}")
    Do(f"Ship: {answer}.")

Start(main)
"#;

#[test]
fn a_timers_task_calls_rollrook_and_goes_on_with_its_answer() {
    let socket = std::env::temp_dir().join(format!("rr-e2e-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let mut list_requests: Vec<serde_json::Value> = Vec::new();
        for answer in [r#"{"userAnswer":{"text":"yes"}}"#, r#"{"done":{}}"#] {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            list_requests.push(serde_json::from_str(&line).unwrap());
            let mut stream = stream;
            writeln!(stream, "{answer}").unwrap();
        }
        list_requests
    });
    let mut rt = Rt::new("rollrook-timer");
    rt.list_env.push((
        "RUNA_RT_WINDOW_SOCKET".to_string(),
        socket.to_string_lossy().into_owned(),
    ));
    let program = rt.program(CHECK_IN, "s1");
    let runa_bin = RunaBin::from_json(&std::fs::read_to_string(&program).unwrap()).unwrap();
    assert_eq!(runa_bin.version, RunaBin::RUNA_BIN_VERSION);
    let run = rt.start_compiled(&program, "s1", &[]);
    assert_has(&rt.stop("claude", "s1"), "Cut the release.");
    assert_has(&rt.stop("claude", "s1"), "Ship: yes.");
    assert_eq!(rt.stop("claude", "s1"), None);
    let list_requests = server.join().unwrap();
    let _ = std::fs::remove_file(&socket);
    assert_eq!(
        list_requests[0]["programAskUser"]["question"]["text"],
        "Ship it?"
    );
    assert_eq!(
        list_requests[1]["programNotify"]["notification"]["body"],
        "The user said yes"
    );
    let list_kinds = rt.kinds(&run);
    for kind in ["timer_set", "timer_fired", "rollrook_called", "finished"] {
        assert!(
            list_kinds.contains(&kind.to_string()),
            "{kind}: {list_kinds:?}"
        );
    }
    assert!(
        rt.ok(&["replay", "--run", &run])
            .stdout
            .contains("\"matches_snapshot\": true")
    );
}
