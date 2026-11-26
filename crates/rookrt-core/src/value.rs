use serde::{Deserialize, Serialize};

/// A value a slot holds as a program runs: one of the five kinds RookLang has, or a loop's own
/// bookkeeping, which a program never shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Value {
    /// Text.
    Text {
        /// The text.
        text: String,
    },
    /// A list of text.
    List {
        /// The items.
        #[serde(rename = "items")]
        list_items: Vec<String>,
    },
    /// A yes or no answer.
    Answer {
        /// Whether it is yes.
        yes: bool,
    },
    /// What a command run by `sh` gave.
    Command {
        /// Whether it exited 0.
        ok: bool,
        /// What it printed, its standard output then its standard error.
        out: String,
        /// Its exit status; -1 when it did not exit on its own.
        code: i32,
    },
    /// A job: a task run beside, read through the run's jobs.
    Job {
        /// The job's id.
        job: String,
    },
    /// A `for` loop's cursor over the list it walks.
    Cursor {
        /// The list walked.
        #[serde(rename = "items")]
        list_items: Vec<String>,
        /// The index of the next item.
        next: usize,
    },
    /// A `while` loop's count of the rounds it has begun.
    Counter {
        /// The rounds begun.
        count: u32,
    },
}

/// How a job looks to a program reading it: its result and its error, once it is done.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobView {
    /// The value its task returned, or the subagent's last reply; `None` until it has one.
    pub result: Option<Value>,
    /// Why it failed; empty when it did not.
    pub error: String,
}

impl Value {
    /// Text.
    pub fn text(text: &str) -> Value {
        Value::Text {
            text: text.to_string(),
        }
    }

    /// A value as it shows in text: text itself, a list's items joined by `, `, an answer as `yes`
    /// or `no`, a command result as what it printed, and a job as its result.
    ///
    /// # Arguments
    ///
    /// * `job_of` - how the run sees a job, by its id
    pub fn shown(&self, job_of: &dyn Fn(&str) -> JobView) -> String {
        match self {
            Value::Text { text } => text.clone(),
            Value::List { list_items } => list_items.join(", "),
            Value::Answer { yes } => Value::yes_or_no(*yes).to_string(),
            Value::Command { out, .. } => out.clone(),
            Value::Job { job } => job_of(job)
                .result
                .map(|result| result.shown(job_of))
                .unwrap_or_default(),
            Value::Cursor { .. } | Value::Counter { .. } => String::new(),
        }
    }

    /// Whether a value holds, as a condition tests it: a yes, a command that exited 0, text or a list
    /// that is not empty, a job whose result is not empty.
    pub fn is_truthy(&self, job_of: &dyn Fn(&str) -> JobView) -> bool {
        match self {
            Value::Text { text } => !text.is_empty(),
            Value::List { list_items } => !list_items.is_empty(),
            Value::Answer { yes } => *yes,
            Value::Command { ok, .. } => *ok,
            Value::Job { .. } => !self.shown(job_of).is_empty(),
            Value::Cursor { .. } | Value::Counter { .. } => false,
        }
    }

    /// Whether a value is empty, as `is empty` tests it: text or a list with nothing in it, or any
    /// other value that shows as no text.
    pub fn is_empty(&self, job_of: &dyn Fn(&str) -> JobView) -> bool {
        match self {
            Value::List { list_items } => list_items.is_empty(),
            _ => self.shown(job_of).is_empty(),
        }
    }

    /// Whether a value contains a text: one of a list's items does, or the value's text does.
    pub fn contains(&self, needle: &str, job_of: &dyn Fn(&str) -> JobView) -> bool {
        match self {
            Value::List { list_items } => list_items.iter().any(|item| item.contains(needle)),
            _ => self.shown(job_of).contains(needle),
        }
    }

