use crate::event::{EventBody, ToldKind};
use crate::machine::Machine;
use crate::state::{PromptSource, RunStatus};

impl Machine {
    /// The name the program, the debugger and `print` read the run's prompt by.
    pub const MACHINE_PROMPT_NAME: &'static str = "prompt";
    /// What introduces the run's prompt when the agent is told it, the program not reading it.
    pub const MACHINE_PROMPT_LEAD: &'static str = "This run of cookbook";
    /// What tells the agent the cookbook leads from the prompt just given, before its first step.
    pub const MACHINE_OPENING_LEAD: &'static str = "Cookbook";

    /// The run's prompt as the program reads it: empty while the run waits for one.
    pub fn prompt_text(&self) -> &str {
        self.state.prompt.as_deref().unwrap_or_default()
    }

    /// Give the run its prompt, writing where it came from.
    pub(crate) fn set_prompt(&mut self, prompt: String, by: PromptSource) {
        self.state.prompt = Some(prompt.clone());
        self.state.prompt_by = Some(by);
        self.emit(0, EventBody::PromptSet { prompt, by });
    }

    /// Mark the run begun as it is about to run its first instruction, fixing its prompt: empty
    /// when none was given or submitted by then.
    pub(crate) fn begin_running(&mut self) {
        if self.state.is_begun {
            return;
        }
        self.state.is_begun = true;
        if self.state.prompt.is_none() {
            self.set_prompt(String::new(), PromptSource::None);
        }
    }

    /// Take what the user submitted at a turn's start: as the run's prompt when it waits for one,
    /// and in any case note that the agent has the prompt when it is what was submitted.
    ///
    /// # Returns
    ///
    /// Whether the submitted text is the run's prompt and the run has not begun, so the cookbook
    /// leads from it once the turn ends.
    pub(crate) fn take_submitted(&mut self, submitted: &str) -> bool {
        if self.state.prompt.is_none() && !self.state.is_begun {
            self.set_prompt(submitted.to_string(), PromptSource::FirstPrompt);
        }
        let is_prompt = self.state.prompt.as_deref() == Some(submitted);
        if is_prompt {
            self.state.is_prompt_told = true;
        }
        is_prompt
            && !self.state.is_begun
            && self.program.start.is_some()
            && !matches!(self.state.status, RunStatus::Failed { .. })
    }

    /// The prompt, told the agent once when the program does not read it itself and the agent does
    /// not have it yet, written as a `told` event; `None` when there is nothing to tell.
    pub(crate) fn tell_prompt(&mut self) -> Option<String> {
        let prompt = self.state.prompt.clone()?;
        if self.state.is_prompt_told || prompt.trim().is_empty() || self.program.reads_prompt() {
            return None;
        }
        self.state.is_prompt_told = true;
        let text = format!(
            "{} {} was started with these words, which its steps do not quote; keep them in mind as you carry the steps out:\n\n{prompt}",
            Machine::MACHINE_PROMPT_LEAD,
            self.state.cookbook
        );
        self.emit(
            0,
            EventBody::Told {
                what: ToldKind::Prompt,
                text: prompt,
                prompt: text.clone(),
            },
        );
        Some(text)
    }

    /// What tells the agent that the cookbook takes the prompt just submitted as its own and leads
    /// from it, written as a `told` event.
    pub(crate) fn tell_opening(&mut self) -> String {
        let text = format!(
            "{} {} takes this prompt as the words its run starts from, and leads from here: do not start on it yourself. End your turn now; rook hands you the cookbook's first step.",
            Machine::MACHINE_OPENING_LEAD,
            self.state.cookbook
        );
        self.emit(
            0,
            EventBody::Told {
                what: ToldKind::Prompt,
                text: self.prompt_text().to_string(),
                prompt: text.clone(),
            },
        );
        text
    }
}
