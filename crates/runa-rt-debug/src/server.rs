use crate::codec::{Codec, CodecError};
use crate::protocol::{Command, EventMessage, Exchange, Message, Request};
use crate::session::DebugSession;
use runa_rt_core::RunStore;
use serde_json::Value as Json;
use std::io::BufReader;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// runa-rt's debug server for one run: the protocol over a unix socket, in the Debug Adapter
/// Protocol's framing, so a debugger (runa-gdb, or an editor through `runa-gdb dap`) attaches to a
/// run on this machine. Each connection is served on a thread of its own; once a connection has
/// sent `attach`, it is also told every event the run writes, whoever's input wrote it, the agent's
/// hooks included. The socket is removed when the server is dropped.
pub struct DebugServer {
    session: DebugSession,
    listener: UnixListener,
    path: PathBuf,
}

/// The outgoing side of a connection: its stream, the numbers it has given its messages, and how
/// far through the run's log it has told the client.
struct Outbox {
    stream: UnixStream,
    seq: u64,
    told_seq: u64,
    is_attached: bool,
}

/// Why the server could not serve.
#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    /// The socket could not be made or read.
    #[error("{path}: {source}")]
    Io {
        /// The socket.
        path: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
    /// Another server answers on the socket.
    #[error("a debug server already serves this run at {path}")]
    InUse {
        /// The socket.
        path: PathBuf,
    },
}

impl DebugServer {
    /// The directory of the state directory the sockets are in.
    pub const SERVER_SOCKET_DIR: &'static str = "debug";
    /// The socket file's extension.
    pub const SERVER_SOCKET_EXTENSION: &'static str = "sock";
    /// How often an attached connection's log is looked at for new events.
    pub const SERVER_TAIL_INTERVAL: Duration = Duration::from_millis(200);

    /// The socket a run is served on: under the state directory's `debug/`, named for the run by
    /// a hash of its id, so the path stays short enough for a unix socket.
    pub fn socket_path(store: &RunStore, run_id: &str) -> PathBuf {
        store
            .root()
            .join(DebugServer::SERVER_SOCKET_DIR)
            .join(format!(
                "{:016x}.{}",
                DebugServer::hash(run_id),
                DebugServer::SERVER_SOCKET_EXTENSION
            ))
    }

