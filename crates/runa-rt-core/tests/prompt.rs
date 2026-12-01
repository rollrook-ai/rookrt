//! The run's prompt: given at launch, taken from the session's first prompt, set by the debugger
//! before the run begins, read by the program as `prompt`, and told the agent once when the
//! program does not read it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Driver, assert_step};
use runa_rt_core::{Constant, DebugCommand, EventBody, Mode, PromptSource, RunError};

const READS: &str = r#"from runa import Do, Rule, Start

Rule(f"Keep to what was asked: {prompt}")

def main():
    if not prompt:
        Do("Ask the user what to do.")
    else:
        Do(f"Plan how to {prompt}.")
    Do("Report.")

Start(main)
"#;
const IGNORES: &str = r#"from runa import Do, Start

def main():
    Do("Look around.")
    Do("Report.")

Start(main)
"#;

fn prompts_set(run: &Driver) -> Vec<(String, PromptSource)> {
    run.bodies()
        .into_iter()
        .filter_map(|body| match body {
            EventBody::PromptSet { prompt, by } => Some((prompt.clone(), *by)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_prompt_given_at_launch_is_read_by_the_program_and_kept_in_the_state() {
    let mut run = Driver::prompted(READS, "fix issue 42", Mode::Use, false);
    assert_eq!(run.machine.state().prompt.as_deref(), Some("fix issue 42"));
    assert_eq!(run.machine.state().prompt_by, Some(PromptSource::Launch));
    let context = run.session_start().unwrap();
    assert!(
        context.contains("- Keep to what was asked: fix issue 42"),
        "{context}"
    );
    let step = assert_step(run.stop(), "Plan how to fix issue 42.");
    assert!(!step.contains("was started with these words"), "{step}");
    let inspection = run.machine.inspect(&run.list_log);
    assert_eq!(inspection.prompt.as_deref(), Some("fix issue 42"));
    assert_eq!(inspection.prompt_by, Some(PromptSource::Launch));
    assert!(prompts_set(&run).is_empty());
}

#[test]
fn the_first_prompt_the_user_submits_becomes_the_run_s_prompt() {
    let mut run = Driver::new(READS);
    assert_eq!(run.machine.state().prompt, None);
    run.session_start();
    let context = run.prompt("tidy the README").unwrap();
    assert!(
        context.contains("Cookbook pb takes this prompt"),
        "{context}"
    );
    assert!(
        !context.contains("was started with these words"),
        "{context}"
    );
    assert_eq!(
        prompts_set(&run),
        vec![("tidy the README".to_string(), PromptSource::FirstPrompt)]
    );
    assert_step(run.stop(), "Plan how to tidy the README.");
    assert_eq!(run.prompt("and the CHANGELOG"), None);
    assert_eq!(
        run.machine.state().prompt.as_deref(),
        Some("tidy the README")
    );
    assert_step(run.stop(), "Report.");
}

#[test]
fn a_run_that_begins_before_any_prompt_has_an_empty_one() {
    let mut run = Driver::new(READS);
    assert_step(run.stop(), "Ask the user what to do.");
    assert_eq!(prompts_set(&run), vec![(String::new(), PromptSource::None)]);
    let context = run.prompt("do this instead");
    assert!(context.is_none_or(|text| !text.contains("takes this prompt")));
    assert_eq!(run.machine.state().prompt.as_deref(), Some(""));
}

#[test]
fn a_program_that_does_not_read_the_prompt_has_it_told_once() {
    let mut run = Driver::prompted(IGNORES, "ship 2.4 tonight", Mode::Use, false);
    assert_eq!(run.session_start(), None);
    let step = assert_step(run.stop(), "Look around.");
    assert!(
        step.starts_with("This run of cookbook pb was started with these words"),
        "{step}"
    );
    assert!(step.contains("ship 2.4 tonight"), "{step}");
    let step = assert_step(run.stop(), "Report.");
    assert!(!step.contains("ship 2.4 tonight"), "{step}");
    assert!(run.bodies().iter().any(|body| matches!(
        body,
        EventBody::Told { what: runa_rt_core::ToldKind::Prompt, text, .. } if text == "ship 2.4 tonight"
    )));
}

#[test]
fn a_prompt_the_agent_was_given_as_its_first_message_is_not_told_again() {
    let mut run = Driver::prompted(IGNORES, "ship 2.4 tonight", Mode::Use, false);
    run.session_start();
    let context = run.prompt("ship 2.4 tonight").unwrap();
    assert!(
        context.contains("Cookbook pb takes this prompt"),
        "{context}"
    );
    let step = assert_step(run.stop(), "Look around.");
    assert!(!step.contains("ship 2.4 tonight"), "{step}");
}

#[test]
fn a_first_prompt_other_than_the_launch_s_has_the_launch_s_told_with_it() {
    let mut run = Driver::prompted(IGNORES, "ship 2.4 tonight", Mode::Use, false);
    let context = run.prompt("hello").unwrap();
    assert!(context.contains("ship 2.4 tonight"), "{context}");
    assert!(!context.contains("takes this prompt"), "{context}");
    assert_eq!(
        run.machine.state().prompt.as_deref(),
        Some("ship 2.4 tonight")
    );
    let step = assert_step(run.stop(), "Look around.");
    assert!(!step.contains("ship 2.4 tonight"), "{step}");
}

#[test]
fn the_debugger_sets_the_prompt_before_the_run_begins_and_not_after() {
    let mut run = Driver::debug_from_entry(READS);
    run.command(DebugCommand::Prompt {
        prompt: "try the new parser".to_string(),
    })
    .unwrap();
    assert_eq!(run.machine.state().prompt_by, Some(PromptSource::Debugger));
    assert_eq!(
        run.machine.print("prompt", None).unwrap(),
        Constant::Str {
            value: "try the new parser".to_string()
        }
    );
    run.prompt("something else");
    assert_eq!(
        run.machine.state().prompt.as_deref(),
        Some("try the new parser")
    );
    let reply = run.command(DebugCommand::Continue).unwrap();
    assert_step(reply.text, "Plan how to try the new parser.");
    assert!(matches!(
        run.command(DebugCommand::Prompt {
            prompt: "too late".to_string()
        }),
        Err(RunError::PromptFixed)
    ));
}

#[test]
fn a_run_stopped_at_entry_still_takes_the_first_prompt() {
    let mut run = Driver::debug_from_entry(READS);
    run.prompt("refactor the lexer");
    assert_eq!(
        run.machine.state().prompt.as_deref(),
        Some("refactor the lexer")
    );
    assert_eq!(run.stop(), None);
    let reply = run.command(DebugCommand::Continue).unwrap();
    assert_step(reply.text, "Plan how to refactor the lexer.");
}

#[test]
fn only_a_run_in_debug_mode_takes_the_debugger_s_prompt() {
    let mut run = Driver::new(READS);
    assert!(matches!(
        run.command(DebugCommand::Prompt {
            prompt: "x".to_string()
        }),
        Err(RunError::NotDebugMode)
    ));
}
