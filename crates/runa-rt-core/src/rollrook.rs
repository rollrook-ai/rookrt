use crate::windows::{Window, WindowHost};
use runa_bin::{Constant, RollRookCall};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::time::Duration;

/// Which run of which cookbook makes a call to RollRook, and from which line, as RollRook's
/// `ProgramSender` is written; RollRook shows it beside a question or a notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollRookSender {
    /// The run's id.
    #[serde(rename = "runId")]
    pub run_id: String,
    /// The cookbook the run runs.
    pub cookbook: String,
    /// The line of the call, from 1; `None` where the source map has none.
    pub line: Option<usize>,
}

/// A call of a program to RollRook, its arguments read: what a `rollrook` instruction asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollRookRequest {
    /// `Notify`: post a notification.
    Notify {
        /// Its title.
        title: String,
        /// Its text; empty for none.
        body: String,
        /// `info`, `warning` or `error`.
        level: String,
    },
    /// `AskUser`: ask the user, and wait for the answer.
    AskUser {
        /// The question.
        question: String,
        /// The answers the user picks among; `None` for an answer in their own words.
        list_choices: Option<Vec<String>>,
    },
    /// `ListEvents`: the events from the start of today for some days.
    ListEvents {
        /// How many days, from 1.
        days: i64,
    },
    /// `ListMail`: the messages, newest first.
    ListMail {
        /// Text the subject, the sender or the opening holds; `None` for any.
        query: Option<String>,
        /// The most messages given.
        limit: i64,
        /// Whether only unread messages are given.
        is_unread_only: bool,
    },
    /// `ReadMail`: one message whole.
    ReadMail {
        /// The message's id, as a `ListMail` record gives it.
        id: i64,
    },
}

/// What answers a program's calls to RollRook: RollRook on this Mac, or, for a replay or a fork,
/// what the run's log recorded. Where there is none, a call raises
/// `Failure("no RollRook here")`.
pub trait RollRookHost {
    /// Make a call and give its answer as the program holds it: `None` for `Notify`, a `str` for
    /// `AskUser`, a `list` of `dict[str, str]` for `ListEvents` and `ListMail`, a
    /// `dict[str, str]` for `ReadMail`.
    ///
    /// # Errors
    ///
    /// Why RollRook did not answer, or what it refused, as the failure raised at the call.
    fn call(
        &mut self,
        sender: &RollRookSender,
        request: &RollRookRequest,
    ) -> Result<Constant, String>;
}

/// RollRook on this Mac, asked over its control socket, one connection a request: the window host
/// of `GetWindows`, `GetWindow` and `StageWindows`, and the host of the calls of `rollrook`. A
/// request while RollRook is not running finds no host.
#[derive(Debug, Clone)]
pub struct RollRookClient {
    socket: PathBuf,
}

/// Gives back, in order, the answers a run's log recorded its calls to RollRook had, for a replay
/// or a fork; a call past them finds no RollRook, as one where there was none.
#[derive(Debug, Clone, Default)]
pub struct RecordedRollRook {
    list_answers: VecDeque<Result<Constant, String>>,
}

impl RollRookRequest {
    /// The most days `ListEvents` reads.
    pub const ROLLROOK_EVENT_DAYS_MAX: i64 = 366;
    /// The most messages `ListMail` gives, as RollRook's search gives at most.
    pub const ROLLROOK_MAIL_LIMIT_MAX: i64 = 200;

    /// The function of `rollrook` the request is a call of.
    pub fn call(&self) -> RollRookCall {
        match self {
            RollRookRequest::Notify { .. } => RollRookCall::Notify,
            RollRookRequest::AskUser { .. } => RollRookCall::AskUser,
            RollRookRequest::ListEvents { .. } => RollRookCall::ListEvents,
            RollRookRequest::ListMail { .. } => RollRookCall::ListMail,
            RollRookRequest::ReadMail { .. } => RollRookCall::ReadMail,
        }
    }

    /// The request as RollRook's `ControlRequest` is written, one JSON line.
    pub fn to_json(&self, sender: &RollRookSender) -> serde_json::Value {
        match self {
            RollRookRequest::Notify { title, body, level } => serde_json::json!({
                "programNotify": { "notification": {
                    "sender": sender, "title": title, "body": body, "level": level,
                } }
            }),
            RollRookRequest::AskUser {
                question,
                list_choices,
            } => serde_json::json!({
                "programAskUser": { "question": {
                    "sender": sender, "text": question, "listChoices": list_choices,
                } }
            }),
            RollRookRequest::ListEvents { days } => serde_json::json!({
                "programMail": { "sender": sender, "query": { "events": { "days": days } } }
            }),
            RollRookRequest::ListMail {
                query,
                limit,
                is_unread_only,
            } => serde_json::json!({
                "programMail": { "sender": sender, "query": { "search": {
                    "text": query, "limit": limit, "isUnreadOnly": is_unread_only,
                } } }
            }),
            RollRookRequest::ReadMail { id } => serde_json::json!({
                "programMail": { "sender": sender, "query": { "message": { "id": id } } }
            }),
        }
    }

