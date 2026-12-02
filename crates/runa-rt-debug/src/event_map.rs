use crate::listing::Listing;
use crate::protocol::{
    Breakpoint, BreakpointEventBody, ContinuedBody, EventMessage, EventName, OutputBody,
    StoppedBody, TerminatedBody, ThreadEventBody,
};
use runa_bin::RunaBin;
use runa_rt_core::{
    AnswerValue, BreakTarget, Event, EventBody, Job, Machine, PauseReason, PromptSource,
};
use serde::Serialize;
use serde_json::Value as Json;
use std::collections::BTreeMap;

/// Turns the events of a run's log into the protocol's events: a stop into `stopped`, going on
/// into `continued`, what the agent is told, answers, commands, prints, warnings, failures raised and
/// errors into `output`,
/// the end of the run into `terminated`, a subagent's job into `thread`, and a breakpoint set or
/// cleared into `breakpoint`. Every other event is left out; the log keeps it.
pub struct EventMapper<'a> {
    program: &'a RunaBin,
    listing: Listing<'a>,
    map_jobs: &'a BTreeMap<String, Job>,
}

impl<'a> EventMapper<'a> {
    /// The output category for what the agent is told and answers.
    pub const CATEGORY_CONSOLE: &'static str = "console";
    /// The output category for a command's result.
    pub const CATEGORY_STDOUT: &'static str = "stdout";
    /// The output category for a warning.
    pub const CATEGORY_IMPORTANT: &'static str = "important";
    /// The output category for an error.
    pub const CATEGORY_STDERR: &'static str = "stderr";

