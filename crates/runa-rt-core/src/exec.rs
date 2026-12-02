use crate::event::{EventBody, ToldKind, WrittenBy};
use crate::machine::Machine;
use crate::rollrook::{RollRookClient, RollRookRequest, RollRookSender};
use crate::shell::Shell;
use crate::state::{
    AnswerValue, Caller, EndHow, EndStage, Ending, Frame, FrameEnd, FrameEntry, GivenAnswer, Job,
    JobStatus, KeptDefer, Pending, Place, RunStatus, SlotValue, Thread,
};
use crate::typed::Typed;
use crate::windows::Window;
use runa_bin::{
    AskForm, Constant, Event as HandlerEvent, Expr, FunctionId, FunctionKind, InstructionId, Op,
    RollRookCall, Slot, Target, WindowQuery,
};
use runa_eval::{Failure, Frame as Memory, Value};
use std::collections::BTreeMap;

/// What running one instruction leaves the run to do next.
pub(crate) enum Flow {
    /// Go on to the next instruction.
    Next,
    /// Hand the agent this and wait for its turn to end.
    Yield(String),
    /// Wait on the clock, with nothing for the agent: the thread goes on at a later input.
    Park,
}

impl Machine {
    /// Move a thread on as its agent ends a turn: take the step it was on as done, or the answer it
    /// gave, then run until the thread needs its agent again.
    ///
    /// # Returns
    ///
    /// What to hand the agent next, or `None` when the program has nothing for it.
    pub(crate) fn end_turn(&mut self, thread: usize, shell: &mut dyn Shell) -> Option<String> {
        if matches!(
            self.state.status,
            RunStatus::Failed { .. } | RunStatus::Stopped
        ) {
            return None;
        }
        let pending = self.thread_mut(thread)?.pending.take();
        match pending {
            None | Some(Pending::Sleep { .. }) => {}
            Some(Pending::Step { text, .. }) => {
                self.emit(thread, EventBody::StepDone { text });
                self.step_past(thread);
            }
            Some(Pending::Ask {
                form,
                question,
                line,
                file,
                answer,
                list_options,
                list_among,
                list_windows,
                ..
            }) => {
                let taken = answer.as_ref().map(|given| {
                    Machine::answer_of(form, given, &list_options, list_among.as_deref())
                });
                match taken {
                    Some(Ok(constant)) => {
                        self.budget.reset();
                        let place = self.place_of(thread)?;
                        if let Some(Op::Ask { dest, .. }) = self.op_at(place) {
                            let stored = self.evaluate(thread, |evaluator| {
                                let value = evaluator.from_constant(&constant);
                                evaluator.assign(&Target::Slot { slot: dest }, value)
                            });
                            if let Err(failure) = stored {
                                self.raise(thread, failure);
                                return self.after_turn(thread, shell);
                            }
                            self.log_slot(thread, dest, WrittenBy::Program);
                        }
                        self.step_past(thread);
                    }
                    taken => {
                        let rejected = match taken {
                            Some(Err(rejected)) => Some(rejected),
                            _ => None,
                        };
                        let reminders = self.thread(thread)?.reminders;
                        if reminders >= Machine::MACHINE_REMINDERS_MAX {
                            self.thread_mut(thread)?.reminders = 0;
                            self.emit(
                                thread,
                                EventBody::Unanswered {
                                    question: question.clone(),
                                },
                            );
                            let place = Machine::place_text(&self.program, file.as_deref(), line);
                            self.raise(
                                thread,
                                Failure::base(format!("the question on {place} went unanswered")),
                            );
                        } else {
                            let waiting = self.thread_mut(thread)?;
                            waiting.reminders = reminders + 1;
                            waiting.pending = Some(Pending::Ask {
                                form,
                                question: question.clone(),
                                line,
                                file,
                                answer: None,
                                list_options,
                                list_among,
                                list_windows,
                                rejected,
                            });
                            let prompt = self.prompt_for(thread);
                            self.emit(
                                thread,
                                EventBody::Told {
                                    what: ToldKind::Reminder,
                                    text: question,
                                    prompt: prompt.clone(),
                                },
                            );
                            return Some(prompt);
                        }
                    }
                }
            }
            Some(Pending::Wait {
                list_jobs,
                line,
                file,
            }) => {
                let list_waiting = self.unfinished(&list_jobs);
                if !list_waiting.is_empty() {
                    self.thread_mut(thread)?.pending = Some(Pending::Wait {
                        list_jobs: list_waiting,
                        line,
                        file,
                    });
                    return None;
                }
            }
        }
        self.after_turn(thread, shell)
    }

    fn after_turn(&mut self, thread: usize, shell: &mut dyn Shell) -> Option<String> {
        if self.state.status == RunStatus::Paused {
            return None;
        }
        self.advance(thread, shell)
    }

    /// The value an answer gives its question's slot, typed by the question's form, as a constant.
    ///
    /// # Errors
    ///
    /// The answer as given, when a choice's answer is none of its options: it is asked again.
    fn answer_of(
        form: AskForm,
        given: &GivenAnswer,
        list_options: &[String],
        list_among: Option<&[Window]>,
    ) -> Result<Constant, String> {
        let constant = match (&given.value, form) {
            (AnswerValue::Yes(yes), _) => Constant::Bool { value: *yes },
            (AnswerValue::Text(text), AskForm::Choice) if !list_options.contains(text) => {
                return Err(text.clone());
            }
            (AnswerValue::Text(text), _) => Constant::str(text.clone()),
            (AnswerValue::List(list_items), _) => Constant::List {
                list_items: list_items.iter().cloned().map(Constant::str).collect(),
            },
            (AnswerValue::Picks { list_windows }, _) => {
                let list_picked: Vec<Constant> = list_windows
                    .iter()
                    .filter_map(|pick| pick.resolve(list_among))
                    .map(|window| Constant::Window {
                        id: window.id,
                        app: window.app,
                        title: window.title,
                    })
                    .collect();
                match form {
                    AskForm::Window => list_picked.into_iter().next().unwrap_or(Constant::None),
                    _ => Constant::List {
                        list_items: list_picked,
                    },
                }
            }
        };
        Ok(constant)
    }

