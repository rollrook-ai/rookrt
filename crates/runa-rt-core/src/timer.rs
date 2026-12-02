use crate::event::{EventBody, ToldKind};
use crate::exec::Flow;
use crate::machine::{Machine, Reply};
use crate::shell::Shell;
use crate::state::{Caller, FrameEntry, Pending, Place, RunStatus, Timer, TimerStatus};
use runa_bin::{Expr, FunctionId, Op, Slot, Target};
use runa_eval::{Failure, Value};

impl Machine {
    /// The prefix of a timer's id, before its number.
    pub const MACHINE_TIMER_PREFIX: &'static str = "t";
    /// Milliseconds in a second.
    pub const MACHINE_MS_PER_SECOND: f64 = 1000.0;
    /// The furthest off a sleep or a timer may be, in seconds: a year.
    pub const MACHINE_SECONDS_MAX: f64 = 366.0 * 24.0 * 3600.0;
    /// The subcommand of runa-rt an agent holds its turn with while the program waits on the clock.
    const MACHINE_WAIT_VERB: &'static str = "wait";
    /// The most a `runa-rt wait` waits before it returns, in minutes, as the agent is told.
    pub const MACHINE_WAIT_MAX_MINUTES: u64 = 9;

    /// Queue the task of every timer that has come due by the time the input arrived, in the order
    /// they came due: a timer whose last firing is still queued or running is skipped, and an
    /// `Every` that missed several periods runs once and keeps its schedule.
    pub(crate) fn tick_timers(&mut self) {
        if matches!(
            self.state.status,
            RunStatus::Failed { .. } | RunStatus::Stopped
        ) {
            return;
        }
        let now_ms = self.now_ms;
        loop {
            let due = self
                .state
                .map_timers
                .values()
                .filter(|timer| timer.status == TimerStatus::Pending && timer.due_ms <= now_ms)
                .min_by_key(|timer| (timer.due_ms, Machine::timer_number(&timer.id)))
                .cloned();
            let Some(timer) = due else {
                return;
            };
            let next_ms = timer.every_ms.map(|every_ms| {
                let missed = (now_ms - timer.due_ms) / every_ms;
                timer.due_ms + every_ms * (missed + 1)
            });
            let is_skipped = timer.is_firing;
            if let Some(entry) = self.state.map_timers.get_mut(&timer.id) {
                entry.due_ms = next_ms.unwrap_or(timer.due_ms);
                if next_ms.is_none() {
                    entry.status = TimerStatus::Done;
                }
                if !is_skipped {
                    entry.is_firing = true;
                    entry.firings += 1;
                }
            }
            if is_skipped {
                self.emit(
                    0,
                    EventBody::TimerSkipped {
                        timer: timer.id,
                        name: timer.name,
                        due_ms: timer.due_ms,
                        next_ms,
                        line: timer.line,
                        file: timer.file,
                    },
                );
                continue;
            }
            if let Some(main) = self.thread_mut(0) {
                main.list_timers_due.push(timer.id.clone());
            }
            self.emit(
                0,
                EventBody::TimerFired {
                    timer: timer.id,
                    name: timer.name,
                    due_ms: timer.due_ms,
                    next_ms,
                    line: timer.line,
                    file: timer.file,
                },
            );
        }
    }

    /// A timer's number, for ordering timers due at the same time by the order they were set.
    fn timer_number(id: &str) -> usize {
        id.strip_prefix(Machine::MACHINE_TIMER_PREFIX)
            .and_then(|number| number.parse().ok())
            .unwrap_or(usize::MAX)
    }

    /// Start the task of the first timer come due, in a frame on the session's agent's thread, as a
    /// handler starts.
    pub(crate) fn start_firing(&mut self) {
        let Some(main) = self.thread_mut(0) else {
            return;
        };
        if main.list_timers_due.is_empty() {
            return;
        }
        let timer_id = main.list_timers_due.remove(0);
        let Some(timer) = self.state.map_timers.get(&timer_id).cloned() else {
            return;
        };
        self.push_frame(
            0,
            FrameEntry {
                function: timer.function,
                list_args: timer.list_args,
                caller: Caller::Timer { timer: timer_id },
                subject: String::new(),
            },
        );
    }

    /// Whether a timer will still come due: one set and neither run out nor cancelled.
    pub(crate) fn has_pending_timers(&self) -> bool {
        self.state
            .map_timers
            .values()
            .any(|timer| timer.status == TimerStatus::Pending)
    }

