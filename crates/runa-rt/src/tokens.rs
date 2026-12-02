use crate::cli::Harness;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Where a run's token count stands in its session's transcript: the transcript, how far into it the
/// count has read, and, for Codex, the session's running total there.
pub struct TokenMeter {
    transcript: String,
    offset: u64,
    codex_total: Option<u64>,
    is_new: bool,
}

impl TokenMeter {
    /// The meter's file, in the run's directory.
    pub const METER_FILE: &'static str = "tokens.json";
    /// How much of a transcript one `Stop` reads at most, from where the last left off.
    pub const METER_READ_MAX_BYTES: u64 = 64 * 1024 * 1024;
    /// How much of a Codex transcript's end is read for its running total when the meter starts.
    pub const METER_TAIL_BYTES: u64 = 4 * 1024 * 1024;

    /// The meter kept for a run, or a new one when none is kept or it read another transcript.
    pub fn load(path: &Path, transcript: &str) -> TokenMeter {
        let kept = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Json>(&text).ok())
            .filter(|kept| kept["transcript"].as_str() == Some(transcript));
        match kept {
            Some(kept) => TokenMeter {
                transcript: transcript.to_string(),
                offset: kept["offset"].as_u64().unwrap_or(0),
                codex_total: kept["codex_total"].as_u64(),
                is_new: false,
            },
            None => TokenMeter {
                transcript: transcript.to_string(),
                offset: 0,
                codex_total: None,
                is_new: true,
            },
        }
    }

    /// Whether the meter has not read its transcript yet.
    pub fn is_new(&self) -> bool {
        self.is_new
    }

    /// Start counting from the transcript's end as it is now.
    pub fn start_at_end(&mut self, harness: Harness, transcript: &Path) {
        let length = std::fs::metadata(transcript).map_or(0, |metadata| metadata.len());
        self.offset = length;
        if harness == Harness::Codex {
            let start = length.saturating_sub(TokenMeter::METER_TAIL_BYTES);
            let tail = TokenMeter::read_range(transcript, start, length);
            self.codex_total = TokenMeter::codex_total_in(&String::from_utf8_lossy(&tail));
        }
        self.is_new = false;
    }

    /// The tokens used since the meter last read, the meter moved on to the transcript's last whole
    /// line.
    ///
    /// # Returns
    ///
    /// The count, or `None` when the new part of the transcript says nothing of tokens.
    pub fn read_on(&mut self, harness: Harness, transcript: &Path) -> Option<u64> {
        let length = std::fs::metadata(transcript).map_or(0, |metadata| metadata.len());
        if length < self.offset {
            self.offset = 0;
        }
        let end = length.min(self.offset + TokenMeter::METER_READ_MAX_BYTES);
        let bytes = TokenMeter::read_range(transcript, self.offset, end);
        let whole = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1);
        self.offset += u64::try_from(whole).unwrap_or(0);
        let text = String::from_utf8_lossy(&bytes[..whole]);
        match harness {
            Harness::Claude => TokenMeter::claude_tokens_in(&text),
            Harness::Codex => {
                let total = TokenMeter::codex_total_in(&text)?;
                let used = total.saturating_sub(self.codex_total.unwrap_or(0));
                self.codex_total = Some(total);
                Some(used)
            }
            Harness::Agy => TokenMeter::agy_tokens_in(&text),
        }
    }

    /// Keep the meter; false when it could not be written.
    pub fn save(&self, path: &Path) -> bool {
        let kept = json!({
            "transcript": self.transcript,
            "offset": self.offset,
            "codex_total": self.codex_total,
        });
        std::fs::write(path, kept.to_string()).is_ok()
    }

    /// The tokens Claude Code's assistant messages in a stretch of transcript used: input, cache
    /// writes and reads, and output, each message once however many lines it is written over.
    fn claude_tokens_in(text: &str) -> Option<u64> {
        let mut map_by_message: BTreeMap<String, u64> = BTreeMap::new();
        for (index, line) in text.lines().enumerate() {
            let Ok(entry) = serde_json::from_str::<Json>(line) else {
                continue;
            };
            let Some(usage) = entry["message"].get("usage") else {
                continue;
            };
            if entry["type"].as_str() != Some("assistant") {
                continue;
            }
            let used: u64 = [
                "input_tokens",
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
                "output_tokens",
            ]
            .iter()
            .filter_map(|field| usage[*field].as_u64())
            .sum();
            let message_id = entry["message"]["id"]
                .as_str()
                .map_or_else(|| format!("line {index}"), str::to_string);
            map_by_message.insert(message_id, used);
        }
        if map_by_message.is_empty() {
            None
        } else {
            Some(map_by_message.values().sum())
        }
    }

    /// The tokens Antigravity's model calls in a stretch of transcript used: each answer step's
    /// input, cache reads and output.
    fn agy_tokens_in(text: &str) -> Option<u64> {
        let list_used: Vec<u64> = text
            .lines()
            .filter_map(|line| serde_json::from_str::<Json>(line).ok())
            .filter(|step| step["type"].as_str() == Some("PLANNER_RESPONSE"))
            .map(|step| {
                ["input_tokens", "cache_read_tokens", "output_tokens"]
                    .iter()
                    .filter_map(|field| step[*field].as_u64())
                    .sum()
            })
            .collect();
        if list_used.is_empty() {
            None
        } else {
            Some(list_used.iter().sum())
        }
    }

    /// The session's running total in the last of Codex's token counts in a stretch of transcript.
    fn codex_total_in(text: &str) -> Option<u64> {
        text.lines()
            .rev()
            .filter_map(|line| serde_json::from_str::<Json>(line).ok())
            .filter(|entry| entry["payload"]["type"].as_str() == Some("token_count"))
            .filter_map(|entry| {
                entry["payload"]["info"]["total_token_usage"]["total_tokens"].as_u64()
            })
            .next()
    }

    fn read_range(path: &Path, start: u64, end: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        let Ok(mut file) = std::fs::File::open(path) else {
            return bytes;
        };
        if file.seek(SeekFrom::Start(start)).is_err() {
            return bytes;
        }
        // A transcript that cannot be read counts no tokens; the turn still ends.
        let _ = file.take(end.saturating_sub(start)).read_to_end(&mut bytes);
        bytes
    }
}
