//! End to end: the bye-world cookbook (a copy of runa-cc's fixture) compiled by runa-cc and run
//! against a scripted agent, and small programs for what bye-world does not hold: a choice asked
//! again, typed launch arguments and the step budget.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_bin::RunaBin;
use runa_cc::compiler::Compiler;
use runa_cc::cookbook::{Cookbook, DependencyPaths};
use runa_rt_core::{AnswerValue, EventBody, Mode, RunError, RunStatus, ScriptedShell};
use std::collections::BTreeMap;
use std::path::Path;

/// The most turns a scripted agent takes before a test gives up on the run ending.
const AGENT_TURNS_MAX: usize = 200;

fn bye_world() -> RunaBin {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/bye-world");
    let cookbook = Cookbook::from_directory(&root, &DependencyPaths::default()).unwrap();
    let build = Compiler::build_cookbook(&cookbook);
    assert!(
        build.unit.list_diagnostics.is_empty(),
        "bye-world compiles clean: {:#?}",
        build.unit.list_diagnostics
    );
    build.runa_bin.unwrap()
}

/// A shell where every command bye-world runs succeeds, but for those named to fail.
fn shell_failing(list_failing: &[&str]) -> ScriptedShell {
    list_failing.iter().fold(
        ScriptedShell::new().on("http.server", true, "http://127.0.0.1:8000"),
        |shell, fragment| shell.on(fragment, false, "boom"),
    )
}

/// An agent that ends every turn, answering each question as `answer` says from the prompt it was
/// handed (`None` to leave it unanswered); every prompt it was handed, in order.
fn drive(run: &mut Driver, mut answer: impl FnMut(&str) -> Option<AnswerValue>) -> Vec<String> {
    let mut list_prompts = Vec::new();
    let mut handed = run.stop();
    for _ in 0..AGENT_TURNS_MAX {
        let Some(prompt) = handed else {
            return list_prompts;
        };
        if prompt.contains("Answer with:")
            && let Some(value) = answer(&prompt)
        {
            run.answer(value).unwrap();
        }
        list_prompts.push(prompt);
        handed = run.stop();
    }
    panic!("the run did not end within {AGENT_TURNS_MAX} turns: {list_prompts:#?}");
}

/// The answers of an agent that carries bye-world through with two leads: `alpha` it drops for want
/// of a source, `beta` it keeps as solved; and every researcher finds leads.
fn willing_agent(prompt: &str) -> Option<AnswerValue> {
    let text = |answer: &str| Some(AnswerValue::Text(answer.to_string()));
    let list = |list_items: &[&str]| {
        Some(AnswerValue::List(
            list_items.iter().map(|item| item.to_string()).collect(),
        ))
    };
    if prompt.contains("What should the timeline cover") {
        return text("every lab, every field, from December 2023 to today");
    }
    if prompt.contains("How many leads did you write") {
        return text("four leads: a, b, c");
    }
    if prompt.contains("pick the 32 that matter most") {
        return list(&["alpha", "beta"]);
    }
    if prompt.contains("List the id of every event") {
        return list(&["beta"]);
    }
    if prompt.contains("Which one kind fits") {
        return text("  Solved ");
    }
    if prompt.contains("still without a primary source, or does the source say") {
        return Some(AnswerValue::Yes(prompt.contains("alpha")));
    }
    Some(AnswerValue::Yes(false))
}

fn steps_with<'a>(list_prompts: &'a [String], fragment: &str) -> Vec<&'a String> {
    list_prompts
        .iter()
        .filter(|prompt| prompt.contains(fragment))
        .collect()
}

fn position_of(list_prompts: &[String], fragment: &str) -> usize {
    list_prompts
        .iter()
        .position(|prompt| prompt.contains(fragment))
        .unwrap_or_else(|| panic!("no prompt holds {fragment:?}"))
}

