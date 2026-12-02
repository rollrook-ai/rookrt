use crate::agent::AgentHarness;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::Path;

/// What an entry of an agent's conversation is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EntryRole {
    /// A prompt handed to the agent: the user's, or one runa-rt or a hook handed it.
    User,
    /// What the agent said.
    Assistant,
    /// The agent's thinking, as far as its harness keeps it.
    Thinking,
    /// A tool the agent called, with its input in short.
    ToolCall,
    /// What a tool call gave back.
    ToolResult,
    /// What the harness put in the context: hook context, reminders, instructions, a compaction's
    /// mark.
    System,
    /// A compaction's summary, which stands for the conversation before it.
    Summary,
}

/// One entry of an agent's conversation, as its transcript records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEntry {
    /// Its place in the whole conversation, from 0.
    pub index: usize,
    /// When it was written, in milliseconds since the Unix epoch, when the transcript says.
    pub at_ms: Option<u64>,
    /// What it is.
    pub role: EntryRole,
    /// What it says, cut to [`Transcript::TRANSCRIPT_TEXT_MAX`] characters.
    pub text: String,
    /// The tool, for a call or its result.
    pub tool: Option<String>,
    /// Whether the text was cut.
    pub is_truncated: bool,
    /// Whether it is a prompt runa-rt handed the agent: it holds what a `told` event told.
    pub from_program: bool,
    /// Whether it is before the last compaction, so no longer in the context window as itself.
    pub is_compacted_away: bool,
}

/// An agent's transcript read up to a point: the latest entries of its conversation, how many
/// there were in all, and what its last model call says of the model and the context window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Transcript {
    /// The latest entries, in order, at most the limit asked for.
    pub list_entries: Vec<AgentEntry>,
    /// How many entries the conversation had before the point.
    pub total: usize,
    /// The model of the last model call.
    pub model: Option<String>,
    /// The tokens the context window held at the last model call.
    pub context_tokens: Option<u64>,
    list_kept: VecDeque<AgentEntry>,
    limit: usize,
    last_compaction: Option<usize>,
    last_boundary: Option<usize>,
    map_tool_names: BTreeMap<String, String>,
    list_program_texts: Vec<String>,
}

impl Transcript {
    /// How many characters of an entry's text are kept.
    pub const TRANSCRIPT_TEXT_MAX: usize = 4000;
    /// The text of the mark Claude Code writes where it compacted the conversation.
    pub const TRANSCRIPT_COMPACTED: &'static str = "Conversation compacted";
    /// The model Claude Code names on messages it made up itself, not a model's.
    pub const TRANSCRIPT_SYNTHETIC_MODEL: &'static str = "<synthetic>";
    /// How Codex's own context messages, handed in the user's role, begin.
    pub const TRANSCRIPT_CODEX_CONTEXT_PREFIXES: [&'static str; 6] = [
        "<environment_context>",
        "<user_instructions>",
        "<turn_aborted>",
        "<permissions instructions>",
        "# AGENTS.md instructions",
        "<INSTRUCTIONS>",
    ];
    /// The tags Antigravity wraps the user's words in, within a prompt that carries its own metadata.
    pub const TRANSCRIPT_AGY_REQUEST_TAGS: [&'static str; 2] =
        ["<USER_REQUEST>", "</USER_REQUEST>"];

    /// Read a transcript up to a point.
    ///
    /// # Arguments
    ///
    /// * `harness` - the harness that wrote it: Claude Code's jsonl, Codex's rollout or
    ///   Antigravity's steps
    /// * `path` - the transcript
    /// * `cut_ms` - lines with a timestamp after this are left out; `None` reads it all
    /// * `list_program_texts` - what runa-rt told the agent, each prompt and the program's text, to
    ///   mark the entries that hold one
    /// * `limit` - at most this many entries are kept, the latest
    ///
    /// # Errors
    ///
    /// The I/O error when the transcript cannot be opened or read.
    pub fn read(
        harness: AgentHarness,
        path: &Path,
        cut_ms: Option<u64>,
        list_program_texts: &[String],
        limit: usize,
    ) -> std::io::Result<Transcript> {
        let file = std::fs::File::open(path)?;
        let mut reader = BufReader::new(file);
        let mut scan = Transcript {
            limit,
            list_program_texts: list_program_texts.to_vec(),
            ..Transcript::default()
        };
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            if reader.read_until(b'\n', &mut bytes)? == 0 {
                break;
            }
            let Ok(line) = serde_json::from_slice::<Json>(&bytes) else {
                continue;
            };
            let at_ms = line["timestamp"]
                .as_str()
                .or_else(|| line["created_at"].as_str())
                .and_then(Transcript::time_ms);
            if cut_ms.is_some_and(|cut| at_ms.is_some_and(|at| at > cut)) {
                break;
            }
            match harness {
                AgentHarness::Claude => scan.claude_line(&line, at_ms),
                AgentHarness::Codex => scan.codex_line(&line, at_ms),
                AgentHarness::Agy => scan.agy_line(&line, at_ms),
            }
        }
        scan.finish();
        Ok(scan)
    }