    /// Run a thread's instructions until one needs the agent, the run stops, or nothing is left.
    pub(crate) fn advance(&mut self, thread: usize, shell: &mut dyn Shell) -> Option<String> {
        self.budget.reset();
        self.budget_refills = 0;
        for _ in 0..Machine::MACHINE_INSTRUCTIONS_MAX {
            if self.is_stopped {
                return None;
            }
            if self.is_halted {
                self.halt(thread);
                return None;
            }
            if matches!(
                self.state.status,
                RunStatus::Paused | RunStatus::Failed { .. } | RunStatus::Stopped
            ) {
                return None;
            }
            if let Some(reason) = self.state.debug.pause_request.take() {
                self.pause(thread, reason);
                return None;
            }
            if self.thread(thread)?.pending.is_some() {
                return None;
            }
            self.begin_running();
            if !self.thread(thread)?.list_queue.is_empty() && !self.is_in_handler(thread) {
                self.start_handler(thread);
                continue;
            }
            if !self.thread(thread)?.list_timers_due.is_empty() && !self.is_in_handler(thread) {
                self.start_firing();
                continue;
            }
            let Some(frame) = self.top(thread) else {
                if thread == 0 && self.fire_idle() {
                    continue;
                }
                if thread == 0 {
                    self.tick_timers();
                    if !self.thread(0)?.list_timers_due.is_empty() {
                        continue;
                    }
                    if !self.has_pending_timers() {
                        self.finish();
                    }
                }
                return None;
            };
            let flow = match frame.ending {
                Some(Ending {
                    stage: EndStage::Jobs | EndStage::Defers,
                    ..
                }) => self.continue_ending(thread),
                _ => {
                    let place = Place {
                        function: frame.function,
                        pc: frame.pc,
                    };
                    match self.op_at(place) {
                        Some(op) => {
                            if self.should_stop(thread, &op) {
                                return None;
                            }
                            self.execute(thread, &op, shell)
                        }
                        None => {
                            self.raise(
                                thread,
                                Failure::base(format!("no instruction {} here", place.pc.0)),
                            );
                            Flow::Next
                        }
                    }
                }
            };
            match flow {
                Flow::Yield(text) => {
                    self.budget.reset();
                    return Some(text);
                }
                Flow::Park => {
                    if thread == 0 {
                        self.tick_timers();
                        if !self.thread(0)?.list_timers_due.is_empty() && !self.is_in_handler(0) {
                            continue;
                        }
                    }
                    self.budget.reset();
                    return None;
                }
                Flow::Next => {}
            }
        }
        let error = format!(
            "more than {} instructions ran without a step for the agent",
            Machine::MACHINE_INSTRUCTIONS_MAX
        );
        self.state.status = RunStatus::Failed {
            error: error.clone(),
        };
        self.emit(thread, EventBody::RunFailed { error });
        None
    }

    fn execute(&mut self, thread: usize, op: &Op, shell: &mut dyn Shell) -> Flow {
        let result = self
            .budget
            .step()
            .and_then(|()| self.try_execute(thread, op, shell));
        match result {
            Ok(flow) => flow,
            Err(failure) => {
                if self.budget.steps_left() == 0 {
                    self.budget_refills += 1;
                    if self.budget_refills > Machine::MACHINE_BUDGET_REFILLS_MAX {
                        let error = format!(
                            "{}, even after catching it {} times",
                            Failure::FAILURE_STEPS,
                            Machine::MACHINE_BUDGET_REFILLS_MAX
                        );
                        self.state.status = RunStatus::Failed {
                            error: error.clone(),
                        };
                        self.emit(thread, EventBody::RunFailed { error });
                        return Flow::Next;
                    }
                    self.budget.reset();
                }
                self.raise(thread, failure);
                Flow::Next
            }
        }
    }

