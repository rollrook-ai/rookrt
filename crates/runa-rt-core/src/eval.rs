use crate::host::RunHost;
use crate::machine::Machine;
use crate::state::RunState;
use crate::typed::Typed;
use runa_bin::{Constant, FunctionId, Global, Rule, RunaBin};
use runa_eval::{Budget, Evaluator, Failure, Frame as Memory};

impl Machine {
    /// Run some evaluation in the thread's innermost frame, its expressions reading the run through
    /// the frame's host and spending the run's budget.
    ///
    /// # Errors
    ///
    /// The failure the evaluation raises, or a `Failure` when the thread runs no frame.
    pub(crate) fn evaluate<T>(
        &mut self,
        thread: usize,
        run: impl FnOnce(&mut Evaluator<'_, RunHost<'_>>) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let Machine {
            program,
            state,
            budget,
            ..
        } = self;
        let RunState {
            list_threads,
            map_jobs,
            prompt,
            harness,
            model,
            ..
        } = state;
        let frame = list_threads
            .get_mut(thread)
            .and_then(|entry| entry.list_stack.last_mut())
            .ok_or_else(|| Failure::base(Machine::lost()))?;
        let mut host = RunHost {
            program,
            map_jobs,
            prompt: prompt.as_deref().unwrap_or_default(),
            harness: harness.as_deref(),
            model: model.as_deref(),
            subject: frame.subject.clone(),
            error: frame.error.clone(),
        };
        let mut evaluator = Evaluator::new(&mut frame.memory, &mut host, budget);
        run(&mut evaluator)
    }

    /// A host reading the run with no frame: the subject and error empty.
    pub(crate) fn frameless_host(&self) -> RunHost<'_> {
        RunHost {
            program: &self.program,
            map_jobs: &self.state.map_jobs,
            prompt: self.prompt_text(),
            harness: self.state.harness.as_deref(),
            model: self.state.model.as_deref(),
            subject: String::new(),
            error: String::new(),
        }
    }

    /// A rule's text, evaluated now and shown as `do` shows its text; when it cannot be, what went
    /// wrong in its place.
    pub(crate) fn rule_text(&self, rule: &Rule) -> String {
        let mut memory = Memory::new(0);
        let mut host = self.frameless_host();
        let mut budget = Budget::new();
        let mut evaluator = Evaluator::new(&mut memory, &mut host, &mut budget);
        let shown = evaluator
            .eval(&rule.text)
            .and_then(|value| evaluator.show(&value));
        shown.unwrap_or_else(|failure| format!("(this rule could not be shown: {failure})"))
    }

    /// A global's value.
    pub(crate) fn global_value(global: &Global) -> Constant {
        global.value.clone()
    }

    /// The name a global is shown by: its own in the entry, else its module's name, a `.` and its
    /// own, as the module's importers read it (`optimize.diagnose.threshold`).
    pub fn global_name(program: &RunaBin, global: &Global) -> String {
        if global.file == 0 {
            return global.name.clone();
        }
        format!(
            "{}.{}",
            Machine::module_of_file(program, global.file),
            global.name
        )
    }

    /// The module a file of the program is, as imports name it: `""` for the entry, else the
    /// module its functions say, or, for a file with none, its path without `.runa`, `/` read as
    /// `.`, and a dependency's `@` and `-` as imports read them.
    pub fn module_of_file(program: &RunaBin, file: usize) -> String {
        if file == 0 {
            return String::new();
        }
        if let Some(function) = program
            .list_functions
            .iter()
            .find(|function| function.file == file)
        {
            return function.module.clone();
        }
        Machine::source_name(program, file)
            .map(|name| {
                name.trim_start_matches('@')
                    .trim_end_matches(Machine::MACHINE_SOURCE_SUFFIX)
                    .replace('/', ".")
                    .replace('-', "_")
            })
            .unwrap_or_default()
    }

    /// The program's standing rules, each evaluated now.
    pub(crate) fn program_rules(&self) -> Vec<String> {
        self.program
            .list_rules
            .iter()
            .map(|rule| self.rule_text(rule))
            .collect()
    }

    /// A task's own rules, each evaluated now.
    pub(crate) fn task_rules(&self, function: FunctionId) -> Vec<String> {
        self.program
            .function(function)
            .map(|task| {
                task.list_rules
                    .iter()
                    .map(|rule| self.rule_text(rule))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A constant as Python's `str()` shows it.
    pub fn shown(constant: &Constant) -> String {
        Typed::str_of(constant)
    }

    /// Every rule in force in a thread, as the agent is told them: the program's, then those of each
    /// task running, outermost first, each rule once (a module's rules hold through all its tasks);
    /// empty when there are none.
    pub(crate) fn rules_in_force(&self, thread: usize) -> String {
        let mut list_parts = Vec::new();
        let list_rules = self.program_rules();
        if !list_rules.is_empty() {
            list_parts.push(Machine::bullets(&list_rules));
        }
        let mut list_told: Vec<String> = Vec::new();
        for frame in self
            .thread(thread)
            .map(|entry| entry.list_stack.as_slice())
            .unwrap_or_default()
        {
            let list_task_rules: Vec<String> = self
                .task_rules(frame.function)
                .into_iter()
                .filter(|rule| !list_told.contains(rule))
                .collect();
            if !list_task_rules.is_empty() {
                let name = self
                    .program
                    .function(frame.function)
                    .map(|task| task.name.as_str())
                    .unwrap_or_default();
                list_parts.push(format!(
                    "While task {name} runs:\n{}",
                    Machine::bullets(&list_task_rules)
                ));
                list_told.extend(list_task_rules);
            }
        }
        list_parts.join("\n")
    }

    /// The rules of the tasks running in a thread, filled in: those a task begun in it need not be
    /// told again, and a task ended in it does not lift.
    pub(crate) fn stack_rules(&self, thread: usize) -> Vec<String> {
        self.thread(thread)
            .map(|entry| entry.list_stack.as_slice())
            .unwrap_or_default()
            .iter()
            .flat_map(|frame| self.task_rules(frame.function))
            .collect()
    }

    /// What changed in the rules since a thread's agent last heard, said once.
    pub(crate) fn take_notices(&mut self, thread: usize) -> String {
        self.thread_mut(thread)
            .map(|entry| std::mem::take(&mut entry.list_notices).join("\n\n"))
            .unwrap_or_default()
    }

    /// Rules as a bulleted list.
    pub(crate) fn bullets(list_rules: &[String]) -> String {
        list_rules
            .iter()
            .map(|rule| format!("- {rule}"))
            .collect::<Vec<String>>()
            .join("\n")
    }
}