    /// When a thread waiting on the clock between its agent's turns, with nothing for its agent,
    /// goes on: its innermost frame's sleep ends, or, for the session's agent, the first timer
    /// comes due; now, when something is already queued.
    ///
    /// # Returns
    ///
    /// The time, in milliseconds since the Unix epoch; `None` when the thread is not waiting on the
    /// clock: it waits on its agent, runs, or has nothing left, or the run is stopped, paused,
    /// failed or done.
    pub fn due_at(&self, thread: usize) -> Option<u64> {
        if matches!(
            self.state.status,
            RunStatus::Paused | RunStatus::Failed { .. } | RunStatus::Stopped | RunStatus::Done
        ) {
            return None;
        }
        let entry = self.thread(thread)?;
        if entry.pending.is_some() {
            return None;
        }
        if !entry.list_queue.is_empty() || !entry.list_timers_due.is_empty() {
            return Some(self.now_ms);
        }
        let sleep_ms = match entry.list_stack.last() {
            Some(frame) => Some(frame.sleep_until_ms?),
            None if thread == 0 => None,
            None => return None,
        };
        let timer_ms = if thread == 0 {
            self.state
                .map_timers
                .values()
                .filter(|timer| timer.status == TimerStatus::Pending)
                .map(|timer| timer.due_ms)
                .min()
        } else {
            None
        };
        match (sleep_ms, timer_ms) {
            (Some(sleep_ms), Some(timer_ms)) => Some(sleep_ms.min(timer_ms)),
            (sleep_ms, timer_ms) => sleep_ms.or(timer_ms),
        }
    }

    /// Run a `sleep`: begin sleeping, or, asked again as the thread goes on, wake once its time has
    /// come.
    pub(crate) fn execute_sleep(&mut self, thread: usize, seconds: &Expr) -> Result<Flow, Failure> {
        let frame = self.top(thread).ok_or_else(Machine::lost_failure)?;
        let frame_id = frame.id;
        if let Some(until_ms) = frame.sleep_until_ms {
            if self.now_ms < until_ms {
                return Ok(Flow::Park);
            }
            if let Some(frame) = self.top_mut(thread) {
                frame.sleep_until_ms = None;
            }
            self.emit(thread, EventBody::Woke { frame: frame_id });
            self.step_past(thread);
            return Ok(Flow::Next);
        }
        let duration_ms = self.duration_of(thread, seconds, "Sleep", false)?;
        if duration_ms == 0 {
            self.step_past(thread);
            return Ok(Flow::Next);
        }
        let until_ms = self.now_ms + duration_ms;
        if let Some(frame) = self.top_mut(thread) {
            frame.sleep_until_ms = Some(until_ms);
        }
        self.emit(
            thread,
            EventBody::Sleeping {
                frame: frame_id,
                until_ms,
            },
        );
        Ok(Flow::Park)
    }

    /// Run a `timer`: set a timer for a task, with copies of its arguments, and keep it in `dest`.
    pub(crate) fn execute_timer(
        &mut self,
        thread: usize,
        function: FunctionId,
        list_args: &[Expr],
        seconds: &Expr,
        is_every: bool,
        dest: Option<Slot>,
    ) -> Result<Flow, Failure> {
        let list_args = self.arguments(thread, function, list_args)?;
        let what = if is_every { "Every" } else { "After" };
        let duration_ms = self.duration_of(thread, seconds, what, is_every)?;
        let place = self.place_of(thread).ok_or_else(Machine::lost_failure)?;
        let name = self
            .program
            .function(function)
            .map(|task| task.name.clone())
            .unwrap_or_default();
        self.state.timer_count += 1;
        let timer_id = format!(
            "{}{}",
            Machine::MACHINE_TIMER_PREFIX,
            self.state.timer_count
        );
        let due_ms = self.now_ms + duration_ms;
        let every_ms = is_every.then_some(duration_ms);
        self.state.map_timers.insert(
            timer_id.clone(),
            Timer {
                id: timer_id.clone(),
                function,
                name: name.clone(),
                list_args: list_args.clone(),
                every_ms,
                due_ms,
                status: TimerStatus::Pending,
                firings: 0,
                is_firing: false,
                line: self.line_of(place),
                file: self.file_of(place.function),
            },
        );
        self.emit(
            thread,
            EventBody::TimerSet {
                timer: timer_id.clone(),
                task: function,
                name,
                list_args,
                every_ms,
                due_ms,
            },
        );
        if let Some(dest) = dest {
            self.store(
                thread,
                &Target::Slot { slot: dest },
                Value::Timer { id: timer_id },
            )?;
        }
        self.step_past(thread);
        Ok(Flow::Next)
    }