    /// The program's value of RollRook's answer to the request, or why it gave none: its
    /// `failure`, or an answer of another shape than the request takes.
    ///
    /// # Errors
    ///
    /// The failure's message, or what was wrong with the answer.
    pub fn read_answer(&self, answer: &serde_json::Value) -> Result<Constant, String> {
        if let Some(message) = answer["failure"]["message"].as_str() {
            return Err(message.to_string());
        }
        let unexpected = || format!("RollRook answered {} with {answer}", self.call().as_str());
        match self {
            RollRookRequest::Notify { .. } => answer
                .get("done")
                .map(|_| Constant::None)
                .ok_or_else(unexpected),
            RollRookRequest::AskUser { .. } => answer["userAnswer"]["text"]
                .as_str()
                .map(Constant::str)
                .ok_or_else(unexpected),
            RollRookRequest::ListEvents { .. }
            | RollRookRequest::ListMail { .. }
            | RollRookRequest::ReadMail { .. } => {
                let list_records = answer["programRecords"]["listRecords"]
                    .as_array()
                    .ok_or_else(unexpected)?;
                let mut list_items = Vec::new();
                for record in list_records {
                    let map_fields: BTreeMap<String, String> =
                        serde_json::from_value(record.clone()).map_err(|_| unexpected())?;
                    list_items.push(Constant::Dict {
                        list_entries: map_fields
                            .into_iter()
                            .map(|(key, value)| (Constant::str(key), Constant::str(value)))
                            .collect(),
                    });
                }
                if matches!(self, RollRookRequest::ReadMail { .. }) {
                    return list_items.into_iter().next().ok_or_else(unexpected);
                }
                Ok(Constant::List { list_items })
            }
        }
    }
}

impl RollRookClient {
    /// The variable naming another socket to ask, for tests; it predates the calls of `rollrook`,
    /// whose requests go to the same socket.
    pub const ROLLROOK_SOCKET_ENV: &'static str = "RUNA_RT_WINDOW_SOCKET";
    /// Where RollRook listens, under the user's home.
    pub const ROLLROOK_SOCKET_PATH: &'static str =
        "Library/Application Support/RollRook/control.sock";
    /// The longest a window query waits for RollRook's answer.
    pub const ROLLROOK_WINDOWS_TIMEOUT: Duration = Duration::from_secs(5);
    /// The longest a notification or a read of mail or calendars waits for RollRook's answer.
    pub const ROLLROOK_CALL_TIMEOUT: Duration = Duration::from_secs(60);
    /// The failure a call to RollRook raises where RollRook is not.
    pub const ROLLROOK_NO_HOST: &'static str = "no RollRook here";

    /// RollRook listening on a socket.
    pub fn at(socket: PathBuf) -> RollRookClient {
        RollRookClient { socket }
    }

    /// RollRook, where its socket is: the one the variable names, else RollRook's own.
    pub fn find() -> Option<RollRookClient> {
        let socket = match std::env::var_os(RollRookClient::ROLLROOK_SOCKET_ENV) {
            Some(path) => PathBuf::from(path),
            None => {
                PathBuf::from(std::env::var_os("HOME")?).join(RollRookClient::ROLLROOK_SOCKET_PATH)
            }
        };
        socket.exists().then_some(RollRookClient { socket })
    }

    /// Send one request and read RollRook's one-line answer, waiting at most `timeout` for it, or
    /// as long as RollRook takes with none.
    ///
    /// # Errors
    ///
    /// `no_host` when RollRook is not listening, else why the exchange broke off.
    #[cfg(unix)]
    fn exchange(
        &self,
        request: &serde_json::Value,
        timeout: Option<Duration>,
        no_host: &str,
    ) -> Result<serde_json::Value, String> {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;
        let mut stream = UnixStream::connect(&self.socket).map_err(|_| no_host.to_string())?;
        stream
            .set_read_timeout(timeout)
            .and_then(|()| stream.set_write_timeout(Some(RollRookClient::ROLLROOK_WINDOWS_TIMEOUT)))
            .map_err(|error| format!("RollRook: {error}"))?;
        writeln!(stream, "{request}").map_err(|error| format!("RollRook: {error}"))?;
        let mut line = String::new();
        BufReader::new(&stream)
            .read_line(&mut line)
            .map_err(|error| format!("RollRook did not answer: {error}"))?;
        if line.trim().is_empty() {
            return Err("RollRook closed the connection without an answer".to_string());
        }
        serde_json::from_str(line.trim())
            .map_err(|error| format!("RollRook answered what is not JSON: {error}"))
    }

