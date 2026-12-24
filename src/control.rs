use crate::client::Status;
use crate::platform::admin_group;
use crate::session::Session;
use crate::system::Cidr;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{PermissionsExt, chown};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use std::{fs, thread};

const PATIENCE: Duration = Duration::from_millis(500);
const LONGEST_REQUEST: u64 = 1 << 16;
const IDLE_CHECK: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    pub session: Session,
    pub routes: Vec<Cidr>,
    pub dns_domains: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "lowercase")]
pub enum Request {
    Status,
    Down,
    Up(Connection),
}

pub struct Switch {
    pub status: Mutex<Status>,
    stop: &'static AtomicBool,
    wanted: Mutex<Option<Connection>>,
    changed: Condvar,
    is_daemon: bool,
}

impl Switch {
    pub fn foreground(stop: &'static AtomicBool) -> Self {
        Self::new(stop, false)
    }

    pub fn daemon(stop: &'static AtomicBool) -> Self {
        Self::new(stop, true)
    }

    fn new(stop: &'static AtomicBool, is_daemon: bool) -> Self {
        let status = Mutex::new(Status::idle("stopped", None));
        Self { status, stop, wanted: Mutex::default(), changed: Condvar::new(), is_daemon }
    }

    pub fn reset(&self, state: &'static str, last_error: Option<String>) {
        *lock(&self.status) = Status::idle(state, last_error);
    }

    pub fn next_connection(&self, terminated: &AtomicBool) -> Option<Connection> {
        let mut wanted = lock(&self.wanted);
        loop {
            if terminated.load(Ordering::SeqCst) {
                return None;
            }
            if let Some(connection) = wanted.take() {
                self.stop.store(false, Ordering::SeqCst);
                return (!terminated.load(Ordering::SeqCst)).then_some(connection);
            }
            wanted = self.changed.wait_timeout(wanted, IDLE_CHECK).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    fn handle(&self, request: Request) -> Result<Value, String> {
        match request {
            Request::Status => serde_json::to_value(&*lock(&self.status)).map_err(|error| error.to_string()),
            Request::Up(_) if !self.is_daemon => Err("uniman is already running in a terminal".into()),
            Request::Up(connection) => {
                self.replace_wanted(Some(connection), "negotiating");
                Ok(json!({}))
            }
            Request::Down => {
                self.replace_wanted(None, "stopped");
                Ok(json!({}))
            }
        }
    }

    fn replace_wanted(&self, connection: Option<Connection>, idle_state: &'static str) {
        let mut wanted = lock(&self.wanted);
        *wanted = connection;
        self.stop.store(true, Ordering::SeqCst);
        if matches!(lock(&self.status).state, "stopped" | "failed") {
            self.reset(idle_state, None);
        }
        self.changed.notify_all();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Server {
    path: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn serve(path: &Path, switch: Arc<Switch>) -> io::Result<Server> {
    if UnixStream::connect(path).is_ok() {
        return Err(io::Error::new(io::ErrorKind::AddrInUse, "uniman is already running"));
    }
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    let _ = chown(path, None, admin_group());
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = answer(stream, &switch);
        }
    });
    Ok(Server { path: path.to_owned() })
}

fn answer(mut stream: UnixStream, switch: &Switch) -> io::Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let mut line = String::new();
    BufReader::new(&stream).take(LONGEST_REQUEST).read_line(&mut line)?;
    let outcome =
        serde_json::from_str(&line).map_err(|error| error.to_string()).and_then(|request| switch.handle(request));
    let reply = outcome.unwrap_or_else(|error| json!({"error": error}));
    stream.write_all(reply.to_string().as_bytes())
}

pub fn request(path: &Path, request: &Request) -> io::Result<Value> {
    let mut stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(PATIENCE * 6))?;
    writeln!(stream, "{}", serde_json::to_string(request)?)?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    let reply: Value = serde_json::from_str(&reply)?;
    match reply["error"].as_str() {
        Some(error) => Err(io::Error::other(error.to_owned())),
        None => Ok(reply),
    }
}
