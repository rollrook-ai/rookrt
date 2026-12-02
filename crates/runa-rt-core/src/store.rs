use crate::agent::AgentRecord;
use crate::event::Event;
use crate::machine::Machine;
use crate::replay::{Replay, ReplayError};
use crate::state::RunState;
use runa_bin::{RunaBin, RunaBinError};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Where runs are kept: under a state directory, a directory per run holding its program, its event
/// log, its latest snapshot and its lock, and a file per session naming the run it drives.
#[derive(Debug, Clone)]
pub struct RunStore {
    root: PathBuf,
}

/// A run opened from the store, held under its lock until it is dropped.
#[derive(Debug)]
pub struct OpenRun {
    /// The run, rebuilt from its snapshot and the log past it.
    pub machine: Machine,
    /// Every event of its log, as read when it was opened, then as committed.
    pub list_log: Vec<Event>,
    dir: PathBuf,
    _lock: File,
}

/// Why the store could not do what it was asked.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// A file could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// A file holds JSON that does not read.
    #[error("{path}: {source}")]
    Json {
        /// The file.
        path: PathBuf,
        /// Why.
        #[source]
        source: serde_json::Error,
    },
    /// A run's program does not read.
    #[error("{path}: {source}")]
    RunaBin {
        /// The file.
        path: PathBuf,
        /// Why.
        #[source]
        source: RunaBinError,
    },
    /// No run of that id is kept.
    #[error("no run {run_id} is kept here")]
    NoRun {
        /// The id.
        run_id: String,
    },
    /// The run's log does not replay to itself.
    #[error("run {run_id} does not replay: {source}")]
    Replay {
        /// The run.
        run_id: String,
        /// Why.
        #[source]
        source: ReplayError,
    },
}

impl RunStore {
    /// The program file in a run's directory.
    pub const STORE_PROGRAM_FILE: &'static str = "program.runabin";
    /// The event log in a run's directory.
    pub const STORE_LOG_FILE: &'static str = "events.jsonl";
    /// The snapshot in a run's directory.
    pub const STORE_STATE_FILE: &'static str = "state.json";
    /// The lock file in a run's directory.
    pub const STORE_LOCK_FILE: &'static str = "lock";
    /// Where a run's agent keeps its transcript, in its directory, as its hooks said.
    pub const STORE_AGENT_FILE: &'static str = "agent.json";
    /// The directory of runs.
    pub const STORE_RUNS_DIR: &'static str = "runs";
    /// The directory of sessions.
    pub const STORE_SESSIONS_DIR: &'static str = "sessions";

    /// A store under a state directory.
    pub fn new(root: &Path) -> RunStore {
        RunStore {
            root: root.to_path_buf(),
        }
    }

    /// The state directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The directory a run is kept in.
    pub fn run_dir(&self, run_id: &str) -> PathBuf {
        self.root
            .join(RunStore::STORE_RUNS_DIR)
            .join(RunStore::key_of(run_id))
    }