    fn try_execute(
        &mut self,
        thread: usize,
        op: &Op,
        shell: &mut dyn Shell,
    ) -> Result<Flow, Failure> {
        let line = self.place_of(thread).map_or(0, |place| self.line_of(place));
        let file = self
            .place_of(thread)
            .and_then(|place| self.file_of(place.function));
        match op {
            Op::Do { text, on } => {
                let text = self.show(thread, text)?;
                let list_windows = self.windows_on(thread, on.as_ref())?;
                self.thread_mut(thread)
                    .ok_or_else(Machine::lost_failure)?
                    .pending = Some(Pending::Step {
                    text: text.clone(),
                    line,
                    file,
                    job: None,
                    list_windows,
                });
                let prompt = self.prompt_for(thread);
                self.emit(
                    thread,
                    EventBody::Told {
                        what: ToldKind::Step,
                        text,
                        prompt: prompt.clone(),
                    },
                );
                Ok(Flow::Yield(prompt))
            }
            Op::Ask {
                form,
                question,
                options,
                among,
                on,
                ..
            } => {
                let pending = self.question_at(thread, *form, question, options, among, on)?;
                let Pending::Ask { question, .. } = &pending else {
                    return Err(Machine::lost_failure());
                };
                let question = question.clone();
                let waiting = self.thread_mut(thread).ok_or_else(Machine::lost_failure)?;
                waiting.reminders = 0;
                waiting.pending = Some(pending);
                let prompt = self.prompt_for(thread);
                self.emit(
                    thread,
                    EventBody::Told {
                        what: ToldKind::Question,
                        text: question,
                        prompt: prompt.clone(),
                    },
                );
                Ok(Flow::Yield(prompt))
            }
            Op::Sh { command, dest } => {
                let command = self.show(thread, command)?;
                let result = shell.run(&command, &self.state.project);
                let value = Value::ShResult {
                    ok: result.ok,
                    out: result.out.clone(),
                    code: i64::from(result.code),
                };
                self.emit(thread, EventBody::Sh { command, result });
                self.store(thread, &Target::Slot { slot: *dest }, value)?;
                self.step_past(thread);
                Ok(Flow::Next)
            }
            Op::Windows {
                query,
                app,
                title,
                dest,
            } => {
                let app = match app {
                    Some(app) => Some(self.text_of(thread, app, "an app")?),
                    None => None,
                };
                let title = match title {
                    Some(title) => self.optional_text(thread, title)?,
                    None => None,
                };
                let host = shell
                    .window_host()
                    .ok_or_else(|| Failure::base(Window::WINDOW_NO_HOST))?;
                let app_name = app.clone().unwrap_or_default();
                let found = match query {
                    WindowQuery::App => host.app_windows(&app_name).map(Some),
                    WindowQuery::Window => host
                        .front_window(&app_name, title.as_deref())
                        .map(|window| window.map(|window| vec![window])),
                    WindowQuery::Stage => host.stage_windows().map(Some),
                }
                .map_err(Failure::base)?;
                let list_windows = found.clone().unwrap_or_default();
                let value = match query {
                    WindowQuery::Window => {
                        list_windows.first().map_or(Value::None, Window::to_value)
                    }
                    WindowQuery::App | WindowQuery::Stage => {
                        self.evaluate(thread, |evaluator| {
                            let list_items: Vec<Constant> = list_windows
                                .iter()
                                .map(|window| Constant::Window {
                                    id: window.id.clone(),
                                    app: window.app.clone(),
                                    title: window.title.clone(),
                                })
                                .collect();
                            Ok(evaluator.from_constant(&Constant::List { list_items }))
                        })?
                    }
                };
                self.emit(
                    thread,
                    EventBody::WindowsFound {
                        query: *query,
                        app,
                        title,
                        list_windows,
                    },
                );
                self.store(thread, &Target::Slot { slot: *dest }, value)?;
                self.step_past(thread);
                Ok(Flow::Next)
            }
            Op::RollRook {
                call,
                list_args,
                dest,
            } => {
                let mut map_args = BTreeMap::new();
                for ((name, _), arg) in call.params().into_iter().zip(list_args) {
                    let constant = if matches!(name, "title" | "body" | "question") {
                        Constant::str(self.show(thread, arg)?)
                    } else {
                        self.evaluate(thread, |evaluator| {
                            let value = evaluator.eval(arg)?;
                            Ok(evaluator.to_constant(&value))
                        })?
                    };
                    map_args.insert(name.to_string(), constant);
                }
                let request = Machine::rollrook_request(*call, &map_args)?;
                let sender = RollRookSender {
                    run_id: self.state.run_id.clone(),
                    cookbook: self.state.cookbook.clone(),
                    line: (line > 0).then_some(line),
                };
                let answered = match shell.rollrook_host() {
                    Some(host) => host.call(&sender, &request),
                    None => Err(RollRookClient::ROLLROOK_NO_HOST.to_string()),
                };
                self.emit(
                    thread,
                    EventBody::RollRookCalled {
                        call: *call,
                        map_args,
                        answer: answered.as_ref().ok().cloned(),
                        failure: answered.as_ref().err().cloned(),
                    },
                );
                let answer = answered.map_err(Failure::base)?;
                if let Some(dest) = dest {
                    let value =
                        self.evaluate(thread, |evaluator| Ok(evaluator.from_constant(&answer)))?;
                    self.store(thread, &Target::Slot { slot: *dest }, value)?;
                }
                self.step_past(thread);
                Ok(Flow::Next)
            }
            Op::Assign { target, value } => {
                let value = self.evaluate(thread, |evaluator| evaluator.eval(value))?;
                self.store(thread, target, value)?;
                self.step_past(thread);
                Ok(Flow::Next)
            }
            Op::Eval { value } => {
                self.evaluate(thread, |evaluator| evaluator.eval(value))?;
                if let Expr::Method { receiver, .. } = value
                    && let Expr::Slot { slot } = receiver.as_ref()
                {
                    self.log_slot(thread, *slot, WrittenBy::Program);
                }
                self.step_past(thread);
                Ok(Flow::Next)
            }
            Op::Print { list_values, sep } => {
                let text = self.evaluate(thread, |evaluator| {
                    let mut list_shown = Vec::new();
                    for value in list_values {
                        let value = evaluator.eval(value)?;
                        list_shown.push(evaluator.str_of(&value));
                    }
                    let separator = match sep {
                        None => Machine::MACHINE_PRINT_SEPARATOR.to_string(),
                        Some(sep) => match evaluator.eval(sep)? {
                            Value::None => Machine::MACHINE_PRINT_SEPARATOR.to_string(),
                            Value::Str { value } => value,
                            other => {
                                return Err(Failure::type_error(format!(
                                    "sep must be None or a string, not {}",
                                    other.type_name()
                                )));
                            }
                        },
                    };
                    Ok(list_shown.join(&separator))
                })?;
                self.emit(thread, EventBody::Printed { text });
                self.step_past(thread);
                Ok(Flow::Next)
            }
            Op::Jump { target } => {
                self.go_to(thread, *target);
                Ok(Flow::Next)
            }
            Op::Branch {
                test,
                then,
                otherwise,
            } => {
                let holds = self.evaluate(thread, |evaluator| {
                    let value = evaluator.eval(test)?;
                    Ok(evaluator.truth(&value))
                })?;
                let target = if holds { *then } else { *otherwise };
                self.emit(thread, EventBody::Branch { holds, target });
                self.go_to(thread, target);
                Ok(Flow::Next)
            }
            Op::IterStart { dest, iterable } => {
                let (cursor, walked) = self.evaluate(thread, |evaluator| {
                    let value = evaluator.eval(iterable)?;
                    let cursor = evaluator.start_iter(&value)?;
                    Ok((cursor, evaluator.to_constant(&value)))
                })?;
                self.emit(thread, EventBody::LoopStarted { value: walked });
                self.keep_in_slot(thread, *dest, cursor);
                self.step_past(thread);
                Ok(Flow::Next)
            }
            Op::IterNext { iter, item, done } => {
                let Some(mut cursor) = self.slot_value(thread, *iter) else {
                    return Err(Failure::base("a for loop lost its place"));
                };
                let next = self.evaluate(thread, |evaluator| evaluator.next_item(&mut cursor))?;
                let round = match &cursor {
                    Value::Cursor { next, .. } => *next,
                    _ => 0,
                };
                self.keep_in_slot(thread, *iter, cursor);
                match next {
                    Some(value) => {
                        let constant = self.constant_in(thread, &value);
                        self.emit(
                            thread,
                            EventBody::LoopRound {
                                round,
                                item: Some(constant),
                            },
                        );
                        self.store(thread, item, value)?;
                        self.step_past(thread);
                    }
                    None => {
                        self.emit(
                            thread,
                            EventBody::LoopRound {
                                round: 0,
                                item: None,
                            },
                        );
                        self.go_to(thread, *done);
                    }
                }
                Ok(Flow::Next)
            }
            Op::RoundStart { counter } => {
                self.keep_in_slot(thread, *counter, Value::int(0));
                self.step_past(thread);
                Ok(Flow::Next)
            }
            Op::Round { counter, max, done } => {
                let Some(Value::Int { value: count }) = self.slot_value(thread, *counter) else {
                    return Err(Failure::base("a while loop lost count of its rounds"));
                };
                if count >= i64::from(*max) {
                    self.emit(
                        thread,
                        EventBody::LoopRound {
                            round: 0,
                            item: None,
                        },
                    );
                    self.go_to(thread, *done);
                } else {
                    self.keep_in_slot(thread, *counter, Value::int(count + 1));
                    self.emit(
                        thread,
                        EventBody::LoopRound {
                            round: usize::try_from(count + 1).unwrap_or(usize::MAX),
                            item: None,
                        },
                    );
                    self.step_past(thread);
                }
                Ok(Flow::Next)
            }
            Op::Call {
                function,
                list_args,
                dest,
            } => {
                let list_args = self.arguments(thread, *function, list_args)?;
                self.push_frame(
                    thread,
                    FrameEntry {
                        function: *function,
                        list_args,
                        caller: Caller::Call { dest: *dest },
                        subject: String::new(),
                    },
                );
                Ok(Flow::Next)
            }
            Op::Spawn {
                function,
                list_args,
                dest,
            } => {
                let list_args = self.arguments(thread, *function, list_args)?;
                self.state.job_count += 1;
                let job_id = format!("j{}", self.state.job_count);
                let entry = FrameEntry {
                    function: *function,
                    list_args,
                    caller: Caller::Job {
                        job: job_id.clone(),
                    },
                    subject: String::new(),
                };
                if let Some(dest) = dest {
                    self.store(
                        thread,
                        &Target::Slot { slot: *dest },
                        Value::Job { id: job_id },
                    )?;
                }
                Ok(self.spawn(thread, entry))
            }
            Op::Wait { jobs } => {
                let list_jobs = match jobs {
                    Some(list_exprs) => self.evaluate(thread, |evaluator| {
                        list_exprs
                            .iter()
                            .map(|expr| match evaluator.eval(expr)? {
                                Value::Job { id } => Ok(id),
                                other => Err(Failure::type_error(format!(
                                    "Wait takes jobs, not {}",
                                    other.type_name()
                                ))),
                            })
                            .collect::<Result<Vec<String>, Failure>>()
                    })?,
                    None => self
                        .top(thread)
                        .map(|frame| frame.list_jobs.clone())
                        .unwrap_or_default(),
                };
                let flow = self.wait_for(thread, list_jobs.clone());
                if matches!(flow, Flow::Next) {
                    self.emit(thread, EventBody::Joined { list_jobs });
                    self.step_past(thread);
                }
                Ok(flow)
            }
            Op::Return { value } => {
                let result = self.evaluate(thread, |evaluator| match value {
                    Some(value) => evaluator.eval(value),
                    None => Ok(Value::None),
                })?;
                let result = self.checked_return(thread, &result)?;
                self.begin_ending(
                    thread,
                    FrameEnd {
                        how: EndHow::Returned,
                        result: Some(result),
                        failure: None,
                    },
                );
                Ok(Flow::Next)
            }
            Op::Warn { text } => {
                let text = self.show(thread, text)?;
                self.thread_mut(thread)
                    .ok_or_else(Machine::lost_failure)?
                    .list_warnings
                    .push(text.clone());
                self.emit(thread, EventBody::Warned { text });
                self.step_past(thread);
                Ok(Flow::Next)
            }
            Op::Raise { value, cause } => {
                let failure = self.evaluate(thread, |evaluator| {
                    let raised = match evaluator.eval(value)? {
                        Value::Failure { failure } => *failure,
                        other => {
                            return Err(Failure::type_error(format!(
                                "only a Failure can be raised, not {}",
                                other.type_name()
                            )));
                        }
                    };
                    let cause = match cause {
                        Some(cause) => evaluator.eval(cause)?,
                        None => Value::None,
                    };
                    match cause {
                        Value::None => Ok(raised),
                        Value::Failure { failure } => Ok(raised.with_cause(*failure)),
                        other => Err(Failure::type_error(format!(
                            "a failure is raised from a Failure or None, not {}",
                            other.type_name()
                        ))),
                    }
                })?;
                Err(failure)
            }
            Op::End => {
                let result = self.checked_return(thread, &Value::None)?;
                self.begin_ending(
                    thread,
                    FrameEnd {
                        how: EndHow::RanOut,
                        result: (result != Constant::None).then_some(result),
                        failure: None,
                    },
                );
                Ok(Flow::Next)
            }
            Op::Defer { region, capture } => {
                let list_values: Vec<SlotValue> = capture
                    .iter()
                    .map(|slot| SlotValue {
                        slot: *slot,
                        value: self
                            .slot_value(thread, *slot)
                            .map(|value| self.constant_in(thread, &value)),
                    })
                    .collect();
                let frame = self.top_mut(thread).ok_or_else(Machine::lost_failure)?;
                frame.list_defers.push(KeptDefer {
                    region: *region,
                    list_values: list_values.clone(),
                });
                let frame_id = frame.id;
                self.emit(
                    thread,
                    EventBody::DeferKept {
                        frame: frame_id,
                        region: *region,
                        list_values,
                    },
                );
                self.step_past(thread);
                Ok(Flow::Next)
            }
            Op::DeferEnd => {
                let list_jobs = self
                    .top(thread)
                    .map(|frame| frame.list_jobs.clone())
                    .unwrap_or_default();
                if let Flow::Yield(text) = self.wait_for(thread, list_jobs) {
                    return Ok(Flow::Yield(text));
                }
                if let Some(ending) = self.top_mut(thread).and_then(|frame| frame.ending.as_mut()) {
                    ending.stage = EndStage::Defers;
                }
                Ok(Flow::Next)
            }
            Op::Sleep { seconds } => self.execute_sleep(thread, seconds),
            Op::Timer {
                function,
                list_args,
                seconds,
                every,
                dest,
            } => self.execute_timer(thread, *function, list_args, seconds, *every, *dest),
            Op::Cancel { timer } => self.execute_cancel(thread, timer),
            Op::Decline => {
                let Some(frame) = self
                    .thread_mut(thread)
                    .and_then(|entry| entry.list_stack.pop())
                else {
                    return Err(Machine::lost_failure());
                };
                let handler = match frame.caller {
                    Caller::Handler { handler } => handler,
                    Caller::Start
                    | Caller::Call { .. }
                    | Caller::Job { .. }
                    | Caller::Timer { .. } => 0,
                };
                let name = self
                    .program
                    .list_handlers
                    .get(handler)
                    .map(|entry| entry.name.clone())
                    .unwrap_or_default();
                self.emit(
                    thread,
                    EventBody::HandlerDeclined {
                        handler,
                        name,
                        frame: frame.id,
                    },
                );
                Ok(Flow::Next)
            }
        }
    }