    /// The milliseconds since the Unix epoch an ISO 8601 time names: `2026-11-28T10:00:00Z`, with
    /// an optional fraction of a second and an offset (`+08:00`, `-0500`); none is taken as UTC.
    ///
    /// # Returns
    ///
    /// The time, or `None` when it does not read or is before the epoch.
    pub fn time_ms(text: &str) -> Option<u64> {
        let text = text.trim();
        let number = |part: &str| -> Option<i64> {
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            part.parse::<i64>().ok()
        };
        let date = text.get(0..10)?;
        let mut list_date = date.split('-');
        let year = number(list_date.next()?)?;
        let month = number(list_date.next()?)?;
        let day = number(list_date.next()?)?;
        let separator = text.get(10..11)?;
        if separator != "T" && separator != "t" && separator != " " {
            return None;
        }
        let clock = text.get(11..19)?;
        let mut list_clock = clock.split(':');
        let hour = number(list_clock.next()?)?;
        let minute = number(list_clock.next()?)?;
        let second = number(list_clock.next()?)?;
        if !(1..=12).contains(&month)
            || !(1..=31).contains(&day)
            || hour > 23
            || minute > 59
            || second > 60
        {
            return None;
        }
        let mut rest = text.get(19..)?;
        let mut millis = 0;
        if let Some(fraction) = rest.strip_prefix('.').or_else(|| rest.strip_prefix(',')) {
            let digits = fraction
                .bytes()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            let head = fraction.get(0..digits.min(3))?;
            let padded = format!("{head:0<3}");
            millis = number(&padded)?;
            rest = fraction.get(digits..)?;
        }
        let offset_minutes = match rest {
            "" | "Z" | "z" => 0,
            _ => {
                let sign = match rest.get(0..1)? {
                    "+" => 1,
                    "-" => -1,
                    _ => return None,
                };
                let zone = rest.get(1..)?.replace(':', "");
                if zone.len() != 4 {
                    return None;
                }
                sign * (number(zone.get(0..2)?)? * 60 + number(zone.get(2..4)?)?)
            }
        };
        let days = Transcript::days_from_civil(year, month, day);
        let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset_minutes * 60;
        u64::try_from(seconds * 1000 + millis).ok()
    }