    /// A name safe to be a file's: letters, digits, `-`, `_` and `.` kept, anything else `_`.
    pub fn key_of(name: &str) -> String {
        name.chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || "-_.".contains(character) {
                    character
                } else {
                    '_'
                }
            })
            .collect()
    }

    /// An id for a new run that no kept run has, from a stem.
    pub fn fresh_run_id(&self, stem: &str) -> String {
        let stem = RunStore::key_of(stem);
        let mut run_id = stem.clone();
        let mut count = 1;
        while self.run_dir(&run_id).exists() {
            count += 1;
            run_id = format!("{stem}-{count}");
        }
        run_id
    }

    /// Keep a new run: its program, the events it has written, its snapshot; and, when it is in a
    /// session, make it the run that session drives.
    ///
    /// # Errors
    ///
    /// [`StoreError::Io`] when a file cannot be written.
    pub fn create(&self, machine: Machine) -> Result<OpenRun, StoreError> {
        let run_id = machine.state().run_id.clone();
        let dir = self.run_dir(&run_id);
        RunStore::make_dir(&dir)?;
        let program_path = dir.join(RunStore::STORE_PROGRAM_FILE);
        let program_json = machine
            .program()
            .to_json()
            .map_err(|source| StoreError::RunaBin {
                path: program_path.clone(),
                source,
            })?;
        RunStore::write_atomically(&program_path, program_json.as_bytes())?;
        let lock = RunStore::lock(&dir)?;
        let mut run = OpenRun {
            machine,
            list_log: Vec::new(),
            dir,
            _lock: lock,
        };
        run.commit()?;
        if let Some(session_id) = run.machine.state().session_id.clone() {
            self.attach(&session_id, &run_id)?;
        }
        Ok(run)
    }

    /// Open a kept run under its lock, rebuilt from its snapshot and the log past it, or from the
    /// log alone when it has no snapshot.
    ///
    /// # Errors
    ///
    /// [`StoreError::NoRun`] when no such run is kept, [`StoreError::Replay`] when its log does not
    /// replay to itself, and the other errors when its files cannot be read.
    pub fn open(&self, run_id: &str) -> Result<OpenRun, StoreError> {
        let dir = self.run_dir(run_id);
        if !dir.join(RunStore::STORE_LOG_FILE).exists() {
            return Err(StoreError::NoRun {
                run_id: run_id.to_string(),
            });
        }
        let lock = RunStore::lock(&dir)?;
        RunStore::cut_torn_line(&dir.join(RunStore::STORE_LOG_FILE))?;
        let program = self.program(run_id)?;
        let list_log = self.events(run_id)?;
        let state_path = dir.join(RunStore::STORE_STATE_FILE);
        let snapshot: Option<RunState> = match std::fs::read_to_string(&state_path) {
            Ok(text) => serde_json::from_str(&text).ok(),
            Err(_) => None,
        };
        let last = list_log.last().map_or(0, |event| event.seq);
        let usable = snapshot.filter(|state| {
            state.seq <= last
                && state.program_hash == Machine::program_hash(&program)
                && state.format == RunState::STATE_FORMAT
                && state.version == RunState::STATE_VERSION
        });
        let replayed = match usable {
            Some(state) => {
                let seq = state.seq;
                let list_tail: Vec<Event> = list_log
                    .iter()
                    .filter(|event| event.seq > seq)
                    .cloned()
                    .collect();
                Replay::new(&program, &list_tail).resume(state)
            }
            None => Replay::new(&program, &list_log).rebuild(),
        };
        let machine = replayed.map_err(|source| StoreError::Replay {
            run_id: run_id.to_string(),
            source,
        })?;
        Ok(OpenRun {
            machine,
            list_log,
            dir,
            _lock: lock,
        })
    }

    /// A run's last snapshot, read without its lock, as a process waiting on the clock looks at it
    /// to see whether the run has moved on or been stopped; `None` when there is none or it does
    /// not read.
    pub fn peek_state(&self, run_id: &str) -> Option<RunState> {
        let path = self.run_dir(run_id).join(RunStore::STORE_STATE_FILE);
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// The program a run runs.
    ///
    /// # Errors
    ///
    /// [`StoreError::NoRun`] or [`StoreError::RunaBin`] when it cannot be read.
    pub fn program(&self, run_id: &str) -> Result<RunaBin, StoreError> {
        let path = self.run_dir(run_id).join(RunStore::STORE_PROGRAM_FILE);
        let text = std::fs::read_to_string(&path).map_err(|_| StoreError::NoRun {
            run_id: run_id.to_string(),
        })?;
        RunaBin::from_json(&text).map_err(|source| StoreError::RunaBin { path, source })
    }

    /// Every event of a run's log, in order. A last line cut off as it was written, as by a crash, is
    /// left out: its input never finished.
    ///
    /// # Errors
    ///
    /// [`StoreError::Io`] when the log cannot be read, [`StoreError::Json`] when a line before the
    /// last does not read.
    pub fn events(&self, run_id: &str) -> Result<Vec<Event>, StoreError> {
        let path = self.run_dir(run_id).join(RunStore::STORE_LOG_FILE);
        let text = std::fs::read_to_string(&path).map_err(|source| StoreError::Io {
            path: path.clone(),
            source,
        })?;
        let list_lines: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        let mut list_events = Vec::with_capacity(list_lines.len());
        for (index, line) in list_lines.iter().enumerate() {
            match serde_json::from_str::<Event>(line) {
                Ok(event) => list_events.push(event),
                Err(_) if index + 1 == list_lines.len() && !text.ends_with('\n') => {}
                Err(source) => {
                    return Err(StoreError::Json {
                        path: path.clone(),
                        source,
                    });
                }
            }
        }
        Ok(list_events)
    }

    /// The run a session drives, if any.
    ///
    /// # Errors
    ///
    /// [`StoreError::Io`] when the session's file is there but cannot be read.
    pub fn run_of_session(&self, session_id: &str) -> Result<Option<String>, StoreError> {
        let path = self.session_path(session_id);
        match std::fs::read_to_string(&path) {
            Ok(text) => Ok(Some(text.trim().to_string()).filter(|run_id| !run_id.is_empty())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(StoreError::Io { path, source }),
        }
    }

    /// Make a run the one a session drives.
    ///
    /// # Errors
    ///
    /// [`StoreError::Io`] when the session's file cannot be written.
    pub fn attach(&self, session_id: &str, run_id: &str) -> Result<(), StoreError> {
        let path = self.session_path(session_id);
        if let Some(parent) = path.parent() {
            RunStore::make_dir(parent)?;
        }
        RunStore::write_atomically(&path, format!("{run_id}\n").as_bytes())
    }

    /// Let a session go of the run it drives, when it drives that run; a session that drives none,
    /// or another, is left as it is.
    ///
    /// # Errors
    ///
    /// [`StoreError::Io`] when the session's file cannot be read or removed.
    pub fn detach(&self, session_id: &str, run_id: &str) -> Result<(), StoreError> {
        if self.run_of_session(session_id)?.as_deref() != Some(run_id) {
            return Ok(());
        }
        let path = self.session_path(session_id);
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(StoreError::Io { path, source }),
        }
    }

    /// The ids of every kept run.
    ///
    /// # Errors
    ///
    /// [`StoreError::Io`] when the runs' directory cannot be listed.
    pub fn list_runs(&self) -> Result<Vec<String>, StoreError> {
        let dir = self.root.join(RunStore::STORE_RUNS_DIR);
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(source) => return Err(StoreError::Io { path: dir, source }),
        };
        let mut list_runs: Vec<String> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().join(RunStore::STORE_LOG_FILE).exists())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        list_runs.sort();
        Ok(list_runs)
    }

    /// Where a run's agent keeps its conversation and memory, as its hooks said; `None` when they
    /// have said nothing, or the record does not read.
    pub fn agent_record(&self, run_id: &str) -> Option<AgentRecord> {
        let path = self.run_dir(run_id).join(RunStore::STORE_AGENT_FILE);
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Take what a hook said of where the agent keeps its conversation into the run's record,
    /// written whole or not at all.
    ///
    /// # Returns
    ///
    /// Whether the record changed.
    ///
    /// # Errors
    ///
    /// [`StoreError::Io`] when the record cannot be written.
    pub fn keep_agent_record(&self, run_id: &str, given: &AgentRecord) -> Result<bool, StoreError> {
        let path = self.run_dir(run_id).join(RunStore::STORE_AGENT_FILE);
        let mut record = self.agent_record(run_id).unwrap_or_default();
        let is_new = !path.exists();
        if !record.merge(given) && !is_new {
            return Ok(false);
        }
        let text = serde_json::to_string_pretty(&record).map_err(|source| StoreError::Json {
            path: path.clone(),
            source,
        })?;
        RunStore::write_atomically(&path, text.as_bytes())?;
        Ok(true)
    }

    /// Cut a last line written only in part off the log, so the next input appends after the last
    /// whole one.
    fn cut_torn_line(path: &Path) -> Result<(), StoreError> {
        let text = std::fs::read(path).map_err(|source| StoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if text.is_empty() || text.ends_with(b"\n") {
            return Ok(());
        }
        let kept = text
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |index| index + 1);
        let file = OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|source| StoreError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        file.set_len(u64::try_from(kept).unwrap_or(0))
            .map_err(|source| StoreError::Io {
                path: path.to_path_buf(),
                source,
            })
    }

    fn session_path(&self, session_id: &str) -> PathBuf {
        self.root
            .join(RunStore::STORE_SESSIONS_DIR)
            .join(RunStore::key_of(session_id))
    }

    fn lock(dir: &Path) -> Result<File, StoreError> {
        let path = dir.join(RunStore::STORE_LOCK_FILE);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|source| StoreError::Io {
                path: path.clone(),
                source,
            })?;
        file.lock()
            .map_err(|source| StoreError::Io { path, source })?;
        Ok(file)
    }

    fn make_dir(dir: &Path) -> Result<(), StoreError> {
        std::fs::create_dir_all(dir).map_err(|source| StoreError::Io {
            path: dir.to_path_buf(),
            source,
        })
    }

    fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
        let staging = path.with_extension("tmp");
        std::fs::write(&staging, bytes).map_err(|source| StoreError::Io {
            path: staging.clone(),
            source,
        })?;
        std::fs::rename(&staging, path).map_err(|source| StoreError::Io {
            path: path.to_path_buf(),
            source,
        })
    }
}

