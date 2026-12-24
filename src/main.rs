use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use uniman::broker::{Broker, PRODUCTION_URL};
use uniman::cli::{Command, HELP, UpOptions, parse};
use uniman::client::{Settings, run};
use uniman::control::{Connection, Request, Switch};
use uniman::daemon::keep_connecting;
use uniman::relays::RelayCache;
use uniman::platform::{SystemHost, service};
use uniman::system::Routing;
use uniman::{control, session};

const NOT_RUNNING: &str = "not running";
static STOP: AtomicBool = AtomicBool::new(false);
static TERMINATED: AtomicBool = AtomicBool::new(false);

extern "C" fn request_stop(_: libc::c_int) {
    TERMINATED.store(true, Ordering::SeqCst);
    STOP.store(true, Ordering::SeqCst);
}

fn main() -> ExitCode {
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        unsafe { libc::signal(signal, request_stop as *const () as libc::sighandler_t) };
    }
    match parse(std::env::args().skip(1)).and_then(execute) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("uniman: {error}");
            ExitCode::FAILURE
        }
    }
}

fn execute(command: Command) -> Result<(), String> {
    match command {
        Command::Pair { invite, session } => pair(&invite, session),
        Command::Up(options) => up(options),
        Command::Down => down(),
        Command::Status => status(),
        Command::Daemon => daemon(),
        Command::Install => as_root("sudo uniman install", service::install),
        Command::Uninstall => as_root("sudo uniman uninstall", service::uninstall),
        Command::Help => {
            print!("{HELP}");
            Ok(())
        }
        Command::Version => {
            println!("uniman {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
    }
}

fn pair(invite: &str, path: Option<PathBuf>) -> Result<(), String> {
    if is_root() {
        return Err("run pair without sudo, the session belongs to your user".into());
    }
    let path = session_path(path)?;
    eprintln!("uniman: waiting for the console...");
    let paired =
        Broker::new(PRODUCTION_URL, &STOP).pair(invite, &computer_name()).map_err(|error| error.to_string())?;
    session::save(&path, &paired).map_err(|error| format!("cannot save {}: {error}", path.display()))?;
    println!("paired, session saved in {}", path.display());
    Ok(())
}

fn up(options: UpOptions) -> Result<(), String> {
    let path = session_path(options.session)?;
    let session = session::load(&path)
        .map_err(|error| format!("cannot read {}: {error}; run uniman pair first", path.display()))?;
    let routes = match options.routing {
        Routing::Full => vec![],
        Routing::Split(networks) => networks,
    };
    let connection = Connection { session, routes, dns_domains: options.dns_domains };
    if !is_root() {
        ask(&Request::Up(connection)).map_err(|error| match error.as_str() {
            NOT_RUNNING => "the service is not installed, run sudo uniman install".into(),
            _ => error,
        })?;
        println!("connecting, see uniman status");
        return Ok(());
    }
    let switch = Arc::new(Switch::foreground(&STOP));
    let _server = control::serve(&socket(), switch.clone()).map_err(|error| error.to_string())?;
    record_traffic(&switch);
    let outcome = connect(connection, &switch, &Arc::default());
    switch.save_traffic();
    outcome
}

fn daemon() -> Result<(), String> {
    let switch = Arc::new(Switch::daemon(&STOP));
    let _server = control::serve(&socket(), switch.clone()).map_err(|error| error.to_string())?;
    record_traffic(&switch);
    let relays = Arc::default();
    keep_connecting(&switch, &TERMINATED, |connection| connect(connection.clone(), &switch, &relays));
    switch.save_traffic();
    Ok(())
}

fn record_traffic(switch: &Arc<Switch>) {
    if let Some(file) = service::TRAFFIC_FILE.filter(|_| is_root()) {
        switch.keep_traffic_in(file.into());
    }
    let switch = switch.clone();
    std::thread::spawn(move || switch.watch_traffic());
}

fn connect(connection: Connection, switch: &Switch, relays: &Arc<RelayCache>) -> Result<(), String> {
    let is_full = connection.routes.is_empty();
    let settings = Settings {
        broker_url: PRODUCTION_URL.into(),
        client_name: computer_name(),
        session: connection.session,
        routing: if is_full { Routing::Full } else { Routing::Split(connection.routes) },
        dns_domains: if is_full { vec![] } else { connection.dns_domains },
        relays: relays.clone(),
    };
    run(&settings, &mut SystemHost::default(), &switch.status, &STOP)
}

fn as_root(command: &str, action: fn() -> std::io::Result<()>) -> Result<(), String> {
    if !is_root() {
        return Err(format!("needs root: {command}"));
    }
    action().map_err(|error| error.to_string())
}

fn status() -> Result<(), String> {
    let status = ask(&Request::Status)?;
    println!("{}", serde_json::to_string_pretty(&status).map_err(|error| error.to_string())?);
    Ok(())
}

fn down() -> Result<(), String> {
    ask(&Request::Down)?;
    for _ in 0..200 {
        match ask(&Request::Status) {
            Ok(status) if status["state"] != "stopped" => std::thread::sleep(Duration::from_millis(100)),
            _ => return Ok(()),
        }
    }
    Err("uniman is still shutting down".into())
}

fn ask(request: &Request) -> Result<serde_json::Value, String> {
    control::request(&socket(), request).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => NOT_RUNNING.into(),
        _ => error.to_string(),
    })
}

fn socket() -> PathBuf {
    std::env::var_os("UNIMAN_SOCKET").map_or_else(|| "/var/run/uniman.sock".into(), PathBuf::from)
}

fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

fn session_path(chosen: Option<PathBuf>) -> Result<PathBuf, String> {
    chosen
        .or_else(|| Some(home_directory()?.join(".config/uniman/session.json")))
        .ok_or_else(|| "cannot find the home directory".into())
}

fn home_directory() -> Option<PathBuf> {
    let sudo_user = std::env::var("SUDO_UID").ok().and_then(|id| id.parse().ok()).filter(|_| is_root());
    let user = sudo_user.unwrap_or_else(|| unsafe { libc::getuid() });
    unsafe {
        let entry = libc::getpwuid(user).as_ref()?;
        Some(std::ffi::CStr::from_ptr(entry.pw_dir).to_str().ok()?.into())
    }
}

fn computer_name() -> String {
    let mut buffer = [0u8; 256];
    unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len() - 1) };
    let name: Vec<u8> = buffer.into_iter().take_while(|byte| *byte != 0).collect();
    String::from_utf8_lossy(&name).trim_end_matches(".local").to_owned()
}
