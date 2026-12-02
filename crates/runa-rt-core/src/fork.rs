use crate::dataflow::{DataFlow, FlowError};
use crate::debug::{DebugCommand, PauseReason};
use crate::event::{Event, EventBody, ForkChange, ForkOrigin, Input, ShResult};
use crate::machine::{Env, Machine, Reply};
use crate::replay::ReplayError;
use crate::shell::RecordedShell;
use crate::state::{AnswerValue, AnsweredBy, GivenAnswer, Pending, RunStatus};
use crate::windows::Window;
use runa_bin::Constant;

/// A fork to make of a run: where, what it changes, and what the new run is called.
#[derive(Debug, Clone, PartialEq)]
pub struct ForkRequest {
    /// The new run's id.
    pub run_id: String,
    /// The session the new run is in; `None` to leave it to no session until one is given.
    pub session_id: Option<String>,
    /// The parent's event the fork is made at: an answer to replace, or the point after which a
    /// variable is changed.
    pub at_seq: u64,
    /// What changes.
    pub change: ForkChange,
}

/// A fork made: the new run, its events not yet taken, and what it hands the agent first, if
/// anything.
#[derive(Debug, Clone)]
pub struct Forked {
    /// The new run.
    pub machine: Machine,
    /// What its first move gave.
    pub reply: Reply,
}

impl DataFlow<'_> {
    /// Fork the run: a new run of the same program, fed the parent's inputs up to the point, so it
    /// is where the parent was, then changed there and moved on.
    ///
    /// For [`ForkChange::Answer`] the point is an answer, the agent's or the debugger's: every input
    /// before it is fed again, and the new answer is given in its place; the new run then waits, as
    /// the parent did, for the agent to end its turn, or, for an answer the debugger gave at a stop
    /// before the question was put to the agent, goes on from the stop with it, handing back its
    /// next step. For [`ForkChange::Variable`] and [`ForkChange::Nothing`] the run is fed up to the
    /// point and stopped just after it, the variable is set in the innermost frame of its thread, and
    /// the run goes on from there as the debugger's `continue` would, handing back its next step.
    ///
    /// # Errors
    ///
    /// [`FlowError::NoPoint`] when the parent never got there, [`FlowError::NotAnAnswer`] when an
    /// answer is given for an event that is not one, [`FlowError::Refused`] when the change does not
    /// fit the run there.
    pub fn fork(&self, request: &ForkRequest, env: &mut Env) -> Result<Forked, FlowError> {
        let at_seq = self.resolve(crate::dataflow::Point::Seq {
            seq: request.at_seq,
        })?;
        let mut options = self.options().ok_or(ReplayError::NoStart)?;
        let parent_run = options.run_id.clone();
        let is_answer = matches!(request.change, ForkChange::Answer { .. });
        let answered_job = match self.list_events.iter().find(|event| event.seq == at_seq) {
            Some(Event {
                body:
                    EventBody::Input {
                        input:
                            Input::Answer { job, .. }
                            | Input::Debug {
                                command: DebugCommand::Answer { job, .. },
                            },
                    },
                ..
            }) => Some(job.clone()),
            _ => None,
        };
        if is_answer && answered_job.is_none() {
            return Err(FlowError::NotAnAnswer { seq: at_seq });
        }
        options.run_id.clone_from(&request.run_id);
        options.session_id.clone_from(&request.session_id);
        options.fork = Some(ForkOrigin {
            parent_run,
            parent_seq: at_seq,
            pause_at: if is_answer { None } else { Some(at_seq) },
            change: request.change.clone(),
        });
        let mut machine = Machine::start(self.program.clone(), options, env)?;
        let cut = if is_answer { at_seq - 1 } else { at_seq };
        self.feed_parent(&mut machine, cut)?;
        let reply = match &request.change {
            ForkChange::Answer { value, why } => {
                let job = answered_job.flatten();
                let thread = machine.thread_of_job(job.as_deref())?;
                let is_unasked = machine
                    .state()
                    .list_threads
                    .get(thread)
                    .is_some_and(|entry| entry.pending.is_none());
                let form = match machine.question_of(thread, true) {
                    Some(Pending::Ask { form, .. }) => form,
                    _ => return Err(FlowError::Refused(crate::RunError::NotWaitingOnAnswer)),
                };
                let answer = AnswerValue::from_json(value, form).ok_or_else(|| {
                    crate::RunError::WrongForm {
                        wanted: Machine::form_name(form).to_string(),
                        hint: "give it as JSON: true or false, [\"a\", \"b\"], \"text\""
                            .to_string(),
                    }
                })?;
                let reply = machine.apply(
                    Input::Answer {
                        job,
                        answer: GivenAnswer {
                            value: answer,
                            why: why.clone(),
                            by: AnsweredBy::Fork,
                        },
                    },
                    env,
                )?;
                if is_unasked {
                    machine.apply(Input::Resume, env)?
                } else {
                    reply
                }
            }
            ForkChange::Variable { name, value, job } => {
                machine.apply(
                    Input::Debug {
                        command: DebugCommand::Assign {
                            name: name.clone(),
                            value: value.clone(),
                            job: job.clone(),
                        },
                    },
                    env,
                )?;
                machine.apply(Input::Resume, env)?
            }
            ForkChange::Nothing => machine.apply(Input::Resume, env)?,
        };
        Ok(Forked { machine, reply })
    }

    fn feed_parent(&self, machine: &mut Machine, cut: u64) -> Result<(), FlowError> {
        let list_results: Vec<ShResult> = self
            .list_events
            .iter()
            .filter(|event| event.seq <= cut)
            .filter_map(|event| match &event.body {
                EventBody::Sh { result, .. } => Some(result.clone()),
                _ => None,
            })
            .collect();
        let list_found: Vec<Vec<Window>> = self
            .list_events
            .iter()
            .filter(|event| event.seq <= cut)
            .filter_map(|event| match &event.body {
                EventBody::WindowsFound { list_windows, .. } => Some(list_windows.clone()),
                _ => None,
            })
            .collect();
        let list_answers: Vec<Result<Constant, String>> = self
            .list_events
            .iter()
            .filter(|event| event.seq <= cut)
            .filter_map(|event| match &event.body {
                EventBody::RollRookCalled {
                    answer, failure, ..
                } => Some(match failure {
                    Some(failure) => Err(failure.clone()),
                    None => Ok(answer.clone().unwrap_or(Constant::None)),
                }),
                _ => None,
            })
            .collect();
        let mut shell =
            RecordedShell::with_windows(list_results, list_found).with_answers(list_answers);
        for event in self.list_events.iter().filter(|event| event.seq <= cut) {
            let Some(input) = event.input() else {
                continue;
            };
            if matches!(input, Input::Start { .. }) {
                continue;
            }
            let mut env = Env {
                shell: &mut shell,
                now_ms: event.at_ms,
            };
            machine
                .apply(input.clone(), &mut env)
                .map_err(|source| ReplayError::Refused {
                    seq: event.seq,
                    source,
                })?;
            let is_fork_stop = machine.state().status == RunStatus::Paused
                && machine
                    .state()
                    .debug
                    .paused
                    .as_ref()
                    .is_some_and(|paused| paused.reason == PauseReason::Fork);
            if is_fork_stop {
                break;
            }
        }
        Ok(())
    }
}