fn warnings(run: &Driver) -> Vec<String> {
    run.bodies()
        .into_iter()
        .filter_map(|body| match body {
            EventBody::Warned { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn bye_world_runs_to_its_end_with_its_jobs_skills_and_defers_last_first() {
    let shell = shell_failing(&["import playwright"]);
    let mut run = Driver::of_program(bye_world(), Some("other"), Mode::Use, shell, false);
    let list_prompts = drive(&mut run, willing_agent);
    assert_eq!(run.machine.state().status, RunStatus::Done);
    assert_eq!(
        steps_with(&list_prompts, "Search the web for results").len(),
        3
    );
    assert_eq!(run.machine.state().map_jobs.len(), 3);
    let read_design = steps_with(&list_prompts, "then write site/index.html");
    assert!(
        read_design[0]
            .contains("Read the skill frontend-design, at .claude/skills/frontend-design/SKILL.md"),
        "{read_design:?}"
    );
    assert_eq!(
        steps_with(
            &list_prompts,
            "Add beta to data/events.json as a solved event"
        )
        .len(),
        1
    );
    assert!(steps_with(&list_prompts, "Add alpha").is_empty());
    let list_warnings = warnings(&run);
    assert!(list_warnings.contains(&"dropped alpha: no primary source backs it".to_string()));
    assert!(list_warnings.contains(
        &"the page was not tried in a browser: Playwright is not installed here".to_string()
    ));
    let noted_alpha = position_of(&list_prompts, "Note under alpha");
    let noted_beta = position_of(&list_prompts, "Note under beta");
    assert!(
        noted_alpha < noted_beta,
        "each verify's defer runs as it returns"
    );
    let report = position_of(&list_prompts, "Write report.md");
    assert!(list_prompts[report].ends_with(
        "if the run failed, why: \n\nWhen this is done, end your turn; rook hands you the cookbook's next step."
    ));
    assert!(
        run.shell
            .list_commands
            .last()
            .unwrap()
            .contains("test -s site/index.html")
    );
    assert_eq!(
        report,
        list_prompts.len() - 2,
        "the report, kept last, runs first; keep_a_page's command needs no step"
    );
    assert!(
        list_prompts[report + 1].contains("Tell the user, in two lines"),
        "then on idle"
    );
}

#[test]
fn a_failure_propagates_out_of_main_through_its_defers_and_fails_the_run() {
    let shell = shell_failing(&["import playwright", "test -s site/index.html"]);
    let mut run = Driver::of_program(bye_world(), Some("other"), Mode::Use, shell, false);
    let list_prompts = drive(&mut run, |prompt| {
        if prompt.contains("List the id of every event") {
            return Some(AnswerValue::List(Vec::new()));
        }
        willing_agent(prompt)
    });
    assert_eq!(
        run.machine.state().status,
        RunStatus::Failed {
            error: "no event survived verification".to_string()
        }
    );
    assert!(
        steps_with(&list_prompts, "then write site/index.html").is_empty(),
        "build never ran"
    );
    let report = position_of(&list_prompts, "Write report.md");
    assert!(
        list_prompts[report].contains("if the run failed, why: no event survived verification")
    );
    let plain = position_of(&list_prompts, "Write a plain site/index.html");
    assert!(report < plain, "the defer kept last runs first");
    assert_eq!(run.count("run_failed"), 1);
}

#[test]
fn a_failure_in_a_called_module_fails_its_caller_unless_caught() {
    let shell = shell_failing(&["mkdir -p research", "test -s site/index.html"]);
    let mut run = Driver::of_program(bye_world(), Some("other"), Mode::Use, shell, false);
    let list_prompts = drive(&mut run, willing_agent);
    assert_eq!(
        run.machine.state().status,
        RunStatus::Failed {
            error: "could not make the working folders: boom".to_string()
        }
    );
    assert!(steps_with(&list_prompts, "Search the web").is_empty());
    assert!(
        position_of(&list_prompts, "Write report.md") < position_of(&list_prompts, "Write a plain")
    );
}

#[test]
fn a_question_left_unanswered_fails_verify_and_verify_all_catches_it() {
    let shell = shell_failing(&["import playwright"]);
    let mut run = Driver::of_program(bye_world(), Some("other"), Mode::Use, shell, false);
    let list_prompts = drive(&mut run, |prompt| {
        if prompt.contains("Is the lead alpha in data/leads.json still without") {
            return None;
        }
        willing_agent(prompt)
    });
    assert_eq!(run.machine.state().status, RunStatus::Done);
    let asked = steps_with(
        &list_prompts,
        "Is the lead alpha in data/leads.json still without",
    );
    assert_eq!(asked.len(), 4, "asked, then reminded three times");
    assert!(asked[3].contains("You have not answered yet."));
    let line = line_with(
        include_str!("fixtures/bye-world/verify.runa"),
        "while MaxRounds(3) and Ask(",
    );
    let warned =
        format!("could not verify alpha: the question on verify.runa line {line} went unanswered");
    assert!(warnings(&run).contains(&warned), "{:?}", warnings(&run));
    assert_eq!(
        steps_with(&list_prompts, "Note under alpha").len(),
        1,
        "a failing task's defer runs"
    );
    assert_eq!(
        steps_with(&list_prompts, "Add beta").len(),
        1,
        "the loop went on to beta"
    );
}

#[test]
fn a_choice_is_asked_again_until_the_answer_is_one_of_its_options() {
    let mut run = Driver::new(
        "from runa import AskChoice, Do, Start\n\nKINDS = (\"fix\", \"feature\")\n\n\ndef main() -> None:\n    kind = AskChoice(\"What kind of change is it?\", KINDS)\n    Do(f\"File it as a {kind}.\")\n\n\nStart(main)\n",
    );
    let asked = assert_step(run.stop(), "Choose one option for this");
    assert!(asked.contains("The options: \"fix\", \"feature\""));
    assert!(asked.contains("--choice \"<one of the options>\""));
    run.answer(AnswerValue::Text("bug".to_string())).unwrap();
    let again = assert_step(run.stop(), "\"bug\" is not one of the options");
    assert!(again.contains("What kind of change is it?"));
    run.answer(AnswerValue::Text("fix".to_string())).unwrap();
    assert_step(run.stop(), "File it as a fix.");
    let written = run.bodies().into_iter().find_map(|body| match body {
        EventBody::SlotWritten {
            name: Some(name),
            value,
            ..
        } if name == "kind" => Some(value.clone()),
        _ => None,
    });
    assert_eq!(written, Some(runa_rt_core::Constant::str("fix")));
}

#[test]
fn a_choice_never_answered_with_an_option_raises_after_three_more_turns() {
    let mut run = Driver::new(
        "from runa import AskChoice, Do, Start, Warn\n\n\ndef main() -> None:\n    try:\n        picked = AskChoice(\"Which?\", [\"a\", \"b\"])\n        Do(f\"Picked {picked}.\")\n    except Failure as failure:\n        Warn(f\"gave up: {failure}\")\n    Do(\"Go on.\")\n\n\nStart(main)\n",
    );
    run.stop();
    for _ in 0..3 {
        run.answer(AnswerValue::Text("c".to_string())).unwrap();
        assert_step(run.stop(), "\"c\" is not one of the options");
    }
    run.answer(AnswerValue::Text("c".to_string())).unwrap();
    assert_step(run.stop(), "Go on.");
    assert_eq!(
        run.machine.state().list_threads[0].list_warnings,
        Vec::<String>::new(),
        "warnings were handed out with the reply"
    );
    assert!(run.bodies().iter().any(|body| matches!(
        body,
        EventBody::Warned { text } if text == "gave up: the question on line 6 went unanswered"
    )));
}

const TYPED_LAUNCH: &str = "from runa import Do, Start\n\n\ndef main(version: str, count: int, dry: bool = True, labels: tuple[str, ...] = ()) -> None:\n    Do(f\"Release {version} {count * 2} times, dry={dry}, labels={', '.join(labels)}.\")\n\n\nStart(main)\n";

fn launch(map_args: &[(&str, &str)]) -> Result<Driver, RunError> {
    Driver::launched(
        TYPED_LAUNCH,
        map_args
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect::<BTreeMap<String, String>>(),
    )
}

#[test]
fn launch_arguments_are_read_as_their_parameters_are_annotated() {
    let mut run = launch(&[
        ("version", "2.4"),
        ("count", "3"),
        ("labels", "[\"a\", \"b\"]"),
    ])
    .unwrap();
    assert_step(run.stop(), "Release 2.4 6 times, dry=True, labels=a, b.");
    let mut run = launch(&[("version", "2.4"), ("count", "-1"), ("dry", "false")]).unwrap();
    assert_step(run.stop(), "Release 2.4 -2 times, dry=False, labels=.");
}

#[test]
fn a_launch_argument_its_type_does_not_read_refuses_the_launch() {
    let refused = launch(&[("version", "2.4"), ("count", "three")]).unwrap_err();
    assert_eq!(
        refused,
        RunError::BadArgument {
            task: "main".to_string(),
            parameter: "count".to_string(),
            message: "'three' is not an int".to_string(),
        }
    );
    assert_eq!(
        launch(&[("count", "3")]).unwrap_err(),
        RunError::MissingArgument {
            task: "main".to_string(),
            parameter: "version".to_string(),
        }
    );
    assert!(matches!(
        launch(&[("version", "1"), ("count", "1"), ("labels", "[1]")]).unwrap_err(),
        RunError::BadArgument { parameter, .. } if parameter == "labels"
    ));
}

#[test]
fn computing_past_the_step_budget_raises_a_failure_a_try_can_catch() {
    let mut run = Driver::new(
        "from runa import Do, Start, Warn\n\n\ndef spin() -> int:\n    count = 0\n    while True:\n        count += 1\n    return count\n\n\ndef main() -> None:\n    try:\n        spin()\n    except Failure as failure:\n        Warn(f\"stopped: {failure}\")\n    Do(\"After the spin.\")\n\n\nStart(main)\n",
    );
    assert_step(run.stop(), "After the spin.");
    assert!(run.bodies().iter().any(|body| matches!(
        body,
        EventBody::Warned { text } if text == "stopped: the program computed too long without a step"
    )));
    assert_eq!(run.stop(), None);
}

#[test]
fn the_budget_is_filled_again_at_every_turn() {
    let mut run = Driver::new(
        "from runa import Do, Start\n\n\ndef main() -> None:\n    for index in range(3):\n        total = 0\n        for number in range(70000):\n            total += number\n        Do(f\"Round {index}: {total}.\")\n\n\nStart(main)\n",
    );
    for round in 0..3 {
        assert_step(run.stop(), &format!("Round {round}: 2449965000."));
    }
    assert_eq!(run.stop(), None);
    assert_eq!(run.machine.state().status, RunStatus::Done);
}

#[test]
fn a_program_that_keeps_catching_the_budget_failure_fails_the_run() {
    let mut run = Driver::new(
        "from runa import Do, Start\n\n\ndef spin() -> None:\n    while True:\n        pass\n\n\ndef main() -> None:\n    while True:\n        try:\n            spin()\n        except Failure:\n            pass\n    Do(\"Never.\")\n\n\nStart(main)\n",
    );
    assert_eq!(run.stop(), None);
    assert_eq!(
        run.machine.state().status,
        RunStatus::Failed {
            error: "the program computed too long without a step, even after catching it 3 times"
                .to_string()
        }
    );
}