    /// The question an `ask` puts, filled in: its text, a choice's options, the windows picked
    /// among and those the turn gives computer use on.
    pub(crate) fn question_at(
        &mut self,
        thread: usize,
        form: AskForm,
        question: &Expr,
        options: &Option<Expr>,
        among: &Option<Expr>,
        on: &Option<Expr>,
    ) -> Result<Pending, Failure> {
        let place = self.place_of(thread).ok_or_else(Machine::lost_failure)?;
        let question = self.show(thread, question)?;
        let list_options = match options {
            Some(options) => self.evaluate(thread, |evaluator| {
                let value = evaluator.eval(options)?;
                if !matches!(value, Value::List { .. } | Value::Tuple { .. }) {
                    return Err(Failure::type_error(format!(
                        "AskChoice's options are a list or tuple of str, not {}",
                        value.type_name()
                    )));
                }
                evaluator
                    .items_of(&value)?
                    .into_iter()
                    .map(|item| match item {
                        Value::Str { value } => Ok(value),
                        other => Err(Failure::type_error(format!(
                            "AskChoice's options are str, and one is {}",
                            other.type_name()
                        ))),
                    })
                    .collect::<Result<Vec<String>, Failure>>()
            })?,
            None => Vec::new(),
        };
        let list_among = match among {
            Some(among) => Some(self.windows_on(thread, Some(among))?),
            None => None,
        };
        let list_windows = self.windows_on(thread, on.as_ref())?;
        Ok(Pending::Ask {
            form,
            question,
            line: self.line_of(place),
            file: self.file_of(place.function),
            answer: None,
            list_options,
            list_among,
            list_windows,
            rejected: None,
        })
    }