    /// A mapper for a run of a program, whose jobs say which thread each subagent runs in.
    pub fn new(program: &'a RunaBin, map_jobs: &'a BTreeMap<String, Job>) -> EventMapper<'a> {
        EventMapper {
            program,
            listing: Listing::new(program),
            map_jobs,
        }
    }

    /// The protocol's events for some of a run's events, in order, numbered 0 for the transport to
    /// number.
    pub fn map(&self, list_events: &[Event]) -> Vec<EventMessage> {
        list_events
            .iter()
            .flat_map(|event| self.map_one(event))
            .collect()
    }

    fn map_one(&self, event: &Event) -> Vec<EventMessage> {
        let log_seq = event.seq;
        let thread_id = event.thread + 1;
        match &event.body {
            EventBody::Paused { reason } => vec![EventMapper::message(
                EventName::EVENT_STOPPED,
                &self.stopped(event, reason),
            )],
            EventBody::Resumed { by } => vec![EventMapper::message(
                EventName::EVENT_CONTINUED,
                &ContinuedBody {
                    thread_id,
                    all_threads_continued: true,
                    by: by.clone(),
                    log_seq,
                },
            )],
            EventBody::Told { what, text, .. } => {
                let what = EventMapper::name_of(what);
                self.output(
                    event,
                    EventMapper::CATEGORY_CONSOLE,
                    &format!("{what}: {text}"),
                )
            }
            EventBody::Answered {
                question, answer, ..
            } => {
                let shown = EventMapper::answer_shown(&answer.value);
                let by = EventMapper::name_of(&answer.by);
                let text = format!("answered {question}: {shown}, by {by}: {}", answer.why);
                self.output(event, EventMapper::CATEGORY_CONSOLE, &text)
            }
            EventBody::Unanswered { question } => self.output(
                event,
                EventMapper::CATEGORY_STDERR,
                &format!("unanswered: {question}"),
            ),
            EventBody::Sh { command, result } => self.output(
                event,
                EventMapper::CATEGORY_STDOUT,
                &format!("$ {command} (exit {})", result.code),
            ),
            EventBody::RollRookCalled {
                call,
                map_args,
                answer,
                failure,
            } => {
                let shown_args = map_args
                    .iter()
                    .map(|(name, value)| {
                        format!(
                            "{name}={}",
                            serde_json::to_string(value).unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                match (answer, failure) {
                    (_, Some(failure)) => self.output(
                        event,
                        EventMapper::CATEGORY_STDERR,
                        &format!("rollrook {}({shown_args}) failed: {failure}", call.as_str()),
                    ),
                    (answer, None) => self.output(
                        event,
                        EventMapper::CATEGORY_CONSOLE,
                        &format!(
                            "rollrook {}({shown_args}): {}",
                            call.as_str(),
                            answer
                                .as_ref()
                                .map(|answer| serde_json::to_string(answer).unwrap_or_default())
                                .unwrap_or_default()
                        ),
                    ),
                }
            }
            EventBody::Warned { text } => self.output(
                event,
                EventMapper::CATEGORY_IMPORTANT,
                &format!("warning: {text}"),
            ),
            EventBody::Printed { text } => self.output(event, EventMapper::CATEGORY_STDOUT, text),
            EventBody::Raised { failure } => self.output(
                event,
                EventMapper::CATEGORY_STDERR,
                &format!("raised {}: {}", failure.kind.as_str(), failure.message),
            ),
            EventBody::DeferFailed { failure, .. } => self.output(
                event,
                EventMapper::CATEGORY_STDERR,
                &format!(
                    "a defer failed, and the next runs: {}: {}",
                    failure.kind.as_str(),
                    failure.message
                ),
            ),
            EventBody::RuntimeError { message } => self.output(
                event,
                EventMapper::CATEGORY_STDERR,
                &format!("error: {message}"),
            ),
            EventBody::RunFailed { error } => {
                let mut list_messages = self.output(
                    event,
                    EventMapper::CATEGORY_STDERR,
                    &format!("the run gave up: {error}"),
                );
                list_messages.push(EventMapper::terminated("failed", log_seq));
                list_messages
            }
            EventBody::PromptSet {
                by: PromptSource::None,
                ..
            } => Vec::new(),
            EventBody::PromptSet { prompt, by } => {
                let by = EventMapper::name_of(by);
                self.output(
                    event,
                    EventMapper::CATEGORY_CONSOLE,
                    &format!("prompt, by {by}: {prompt}"),
                )
            }
            EventBody::Finished => vec![EventMapper::terminated("done", log_seq)],
            EventBody::BreakpointSet { breakpoint } => vec![EventMapper::message(
                EventName::EVENT_BREAKPOINT,
                &BreakpointEventBody {
                    reason: "new".to_string(),
                    breakpoint: Breakpoint {
                        id: Some(breakpoint.id),
                        verified: true,
                        line: match &breakpoint.target {
                            BreakTarget::Line { line, .. } => Some(*line),
                            BreakTarget::Ask
                            | BreakTarget::Event { .. }
                            | BreakTarget::Watch { .. } => None,
                        },
                        file: match &breakpoint.target {
                            BreakTarget::Line { file, .. } => file.clone(),
                            BreakTarget::Ask
                            | BreakTarget::Event { .. }
                            | BreakTarget::Watch { .. } => None,
                        },
                        message: None,
                    },
                    log_seq,
                },
            )],
            EventBody::BreakpointCleared { id } => vec![EventMapper::message(
                EventName::EVENT_BREAKPOINT,
                &BreakpointEventBody {
                    reason: "removed".to_string(),
                    breakpoint: Breakpoint {
                        id: Some(*id),
                        verified: false,
                        line: None,
                        file: None,
                        message: None,
                    },
                    log_seq,
                },
            )],
            EventBody::TimerSet {
                timer,
                name,
                every_ms,
                due_ms,
                ..
            } => {
                let how = match every_ms {
                    Some(every_ms) => format!("every {}", Machine::span_text(*every_ms)),
                    None => "once".to_string(),
                };
                self.output(
                    event,
                    EventMapper::CATEGORY_CONSOLE,
                    &format!(
                        "timer {timer} set: runs {name} {how}, first at {} UTC",
                        Machine::clock_text(*due_ms)
                    ),
                )
            }
            EventBody::TimerFired { timer, name, .. } => self.output(
                event,
                EventMapper::CATEGORY_CONSOLE,
                &format!("timer {timer} came due: {name} runs"),
            ),
            EventBody::TimerSkipped { timer, name, .. } => self.output(
                event,
                EventMapper::CATEGORY_CONSOLE,
                &format!("timer {timer} came due while {name} still ran, and was skipped"),
            ),
            EventBody::TimerCancelled { timer, name, .. } => self.output(
                event,
                EventMapper::CATEGORY_CONSOLE,
                &format!("timer {timer} of {name} cancelled"),
            ),
            EventBody::Sleeping { until_ms, .. } => self.output(
                event,
                EventMapper::CATEGORY_CONSOLE,
                &format!("sleeping until {} UTC", Machine::clock_text(*until_ms)),
            ),
            EventBody::Woke { .. } => self.output(event, EventMapper::CATEGORY_CONSOLE, "woke"),
            EventBody::RunStopped => vec![EventMapper::terminated("stopped", log_seq)],
            EventBody::JobAttached { job, .. } => self.thread_event(job, "started", log_seq),
            EventBody::JobDone { job, .. } => self.thread_event(job, "exited", log_seq),
            _ => Vec::new(),
        }
    }

    fn output(&self, event: &Event, category: &str, text: &str) -> Vec<EventMessage> {
        vec![EventMapper::message(
            EventName::EVENT_OUTPUT,
            &OutputBody {
                category: category.to_string(),
                output: format!("{text}\n"),
                line: event.line(),
                file: event.file().map(str::to_string),
                data: serde_json::to_value(event).unwrap_or(Json::Null),
                log_seq: event.seq,
            },
        )]
    }

    fn thread_event(&self, job: &str, reason: &str, log_seq: u64) -> Vec<EventMessage> {
        let Some(thread) = self.map_jobs.get(job).and_then(|entry| entry.thread) else {
            return Vec::new();
        };
        vec![EventMapper::message(
            EventName::EVENT_THREAD,
            &ThreadEventBody {
                reason: reason.to_string(),
                thread_id: thread + 1,
                log_seq,
            },
        )]
    }

    fn terminated(status: &str, log_seq: u64) -> EventMessage {
        EventMapper::message(
            EventName::EVENT_TERMINATED,
            &TerminatedBody {
                status: status.to_string(),
                log_seq,
            },
        )
    }

    /// A stop as the protocol tells it: DAP's reason, runa-rt's words for it, the breakpoint hit.
    fn stopped(&self, event: &Event, reason: &PauseReason) -> StoppedBody {
        let line = event.line();
        let mut body = StoppedBody {
            reason: "step".to_string(),
            description: String::new(),
            thread_id: event.thread + 1,
            all_threads_stopped: true,
            list_hit_breakpoint_ids: Vec::new(),
            line,
            file: event.file().map(str::to_string),
            entry: Machine::source_name(self.program, 0),
            line_text: line
                .and_then(|line| self.listing.line_in(event.file(), line))
                .map(str::to_string),
            function: event.location.as_ref().and_then(|location| {
                self.program
                    .function(location.function)
                    .map(|function| function.name.clone())
            }),
            log_seq: event.seq,
        };
        match reason {
            PauseReason::Breakpoint { id } => {
                body.reason = "breakpoint".to_string();
                body.description = format!("breakpoint {id}");
                body.list_hit_breakpoint_ids.push(*id);
            }
            PauseReason::Watch { id, name } => {
                body.reason = "data breakpoint".to_string();
                body.description = format!("watch {id} on {name}");
                body.list_hit_breakpoint_ids.push(*id);
            }
            PauseReason::Step => body.description = "step".to_string(),
            PauseReason::Next => body.description = "next".to_string(),
            PauseReason::Finish => body.description = "finish".to_string(),
            PauseReason::Pause => {
                body.reason = "pause".to_string();
                body.description = "pause".to_string();
            }
            PauseReason::Fork => {
                body.reason = "entry".to_string();
                body.description = "fork".to_string();
            }
            PauseReason::Entry => {
                body.reason = "entry".to_string();
                body.description = "entry".to_string();
            }
        }
        body
    }

    /// An answer as shown: yes or no, a list or windows as JSON, text quoted.
    pub fn answer_shown(value: &AnswerValue) -> String {
        match value {
            AnswerValue::Yes(yes) => if *yes { "yes" } else { "no" }.to_string(),
            AnswerValue::List(_) | AnswerValue::Text(_) | AnswerValue::Picks { .. } => {
                serde_json::to_string(value).unwrap_or_default()
            }
        }
    }

    /// The name serde gives a unit variant, as the log writes it.
    fn name_of<T: Serialize>(value: &T) -> String {
        match serde_json::to_value(value) {
            Ok(Json::String(name)) => name,
            _ => String::new(),
        }
    }

    /// An event of the protocol, numbered 0.
    pub fn message<T: Serialize>(event: &str, body: &T) -> EventMessage {
        EventMessage {
            seq: 0,
            event: event.to_string(),
            body: serde_json::to_value(body).unwrap_or(Json::Null),
        }
    }
}