    /// Run a `cancel`: the timer comes due no more, and a firing of it queued but not begun is
    /// dropped; one running finishes. A timer run out or cancelled is left as it is.
    pub(crate) fn execute_cancel(&mut self, thread: usize, timer: &Expr) -> Result<Flow, Failure> {
        let timer_id = match self.evaluate(thread, |evaluator| evaluator.eval(timer))? {
            Value::Timer { id } => id,
            other => {
                return Err(Failure::type_error(format!(
                    "Cancel takes a Timer, not {}",
                    other.type_name()
                )));
            }
        };
        let is_queued = self
            .thread(0)
            .is_some_and(|main| main.list_timers_due.contains(&timer_id));
        if let Some(main) = self.thread_mut(0) {
            main.list_timers_due.retain(|queued| *queued != timer_id);
        }
        let cancelled = match self.state.map_timers.get_mut(&timer_id) {
            Some(entry) if entry.status == TimerStatus::Pending || is_queued => {
                entry.status = TimerStatus::Cancelled;
                if is_queued {
                    entry.is_firing = false;
                }
                Some(entry.clone())
            }
            _ => None,
        };
        if let Some(entry) = cancelled {
            self.emit(
                thread,
                EventBody::TimerCancelled {
                    timer: entry.id,
                    name: entry.name,
                    line: entry.line,
                    file: entry.file,
                },
            );
        }
        self.step_past(thread);
        Ok(Flow::Next)
    }

    /// A length of time a program gives in seconds, as milliseconds.
    ///
    /// # Errors
    ///
    /// `TypeError` for a value that is not an `int` or a `float`; `ValueError` for one that is
    /// negative, not finite, more than a year, or, for `Every`, less than a second.
    fn duration_of(
        &mut self,
        thread: usize,
        seconds: &Expr,
        what: &str,
        is_every: bool,
    ) -> Result<u64, Failure> {
        let value = self.evaluate(thread, |evaluator| evaluator.eval(seconds))?;
        let Some(number) = value.as_number() else {
            return Err(Failure::type_error(format!(
                "{what} takes its seconds as an int or a float, not {}",
                value.type_name()
            )));
        };
        let seconds = number.to_f64();
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(Failure::value_error(format!(
                "{what} takes a number of seconds of 0 or more, not {seconds}"
            )));
        }
        if seconds > Machine::MACHINE_SECONDS_MAX {
            return Err(Failure::value_error(format!(
                "{what} takes at most a year of seconds, not {seconds}"
            )));
        }
        if is_every && seconds < Op::TIMER_EVERY_MIN_SECONDS {
            return Err(Failure::value_error(format!(
                "Every runs its task at most once every {} second, not every {seconds}",
                Op::TIMER_EVERY_MIN_SECONDS
            )));
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let duration_ms = (seconds * Machine::MACHINE_MS_PER_SECOND).round() as u64;
        Ok(duration_ms)
    }

    /// When a thread goes on by the clock: as [`Machine::due_at`] says, or, while its agent was handed
    /// the wait to hold, the time it holds it until.
    ///
    /// # Returns
    ///
    /// The time, in milliseconds since the Unix epoch; `None` when the thread does not wait on the
    /// clock.
    pub fn clock_at(&self, thread: usize) -> Option<u64> {
        if matches!(
            self.state.status,
            RunStatus::Paused | RunStatus::Failed { .. } | RunStatus::Stopped | RunStatus::Done
        ) {
            return None;
        }
        match self.thread(thread)?.pending {
            Some(Pending::Sleep { until_ms, .. }) => Some(until_ms),
            _ => self.due_at(thread),
        }
    }

    /// Go on with a thread waiting on the clock, as time has passed: its sleep ends, or the tasks of
    /// the timers come due run. A wait its agent was handed to hold ends once its time has come, as
    /// when the agent ends that turn. A thread waiting on its agent otherwise is left to its agent.
    pub(crate) fn tick(&mut self, job: Option<&str>, shell: &mut dyn Shell) -> Reply {
        let Ok(thread) = self.thread_of_job(job) else {
            return Reply::default();
        };
        if self
            .clock_at(thread)
            .is_none_or(|due_ms| due_ms > self.now_ms)
        {
            return Reply::default();
        }
        if let Some(entry) = self.thread_mut(thread)
            && matches!(entry.pending, Some(Pending::Sleep { .. }))
        {
            entry.pending = None;
        }
        let text = self.advance(thread, shell);
        Reply {
            text,
            thread,
            job: job.map(str::to_string),
            ..Reply::default()
        }
    }