    #[cfg(not(unix))]
    fn exchange(
        &self,
        _request: &serde_json::Value,
        _timeout: Option<Duration>,
        no_host: &str,
    ) -> Result<serde_json::Value, String> {
        Err(no_host.to_string())
    }

    /// Ask RollRook one window query, as its `ControlRequest.windows` is written, and read the
    /// windows it found.
    fn windows(&self, query: serde_json::Value) -> Result<Vec<Window>, String> {
        let answer = self.exchange(
            &serde_json::json!({ "windows": { "query": query } }),
            Some(RollRookClient::ROLLROOK_WINDOWS_TIMEOUT),
            Window::WINDOW_NO_HOST,
        )?;
        RollRookClient::read_windows(&answer)
    }

    /// The windows in RollRook's answer to a window query, or why it found none.
    ///
    /// # Errors
    ///
    /// The failure's message, or that the answer holds no windows.
    pub fn read_windows(answer: &serde_json::Value) -> Result<Vec<Window>, String> {
        if let Some(message) = answer["failure"]["message"].as_str() {
            return Err(message.to_string());
        }
        let list_windows = answer["windows"]["listWindows"]
            .as_array()
            .ok_or_else(|| "the window host answered no windows".to_string())?;
        Ok(list_windows
            .iter()
            .map(|window| Window {
                id: window["id"].as_str().unwrap_or_default().to_string(),
                app: window["app"].as_str().unwrap_or_default().to_string(),
                title: window["title"].as_str().unwrap_or_default().to_string(),
            })
            .collect())
    }
}

impl WindowHost for RollRookClient {
    fn app_windows(&mut self, app: &str) -> Result<Vec<Window>, String> {
        self.windows(serde_json::json!({ "app": { "name": app } }))
    }

    fn front_window(&mut self, app: &str, title: Option<&str>) -> Result<Option<Window>, String> {
        self.windows(serde_json::json!({ "front": { "app": app, "title": title } }))
            .map(|list_windows| list_windows.into_iter().next())
    }

    fn stage_windows(&mut self) -> Result<Vec<Window>, String> {
        self.windows(serde_json::json!({ "stage": {} }))
    }
}

impl RollRookHost for RollRookClient {
    fn call(
        &mut self,
        sender: &RollRookSender,
        request: &RollRookRequest,
    ) -> Result<Constant, String> {
        let timeout = match request {
            RollRookRequest::AskUser { .. } => None,
            _ => Some(RollRookClient::ROLLROOK_CALL_TIMEOUT),
        };
        let answer = self.exchange(
            &request.to_json(sender),
            timeout,
            RollRookClient::ROLLROOK_NO_HOST,
        )?;
        request.read_answer(&answer)
    }
}

impl RecordedRollRook {
    /// A host giving these answers, in order.
    pub fn new(list_answers: Vec<Result<Constant, String>>) -> RecordedRollRook {
        RecordedRollRook {
            list_answers: list_answers.into(),
        }
    }
}