    /// The request a call of `rollrook` makes of its arguments, by parameter, each checked against
    /// the parameter's type and range.
    ///
    /// # Errors
    ///
    /// `TypeError` for an argument of the wrong type, `ValueError` for one out of range.
    fn rollrook_request(
        call: RollRookCall,
        map_args: &BTreeMap<String, Constant>,
    ) -> Result<RollRookRequest, Failure> {
        let text = |name: &str| match map_args.get(name) {
            Some(Constant::Str { value }) => Ok(value.clone()),
            _ => Err(Failure::type_error(format!(
                "{}'s {name} is a str",
                call.as_str()
            ))),
        };
        let integer = |name: &str, low: i64, high: i64| match map_args.get(name) {
            Some(Constant::Int { value }) if (low..=high).contains(value) => Ok(*value),
            Some(Constant::Int { value }) => Err(Failure::value_error(format!(
                "{}'s {name} is from {low} to {high}, not {value}",
                call.as_str()
            ))),
            _ => Err(Failure::type_error(format!(
                "{}'s {name} is an int",
                call.as_str()
            ))),
        };
        Ok(match call {
            RollRookCall::Notify => {
                let level = text("level")?;
                if !RollRookCall::ROLLROOK_NOTIFY_LEVELS.contains(&level.as_str()) {
                    return Err(Failure::value_error(format!(
                        "Notify's level is info, warning or error, not {level:?}"
                    )));
                }
                RollRookRequest::Notify {
                    title: text("title")?,
                    body: text("body")?,
                    level,
                }
            }
            RollRookCall::AskUser => {
                let list_choices = match map_args.get("choices") {
                    None | Some(Constant::None) => None,
                    Some(Constant::List { list_items } | Constant::Tuple { list_items }) => {
                        let mut list_choices = Vec::new();
                        for item in list_items {
                            let Constant::Str { value } = item else {
                                return Err(Failure::type_error(
                                    "AskUser's choices are each a str",
                                ));
                            };
                            list_choices.push(value.clone());
                        }
                        if list_choices.is_empty() {
                            return Err(Failure::value_error(
                                "AskUser's choices are None or at least one",
                            ));
                        }
                        Some(list_choices)
                    }
                    Some(_) => {
                        return Err(Failure::type_error(
                            "AskUser's choices are a list of str, or None",
                        ));
                    }
                };
                RollRookRequest::AskUser {
                    question: text("question")?,
                    list_choices,
                }
            }
            RollRookCall::ListEvents => RollRookRequest::ListEvents {
                days: integer("days", 1, RollRookRequest::ROLLROOK_EVENT_DAYS_MAX)?,
            },
            RollRookCall::ListMail => RollRookRequest::ListMail {
                query: match map_args.get("query") {
                    None | Some(Constant::None) => None,
                    Some(Constant::Str { value }) => Some(value.clone()),
                    Some(_) => {
                        return Err(Failure::type_error("ListMail's query is a str, or None"));
                    }
                },
                limit: integer("limit", 1, RollRookRequest::ROLLROOK_MAIL_LIMIT_MAX)?,
                is_unread_only: match map_args.get("unread") {
                    Some(Constant::Bool { value }) => *value,
                    _ => return Err(Failure::type_error("ListMail's unread is a bool")),
                },
            },
            RollRookCall::ReadMail => RollRookRequest::ReadMail {
                id: match map_args.get("id") {
                    Some(Constant::Int { value }) => *value,
                    Some(Constant::Str { value }) => value.trim().parse().map_err(|_| {
                        Failure::value_error(format!(
                            "ReadMail's id is a message's id, not {value:?}"
                        ))
                    })?,
                    _ => return Err(Failure::type_error("ReadMail's id is a str")),
                },
            },
        })
    }

    /// The windows a value names: a `Window`, a list or tuple of them, or none for `None`.
    fn windows_on(&mut self, thread: usize, on: Option<&Expr>) -> Result<Vec<Window>, Failure> {
        let Some(on) = on else {
            return Ok(Vec::new());
        };
        self.evaluate(thread, |evaluator| {
            let value = evaluator.eval(on)?;
            let list_items = match value {
                Value::None => Vec::new(),
                Value::Window { .. } => vec![value],
                Value::List { .. } | Value::Tuple { .. } => evaluator.items_of(&value)?,
                other => {
                    return Err(Failure::type_error(format!(
                        "windows are a Window or a list of Window, not {}",
                        other.type_name()
                    )));
                }
            };
            list_items
                .iter()
                .map(|item| {
                    Window::of_value(item).ok_or_else(|| {
                        Failure::type_error(format!(
                            "windows are a Window or a list of Window, and one is {}",
                            item.type_name()
                        ))
                    })
                })
                .collect()
        })
    }

    /// A value shown as text, as `do` shows its text.
    fn show(&mut self, thread: usize, expr: &Expr) -> Result<String, Failure> {
        self.evaluate(thread, |evaluator| {
            let value = evaluator.eval(expr)?;
            evaluator.show(&value)
        })
    }

    /// A value that must be a `str`.
    fn text_of(&mut self, thread: usize, expr: &Expr, what: &str) -> Result<String, Failure> {
        match self.evaluate(thread, |evaluator| evaluator.eval(expr))? {
            Value::Str { value } => Ok(value),
            other => Err(Failure::type_error(format!(
                "{what} is a str, not {}",
                other.type_name()
            ))),
        }
    }

    /// A value that must be a `str` or `None`.
    fn optional_text(&mut self, thread: usize, expr: &Expr) -> Result<Option<String>, Failure> {
        match self.evaluate(thread, |evaluator| evaluator.eval(expr))? {
            Value::None => Ok(None),
            Value::Str { value } => Ok(Some(value)),
            other => Err(Failure::type_error(format!(
                "a title is a str or None, not {}",
                other.type_name()
            ))),
        }
    }

    /// The arguments of a call or a spawn, evaluated, checked against the task's annotated
    /// parameters and copied out of the frame.
    pub(crate) fn arguments(
        &mut self,
        thread: usize,
        function: FunctionId,
        list_args: &[Expr],
    ) -> Result<Vec<Constant>, Failure> {
        let callee = self
            .program
            .function(function)
            .cloned()
            .ok_or_else(|| Failure::base(format!("no task {}", function.0)))?;
        self.evaluate(thread, |evaluator| {
            let mut list_constants = Vec::new();
            for (index, arg) in list_args.iter().enumerate() {
                let value = evaluator.eval(arg)?;
                if let Some(param) = callee.list_params.get(index)
                    && let Some(spec) = &param.type_spec
                    && !evaluator.check_type(&value, spec)
                {
                    return Err(Failure::type_error(format!(
                        "{}() takes {} as {}, not {}",
                        callee.name,
                        param.name,
                        Typed::spec_text(spec),
                        evaluator.repr_of(&value)
                    )));
                }
                list_constants.push(evaluator.to_constant(&value));
            }
            Ok(list_constants)
        })
    }

