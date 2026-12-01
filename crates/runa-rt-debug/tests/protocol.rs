#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use runa_rt_debug::{
    Capabilities, Codec, Command, EventMessage, Exchange, Message, Reference, Request, Response,
    ScopeKind, ScopeRef,
};
use serde_json::{Value as Json, json};
use std::io::BufReader;

#[test]
fn messages_read_and_write_in_the_debug_adapter_protocols_envelope() {
    let list_texts = [
        json!({"seq": 3, "type": "request", "command": "stackTrace", "arguments": {"threadId": 1}}),
        json!({"seq": 4, "type": "request", "command": "threads"}),
        json!({"seq": 9, "type": "response", "request_seq": 3, "success": true, "command": "stackTrace",
               "body": {"stackFrames": [], "totalFrames": 0}}),
        json!({"seq": 10, "type": "response", "request_seq": 4, "success": false, "command": "next",
               "message": "the run is not paused"}),
        json!({"seq": 11, "type": "event", "event": "stopped",
               "body": {"reason": "breakpoint", "threadId": 1, "logSeq": 12}}),
        json!({"seq": 12, "type": "event", "event": "initialized"}),
    ];
    for text in list_texts {
        let message: Message = serde_json::from_value(text.clone()).unwrap();
        assert_eq!(serde_json::to_value(&message).unwrap(), text);
    }
    let Message::Event(stopped) =
        serde_json::from_value(json!({"seq": 1, "type": "event", "event": "stopped",
        "body": {"logSeq": 12}}))
        .unwrap()
    else {
        panic!("not an event");
    };
    assert_eq!(stopped.log_seq(), Some(12));
}

#[test]
fn an_exchange_carries_the_response_and_the_events_after_it() {
    let exchange = Exchange {
        response: Response {
            seq: 1,
            request_seq: 7,
            success: true,
            command: "next".to_string(),
            message: None,
            body: json!({"allThreadsContinued": true, "instruction": null}),
        },
        list_events: vec![EventMessage {
            seq: 2,
            event: "continued".to_string(),
            body: json!({"threadId": 1}),
        }],
    };
    let text = serde_json::to_value(&exchange).unwrap();
    assert_eq!(text["events"][0]["event"], "continued");
    assert_eq!(text["response"]["request_seq"], 7);
    assert_eq!(serde_json::from_value::<Exchange>(text).unwrap(), exchange);
}

#[test]
fn every_command_goes_by_its_protocol_name() {
    let list_commands = [
        (Command::Initialize, "initialize"),
        (Command::ConfigurationDone, "configurationDone"),
        (Command::StackTrace, "stackTrace"),
        (Command::SetExceptionBreakpoints, "setExceptionBreakpoints"),
        (Command::DataBreakpointInfo, "dataBreakpointInfo"),
        (Command::StepIn, "stepIn"),
        (Command::StepOut, "stepOut"),
        (Command::SetVariable, "setVariable"),
        (Command::AddBreakpoint, "addBreakpoint"),
        (Command::RemoveBreakpoint, "removeBreakpoint"),
        (Command::Context, "context"),
        (Command::Fork, "fork"),
        (Command::Diff, "diff"),
        (Command::Events, "events"),
        (Command::AgentContext, "agentContext"),
        (Command::AgentAsk, "agentAsk"),
        (Command::SetPrompt, "setPrompt"),
    ];
    for (command, name) in list_commands {
        assert_eq!(command.name(), name);
        assert_eq!(Command::named(name), Some(command));
    }
    assert_eq!(Command::named("restartFrame"), None);
    assert!(Command::StepOut.is_resume());
    assert!(!Command::Pause.is_resume());
    let request = Request::new(5, Command::Threads, Json::Null);
    assert_eq!(
        serde_json::to_value(Message::Request(request)).unwrap(),
        json!({"seq": 5, "type": "request", "command": "threads"})
    );
}

