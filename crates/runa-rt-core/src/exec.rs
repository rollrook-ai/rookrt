use crate::event::{EventBody, ToldKind, WrittenBy};
use crate::machine::Machine;
use crate::shell::Shell;
use crate::state::{
    Caller, EndHow, EndStage, Ending, Frame, FrameEnd, FrameEntry, Job, JobStatus, KeptDefer,
    Pending, Place, RunStatus, SlotValue, Thread,
};
use crate::value::Value;
use runa_bin::{Event as HandlerEvent, FunctionKind, InstructionId, Op, Slot};

/// What running one instruction leaves the run to do next.
pub(crate) enum Flow {
    /// Go on to the next instruction.
    Next,
    /// Hand the agent this and wait for its turn to end.
    Yield(String),
}

impl Machine {
    /// Move a thread on as its agent ends a turn: take the step it was on as done, or the answer it
    /// gave, then run until the thread needs its agent again.
    ///
    /// # Returns
    ///
    /// What to hand the agent next, or `None` when the program has nothing for it.
    pub(crate) fn end_turn(&mut self, thread: usize, shell: &mut dyn Shell) -> Option<String> {
        if matches!(self.state.status, RunStatus::Failed { .. }) {
            return None;
        }
        let pending = self.thread_mut(thread)?.pending.take();
        match pending {
            None => {}
            Some(Pending::Step { text, .. }) => {
                self.emit(thread, EventBody::StepDone { text });
                self.step_past(thread);
            }
            Some(Pending::Ask {
                answer: Some(answer),
                ..
            }) => {
                let place = self.place_of(thread)?;
                if let Some(Op::Ask { dest, .. }) = self.op_at(place) {
                    self.write_slot(thread, dest, answer.value.to_value(), WrittenBy::Program);
                }
                self.step_past(thread);
            }
            Some(Pending::Ask {
                form,
                question,
                line,
                file,
                answer: None,
            }) => {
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
                    self.fault(thread, format!("the question on {place} went unanswered"));
                } else {
                    let waiting = self.thread_mut(thread)?;
                    waiting.reminders = reminders + 1;
                    waiting.pending = Some(Pending::Ask {
                        form,
                        question: question.clone(),
                        line,
                        file,
                        answer: None,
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
        if self.state.status == RunStatus::Paused {
            return None;
        }
        self.advance(thread, shell)
    }

    /// Run a thread's instructions until one needs the agent, the run stops, or nothing is left.
    pub(crate) fn advance(&mut self, thread: usize, shell: &mut dyn Shell) -> Option<String> {
        for _ in 0..Machine::MACHINE_STEPS_PER_ADVANCE {
            if self.is_stopped {
                return None;
            }
            if self.is_halted {
                self.halt(thread);
                return None;
            }
            if matches!(
                self.state.status,
                RunStatus::Paused | RunStatus::Failed { .. }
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
            let Some(frame) = self.top(thread) else {
                if thread == 0 && self.fire_idle() {
                    continue;
                }
                if thread == 0 {
                    self.finish();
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
                            self.fault(thread, format!("no instruction {} here", place.pc.0));
                            Flow::Next
                        }
                    }
                }
            };
            match flow {
                Flow::Next => {}
                Flow::Yield(text) => return Some(text),
            }
        }
        let error = format!(
            "more than {} instructions ran without a step for the agent",
            Machine::MACHINE_STEPS_PER_ADVANCE
        );
        self.state.status = RunStatus::Failed {
            error: error.clone(),
        };
        self.emit(thread, EventBody::RunFailed { error });
        None
    }

    fn execute(&mut self, thread: usize, op: &Op, shell: &mut dyn Shell) -> Flow {
        match self.try_execute(thread, op, shell) {
            Ok(flow) => flow,
            Err(message) => {
                self.fault(thread, message);
                Flow::Next
            }
        }
    }

    fn try_execute(
        &mut self,
        thread: usize,
        op: &Op,
        shell: &mut dyn Shell,
    ) -> Result<Flow, String> {
        let line = self.place_of(thread).map_or(0, |place| self.line_of(place));
        let file = self
            .place_of(thread)
            .and_then(|place| self.file_of(place.function));
        match op {
            Op::Do { text } => {
                let text = self.fill(thread, text)?;
                self.thread_mut(thread).ok_or_else(Machine::lost)?.pending = Some(Pending::Step {
                    text: text.clone(),
                    line,
                    file,
                    job: None,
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
            Op::Ask { form, question, .. } => {
                let question = self.fill(thread, question)?;
                let waiting = self.thread_mut(thread).ok_or_else(Machine::lost)?;
                waiting.reminders = 0;
                waiting.pending = Some(Pending::Ask {
                    form: *form,
                    question: question.clone(),
                    line,
                    file,
                    answer: None,
                });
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
                let command = self.fill(thread, command)?;
                let result = shell.run(&command, &self.state.project);
                let value = Value::Command {
                    ok: result.ok,
                    out: result.out.clone(),
                    code: result.code,
                };
                self.emit(thread, EventBody::Sh { command, result });
                self.write_slot(thread, *dest, value, WrittenBy::Program);
                self.step_past(thread);
                Ok(Flow::Next)
            }
            Op::Let { dest, value } => {
                let value = self.read(thread, value)?;
                self.write_slot(thread, *dest, value, WrittenBy::Program);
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
                let holds = self.test(thread, test)?;
                let target = if holds { *then } else { *otherwise };
                self.emit(thread, EventBody::Branch { holds, target });
                self.go_to(thread, target);
                Ok(Flow::Next)
            }
            Op::IterStart { dest, list } => match self.read(thread, list)? {
                Value::List { list_items } => {
                    self.emit(
                        thread,
                        EventBody::LoopStarted {
                            list_items: list_items.clone(),
                        },
                    );
                    self.keep_in_slot(
                        thread,
                        *dest,
                        Value::Cursor {
                            list_items,
                            next: 0,
                        },
                    );
                    self.step_past(thread);
                    Ok(Flow::Next)
                }
                other => Err(format!(
                    "for walks a list, and this is {}",
                    other.kind_name()
                )),
            },
            Op::IterNext { iter, item, done } => {
                let Some(Value::Cursor { list_items, next }) = self.slot_value(thread, *iter)
                else {
                    return Err("a for loop lost its place in its list".to_string());
                };
                match list_items.get(next).cloned() {
                    Some(text) => {
                        self.keep_in_slot(
                            thread,
                            *iter,
                            Value::Cursor {
                                list_items,
                                next: next + 1,
                            },
                        );
                        self.emit(
                            thread,
                            EventBody::LoopRound {
                                round: next + 1,
                                item: Some(text.clone()),
                            },
                        );
                        self.write_slot(thread, *item, Value::text(&text), WrittenBy::Program);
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
                self.keep_in_slot(thread, *counter, Value::Counter { count: 0 });
                self.step_past(thread);
                Ok(Flow::Next)
            }
            Op::Round { counter, max, done } => {
                let Some(Value::Counter { count }) = self.slot_value(thread, *counter) else {
                    return Err("a while loop lost count of its rounds".to_string());
                };
                if count >= *max {
                    self.emit(
                        thread,
                        EventBody::LoopRound {
                            round: 0,
                            item: None,
                        },
                    );
                    self.go_to(thread, *done);
                } else {
                    self.keep_in_slot(thread, *counter, Value::Counter { count: count + 1 });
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
                let list_args = self.read_all(thread, list_args)?;
                self.step_past(thread);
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
                let list_args = self.read_all(thread, list_args)?;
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
                    self.write_slot(
                        thread,
                        *dest,
                        Value::Job { job: job_id },
                        WrittenBy::Program,
                    );
                }
                Ok(self.spawn(thread, entry))
            }
            Op::Wait { jobs } => {
                let list_jobs = match jobs {
                    Some(list_slots) => list_slots
                        .iter()
                        .map(|slot| match self.slot_value(thread, *slot) {
                            Some(Value::Job { job }) => Ok(job),
                            _ => Err("wait names a variable that holds no job".to_string()),
                        })
                        .collect::<Result<Vec<String>, String>>()?,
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
                let result = match value {
                    Some(operand) => Some(self.read(thread, operand)?),
                    None => None,
                };
                self.begin_ending(
                    thread,
                    FrameEnd {
                        how: EndHow::Returned,
                        error: String::new(),
                        result,
                    },
                );
                Ok(Flow::Next)
            }
            Op::Warn { text } => {
                let text = self.fill(thread, text)?;
                self.thread_mut(thread)
                    .ok_or_else(Machine::lost)?
                    .list_warnings
                    .push(text.clone());
                self.emit(thread, EventBody::Warned { text });
                self.step_past(thread);
                Ok(Flow::Next)
            }
            Op::Fail { reason } => {
                let reason = self.fill(thread, reason)?;
                self.begin_ending(
                    thread,
                    FrameEnd {
                        how: EndHow::Failed,
                        error: reason,
                        result: None,
                    },
                );
                Ok(Flow::Next)
            }
            Op::End => {
                self.begin_ending(
                    thread,
                    FrameEnd {
                        how: EndHow::RanOut,
                        error: String::new(),
                        result: None,
                    },
                );
                Ok(Flow::Next)
            }
            Op::Defer { region, capture } => {
                let list_values: Vec<SlotValue> = capture
                    .iter()
                    .map(|slot| SlotValue {
                        slot: *slot,
                        value: self.slot_value(thread, *slot),
                    })
                    .collect();
                let frame = self.top_mut(thread).ok_or_else(Machine::lost)?;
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
            Op::Decline => {
                let Some(frame) = self
                    .thread_mut(thread)
                    .and_then(|entry| entry.list_stack.pop())
                else {
                    return Err(Machine::lost());
                };
                let handler = match frame.caller {
                    Caller::Handler { handler } => handler,
                    Caller::Start | Caller::Call { .. } | Caller::Job { .. } => 0,
                };
                self.emit(
                    thread,
                    EventBody::HandlerDeclined {
                        handler,
                        frame: frame.id,
                    },
                );
                Ok(Flow::Next)
            }
        }
    }

    fn spawn(&mut self, thread: usize, entry: FrameEntry) -> Flow {
        let job_id = match &entry.caller {
            Caller::Job { job } => job.clone(),
            Caller::Start | Caller::Handler { .. } | Caller::Call { .. } => String::new(),
        };
        let name = self
            .program
            .function(entry.function)
            .map(|function| function.name.clone())
            .unwrap_or_default();
        let is_subagent_thread = self.thread(thread).is_some_and(|entry| entry.job.is_some());
        let is_in_turn = is_subagent_thread
            || self.state.harness.as_deref().is_some_and(|harness| {
                !harness.is_empty() && harness != Machine::MACHINE_SUBAGENT_HARNESS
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

    fn begin_ending(&mut self, thread: usize, end: FrameEnd) {
        let FrameEnd { how, error, result } = end;
        let Some(frame) = self.top_mut(thread) else {
            return;
        };
        frame.error = error.clone();
        frame.result = result.clone();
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
            if let Some(slot) = frame.list_slots.get_mut(captured.slot.0) {
                slot.clone_from(&captured.value);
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
        let mut list_slots: Vec<Option<Value>> = vec![None; function.slot_count];
        for (slot, value) in list_slots.iter_mut().zip(&entry.list_args) {
            *slot = Some(value.clone());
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
            list_slots,
            error: String::new(),
            result: None,
            list_defers: Vec::new(),
            list_jobs: Vec::new(),
            ending: None,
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
            },
        );
        match frame.caller {
            Caller::Call { dest } => {
                if let Some(caller) = self.top_mut(thread) {
                    caller.error.clone_from(&frame.error);
                }
                if let Some(dest) = dest {
                    let value = frame.result.unwrap_or_else(|| Value::text(""));
                    self.write_slot(thread, dest, value, WrittenBy::Call);
                }
            }
            Caller::Job { job } => {
                if let Some(entry) = self.state.map_jobs.get_mut(&job) {
                    entry.status = JobStatus::Done;
                    entry.result.clone_from(&frame.result);
                    entry.error.clone_from(&frame.error);
                }
                self.emit(
                    thread,
                    EventBody::JobDone {
                        job,
                        result: frame.result,
                        error: frame.error,
                    },
                );
            }
            Caller::Start | Caller::Handler { .. } => {}
        }
    }

    /// End the thread's innermost frame on an error; in a defer, go on to the next defer.
    pub(crate) fn fault(&mut self, thread: usize, message: String) {
        self.emit(
            thread,
            EventBody::RuntimeError {
                message: message.clone(),
            },
        );
        let Some(frame) = self.top_mut(thread) else {
            return;
        };
        match frame.ending.as_mut() {
            Some(ending) => ending.stage = EndStage::Defers,
            None => self.begin_ending(
                thread,
                FrameEnd {
                    how: EndHow::Errored,
                    error: message,
                    result: None,
                },
            ),
        }
    }

    /// Whether a handler is running in the thread: the next queued one starts only once it has ended.
    fn is_in_handler(&self, thread: usize) -> bool {
        self.thread(thread).is_some_and(|entry| {
            entry
                .list_stack
                .iter()
                .any(|frame| matches!(frame.caller, Caller::Handler { .. }))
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

    /// Write a slot of the thread's innermost frame, and the event that says so.
    pub(crate) fn write_slot(&mut self, thread: usize, slot: Slot, value: Value, by: WrittenBy) {
        let Some(frame) = self.top_mut(thread) else {
            return;
        };
        let Some(cell) = frame.list_slots.get_mut(slot.0) else {
            return;
        };
        *cell = Some(value.clone());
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
            .and_then(|frame| frame.list_slots.get_mut(slot.0))
        {
            *cell = Some(value);
        }
    }

    pub(crate) fn slot_value(&self, thread: usize, slot: Slot) -> Option<Value> {
        self.top(thread)?.list_slots.get(slot.0)?.clone()
    }

    pub(crate) fn place_of(&self, thread: usize) -> Option<Place> {
        self.top(thread).map(|frame| Place {
            function: frame.function,
            pc: frame.pc,
        })
    }

    fn step_past(&mut self, thread: usize) {
        if let Some(frame) = self.top_mut(thread) {
            frame.pc = InstructionId(frame.pc.0 + 1);
        }
    }

    fn go_to(&mut self, thread: usize, target: InstructionId) {
        if let Some(frame) = self.top_mut(thread) {
            frame.pc = target;
        }
    }

    fn lost() -> String {
        "the frame running went missing".to_string()
    }
}