    /// A value a frame returns, checked against its task's annotated return type, copied out.
    fn checked_return(&mut self, thread: usize, value: &Value) -> Result<Constant, Failure> {
        let function = self.top(thread).map(|frame| frame.function);
        let task = function.and_then(|function| self.program.function(function));
        let returns = task.and_then(|task| task.returns.clone());
        let name = task.map(|task| task.name.clone()).unwrap_or_default();
        self.evaluate(thread, |evaluator| {
            if let Some(spec) = &returns
                && !evaluator.check_type(value, spec)
            {
                return Err(Failure::type_error(format!(
                    "{name}() returns {}, not {}",
                    Typed::spec_text(spec),
                    evaluator.repr_of(value)
                )));
            }
            Ok(evaluator.to_constant(value))
        })
    }

    /// Keep a value in a target of the thread's innermost frame, logging each slot it writes.
    pub(crate) fn store(
        &mut self,
        thread: usize,
        target: &Target,
        value: Value,
    ) -> Result<(), Failure> {
        self.evaluate(thread, |evaluator| evaluator.assign(target, value))?;
        let mut list_slots = Vec::new();
        target.collect_own_slots(&mut list_slots);
        if let Target::Index { value, .. } = target
            && let Expr::Slot { slot } = value
        {
            list_slots.push(*slot);
        }
        for slot in list_slots {
            self.log_slot(thread, slot, WrittenBy::Program);
        }
        Ok(())
    }

    fn spawn(&mut self, thread: usize, entry: FrameEntry) -> Flow {
        let job_id = match &entry.caller {
            Caller::Job { job } => job.clone(),
            Caller::Start | Caller::Handler { .. } | Caller::Call { .. } | Caller::Timer { .. } => {
                String::new()
            }
        };
        let name = self
            .program
            .function(entry.function)
            .map(|function| function.name.clone())
            .unwrap_or_default();
        let is_subagent_thread = self.thread(thread).is_some_and(|entry| entry.job.is_some());
        let is_in_turn = is_subagent_thread
            || self.state.harness.as_deref().is_some_and(|harness| {
                !harness.is_empty() && !Machine::MACHINE_SUBAGENT_HARNESSES.contains(&harness)
            });
        self.state.map_jobs.insert(
            job_id.clone(),
            Job {
                id: job_id.clone(),
                function: entry.function,
                name: name.clone(),
                status: if is_in_turn {
                    JobStatus::InTurn
                } else {
                    JobStatus::Starting
                },
                agent_id: None,
                thread: None,
                result: None,
                error: String::new(),
                failure: None,
            },
        );
        if let Some(frame) = self.top_mut(thread) {
            frame.list_jobs.push(job_id.clone());
        }
        self.emit(
            thread,
            EventBody::JobSpawned {
                job: job_id.clone(),
                task: entry.function,
                name: name.clone(),
                is_in_turn,
            },
        );
        if is_in_turn {
            self.step_past(thread);
            self.push_frame(thread, entry);
            return Flow::Next;
        }
        let job_thread = self.state.list_threads.len();
        let mut new_thread = Thread::new(job_thread, Some(job_id.clone()));
        let list_rules = self.program_rules();
        if !list_rules.is_empty() {
            new_thread.list_notices.push(format!(
                "Standing rules of the cookbook:\n{}",
                Machine::bullets(&list_rules)
            ));
        }
        self.state.list_threads.push(new_thread);
        if let Some(job) = self.state.map_jobs.get_mut(&job_id) {
            job.thread = Some(job_thread);
        }
        self.push_frame(job_thread, entry);
        let line = self.place_of(thread).map_or(0, |place| self.line_of(place));
        let file = self
            .place_of(thread)
            .and_then(|place| self.file_of(place.function));
        let step = format!("start a subagent for task {name}");
        if let Some(entry) = self.thread_mut(thread) {
            entry.pending = Some(Pending::Step {
                text: step.clone(),
                line,
                file,
                job: Some(job_id),
                list_windows: Vec::new(),
            });
        }
        let prompt = self.prompt_for(thread);
        self.emit(
            thread,
            EventBody::Told {
                what: ToldKind::Spawn,
                text: step,
                prompt: prompt.clone(),
            },
        );
        Flow::Yield(prompt)
    }

    /// Wait for jobs, yielding to the agent while any is not done.
    fn wait_for(&mut self, thread: usize, list_jobs: Vec<String>) -> Flow {
        let list_waiting = self.unfinished(&list_jobs);
        if list_waiting.is_empty() {
            return Flow::Next;
        }
        let line = self.place_of(thread).map_or(0, |place| self.line_of(place));
        let file = self
            .place_of(thread)
            .and_then(|place| self.file_of(place.function));
        if let Some(entry) = self.thread_mut(thread) {
            entry.pending = Some(Pending::Wait {
                list_jobs: list_waiting.clone(),
                line,
                file,
            });
        }
        let prompt = self.prompt_for(thread);
        self.emit(
            thread,
            EventBody::Waiting {
                list_jobs: list_waiting,
            },
        );
        self.emit(
            thread,
            EventBody::Told {
                what: ToldKind::Wait,
                text: String::new(),
                prompt: prompt.clone(),
            },
        );
        Flow::Yield(prompt)
    }

