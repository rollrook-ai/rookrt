use crate::machine::Machine;
use crate::state::Frame;
use crate::value::{JobView, Value};
use runa_bin::{
    AgentField, Field, FunctionId, Global, GlobalValue, Operand, Part, RunaBin, Template, Test,
};

impl Machine {
    /// Read an operand in the thread's innermost frame.
    ///
    /// # Errors
    ///
    /// The message of the runtime error: a slot not yet written, a field the value does not have.
    pub(crate) fn read(&self, thread: usize, operand: &Operand) -> Result<Value, String> {
        self.read_in(self.top(thread), operand)
    }

    /// Read the arguments of a call or a spawn.
    pub(crate) fn read_all(
        &self,
        thread: usize,
        list_operands: &[Operand],
    ) -> Result<Vec<Value>, String> {
        list_operands
            .iter()
            .map(|operand| self.read(thread, operand))
            .collect()
    }

    /// Fill a template in the thread's innermost frame.
    pub(crate) fn fill(&self, thread: usize, template: &Template) -> Result<String, String> {
        self.fill_in(self.top(thread), template)
    }

    /// Whether a branch's test holds in the thread's innermost frame.
    pub(crate) fn test(&self, thread: usize, test: &Test) -> Result<bool, String> {
        let job_of = |job_id: &str| self.job_view(job_id);
        match test {
            Test::Truthy { value } => Ok(self.read(thread, value)?.is_truthy(&job_of)),
            Test::Empty { value } => Ok(self.read(thread, value)?.is_empty(&job_of)),
            Test::Equals { value, text } => {
                Ok(self.read(thread, value)?.shown(&job_of) == self.fill(thread, text)?)
            }
            Test::NotEquals { value, text } => {
                Ok(self.read(thread, value)?.shown(&job_of) != self.fill(thread, text)?)
            }
            Test::Contains { value, text } => {
                let needle = self.fill(thread, text)?;
                Ok(self.read(thread, value)?.contains(&needle, &job_of))
            }
        }
    }

    fn read_in(&self, frame: Option<&Frame>, operand: &Operand) -> Result<Value, String> {
        match operand {
            Operand::Text { text } => Ok(Value::text(&self.fill_in(frame, text)?)),
            Operand::List { list_items } => Ok(Value::List {
                list_items: list_items
                    .iter()
                    .map(|item| self.fill_in(frame, item))
                    .collect::<Result<Vec<String>, String>>()?,
            }),
            Operand::Slot { slot, field } => {
                let Some(frame) = frame else {
                    return Ok(Value::text(""));
                };
                let place = crate::state::Place {
                    function: frame.function,
                    pc: frame.pc,
                };
                let name = self
                    .name_of_slot(place, *slot)
                    .unwrap_or_else(|| format!("slot {}", slot.0));
                let value = frame
                    .list_slots
                    .get(slot.0)
                    .cloned()
                    .flatten()
                    .ok_or_else(|| format!("{name} is not set"))?;
                match field {
                    Some(field) => self.field_of(&value, *field, &name),
                    None => Ok(value),
                }
            }
            Operand::Global { global } => match self.program.list_globals.get(global.0) {
                Some(entry) => Ok(Machine::global_value(&entry.value)),
                None => Err(format!("no global {}", global.0)),
            },
            Operand::Error => Ok(Value::text(
                frame.map(|frame| frame.error.as_str()).unwrap_or_default(),
            )),
            Operand::Subject => Ok(Value::text(
                frame
                    .map(|frame| frame.subject.as_str())
                    .unwrap_or_default(),
            )),
            Operand::Prompt => Ok(Value::text(self.prompt_text())),
            Operand::Agent { field } => Ok(Value::text(match field {
                AgentField::Model => self.state.model.as_deref().unwrap_or_default(),
                AgentField::Harness => self.state.harness.as_deref().unwrap_or_default(),
            })),
        }
    }

    fn field_of(&self, value: &Value, field: Field, name: &str) -> Result<Value, String> {
        match (value, field) {
            (Value::Command { ok, .. }, Field::Ok) => Ok(Value::Answer { yes: *ok }),
            (Value::Answer { yes }, Field::Ok) => Ok(Value::Answer { yes: *yes }),
            (Value::Command { out, .. }, Field::Out) => Ok(Value::text(out)),
            (Value::Command { code, .. }, Field::Code) => Ok(Value::text(&code.to_string())),
            (Value::Job { job }, Field::Result) => {
                Ok(self.job_view(job).result.unwrap_or_else(|| Value::text("")))
            }
            (Value::Job { job }, Field::Error) => Ok(Value::text(&self.job_view(job).error)),
            _ => Err(format!(
                "{name} is {} and has no field {}",
                value.kind_name(),
                Machine::field_name(field)
            )),
        }
    }

    fn fill_in(&self, frame: Option<&Frame>, template: &Template) -> Result<String, String> {
        let job_of = |job_id: &str| self.job_view(job_id);
        let mut text = String::new();
        for part in &template.list_parts {
            match part {
                Part::Text(literal) => text.push_str(literal),
                Part::Ref(operand) => text.push_str(&self.read_in(frame, operand)?.shown(&job_of)),
            }
        }
        Ok(text)
    }

    /// A global's value.
    pub(crate) fn global_value(value: &GlobalValue) -> Value {
        match value {
            GlobalValue::Text { text } => Value::text(text),
            GlobalValue::List { list_items } => Value::List {
                list_items: list_items.clone(),
            },
        }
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

    /// The program's standing rules, filled in.
    pub(crate) fn program_rules(&self) -> Vec<String> {
        self.program
            .list_rules
            .iter()
            .map(|rule| self.fill_in(None, &rule.text).unwrap_or_default())
            .collect()
    }

    /// A task's own rules, filled in.
    pub(crate) fn task_rules(&self, function: FunctionId) -> Vec<String> {
        self.program
            .function(function)
            .map(|task| {
                task.list_rules
                    .iter()
                    .map(|rule| self.fill_in(None, &rule.text).unwrap_or_default())
                    .collect()
            })
            .unwrap_or_default()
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

    fn field_name(field: Field) -> &'static str {
        match field {
            Field::Ok => "ok",
            Field::Out => "out",
            Field::Code => "code",
            Field::Result => "result",
            Field::Error => "error",
        }
    }

    /// A value as it shows in text, seen from this run's jobs.
    pub fn shown(&self, value: &Value) -> String {
        value.shown(&|job_id: &str| -> JobView { self.job_view(job_id) })
    }
}
