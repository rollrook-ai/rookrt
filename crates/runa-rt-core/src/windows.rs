use runa_eval::Value;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// A window a program selected: the window host's id for it, its app and its title when it was
/// selected. A `Window` value of the program, as the run keeps it outside a frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    /// The window host's id for it; empty for one an agent named where no host gave ids.
    pub id: String,
    /// Its app, as the Dock names it.
    pub app: String,
    /// Its title when it was selected.
    pub title: String,
}

/// A window an agent picks in answering: by its number in the list it was asked among, from 1, or
/// by its app and title where it was asked among every window on screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowPick {
    /// Its number in the list asked among, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    /// Its app, for a window not in a list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// Its title, for a window not in a list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// What finds windows for a program without the agent: `GetWindows`, `GetWindow` and
/// `StageWindows`. RollRook provides one on the machine it runs on; elsewhere there is none, and a
/// window query raises `Failure("no window host here")`.
pub trait WindowHost {
    /// The windows of an app, front to back.
    ///
    /// # Errors
    ///
    /// Why the host could not say, as the failure raised at the query.
    fn app_windows(&mut self, app: &str) -> Result<Vec<Window>, String>;

    /// The frontmost window of an app whose title contains a text, case-insensitively, or the
    /// frontmost of all with none.
    ///
    /// # Errors
    ///
    /// Why the host could not say.
    fn front_window(&mut self, app: &str, title: Option<&str>) -> Result<Option<Window>, String>;

    /// The windows RollRook's stage manages, in stage order.
    ///
    /// # Errors
    ///
    /// Why the host could not say.
    fn stage_windows(&mut self) -> Result<Vec<Window>, String>;
}

impl Window {
    /// The failure a window query raises where no window host is.
    pub const WINDOW_NO_HOST: &'static str = "no window host here";

    /// The window as a program holds it.
    pub fn to_value(&self) -> Value {
        Value::Window {
            id: self.id.clone(),
            app: self.app.clone(),
            title: self.title.clone(),
        }
    }

    /// The window a program's value is, if it is one.
    pub fn of_value(value: &Value) -> Option<Window> {
        match value {
            Value::Window { id, app, title } => Some(Window {
                id: id.clone(),
                app: app.clone(),
                title: title.clone(),
            }),
            _ => None,
        }
    }

    /// The window as the agent is told it, as runa-eval shows a window.
    pub fn described(&self) -> String {
        format!("the window {} of {}", self.title, self.app)
    }
}

impl WindowPick {
    /// A pick from JSON: a number, the window's in the list asked among; or an object with `app`
    /// and `title`, or `index`.
    pub fn from_json(json: &serde_json::Value) -> Option<WindowPick> {
        match json {
            serde_json::Value::Number(number) => Some(WindowPick {
                index: number
                    .as_u64()
                    .and_then(|index| usize::try_from(index).ok()),
                app: None,
                title: None,
            })
            .filter(|pick| pick.index.is_some()),
            serde_json::Value::Object(_) => serde_json::from_value(json.clone()).ok(),
            _ => None,
        }
    }

    /// The window picked, among a list or, for a pick by app and title, as named.
    ///
    /// # Returns
    ///
    /// The window, or `None` when the pick names none: a number out of the list, or no app.
    pub fn resolve(&self, list_among: Option<&[Window]>) -> Option<Window> {
        match (self.index, list_among) {
            (Some(index), Some(list_among)) => index
                .checked_sub(1)
                .and_then(|at| list_among.get(at))
                .cloned(),
            (Some(_), None) => None,
            (None, _) => self.app.as_ref().map(|app| Window {
                id: String::new(),
                app: app.clone(),
                title: self.title.clone().unwrap_or_default(),
            }),
        }
    }
}

/// Gives back, in order, the windows a run's log recorded its queries found, for a replay or a
/// fork; a query past them finds no host, as one where there was none.
#[derive(Debug, Clone, Default)]
pub struct RecordedWindows {
    list_found: VecDeque<Vec<Window>>,
}

impl RecordedWindows {
    /// A host giving what each query found, in order.
    pub fn new(list_found: Vec<Vec<Window>>) -> RecordedWindows {
        RecordedWindows {
            list_found: list_found.into(),
        }
    }

    fn next(&mut self) -> Result<Vec<Window>, String> {
        self.list_found
            .pop_front()
            .ok_or_else(|| Window::WINDOW_NO_HOST.to_string())
    }
}

impl WindowHost for RecordedWindows {
    fn app_windows(&mut self, _app: &str) -> Result<Vec<Window>, String> {
        self.next()
    }

    fn front_window(&mut self, _app: &str, _title: Option<&str>) -> Result<Option<Window>, String> {
        self.next()
            .map(|list_windows| list_windows.into_iter().next())
    }

    fn stage_windows(&mut self) -> Result<Vec<Window>, String> {
        self.next()
    }
}