    /// Raise a failure at the thread's innermost frame's instruction: the first clause of the
    /// innermost try region holding it that matches catches it; else, in a defer region, it is
    /// recorded and the next defer runs; else the frame ends failed.
    pub(crate) fn raise(&mut self, thread: usize, failure: Failure) {
        self.emit(
            thread,
            EventBody::Raised {
                failure: failure.clone(),
            },
        );
        let Some(frame) = self.top(thread) else {
            return;
        };
        let pc = frame.pc;
        let ending = frame.ending;
        let caught = self.program.function(frame.function).and_then(|function| {
            function
                .list_try_regions
                .iter()
                .filter(|region| region.start <= pc && pc < region.end)
                .find_map(|region| {
                    region.list_clauses.iter().find(|clause| {
                        clause.kinds.as_ref().is_none_or(|list_kinds| {
                            list_kinds.iter().any(|kind| kind.catches(failure.kind))
                        })
                    })
                })
                .cloned()
        });
        if let Some(clause) = caught {
            if let Some(dest) = clause.dest {
                let value = Value::Failure {
                    failure: Box::new(failure),
                };
                if let Some(frame) = self.top_mut(thread)
                    && let Some(cell) = frame.memory.list_slots.get_mut(dest.0)
                {
                    *cell = Some(value);
                }
                self.log_slot(thread, dest, WrittenBy::Program);
            }
            self.emit(
                thread,
                EventBody::Caught {
                    target: clause.target,
                },
            );
            self.go_to(thread, clause.target);
            return;
        }
        match ending {
            Some(Ending {
                stage: EndStage::InDefer { region },
                ..
            }) => {
                let frame_id = self.top(thread).map_or(0, |frame| frame.id);
                self.emit(
                    thread,
                    EventBody::DeferFailed {
                        frame: frame_id,
                        region,
                        failure,
                    },
                );
                if let Some(ending) = self.top_mut(thread).and_then(|frame| frame.ending.as_mut()) {
                    ending.stage = EndStage::Defers;
                }
            }
            Some(_) => {
                self.emit(
                    thread,
                    EventBody::RuntimeError {
                        message: failure.message,
                    },
                );
            }
            None => self.begin_ending(
                thread,
                FrameEnd {
                    how: EndHow::Failed,
                    result: None,
                    failure: Some(failure),
                },
            ),
        }
    }

    fn begin_ending(&mut self, thread: usize, end: FrameEnd) {
        let FrameEnd {
            how,
            result,
            failure,
        } = end;
        let error = failure
            .as_ref()
            .map(|failure| failure.message.clone())
            .unwrap_or_default();
        let Some(frame) = self.top_mut(thread) else {
            return;
        };
        frame.error = error.clone();
        frame.result = result.clone();
        frame.failure = failure.clone();
        frame.ending = Some(Ending {
            how,
            stage: EndStage::Jobs,
        });
        let frame_id = frame.id;
        self.emit(
            thread,
            EventBody::FrameEnding {
                frame: frame_id,
                how,
                error,
                result,
                failure,
            },
        );
    }

    fn continue_ending(&mut self, thread: usize) -> Flow {
        let Some(frame) = self.top(thread) else {
            return Flow::Next;
        };
        let stage = frame.ending.map(|ending| ending.stage);
        match stage {
            Some(EndStage::Jobs) => {
                let list_jobs = frame.list_jobs.clone();
                if let Flow::Yield(text) = self.wait_for(thread, list_jobs) {
                    return Flow::Yield(text);
                }
                if let Some(ending) = self.top_mut(thread).and_then(|frame| frame.ending.as_mut()) {
                    ending.stage = EndStage::Defers;
                }
                Flow::Next
            }
            Some(EndStage::Defers) => {
                let kept = self
                    .top_mut(thread)
                    .and_then(|frame| frame.list_defers.pop());
                match kept {
                    Some(kept) => self.run_defer(thread, &kept),
                    None => self.pop_frame(thread),
                }
                Flow::Next
            }
            Some(EndStage::InDefer { .. }) | None => Flow::Next,
        }
    }

    fn run_defer(&mut self, thread: usize, kept: &KeptDefer) {
        let entry = self
            .top(thread)
            .and_then(|frame| self.program.function(frame.function))
            .and_then(|function| function.list_regions.get(kept.region.0))
            .map(|region| region.entry);
        let Some(frame) = self.top_mut(thread) else {
            return;
        };
        for captured in &kept.list_values {
            let value = captured
                .value
                .as_ref()
                .map(|constant| Typed::into_frame(&mut frame.memory, constant));
            if let Some(slot) = frame.memory.list_slots.get_mut(captured.slot.0) {
                *slot = value;
            }
        }
        let frame_id = frame.id;
        match entry {
            Some(entry) => {
                frame.pc = entry;
                if let Some(ending) = frame.ending.as_mut() {
                    ending.stage = EndStage::InDefer {
                        region: kept.region,
                    };
                }
                self.emit(
                    thread,
                    EventBody::DeferRun {
                        frame: frame_id,
                        region: kept.region,
                        list_values: kept.list_values.clone(),
                    },
                );
            }
            None => self.emit(
                thread,
                EventBody::RuntimeError {
                    message: format!("no defer region {}", kept.region.0),
                },
            ),
        }
    }

    pub(crate) fn push_frame(&mut self, thread: usize, entry: FrameEntry) {
        let Some(function) = self.program.function(entry.function) else {
            return;
        };
        let mut memory = Memory::new(function.slot_count);
        for (index, constant) in entry.list_args.iter().enumerate() {
            let value = Typed::into_frame(&mut memory, constant);
            if let Some(slot) = memory.list_slots.get_mut(index) {
                *slot = Some(value);
            }
        }
        let name = function.name.clone();
        let list_held = self.stack_rules(thread);
        let list_rules: Vec<String> = if function.kind == FunctionKind::Task {
            self.task_rules(entry.function)
                .into_iter()
                .filter(|rule| !list_held.contains(rule))
                .collect()
        } else {
            Vec::new()
        };
        self.state.frame_count += 1;
        let frame = Frame {
            id: self.state.frame_count,
            function: entry.function,
            pc: InstructionId(0),
            memory,
            error: String::new(),
            result: None,
            failure: None,
            list_defers: Vec::new(),
            list_jobs: Vec::new(),
            ending: None,
            sleep_until_ms: None,
            subject: entry.subject.clone(),
            caller: entry.caller.clone(),
        };
        let frame_id = frame.id;
        let Some(target) = self.thread_mut(thread) else {
            return;
        };
        target.list_stack.push(frame);
        self.emit(
            thread,
            EventBody::FramePushed {
                frame: frame_id,
                callee: entry.function,
                name: name.clone(),
                caller: entry.caller,
                list_args: entry.list_args,
                subject: entry.subject,
            },
        );
        if !list_rules.is_empty()
            && let Some(target) = self.thread_mut(thread)
        {
            target.list_notices.push(format!(
                "Task {name} begins; until it ends, also keep to:\n{}",
                Machine::bullets(&list_rules)
            ));
        }
    }