    /// Days since 1970-01-01 of a date in the proleptic Gregorian calendar.
    fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
        let year = if month <= 2 { year - 1 } else { year };
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let shifted_month = (month + 9) % 12;
        let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }

    /// A tool call's input in short: its command for a shell, its file for an edit or a read,
    /// else its JSON.
    pub fn call_text(input: &Json) -> String {
        for key in ["command", "cmd", "CommandLine"] {
            match &input[key] {
                Json::String(command) => return command.clone(),
                Json::Array(list_words) => {
                    let list_words: Vec<&str> =
                        list_words.iter().filter_map(Json::as_str).collect();
                    let is_shell_wrapped =
                        list_words.len() == 3 && (list_words[1] == "-lc" || list_words[1] == "-c");
                    return if is_shell_wrapped {
                        list_words[2].to_string()
                    } else {
                        list_words.join(" ")
                    };
                }
                _ => {}
            }
        }
        for key in [
            "file_path",
            "notebook_path",
            "path",
            "TargetFile",
            "Path",
            "AbsolutePath",
        ] {
            if let Some(path) = input[key].as_str() {
                return path.to_string();
            }
        }
        match input {
            Json::String(text) => text.clone(),
            _ => input.to_string(),
        }
    }

    /// A text cut to at most `max` characters, and whether it was cut.
    pub fn cut(text: &str, max: usize) -> (String, bool) {
        match text.char_indices().nth(max) {
            Some((end, _)) => (text[..end].to_string(), true),
            None => (text.to_string(), false),
        }
    }

    /// The text of a message's content: a string, or the text of its parts.
    fn content_text(content: &Json) -> String {
        match content {
            Json::String(text) => text.clone(),
            Json::Array(list_parts) => list_parts
                .iter()
                .filter_map(|part| match part {
                    Json::String(text) => Some(text.clone()),
                    _ => match part["type"].as_str() {
                        Some("image" | "input_image") => Some("[image]".to_string()),
                        _ => part["text"].as_str().map(str::to_string),
                    },
                })
                .collect::<Vec<String>>()
                .join("\n"),
            Json::Null => String::new(),
            _ => content.to_string(),
        }
    }

    fn push(&mut self, role: EntryRole, at_ms: Option<u64>, text: &str, tool: Option<String>) {
        let index = self.total;
        let is_prompt = matches!(role, EntryRole::User | EntryRole::System);
        let from_program = is_prompt
            && self
                .list_program_texts
                .iter()
                .any(|told| !told.trim().is_empty() && text.contains(told.trim()));
        let (text, is_truncated) = Transcript::cut(text, Transcript::TRANSCRIPT_TEXT_MAX);
        self.total += 1;
        if self.limit == 0 {
            return;
        }
        self.list_kept.push_back(AgentEntry {
            index,
            at_ms,
            role,
            text,
            tool,
            is_truncated,
            from_program,
            is_compacted_away: false,
        });
        if self.list_kept.len() > self.limit {
            self.list_kept.pop_front();
        }
    }

    /// Mark the entry just pushed as where the conversation was compacted: the last mark, unless a
    /// summary follows the boundary that came just before it.
    fn mark_compaction(&mut self, is_boundary: bool) {
        let Some(index) = self.total.checked_sub(1) else {
            return;
        };
        let follows_boundary = self
            .last_boundary
            .is_some_and(|boundary| boundary + 1 == index);
        if is_boundary {
            self.last_boundary = Some(index);
        }
        if !follows_boundary || is_boundary {
            self.last_compaction = Some(index);
        }
    }

    fn finish(&mut self) {
        let last_compaction = self.last_compaction;
        self.list_entries = std::mem::take(&mut self.list_kept)
            .into_iter()
            .map(|entry| AgentEntry {
                is_compacted_away: last_compaction.is_some_and(|mark| entry.index < mark),
                ..entry
            })
            .collect();
    }

    fn claude_line(&mut self, line: &Json, at_ms: Option<u64>) {
        match line["type"].as_str() {
            Some("user") => {
                let is_summary = line["isCompactSummary"].as_bool() == Some(true);
                let role = if is_summary {
                    EntryRole::Summary
                } else if line["isMeta"].as_bool() == Some(true) {
                    EntryRole::System
                } else {
                    EntryRole::User
                };
                match &line["message"]["content"] {
                    Json::Array(list_blocks) => {
                        for block in list_blocks {
                            self.claude_user_block(block, role, at_ms);
                        }
                    }
                    content => {
                        let text = Transcript::content_text(content);
                        if !text.is_empty() {
                            self.push(role, at_ms, &text, None);
                        }
                    }
                }
                if is_summary {
                    self.mark_compaction(false);
                }
            }
            Some("assistant") => {
                let message = &line["message"];
                if let Some(model) = message["model"].as_str()
                    && model != Transcript::TRANSCRIPT_SYNTHETIC_MODEL
                {
                    self.model = Some(model.to_string());
                }
                if let Some(usage) = message.get("usage").filter(|usage| usage.is_object()) {
                    let tokens: u64 = [
                        "input_tokens",
                        "cache_creation_input_tokens",
                        "cache_read_input_tokens",
                        "output_tokens",
                    ]
                    .iter()
                    .filter_map(|field| usage[*field].as_u64())
                    .sum();
                    self.context_tokens = Some(tokens);
                }
                match &message["content"] {
                    Json::Array(list_blocks) => {
                        for block in list_blocks {
                            self.claude_assistant_block(block, at_ms);
                        }
                    }
                    content => {
                        let text = Transcript::content_text(content);
                        if !text.is_empty() {
                            self.push(EntryRole::Assistant, at_ms, &text, None);
                        }
                    }
                }
            }
            Some("system") => {
                if line["subtype"].as_str() == Some("compact_boundary") {
                    self.push(
                        EntryRole::System,
                        at_ms,
                        Transcript::TRANSCRIPT_COMPACTED,
                        None,
                    );
                    self.mark_compaction(true);
                } else if let Some(content) = line["content"].as_str()
                    && !content.is_empty()
                {
                    self.push(EntryRole::System, at_ms, content, None);
                }
            }
            Some("summary") => {
                let text = line["summary"].as_str().unwrap_or_default();
                self.push(EntryRole::Summary, at_ms, text, None);
                self.mark_compaction(false);
            }
            Some("attachment") => {
                let attachment = &line["attachment"];
                let kind = attachment["type"].as_str().unwrap_or_default();
                if kind == "queued_command" {
                    let text = Transcript::content_text(&attachment["prompt"]);
                    if !text.is_empty() {
                        self.push(EntryRole::User, at_ms, &text, None);
                    }
                } else if kind.starts_with("hook_") {
                    let text = Transcript::content_text(&attachment["content"]);
                    if !text.is_empty() {
                        self.push(EntryRole::System, at_ms, &text, None);
                    }
                }
            }
            _ => {}
        }
    }

    fn claude_user_block(&mut self, block: &Json, role: EntryRole, at_ms: Option<u64>) {
        match block["type"].as_str() {
            Some("tool_result") => {
                let tool = block["tool_use_id"]
                    .as_str()
                    .and_then(|id| self.map_tool_names.get(id).cloned());
                let text = Transcript::content_text(&block["content"]);
                self.push(EntryRole::ToolResult, at_ms, &text, tool);
            }
            Some("image") => self.push(role, at_ms, "[image]", None),
            Some("document") => self.push(role, at_ms, "[document]", None),
            _ => {
                let text = block["text"].as_str().unwrap_or_default();
                if !text.is_empty() {
                    self.push(role, at_ms, text, None);
                }
            }
        }
    }

    fn claude_assistant_block(&mut self, block: &Json, at_ms: Option<u64>) {
        match block["type"].as_str() {
            Some("thinking") => {
                let text = block["thinking"].as_str().unwrap_or_default();
                if !text.is_empty() {
                    self.push(EntryRole::Thinking, at_ms, text, None);
                }
            }
            Some("redacted_thinking") => self.push(EntryRole::Thinking, at_ms, "[redacted]", None),
            Some("tool_use" | "server_tool_use") => {
                let name = block["name"].as_str().unwrap_or_default().to_string();
                if let Some(id) = block["id"].as_str() {
                    self.map_tool_names.insert(id.to_string(), name.clone());
                }
                let text = Transcript::call_text(&block["input"]);
                self.push(EntryRole::ToolCall, at_ms, &text, Some(name));
            }
            _ => {
                let text = block["text"].as_str().unwrap_or_default();
                if !text.is_empty() {
                    self.push(EntryRole::Assistant, at_ms, text, None);
                }
            }
        }
    }

    /// One of Antigravity's steps: the user's prompt, the model's answer with its thinking and its
    /// tool calls, a message the harness or a hook handed the agent, a compaction's checkpoint, or
    /// what a tool step gave back.
    fn agy_line(&mut self, line: &Json, at_ms: Option<u64>) {
        let content = line["content"].as_str().unwrap_or_default();
        match line["type"].as_str() {
            Some("USER_INPUT") => {
                let text = Transcript::agy_request(content);
                if !text.is_empty() {
                    self.push(EntryRole::User, at_ms, &text, None);
                }
            }
            Some("PLANNER_RESPONSE") => {
                if let Some(model) = line["model"].as_str() {
                    self.model = Some(model.to_string());
                }
                let tokens: u64 = ["input_tokens", "cache_read_tokens", "output_tokens"]
                    .iter()
                    .filter_map(|field| line[*field].as_u64())
                    .sum();
                if tokens > 0 {
                    self.context_tokens = Some(tokens);
                }
                if let Some(thinking) = line["thinking"].as_str().filter(|text| !text.is_empty()) {
                    self.push(EntryRole::Thinking, at_ms, thinking, None);
                }
                if !content.is_empty() {
                    self.push(EntryRole::Assistant, at_ms, content, None);
                }
                for call in line["tool_calls"].as_array().into_iter().flatten() {
                    let name = call["name"].as_str().unwrap_or_default().to_string();
                    let text = Transcript::call_text(&call["args"]);
                    self.push(EntryRole::ToolCall, at_ms, &text, Some(name));
                }
            }
            Some("SYSTEM_MESSAGE" | "EPHEMERAL_MESSAGE") => {
                if !content.is_empty() {
                    self.push(EntryRole::System, at_ms, content, None);
                }
            }
            Some("CHECKPOINT") => {
                self.push(EntryRole::Summary, at_ms, content, None);
                self.mark_compaction(false);
            }
            Some(_) if line["source"].as_str() == Some("MODEL") => {
                let text = Some(content)
                    .filter(|text| !text.is_empty())
                    .or_else(|| line["error"].as_str())
                    .unwrap_or_default();
                if !text.is_empty() {
                    self.push(EntryRole::ToolResult, at_ms, text, None);
                }
            }
            _ => {}
        }
    }

    /// The user's words in an Antigravity prompt: what its request tags hold, else all of it.
    fn agy_request(content: &str) -> String {
        let [open, close] = Transcript::TRANSCRIPT_AGY_REQUEST_TAGS;
        content
            .split_once(open)
            .and_then(|(_, rest)| rest.split_once(close))
            .map_or(content, |(request, _)| request)
            .trim()
            .to_string()
    }

    fn codex_line(&mut self, line: &Json, at_ms: Option<u64>) {
        let payload = &line["payload"];
        match line["type"].as_str() {
            Some("turn_context") => {
                if let Some(model) = payload["model"].as_str() {
                    self.model = Some(model.to_string());
                }
            }
            Some("compacted") => {
                let text = payload["message"].as_str().unwrap_or_default();
                self.push(EntryRole::Summary, at_ms, text, None);
                self.mark_compaction(false);
            }
            Some("event_msg") if payload["type"].as_str() == Some("token_count") => {
                let usage = &payload["info"]["last_token_usage"];
                let input = usage["input_tokens"].as_u64();
                let output = usage["output_tokens"].as_u64();
                if input.is_some() || output.is_some() {
                    self.context_tokens = Some(input.unwrap_or(0) + output.unwrap_or(0));
                }
            }
            Some("response_item") => self.codex_item(payload, at_ms),
            _ => {}
        }
    }

    fn codex_item(&mut self, item: &Json, at_ms: Option<u64>) {
        match item["type"].as_str() {
            Some("message") => {
                let text = Transcript::content_text(&item["content"]);
                if text.is_empty() {
                    return;
                }
                let role = match item["role"].as_str() {
                    Some("assistant") => EntryRole::Assistant,
                    Some("user") => {
                        let trimmed = text.trim_start();
                        let is_context = Transcript::TRANSCRIPT_CODEX_CONTEXT_PREFIXES
                            .iter()
                            .any(|prefix| trimmed.starts_with(prefix));
                        if is_context {
                            EntryRole::System
                        } else {
                            EntryRole::User
                        }
                    }
                    _ => EntryRole::System,
                };
                self.push(role, at_ms, &text, None);
            }
            Some("reasoning") => {
                let mut text = Transcript::content_text(&item["summary"]);
                if text.is_empty() {
                    text = Transcript::content_text(&item["content"]);
                }
                if !text.is_empty() {
                    self.push(EntryRole::Thinking, at_ms, &text, None);
                }
            }
            Some("function_call" | "custom_tool_call") => {
                let name = item["name"].as_str().unwrap_or_default().to_string();
                if let Some(id) = item["call_id"].as_str() {
                    self.map_tool_names.insert(id.to_string(), name.clone());
                }
                let input = match (&item["arguments"], &item["input"]) {
                    (Json::String(arguments), _) => serde_json::from_str::<Json>(arguments)
                        .unwrap_or_else(|_| Json::String(arguments.clone())),
                    (Json::Null, input) => input.clone(),
                    (arguments, _) => arguments.clone(),
                };
                let text = Transcript::call_text(&input);
                self.push(EntryRole::ToolCall, at_ms, &text, Some(name));
            }
            Some("function_call_output" | "custom_tool_call_output") => {
                let tool = item["call_id"]
                    .as_str()
                    .and_then(|id| self.map_tool_names.get(id).cloned());
                let text = match &item["output"] {
                    Json::String(output) => match serde_json::from_str::<Json>(output) {
                        Ok(Json::Object(map_output)) => map_output
                            .get("output")
                            .and_then(Json::as_str)
                            .map_or_else(|| output.clone(), str::to_string),
                        _ => output.clone(),
                    },
                    Json::Object(map_output) => map_output
                        .get("content")
                        .or_else(|| map_output.get("output"))
                        .map(Transcript::content_text)
                        .unwrap_or_default(),
                    output => Transcript::content_text(output),
                };
                self.push(EntryRole::ToolResult, at_ms, &text, tool);
            }
            Some("local_shell_call") => {
                let text = Transcript::call_text(&item["action"]);
                self.push(EntryRole::ToolCall, at_ms, &text, Some("shell".to_string()));
            }
            Some("web_search_call") => {
                let text = item["action"]["query"]
                    .as_str()
                    .map_or_else(|| item["action"].to_string(), str::to_string);
                self.push(
                    EntryRole::ToolCall,
                    at_ms,
                    &text,
                    Some("web_search".to_string()),
                );
            }
            _ => {}
        }
    }
}