    /// Hand a thread's agent the wait for the clock, to hold its turn until the time comes.
    pub(crate) fn hold(&mut self, job: Option<&str>) -> Reply {
        let Ok(thread) = self.thread_of_job(job) else {
            return Reply::default();
        };
        let Some(until_ms) = self.due_at(thread) else {
            return Reply::default();
        };
        let sleeping = self.top(thread).and_then(|frame| {
            frame
                .sleep_until_ms
                .filter(|sleep_ms| *sleep_ms <= until_ms)?;
            Some(Place {
                function: frame.function,
                pc: frame.pc,
            })
        });
        let (line, file) = match sleeping {
            Some(place) => (self.line_of(place), self.file_of(place.function)),
            None => self
                .state
                .map_timers
                .values()
                .filter(|timer| timer.status == TimerStatus::Pending)
                .min_by_key(|timer| (timer.due_ms, Machine::timer_number(&timer.id)))
                .map(|timer| (timer.line, timer.file.clone()))
                .unwrap_or_default(),
        };
        if let Some(entry) = self.thread_mut(thread) {
            entry.pending = Some(Pending::Sleep {
                until_ms,
                line,
                file,
            });
        }
        let prompt = self.prompt_for(thread);
        self.emit(
            thread,
            EventBody::Told {
                what: ToldKind::Sleep,
                text: String::new(),
                prompt: prompt.clone(),
            },
        );
        Reply {
            text: Some(prompt),
            thread,
            job: job.map(str::to_string),
            ..Reply::default()
        }
    }

    /// Note in the run's log that rook could not wake its idle agent for a time come due: the agent
    /// stayed busy, or its input line held text, through every try.
    pub(crate) fn note_wake_missed(&mut self, due_ms: u64, tries: u32) {
        let text = format!(
            "rook could not wake the agent for the time due at {} UTC after {tries} tries, as it was busy or its input line held text; the cookbook goes on when the agent's turn next ends",
            Machine::clock_text(due_ms)
        );
        self.emit(0, EventBody::Warned { text });
    }

    /// Stop the run: it runs nothing more, and its timers come due no more.
    pub(crate) fn stop(&mut self) {
        self.state.status = RunStatus::Stopped;
        for timer in self.state.map_timers.values_mut() {
            if timer.status == TimerStatus::Pending {
                timer.status = TimerStatus::Cancelled;
            }
        }
        for entry in &mut self.state.list_threads {
            entry.list_timers_due.clear();
        }
        self.emit(0, EventBody::RunStopped);
    }

    /// What the agent is told while it holds its turn for the clock: when the wait is over, and the
    /// command that holds it.
    pub(crate) fn sleep_text(&self, until_ms: u64, job: Option<&str>) -> String {
        let mut command = Machine::runtime_command(Machine::MACHINE_WAIT_VERB);
        if self.state.session_id.is_none() {
            command.push_str(&format!(" --run {}", self.state.run_id));
        }
        if let Some(job) = job {
            command.push_str(&format!(" --job {job}"));
        }
        format!(
            "The cookbook waits until {} UTC, {} from now, with nothing for you to do until then. Hold this turn for it: run `{command}`, which returns when the time comes or after {} minutes at most (give the command that long), then end your turn; rook hands you the cookbook's next step.",
            Machine::clock_text(until_ms),
            Machine::span_text(until_ms.saturating_sub(self.now_ms)),
            Machine::MACHINE_WAIT_MAX_MINUTES
        )
    }

    /// Milliseconds as seconds.
    #[allow(clippy::cast_precision_loss)]
    pub fn seconds_of_ms(duration_ms: u64) -> f64 {
        duration_ms as f64 / Machine::MACHINE_MS_PER_SECOND
    }

    /// A time of day, in UTC, as `14:05:07`.
    pub fn clock_text(at_ms: u64) -> String {
        let seconds = (at_ms / 1000) % 86_400;
        format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            (seconds / 60) % 60,
            seconds % 60
        )
    }

    /// A length of time, rounded up to the second, as `45 seconds`, `3 minutes 20 seconds` or
    /// `2 hours 5 minutes`.
    pub fn span_text(duration_ms: u64) -> String {
        let seconds = duration_ms.div_ceil(1000);
        let unit = |count: u64, name: &str| {
            if count == 1 {
                format!("1 {name}")
            } else {
                format!("{count} {name}s")
            }
        };
        match (seconds / 3600, (seconds / 60) % 60, seconds % 60) {
            (0, 0, rest) => unit(rest, "second"),
            (0, minutes, 0) => unit(minutes, "minute"),
            (0, minutes, rest) => format!("{} {}", unit(minutes, "minute"), unit(rest, "second")),
            (hours, 0, _) => unit(hours, "hour"),
            (hours, minutes, _) => format!("{} {}", unit(hours, "hour"), unit(minutes, "minute")),
        }
    }
}