    fn pop_frame(&mut self, thread: usize) {
        let Some(frame) = self
            .thread_mut(thread)
            .and_then(|entry| entry.list_stack.pop())
        else {
            return;
        };
        let list_held = self.stack_rules(thread);
        let list_rules: Vec<String> = self
            .task_rules(frame.function)
            .into_iter()
            .filter(|rule| !list_held.contains(rule))
            .collect();
        if !list_rules.is_empty() {
            let name = self
                .program
                .function(frame.function)
                .map(|function| function.name.clone())
                .unwrap_or_default();
            if let Some(target) = self.thread_mut(thread) {
                target.list_notices.push(format!(
                    "Task {name} has ended; these rules no longer apply:\n{}",
                    Machine::bullets(&list_rules)
                ));
            }
        }
        self.emit(
            thread,
            EventBody::FramePopped {
                frame: frame.id,
                error: frame.error.clone(),
                result: frame.result.clone(),
                failure: frame.failure.clone(),
            },
        );
        match frame.caller {
            Caller::Call { dest } => match frame.failure {
                Some(failure) => self.raise(thread, failure),
                None => {
                    if let Some(dest) = dest {
                        let constant = frame.result.unwrap_or(Constant::None);
                        let stored = self.evaluate(thread, |evaluator| {
                            let value = evaluator.from_constant(&constant);
                            evaluator.assign(&Target::Slot { slot: dest }, value)
                        });
                        if let Err(failure) = stored {
                            self.raise(thread, failure);
                            return;
                        }
                        self.log_slot(thread, dest, WrittenBy::Call);
                    }
                    self.step_past(thread);
                }
            },
            Caller::Job { job } => {
                if let Some(entry) = self.state.map_jobs.get_mut(&job) {
                    entry.status = JobStatus::Done;
                    entry.result.clone_from(&frame.result);
                    entry.error.clone_from(&frame.error);
                    entry.failure.clone_from(&frame.failure);
                }
                self.emit(
                    thread,
                    EventBody::JobDone {
                        job,
                        result: frame.result,
                        error: frame.error,
                        failure: frame.failure,
                    },
                );
            }
            Caller::Start | Caller::Handler { .. } | Caller::Timer { .. } => {
                if let Caller::Timer { timer } = &frame.caller
                    && let Some(entry) = self.state.map_timers.get_mut(timer)
                {
                    entry.is_firing = false;
                }
                if let Some(failure) = frame.failure {
                    let error = failure.message;
                    self.state.status = RunStatus::Failed {
                        error: error.clone(),
                    };
                    self.emit(thread, EventBody::RunFailed { error });
                }
            }
        }
    }

    /// Whether a handler, or a timer's task, is running in the thread: the next queued one starts
    /// only once it has ended.
    fn is_in_handler(&self, thread: usize) -> bool {
        self.thread(thread).is_some_and(|entry| {
            entry
                .list_stack
                .iter()
                .any(|frame| matches!(frame.caller, Caller::Handler { .. } | Caller::Timer { .. }))
        })
    }

    fn start_handler(&mut self, thread: usize) {
        let Some(target) = self.thread_mut(thread) else {
            return;
        };
        if target.list_queue.is_empty() {
            return;
        }
        let entry = target.list_queue.remove(0);
        let Some(handler) = self.program.list_handlers.get(entry.handler).cloned() else {
            return;
        };
        self.push_frame(
            thread,
            FrameEntry {
                function: handler.function,
                list_args: Vec::new(),
                caller: Caller::Handler {
                    handler: entry.handler,
                },
                subject: entry.subject.clone(),
            },
        );
        self.check_event_breakpoint(thread, &handler, &entry.subject);
    }

    fn fire_idle(&mut self) -> bool {
        if self.state.is_idle_fired {
            return false;
        }
        self.state.is_idle_fired = true;
        let list_idle: Vec<usize> = self
            .program
            .list_handlers
            .iter()
            .enumerate()
            .filter(|(_, handler)| handler.event == HandlerEvent::Idle)
            .map(|(index, _)| index)
            .collect();
        for handler in list_idle {
            self.queue(
                0,
                crate::state::QueuedHandler {
                    handler,
                    subject: String::new(),
                },
            );
        }
        self.thread(0)
            .is_some_and(|main| !main.list_queue.is_empty())
    }

    fn finish(&mut self) {
        if self.state.status != RunStatus::Done {
            self.state.status = RunStatus::Done;
            self.emit(0, EventBody::Finished);
        }
    }

    pub(crate) fn halt(&mut self, thread: usize) {
        self.is_halted = false;
        self.pause_at = None;
        self.pause(thread, crate::debug::PauseReason::Fork);
    }

    /// Put a constant in a slot of the thread's innermost frame, and the event that says so.
    pub(crate) fn write_slot(
        &mut self,
        thread: usize,
        slot: Slot,
        constant: &Constant,
        by: WrittenBy,
    ) {
        let Some(frame) = self.top_mut(thread) else {
            return;
        };
        let value = Typed::into_frame(&mut frame.memory, constant);
        let Some(cell) = frame.memory.list_slots.get_mut(slot.0) else {
            return;
        };
        *cell = Some(value);
        self.log_slot(thread, slot, by);
    }

    /// Write the event that a slot of the thread's innermost frame was written, with its value now.
    pub(crate) fn log_slot(&mut self, thread: usize, slot: Slot, by: WrittenBy) {
        let Some(frame) = self.top_mut(thread) else {
            return;
        };
        let Some(Some(value)) = frame.memory.list_slots.get(slot.0).cloned() else {
            return;
        };
        let value = Typed::constant_of(&mut frame.memory, &value);
        let frame_id = frame.id;
        let place = Place {
            function: frame.function,
            pc: frame.pc,
        };
        let name = self.name_of_slot(place, slot);
        self.emit(
            thread,
            EventBody::SlotWritten {
                frame: frame_id,
                slot,
                name,
                value,
                by,
            },
        );
    }

    /// Keep a loop's own bookkeeping in a slot, which no event records: the loop's rounds do.
    fn keep_in_slot(&mut self, thread: usize, slot: Slot, value: Value) {
        if let Some(cell) = self
            .top_mut(thread)
            .and_then(|frame| frame.memory.list_slots.get_mut(slot.0))
        {
            *cell = Some(value);
        }
    }

    /// A slot's value in the thread's innermost frame.
    pub(crate) fn slot_value(&self, thread: usize, slot: Slot) -> Option<Value> {
        self.top(thread)?.memory.list_slots.get(slot.0)?.clone()
    }

    /// A value of the thread's innermost frame, copied out as a constant.
    fn constant_in(&mut self, thread: usize, value: &Value) -> Constant {
        self.top_mut(thread).map_or(Constant::None, |frame| {
            Typed::constant_of(&mut frame.memory, value)
        })
    }

    pub(crate) fn place_of(&self, thread: usize) -> Option<Place> {
        self.top(thread).map(|frame| Place {
            function: frame.function,
            pc: frame.pc,
        })
    }

    pub(crate) fn step_past(&mut self, thread: usize) {
        if let Some(frame) = self.top_mut(thread) {
            frame.pc = InstructionId(frame.pc.0 + 1);
        }
    }

    fn go_to(&mut self, thread: usize, target: InstructionId) {
        if let Some(frame) = self.top_mut(thread) {
            frame.pc = target;
        }
    }

    pub(crate) fn lost() -> String {
        "the frame running went missing".to_string()
    }

    pub(crate) fn lost_failure() -> Failure {
        Failure::base(Machine::lost())
    }
}