    /// What kind of value this is, as an error names it.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Value::Text { .. } => "text",
            Value::List { .. } => "a list",
            Value::Answer { .. } => "an answer",
            Value::Command { .. } => "a command result",
            Value::Job { .. } => "a job",
            Value::Cursor { .. } => "a loop's cursor",
            Value::Counter { .. } => "a loop's counter",
        }
    }

    /// A value from JSON a person or the debugger gives: a string is text, an array of strings a
    /// list, `true` or `false` an answer, an object with `ok`, `out` and `code` a command result;
    /// anything else is kept as its JSON text.
    pub fn from_json(json: &serde_json::Value) -> Value {
        match json {
            serde_json::Value::String(text) => Value::text(text),
            serde_json::Value::Bool(yes) => Value::Answer { yes: *yes },
            serde_json::Value::Array(list_json) => Value::List {
                list_items: list_json
                    .iter()
                    .map(|item| match item {
                        serde_json::Value::String(text) => text.clone(),
                        other => other.to_string(),
                    })
                    .collect(),
            },
            serde_json::Value::Object(map_fields) => {
                let ok = map_fields.get("ok").and_then(serde_json::Value::as_bool);
                let out = map_fields.get("out").and_then(serde_json::Value::as_str);
                let code = map_fields
                    .get("code")
                    .and_then(serde_json::Value::as_i64)
                    .and_then(|code| i32::try_from(code).ok());
                match (ok, out, code) {
                    (Some(ok), Some(out), Some(code)) => Value::Command {
                        ok,
                        out: out.to_string(),
                        code,
                    },
                    _ => Value::text(&json.to_string()),
                }
            }
            serde_json::Value::Null | serde_json::Value::Number(_) => {
                Value::text(&json.to_string())
            }
        }
    }

    /// `yes` or `no`.
    pub fn yes_or_no(yes: bool) -> &'static str {
        if yes { "yes" } else { "no" }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_jobs(_: &str) -> JobView {
        JobView::default()
    }

    fn done_job(_: &str) -> JobView {
        JobView {
            result: Some(Value::text("all pass")),
            error: String::new(),
        }
    }

    #[test]
    fn values_show_as_the_language_says() {
        assert_eq!(Value::text("a").shown(&no_jobs), "a");
        let list = Value::List {
            list_items: vec!["a".to_string(), "b".to_string()],
        };
        assert_eq!(list.shown(&no_jobs), "a, b");
        assert_eq!(Value::Answer { yes: false }.shown(&no_jobs), "no");
        let command = Value::Command {
            ok: false,
            out: "boom".to_string(),
            code: 2,
        };
        assert_eq!(command.shown(&no_jobs), "boom");
        let job = Value::Job {
            job: "j1".to_string(),
        };
        assert_eq!(job.shown(&no_jobs), "");
        assert_eq!(job.shown(&done_job), "all pass");
        assert_eq!(Value::Counter { count: 3 }.shown(&no_jobs), "");
    }

    #[test]
    fn truth_emptiness_and_containment_follow_the_kind() {
        assert!(Value::text("x").is_truthy(&no_jobs));
        assert!(!Value::text("").is_truthy(&no_jobs));
        assert!(Value::Answer { yes: true }.is_truthy(&no_jobs));
        let failed = Value::Command {
            ok: false,
            out: "x".to_string(),
            code: 1,
        };
        assert!(!failed.is_truthy(&no_jobs));
        let job = Value::Job {
            job: "j1".to_string(),
        };
        assert!(!job.is_truthy(&no_jobs));
        assert!(job.is_truthy(&done_job));
        let list = Value::List {
            list_items: vec!["api".to_string(), "web".to_string()],
        };
        assert!(list.contains("we", &no_jobs));
        assert!(!list.contains("api, web", &no_jobs));
        assert!(Value::List { list_items: vec![] }.is_empty(&no_jobs));
        assert!(Value::text("").is_empty(&no_jobs));
    }

    #[test]
    fn json_reads_as_the_debugger_gives_it() {
        assert_eq!(
            Value::from_json(&serde_json::json!("2.4.1")),
            Value::text("2.4.1")
        );
        assert_eq!(
            Value::from_json(&serde_json::json!(true)),
            Value::Answer { yes: true }
        );
        assert_eq!(
            Value::from_json(&serde_json::json!(["a", 1])),
            Value::List {
                list_items: vec!["a".to_string(), "1".to_string()]
            }
        );
        assert_eq!(
            Value::from_json(&serde_json::json!({"ok": true, "out": "x", "code": 0})),
            Value::Command {
                ok: true,
                out: "x".to_string(),
                code: 0
            }
        );
        assert_eq!(Value::from_json(&serde_json::json!(7)), Value::text("7"));
    }
}
