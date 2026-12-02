#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::*;
use runa_rt_core::{
    AgentContext, AgentHarness, AgentMemory, AgentQuery, AgentRecord, DataFlow, EntryRole,
    EventBody, FlowError, Point, Transcript,
};
use serde_json::{Value as Json, json};
use std::path::{Path, PathBuf};

const STEPS: &str = r#"from runa import Do, Start

def t():
    Do("Cut the release.")
    Do("Tag it.")

Start(t)
"#;

/// An ISO 8601 time this many milliseconds after the epoch, as transcripts write them.
fn at(ms: u64) -> String {
    format!("1970-01-01T00:00:{:02}.{:03}Z", ms / 1000, ms % 1000)
}

fn write_lines(path: &Path, list_lines: &[Json]) {
    let text: String = list_lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(path, text).unwrap();
}

fn roles(list_entries: &[runa_rt_core::AgentEntry]) -> Vec<EntryRole> {
    list_entries.iter().map(|entry| entry.role).collect()
}

/// A run told two steps, at 2 s and 3 s, and the prompt each step was handed with.
fn told_run() -> (Driver, Vec<String>) {
    let mut run = Driver::on("claude", STEPS);
    run.stop();
    run.stop();
    let list_prompts = run
        .list_log
        .iter()
        .filter_map(|event| match &event.body {
            EventBody::Told { prompt, .. } => Some(prompt.clone()),
            _ => None,
        })
        .collect();
    (run, list_prompts)
}