impl OpenRun {
    /// Append the events the run has written to its log, then keep its snapshot. The log is written
    /// first: a snapshot is only ever behind it, and opening the run replays what it lacks.
    ///
    /// # Errors
    ///
    /// [`StoreError::Io`] when the log or the snapshot cannot be written.
    pub fn commit(&mut self) -> Result<(), StoreError> {
        let list_new = self.machine.take_events();
        let log_path = self.dir.join(RunStore::STORE_LOG_FILE);
        if !list_new.is_empty() || !log_path.exists() {
            let mut text = String::new();
            for event in &list_new {
                let line = serde_json::to_string(event).map_err(|source| StoreError::Json {
                    path: log_path.clone(),
                    source,
                })?;
                text.push_str(&line);
                text.push('\n');
            }
            let mut log = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path)
                .map_err(|source| StoreError::Io {
                    path: log_path.clone(),
                    source,
                })?;
            log.write_all(text.as_bytes())
                .and_then(|()| log.sync_data())
                .map_err(|source| StoreError::Io {
                    path: log_path.clone(),
                    source,
                })?;
            self.list_log.extend(list_new);
        }
        let state_path = self.dir.join(RunStore::STORE_STATE_FILE);
        let state = serde_json::to_string_pretty(self.machine.state()).map_err(|source| {
            StoreError::Json {
                path: state_path.clone(),
                source,
            }
        })?;
        RunStore::write_atomically(&state_path, state.as_bytes())
    }

    /// The directory the run is kept in.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}