#[test]
fn references_name_scopes_and_parts_and_read_back() {
    let list_references = [
        Reference::Scope(ScopeRef::GLOBALS),
        Reference::Scope(ScopeRef {
            frame: Some(0),
            kind: ScopeKind::Agent,
        }),
        Reference::Scope(ScopeRef {
            frame: Some(0),
            kind: ScopeKind::Locals,
        }),
        Reference::Scope(ScopeRef {
            frame: Some(70_000),
            kind: ScopeKind::Run,
        }),
        Reference::Part {
            scope: ScopeRef {
                frame: Some(3),
                kind: ScopeKind::Parameters,
            },
            index: 0,
        },
        Reference::Part {
            scope: ScopeRef::GLOBALS,
            index: 4000,
        },
    ];
    let mut list_numbers = Vec::new();
    for reference in list_references {
        let number = reference.number();
        assert!(number > 0 && number < (1 << 53));
        assert_eq!(Reference::of_number(number), Some(reference));
        list_numbers.push(number);
    }
    list_numbers.dedup();
    assert_eq!(list_numbers.len(), list_references.len());
    assert_eq!(Reference::of_number(0), None);
    assert_eq!(Reference::of_number(9 * 8), None);
    assert!(!Reference::can_name_part(4095));
}

#[test]
fn the_codec_frames_messages_as_the_debug_adapter_protocol_does() {
    let mut list_bytes = Vec::new();
    let first = json!({"seq": 1, "type": "request", "command": "threads"});
    let second = json!({"seq": 2, "type": "request", "command": "évaluer"});
    Codec::write(&mut list_bytes, &first).unwrap();
    Codec::write(&mut list_bytes, &second).unwrap();
    let text = String::from_utf8(list_bytes.clone()).unwrap();
    let length = serde_json::to_vec(&first).unwrap().len();
    assert!(text.starts_with(&format!("Content-Length: {length}\r\n\r\n{{")));
    let mut reader = BufReader::new(list_bytes.as_slice());
    assert_eq!(Codec::read::<Json>(&mut reader).unwrap(), Some(first));
    assert_eq!(Codec::read::<Json>(&mut reader).unwrap(), Some(second));
    assert_eq!(Codec::read::<Json>(&mut reader).unwrap(), None);
    let extra = b"Content-Type: application/json\r\ncontent-length: 2\r\n\r\n{}";
    assert_eq!(
        Codec::read::<Json>(&mut BufReader::new(&extra[..])).unwrap(),
        Some(json!({}))
    );
    let lengthless = b"Content-Type: x\r\n\r\n{}";
    assert!(Codec::read::<Json>(&mut BufReader::new(&lengthless[..])).is_err());
}

#[test]
fn the_capabilities_offer_ask_and_event_filters() {
    let capabilities = serde_json::to_value(Capabilities::runa_rt()).unwrap();
    assert_eq!(capabilities["supportsDataBreakpoints"], true);
    assert_eq!(
        capabilities["exceptionBreakpointFilters"][0]["filter"],
        "ask"
    );
    assert_eq!(
        capabilities["exceptionBreakpointFilters"][1]["filter"],
        "event"
    );
    assert_eq!(
        capabilities["exceptionBreakpointFilters"][1]["supportsCondition"],
        true
    );
}

#[test]
fn prints_and_failures_raised_reach_the_debugger_as_output() {
    let build = runa_cc::compiler::Compiler::build(&runa_cc::source::SourceFile::new(
        Some("t.runa".to_string()),
        "from runa import Do, Start\n\ndef main():\n    Do(\"x\")\n\nStart(main)\n",
    ));
    let program = build.runa_bin.unwrap();
    let map_jobs = std::collections::BTreeMap::new();
    let mapper = runa_rt_debug::EventMapper::new(&program, &map_jobs);
    let failure = runa_rt_core::Failure::new(runa_bin::FailureKind::KeyError, "'k'");
    let list_bodies = [
        runa_rt_core::EventBody::Printed {
            text: "3 kept".to_string(),
        },
        runa_rt_core::EventBody::Raised {
            failure: failure.clone(),
        },
        runa_rt_core::EventBody::DeferFailed {
            frame: 1,
            region: runa_bin::RegionId(0),
            failure,
        },
    ];
    let list_events: Vec<runa_rt_core::Event> = list_bodies
        .into_iter()
        .enumerate()
        .map(|(index, body)| runa_rt_core::Event {
            seq: index as u64 + 1,
            at_ms: 0,
            thread: 0,
            location: None,
            body,
        })
        .collect();
    let list_outputs: Vec<(String, String)> = mapper
        .map(&list_events)
        .into_iter()
        .map(|message| {
            (
                message.body["category"].as_str().unwrap().to_string(),
                message.body["output"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        list_outputs,
        [
            ("stdout".to_string(), "3 kept\n".to_string()),
            ("stderr".to_string(), "raised KeyError: 'k'\n".to_string()),
            (
                "stderr".to_string(),
                "a defer failed, and the next runs: KeyError: 'k'\n".to_string()
            ),
        ]
    );
}