    /// Listen on a socket for a session's run, removing a socket no server answers on.
    ///
    /// # Errors
    ///
    /// [`ServeError::InUse`] when a server already answers there, and [`ServeError::Io`] when the
    /// socket cannot be made.
    pub fn bind(session: DebugSession, path: &Path) -> Result<DebugServer, ServeError> {
        let io_error = |source| ServeError::Io {
            path: path.to_path_buf(),
            source,
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io_error)?;
        }
        if path.exists() {
            if UnixStream::connect(path).is_ok() {
                return Err(ServeError::InUse {
                    path: path.to_path_buf(),
                });
            }
            std::fs::remove_file(path).map_err(io_error)?;
        }
        let listener = UnixListener::bind(path).map_err(io_error)?;
        Ok(DebugServer {
            session,
            listener,
            path: path.to_path_buf(),
        })
    }

    /// The socket served on.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Serve connections until the listener fails, or, when `is_once`, until the first connection
    /// ends.
    ///
    /// # Errors
    ///
    /// [`ServeError::Io`] when a connection cannot be taken.
    pub fn serve(&self, is_once: bool) -> Result<(), ServeError> {
        std::thread::scope(|scope| {
            for stream in self.listener.incoming() {
                let stream = stream.map_err(|source| ServeError::Io {
                    path: self.path.clone(),
                    source,
                })?;
                if is_once {
                    self.connection(stream);
                    return Ok(());
                }
                scope.spawn(|| self.connection(stream));
            }
            Ok(())
        })
    }

    /// Serve one connection until it ends, sends `disconnect`, or fails.
    fn connection(&self, stream: UnixStream) {
        let Ok(reading) = stream.try_clone() else {
            return;
        };
        let outbox = Mutex::new(Outbox {
            stream,
            seq: 0,
            told_seq: 0,
            is_attached: false,
        });
        let is_closed = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| self.tail(&outbox, &is_closed));
            let mut reader = BufReader::new(reading);
            // A connection that fails or sends what does not read ends; its client sees it closed.
            while let Ok(Some(message)) = Codec::read::<Json>(&mut reader) {
                let Ok(Message::Request(request)) = serde_json::from_value::<Message>(message)
                else {
                    continue;
                };
                if self.answer(&outbox, &request).is_err()
                    || Command::named(&request.command) == Some(Command::Disconnect)
                {
                    break;
                }
            }
            is_closed.store(true, Ordering::SeqCst);
        });
    }

    /// Carry out a request and send its response, then the events it caused.
    fn answer(&self, outbox: &Mutex<Outbox>, request: &Request) -> Result<(), CodecError> {
        let Ok(mut outbox) = outbox.lock() else {
            return Ok(());
        };
        let exchange = self.session.handle(request);
        let is_attach = Command::named(&request.command) == Some(Command::Attach);
        if is_attach && exchange.response.success {
            let last_seq = self
                .session
                .events_after(u64::MAX)
                .map_or(0, |body| body.last_seq);
            outbox.is_attached = true;
            outbox.told_seq = outbox.told_seq.max(last_seq);
        }
        outbox.send_exchange(exchange)
    }

    /// While a connection is open, tell it, once it has attached, the events the run writes.
    fn tail(&self, outbox: &Mutex<Outbox>, is_closed: &AtomicBool) {
        let mut seen_length = None;
        while !is_closed.load(Ordering::SeqCst) {
            std::thread::sleep(DebugServer::SERVER_TAIL_INTERVAL);
            let length = self.log_length();
            if length == seen_length {
                continue;
            }
            let Ok(mut outbox) = outbox.lock() else {
                return;
            };
            if !outbox.is_attached {
                continue;
            }
            seen_length = length;
            let Ok(body) = self.session.events_after(outbox.told_seq) else {
                continue;
            };
            if outbox.send_events(body.list_events).is_err() {
                return;
            }
        }
    }

    fn log_length(&self) -> Option<u64> {
        let run_id = self.session.run_id().ok()?;
        let path = self
            .session
            .store()
            .run_dir(&run_id)
            .join(RunStore::STORE_LOG_FILE);
        std::fs::metadata(path).ok().map(|metadata| metadata.len())
    }

    /// FNV-1a, 64 bits: a short, stable name for a run's socket.
    fn hash(text: &str) -> u64 {
        const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
        const FNV_PRIME: u64 = 0x0100_0000_01b3;
        text.bytes().fold(FNV_OFFSET, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
        })
    }
}

impl Outbox {
    fn send_exchange(&mut self, exchange: Exchange) -> Result<(), CodecError> {
        self.seq += 1;
        let mut response = exchange.response;
        response.seq = self.seq;
        Codec::write(&mut self.stream, &Message::Response(response))?;
        self.send_events(exchange.list_events)
    }

    /// Send events, each numbered, leaving out those of the log already told.
    fn send_events(&mut self, list_events: Vec<EventMessage>) -> Result<(), CodecError> {
        let told_before = self.told_seq;
        for mut event in list_events {
            if let Some(log_seq) = event.log_seq() {
                if log_seq <= told_before {
                    continue;
                }
                self.told_seq = self.told_seq.max(log_seq);
            }
            self.seq += 1;
            event.seq = self.seq;
            Codec::write(&mut self.stream, &Message::Event(event))?;
        }
        Ok(())
    }
}

impl Drop for DebugServer {
    fn drop(&mut self) {
        // A socket already gone leaves nothing to remove.
        let _ = std::fs::remove_file(&self.path);
    }
}