impl RollRookHost for RecordedRollRook {
    fn call(
        &mut self,
        _sender: &RollRookSender,
        _request: &RollRookRequest,
    ) -> Result<Constant, String> {
        self.list_answers
            .pop_front()
            .unwrap_or_else(|| Err(RollRookClient::ROLLROOK_NO_HOST.to_string()))
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    /// A fake RollRook on a socket of its own: answers each connection's one request with the
    /// next line given, and gives back the requests it read.
    fn fake_rollrook(
        name: &str,
        list_answers: Vec<&'static str>,
    ) -> (PathBuf, std::thread::JoinHandle<Vec<serde_json::Value>>) {
        let dir = std::env::temp_dir().join(format!("runa-rt-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("c.sock");
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let mut list_requests = Vec::new();
            for answer in list_answers {
                let (stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                list_requests.push(serde_json::from_str(&line).unwrap());
                let mut stream = stream;
                writeln!(stream, "{answer}").unwrap();
            }
            list_requests
        });
        (socket, server)
    }

    fn sender() -> RollRookSender {
        RollRookSender {
            run_id: "r1".to_string(),
            cookbook: "inbox".to_string(),
            line: Some(7),
        }
    }

    #[test]
    fn rollrooks_window_host_asks_over_its_socket_and_reads_the_windows_found() {
        let (socket, server) = fake_rollrook(
            "windows",
            vec![r#"{"windows":{"listWindows":[{"id":"7","app":"Safari","title":"Docs"}]}}"#],
        );
        let mut host = RollRookClient::at(socket.clone());
        let found = host.app_windows("Safari").unwrap();
        assert_eq!(
            found,
            vec![Window {
                id: "7".to_string(),
                app: "Safari".to_string(),
                title: "Docs".to_string(),
            }]
        );
        assert_eq!(
            server.join().unwrap(),
            vec![serde_json::json!({"windows": {"query": {"app": {"name": "Safari"}}}})]
        );
        std::fs::remove_file(&socket).unwrap();
        assert_eq!(
            host.stage_windows(),
            Err(Window::WINDOW_NO_HOST.to_string())
        );
        assert_eq!(
            RollRookClient::read_windows(&serde_json::json!({"failure": {"message": "no stage"}})),
            Err("no stage".to_string())
        );
    }

    #[test]
    fn each_call_is_written_as_rollrooks_control_requests_and_its_answer_read_as_a_value() {
        let (socket, server) = fake_rollrook(
            "calls",
            vec![
                r#"{"done":{}}"#,
                r#"{"userAnswer":{"text":"Short"}}"#,
                r#"{"programRecords":{"listRecords":[{"title":"Standup","start":"2026-12-02T09:30:00+08:00"}]}}"#,
                r#"{"programRecords":{"listRecords":[{"id":"42","subject":"Invoice"}]}}"#,
                r#"{"failure":{"message":"the user declined to answer"}}"#,
            ],
        );
        let mut host = RollRookClient::at(socket.clone());
        let notify = RollRookRequest::Notify {
            title: "Done".to_string(),
            body: String::new(),
            level: "info".to_string(),
        };
        assert_eq!(host.call(&sender(), &notify), Ok(Constant::None));
        let ask = RollRookRequest::AskUser {
            question: "Which?".to_string(),
            list_choices: Some(vec!["Short".to_string(), "Long".to_string()]),
        };
        assert_eq!(host.call(&sender(), &ask), Ok(Constant::str("Short")));
        let events = host
            .call(&sender(), &RollRookRequest::ListEvents { days: 1 })
            .unwrap();
        assert_eq!(
            events,
            Constant::List {
                list_items: vec![Constant::Dict {
                    list_entries: vec![
                        (
                            Constant::str("start"),
                            Constant::str("2026-12-02T09:30:00+08:00")
                        ),
                        (Constant::str("title"), Constant::str("Standup")),
                    ],
                }],
            }
        );
        let message = host
            .call(&sender(), &RollRookRequest::ReadMail { id: 42 })
            .unwrap();
        assert!(matches!(message, Constant::Dict { .. }));
        assert_eq!(
            host.call(&sender(), &ask),
            Err("the user declined to answer".to_string())
        );
        let list_requests = server.join().unwrap();
        assert_eq!(
            list_requests[0],
            serde_json::json!({"programNotify": {"notification": {
                "sender": {"runId": "r1", "cookbook": "inbox", "line": 7},
                "title": "Done", "body": "", "level": "info",
            }}})
        );
        assert_eq!(
            list_requests[1]["programAskUser"]["question"]["listChoices"],
            serde_json::json!(["Short", "Long"])
        );
        assert_eq!(
            list_requests[2]["programMail"]["query"],
            serde_json::json!({"events": {"days": 1}})
        );
        assert_eq!(
            list_requests[3]["programMail"]["query"],
            serde_json::json!({"message": {"id": 42}})
        );
        std::fs::remove_file(&socket).unwrap();
        assert_eq!(
            host.call(&sender(), &notify),
            Err(RollRookClient::ROLLROOK_NO_HOST.to_string())
        );
    }

    #[test]
    fn a_search_carries_its_text_limit_and_unread_flag() {
        let request = RollRookRequest::ListMail {
            query: None,
            limit: 20,
            is_unread_only: true,
        };
        assert_eq!(
            request.to_json(&sender())["programMail"]["query"],
            serde_json::json!({"search": {"text": null, "limit": 20, "isUnreadOnly": true}})
        );
        assert!(
            request
                .read_answer(&serde_json::json!({"done": {}}))
                .is_err()
        );
    }

    #[test]
    fn recorded_answers_come_back_in_order_then_no_rollrook() {
        let mut host = RecordedRollRook::new(vec![
            Ok(Constant::str("a")),
            Err("the user declined to answer".to_string()),
        ]);
        let ask = RollRookRequest::AskUser {
            question: "q".to_string(),
            list_choices: None,
        };
        assert_eq!(host.call(&sender(), &ask), Ok(Constant::str("a")));
        assert!(host.call(&sender(), &ask).is_err());
        assert_eq!(
            host.call(&sender(), &ask),
            Err(RollRookClient::ROLLROOK_NO_HOST.to_string())
        );
    }
}