fn claude_transcript(path: &Path, list_prompts: &[String]) {
    let usage = json!({"input_tokens": 100, "cache_creation_input_tokens": 10,
        "cache_read_input_tokens": 1000, "output_tokens": 5});
    write_lines(
        path,
        &[
            json!({"type": "user", "timestamp": at(1500), "message": {"role": "user", "content": "please release"}}),
            json!({"type": "user", "timestamp": at(2100), "isMeta": true,
                "message": {"role": "user", "content": format!("Stop hook feedback:\n{}", list_prompts[0])}}),
            json!({"type": "assistant", "timestamp": at(2200), "message": {"model": "claude-opus-5-5",
                "content": [{"type": "thinking", "thinking": "I should cut it"}], "usage": usage}}),
            json!({"type": "assistant", "timestamp": at(2200), "message": {"model": "claude-opus-5-5",
                "content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "make release"}}],
                "usage": usage}}),
            json!({"type": "user", "timestamp": at(2300), "message": {"role": "user",
                "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "built"}]}}),
            json!({"type": "file-history-snapshot", "snapshot": {}}),
            json!({"type": "system", "subtype": "compact_boundary", "timestamp": at(2400)}),
            json!({"type": "user", "timestamp": at(2500), "isCompactSummary": true,
                "message": {"role": "user", "content": "Summary: the release was cut"}}),
            json!({"type": "assistant", "timestamp": at(2600), "message": {"model": "claude-opus-5-5",
                "content": [{"type": "text", "text": "Cut done."}], "usage": usage}}),
            json!({"type": "user", "timestamp": at(3500), "isMeta": true,
                "message": {"role": "user", "content": format!("Stop hook feedback:\n{}", list_prompts[1])}}),
            json!({"type": "assistant", "timestamp": at(3600), "message": {"model": "claude-later",
                "content": [{"type": "text", "text": "Tagged."}],
                "usage": {"input_tokens": 1, "output_tokens": 1}}}),
        ],
    );
}

#[test]
fn iso_times_read_exactly_to_the_millisecond() {
    let list_cases = [
        ("1970-01-01T00:00:00Z", Some(0)),
        ("2026-11-28T10:00:00.123Z", Some(1_795_860_000_123)),
        ("2026-11-28T10:00:00.1234567+00:00", Some(1_795_860_000_123)),
        ("2024-02-29T12:00:00+08:00", Some(1_709_179_200_000)),
        ("2000-03-01T00:00:00-05:30", Some(951_888_600_000)),
        ("2000-03-01 00:00:00-0530", Some(951_888_600_000)),
        ("2000-03-01T00:00:00", Some(951_868_800_000)),
        ("1969-12-31T23:59:59Z", None),
        ("2026-13-01T00:00:00Z", None),
        ("yesterday", None),
    ];
    for (text, expected) in list_cases {
        assert_eq!(Transcript::time_ms(text), expected, "{text}");
    }
}

#[test]
fn a_claude_transcript_is_cut_at_the_point_and_marks_compaction_and_the_programs_prompts() {
    let dir = TempDir::new("claude-transcript");
    let (run, list_prompts) = told_run();
    let path = dir.path.join("session.jsonl");
    claude_transcript(&path, &list_prompts);
    let record = AgentRecord {
        harness: Some("claude".to_string()),
        transcript: Some(path.to_string_lossy().into_owned()),
        cwd: Some(dir.path.to_string_lossy().into_owned()),
        config_dir: Some(dir.path.join("config").to_string_lossy().into_owned()),
        ..AgentRecord::default()
    };
    let flow = DataFlow::new(run.machine.program(), &run.list_log);
    let second_told = run
        .list_log
        .iter()
        .filter(|event| matches!(event.body, EventBody::Told { .. }))
        .nth(1)
        .unwrap()
        .seq;
    let query = AgentQuery {
        point: Point::Seq { seq: second_told },
        job: None,
        limit: None,
    };
    let body = flow.agent_context(&query, Some(&record)).unwrap();
    assert_eq!(body.at_ms, 3000);
    assert_eq!(body.problem, None);
    assert_eq!(body.harness.as_deref(), Some("claude"));
    assert_eq!(body.model.as_deref(), Some("claude-opus-5-5"));
    assert_eq!(body.context_tokens, Some(1115));
    assert_eq!(body.omitted, 0);
    assert_eq!(
        roles(&body.list_entries),
        [
            EntryRole::User,
            EntryRole::System,
            EntryRole::Thinking,
            EntryRole::ToolCall,
            EntryRole::ToolResult,
            EntryRole::System,
            EntryRole::Summary,
            EntryRole::Assistant,
        ]
    );
    let list_away: Vec<bool> = body
        .list_entries
        .iter()
        .map(|entry| entry.is_compacted_away)
        .collect();
    assert_eq!(
        list_away,
        [true, true, true, true, true, false, false, false]
    );
    let list_from: Vec<bool> = body
        .list_entries
        .iter()
        .map(|entry| entry.from_program)
        .collect();
    assert_eq!(
        list_from,
        [false, true, false, false, false, false, false, false]
    );
    let call = &body.list_entries[3];
    assert_eq!(
        (call.tool.as_deref(), call.text.as_str()),
        (Some("Bash"), "make release")
    );
    assert_eq!(body.list_entries[4].tool.as_deref(), Some("Bash"));
    assert_eq!(body.list_entries[0].at_ms, Some(1500));
    let wire = serde_json::to_value(&body).unwrap();
    assert_eq!(wire["entries"][1]["fromProgram"], true);
    assert_eq!(wire["entries"][0]["isCompactedAway"], true);
    assert_eq!(wire["entries"][3]["role"], "toolCall");
    assert_eq!(wire["contextTokens"], 1115);
    let end = flow
        .agent_context(
            &AgentQuery {
                point: Point::End,
                job: None,
                limit: None,
            },
            Some(&record),
        )
        .unwrap();
    assert_eq!(end.list_entries.len(), 10);
    assert_eq!(end.model.as_deref(), Some("claude-later"));
    assert_eq!(end.context_tokens, Some(2));
    assert!(end.list_entries[8].from_program);
}

#[test]
fn a_codex_rollout_reads_its_messages_calls_reasoning_compaction_and_token_count() {
    let dir = TempDir::new("codex-transcript");
    let path = dir.path.join("rollout.jsonl");
    let item = |ms: u64, payload: Json| json!({"timestamp": at(ms), "type": "response_item", "payload": payload});
    write_lines(
        &path,
        &[
            json!({"timestamp": at(1000), "type": "session_meta", "payload": {"cwd": "/src"}}),
            json!({"timestamp": at(1000), "type": "turn_context", "payload": {"model": "gpt-5-codex"}}),
            item(
                1100,
                json!({"type": "message", "role": "user",
                "content": [{"type": "input_text", "text": "<environment_context>cwd</environment_context>"}]}),
            ),
            item(
                1200,
                json!({"type": "message", "role": "user",
                "content": [{"type": "input_text", "text": "Cut the release."}]}),
            ),
            item(
                1300,
                json!({"type": "reasoning", "summary": [{"type": "summary_text", "text": "Plan the cut"}]}),
            ),
            item(
                1400,
                json!({"type": "function_call", "name": "shell", "call_id": "c1",
                "arguments": "{\"command\":[\"bash\",\"-lc\",\"make release\"]}"}),
            ),
            item(
                1500,
                json!({"type": "function_call_output", "call_id": "c1",
                "output": "{\"output\":\"built\",\"metadata\":{\"exit_code\":0}}"}),
            ),
            json!({"timestamp": at(1600), "type": "compacted", "payload": {"message": "Summary so far"}}),
            item(
                1700,
                json!({"type": "custom_tool_call", "name": "apply_patch", "call_id": "c2",
                "input": "*** Begin Patch"}),
            ),
            item(
                1800,
                json!({"type": "message", "role": "assistant",
                "content": [{"type": "output_text", "text": "Done."}]}),
            ),
            json!({"timestamp": at(1900), "type": "event_msg", "payload": {"type": "token_count",
                "info": {"last_token_usage": {"input_tokens": 900, "cached_input_tokens": 800, "output_tokens": 50},
                         "total_token_usage": {"total_tokens": 5000}}}}),
            item(
                5000,
                json!({"type": "message", "role": "assistant",
                "content": [{"type": "output_text", "text": "Later."}]}),
            ),
        ],
    );
    let read = Transcript::read(
        AgentHarness::Codex,
        &path,
        Some(2000),
        &["Cut the release.".to_string()],
        100,
    )
    .unwrap();
    assert_eq!(read.total, 8);
    assert_eq!(read.model.as_deref(), Some("gpt-5-codex"));
    assert_eq!(read.context_tokens, Some(950));
    assert_eq!(
        roles(&read.list_entries),
        [
            EntryRole::System,
            EntryRole::User,
            EntryRole::Thinking,
            EntryRole::ToolCall,
            EntryRole::ToolResult,
            EntryRole::Summary,
            EntryRole::ToolCall,
            EntryRole::Assistant,
        ]
    );
    assert!(read.list_entries[1].from_program);
    assert_eq!(read.list_entries[3].text, "make release");
    assert_eq!(read.list_entries[4].text, "built");
    assert_eq!(read.list_entries[4].tool.as_deref(), Some("shell"));
    assert_eq!(read.list_entries[6].tool.as_deref(), Some("apply_patch"));
    let list_away: Vec<bool> = read
        .list_entries
        .iter()
        .map(|entry| entry.is_compacted_away)
        .collect();
    assert_eq!(
        list_away,
        [true, true, true, true, true, false, false, false]
    );
}

#[test]
fn long_texts_are_cut_and_only_the_latest_entries_kept_within_the_budget() {
    let dir = TempDir::new("budget");
    let path = dir.path.join("long.jsonl");
    let list_lines: Vec<Json> = (0..100)
        .map(|index| {
            json!({"type": "assistant", "timestamp": at(1000 + index),
                "message": {"content": [{"type": "text", "text": "é".repeat(5000)}]}})
        })
        .collect();
    write_lines(&path, &list_lines);
    let read = Transcript::read(AgentHarness::Claude, &path, None, &[], 3).unwrap();
    assert_eq!(read.total, 100);
    let list_indices: Vec<usize> = read.list_entries.iter().map(|entry| entry.index).collect();
    assert_eq!(list_indices, [97, 98, 99]);
    assert!(read.list_entries[0].is_truncated);
    assert_eq!(
        read.list_entries[0].text.chars().count(),
        Transcript::TRANSCRIPT_TEXT_MAX
    );
    let run = Driver::on("claude", STEPS);
    let record = AgentRecord {
        harness: Some("claude".to_string()),
        transcript: Some(path.to_string_lossy().into_owned()),
        cwd: Some(dir.path.to_string_lossy().into_owned()),
        config_dir: Some(dir.path.to_string_lossy().into_owned()),
        ..AgentRecord::default()
    };
    let body = DataFlow::new(run.machine.program(), &run.list_log)
        .agent_context(
            &AgentQuery {
                point: Point::End,
                job: None,
                limit: Some(5000),
            },
            Some(&record),
        )
        .unwrap();
    let size = serde_json::to_string(&body).unwrap().chars().count();
    assert!(size < AgentContext::AGENT_BODY_MAX, "{size}");
    assert!(body.omitted > 0);
    assert_eq!(body.omitted + body.list_entries.len(), 100);
    assert_eq!(body.list_entries.last().unwrap().index, 99);
    assert_eq!(body.list_entries[0].index, body.omitted);
}

#[test]
fn claude_codes_memory_and_skills_are_found_from_the_root_down_to_the_working_directory() {
    let dir = TempDir::new("claude-memory");
    let config = dir.path.join("config");
    let top = dir.path.join("top");
    let cwd = top.join("app.v2");
    let write = |path: &Path, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(&config.join("CLAUDE.md"), "user rules");
    write(&top.join("CLAUDE.md"), "top rules");
    write(&cwd.join(".claude/CLAUDE.md"), "app rules");
    write(&cwd.join("CLAUDE.local.md"), "my rules");
    write(&cwd.join(".claude/rules/b.md"), "rule b");
    write(&cwd.join(".claude/rules/a.md"), &"x".repeat(20_000));
    write(&cwd.join(".claude/rules/notes.txt"), "not a rule");
    let auto = config
        .join("projects")
        .join(AgentMemory::project_key(&cwd))
        .join("memory");
    write(&auto.join("alpha.md"), "alpha");
    write(&auto.join("MEMORY.md"), "- [alpha](alpha.md)");
    write(
        &cwd.join(".claude/skills/release/SKILL.md"),
        "---\nname: release\ndescription: \"Cut a release\"\n---\nbody",
    );
    write(&config.join("skills/notes/SKILL.md"), "no front matter");
    assert!(AgentMemory::project_key(&cwd).ends_with("-top-app-v2"));
    let memory = AgentMemory {
        harness: AgentHarness::Claude,
        cwd: cwd.clone(),
        config_dir: config.clone(),
    };
    let list_files: Vec<(String, String)> = memory
        .files(None)
        .into_iter()
        .filter(|file| file.path.starts_with(dir.path.to_string_lossy().as_ref()))
        .map(|file| {
            let name = file
                .path
                .strip_prefix(dir.path.to_string_lossy().as_ref())
                .unwrap()
                .to_string();
            (file.scope, name)
        })
        .collect();
    let auto_dir = format!("/config/projects/{}/memory", AgentMemory::project_key(&cwd));
    assert_eq!(
        list_files,
        [
            ("user".to_string(), "/config/CLAUDE.md".to_string()),
            ("project".to_string(), "/top/CLAUDE.md".to_string()),
            (
                "project".to_string(),
                "/top/app.v2/.claude/CLAUDE.md".to_string()
            ),
            (
                "local".to_string(),
                "/top/app.v2/CLAUDE.local.md".to_string()
            ),
            (
                "rules".to_string(),
                "/top/app.v2/.claude/rules/a.md".to_string()
            ),
            (
                "rules".to_string(),
                "/top/app.v2/.claude/rules/b.md".to_string()
            ),
            ("auto".to_string(), format!("{auto_dir}/MEMORY.md")),
            ("auto".to_string(), format!("{auto_dir}/alpha.md")),
        ]
    );
    let long = memory
        .files(Some(0))
        .into_iter()
        .find(|file| file.path.ends_with("a.md"))
        .unwrap();
    assert!(long.is_truncated && long.changed_after);
    assert_eq!(long.bytes, 20_000);
    assert_eq!(long.text.len(), AgentMemory::MEMORY_TEXT_MAX);
    assert!(
        !memory
            .files(Some(u64::MAX))
            .iter()
            .any(|file| file.changed_after)
    );
    let list_skills: Vec<(String, String)> = memory
        .skills()
        .into_iter()
        .map(|skill| (skill.name, skill.description))
        .collect();
    assert_eq!(
        list_skills,
        [
            ("release".to_string(), "Cut a release".to_string()),
            ("notes".to_string(), String::new()),
        ]
    );
}

#[test]
fn codexs_agents_files_are_found_from_the_git_root_an_override_standing_in() {
    let dir = TempDir::new("codex-memory");
    let config = dir.path.join("codex");
    let root = dir.path.join("repo");
    let cwd = root.join("sub");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(dir.path.join("AGENTS.md"), "above the repo").unwrap();
    std::fs::write(config.join("AGENTS.md"), "user").unwrap();
    std::fs::write(config.join("AGENTS.override.md"), "user override").unwrap();
    std::fs::write(root.join("AGENTS.md"), "repo").unwrap();
    std::fs::write(cwd.join("AGENTS.md"), "sub").unwrap();
    std::fs::write(cwd.join("AGENTS.override.md"), "sub override").unwrap();
    let memory = AgentMemory {
        harness: AgentHarness::Codex,
        cwd,
        config_dir: config,
    };
    let list_files: Vec<(String, String)> = memory
        .files(None)
        .into_iter()
        .map(|file| (file.scope, file.text))
        .collect();
    assert_eq!(
        list_files,
        [
            ("user".to_string(), "user override".to_string()),
            ("project".to_string(), "repo".to_string()),
            ("project".to_string(), "sub override".to_string()),
        ]
    );
}

#[test]
fn codexs_skills_are_found_in_agents_skills_from_the_git_root_down() {
    let dir = TempDir::new("codex-skills");
    let config = dir.path.join("codex");
    let root = dir.path.join("repo");
    let cwd = root.join("sub");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    let skill = |path: PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    skill(
        root.join(".agents/skills/cookbook/SKILL.md"),
        "---\nname: cookbook\ndescription: Follow the cookbook\n---\n",
    );
    skill(cwd.join(".agents/skills/local/SKILL.md"), "no front matter");
    skill(cwd.join(".codex/skills/stale/SKILL.md"), "not read");
    skill(config.join("skills/mine/SKILL.md"), "no front matter");
    let memory = AgentMemory {
        harness: AgentHarness::Codex,
        cwd,
        config_dir: config,
    };
    let list_names: Vec<String> = memory
        .skills()
        .into_iter()
        .map(|skill| skill.name)
        .collect();
    assert_eq!(list_names, ["cookbook", "local", "mine"]);
}

#[test]
fn an_agy_transcript_reads_its_prompts_answers_calls_and_results() {
    let dir = TempDir::new("agy-transcript");
    let path = dir.path.join("transcript_full.jsonl");
    let step = |ms: u64, fields: Json| {
        let mut step = json!({"step_index": 0, "status": "DONE", "created_at": at(ms)});
        step.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        step
    };
    write_lines(
        &path,
        &[
            step(
                1000,
                json!({"source": "USER_EXPLICIT", "type": "USER_INPUT",
                "content": "<USER_REQUEST>\nCut the release.\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nlocal time\n</ADDITIONAL_METADATA>"}),
            ),
            step(
                1100,
                json!({"source": "MODEL", "type": "PLANNER_RESPONSE", "model": "gemini-4-hydrogen-high",
                "input_tokens": 900, "cache_read_tokens": 100, "output_tokens": 50, "thinking": "Plan the cut",
                "tool_calls": [{"name": "run_command", "args": {"CommandLine": "make release", "WaitMsBeforeAsync": 5000}}]}),
            ),
            step(
                1200,
                json!({"source": "MODEL", "type": "RUN_COMMAND", "content": "built"}),
            ),
            step(
                1300,
                json!({"source": "SYSTEM", "type": "SYSTEM_MESSAGE", "content": "A message from your teammate"}),
            ),
            step(
                1400,
                json!({"source": "MODEL", "type": "PLANNER_RESPONSE", "model": "gemini-4-hydrogen-high",
                "input_tokens": 20, "cache_read_tokens": 1000, "output_tokens": 5, "content": "Done."}),
            ),
            step(
                5000,
                json!({"source": "MODEL", "type": "PLANNER_RESPONSE", "content": "Later."}),
            ),
        ],
    );
    let read = Transcript::read(
        AgentHarness::Agy,
        &path,
        Some(2000),
        &["Cut the release.".to_string()],
        100,
    )
    .unwrap();
    assert_eq!(read.total, 6);
    assert_eq!(read.model.as_deref(), Some("gemini-4-hydrogen-high"));
    assert_eq!(read.context_tokens, Some(1025));
    assert_eq!(
        roles(&read.list_entries),
        [
            EntryRole::User,
            EntryRole::Thinking,
            EntryRole::ToolCall,
            EntryRole::ToolResult,
            EntryRole::System,
            EntryRole::Assistant,
        ]
    );
    assert_eq!(read.list_entries[0].text, "Cut the release.");
    assert!(read.list_entries[0].from_program);
    assert_eq!(read.list_entries[2].text, "make release");
    assert_eq!(read.list_entries[2].tool.as_deref(), Some("run_command"));
}

#[test]
fn agys_rules_and_skills_are_found_from_the_git_root_and_its_config() {
    let dir = TempDir::new("agy-memory");
    let config = dir.path.join(".gemini/antigravity-cli");
    let customizations = dir.path.join(".gemini/config");
    let root = dir.path.join("repo");
    let cwd = root.join("sub");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    std::fs::create_dir_all(&customizations).unwrap();
    std::fs::write(dir.path.join("GEMINI.md"), "above the repo").unwrap();
    std::fs::write(customizations.join("GEMINI.md"), "user").unwrap();
    std::fs::write(root.join("AGENTS.md"), "repo agents").unwrap();
    std::fs::write(cwd.join("GEMINI.md"), "sub gemini").unwrap();
    std::fs::write(cwd.join("AGENTS.md"), "sub agents").unwrap();
    let skill = |path: PathBuf| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "no front matter").unwrap();
    };
    skill(root.join(".agents/skills/cookbook/SKILL.md"));
    skill(customizations.join("skills/mine/SKILL.md"));
    skill(config.join("skills/not-read/SKILL.md"));
    let memory = AgentMemory {
        harness: AgentHarness::Agy,
        cwd,
        config_dir: config,
    };
    let list_files: Vec<(String, String)> = memory
        .files(None)
        .into_iter()
        .map(|file| (file.scope, file.text))
        .collect();
    assert_eq!(
        list_files,
        [
            ("user".to_string(), "user".to_string()),
            ("project".to_string(), "repo agents".to_string()),
            ("project".to_string(), "sub gemini".to_string()),
            ("project".to_string(), "sub agents".to_string()),
        ]
    );
    let list_names: Vec<String> = memory
        .skills()
        .into_iter()
        .map(|skill| skill.name)
        .collect();
    assert_eq!(list_names, ["cookbook", "mine"]);
}

#[test]
fn with_no_record_or_transcript_the_body_says_why_and_still_gives_memory() {
    let dir = TempDir::new("no-record");
    let run = Driver::on("claude", STEPS);
    let flow = DataFlow::new(run.machine.program(), &run.list_log);
    let end = AgentQuery {
        point: Point::End,
        job: None,
        limit: None,
    };
    let body = flow.agent_context(&end, None).unwrap();
    assert_eq!(
        body.problem.as_deref(),
        Some("the run's hooks have not said where the agent's transcript is")
    );
    assert!(body.list_entries.is_empty());
    assert_eq!(body.harness.as_deref(), Some("claude"));
    assert_eq!(body.model.as_deref(), Some("claude-test"));
    std::fs::write(dir.path.join("CLAUDE.md"), "project rules").unwrap();
    let record = AgentRecord {
        harness: Some("claude".to_string()),
        transcript: Some(dir.path.join("gone.jsonl").to_string_lossy().into_owned()),
        cwd: Some(dir.path.to_string_lossy().into_owned()),
        config_dir: Some(dir.path.join("config").to_string_lossy().into_owned()),
        ..AgentRecord::default()
    };
    let gone = flow.agent_context(&end, Some(&record)).unwrap();
    assert_eq!(
        gone.problem, None,
        "a transcript not written yet is an agent that has not taken a turn"
    );
    assert!(gone.list_entries.is_empty());
    assert!(gone.transcript.as_deref().unwrap().ends_with("gone.jsonl"));
    assert!(
        gone.list_memory
            .iter()
            .any(|file| file.text == "project rules")
    );
    let no_job = flow.agent_context(
        &AgentQuery {
            job: Some("j9".to_string()),
            ..end
        },
        Some(&record),
    );
    assert_eq!(no_job, Err(FlowError::NoJob("j9".to_string())));
}

#[test]
fn a_record_takes_in_what_later_hooks_say() {
    let mut record = AgentRecord::default();
    let first = AgentRecord {
        harness: Some("claude".to_string()),
        transcript: Some("/t/a.jsonl".to_string()),
        cwd: Some("/src".to_string()),
        ..AgentRecord::default()
    };
    assert!(record.merge(&first));
    assert!(!record.merge(&first));
    let mut later = AgentRecord {
        cwd: Some(String::new()),
        ..AgentRecord::default()
    };
    later
        .map_subagents
        .insert("a1".to_string(), "/t/a1.jsonl".to_string());
    assert!(record.merge(&later));
    assert_eq!(record.cwd.as_deref(), Some("/src"));
    assert_eq!(
        serde_json::to_value(&record).unwrap(),
        json!({"harness": "claude", "transcript": "/t/a.jsonl", "cwd": "/src", "config_dir": null,
               "subagents": {"a1": "/t/a1.jsonl"}})
    );
}
