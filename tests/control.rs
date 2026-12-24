use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uniman::control::{Connection, Request, Switch, request, serve};
use uniman::daemon::keep_connecting;
use uniman::session::Session;

fn socket_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("uniman-{name}-{}", std::process::id()))
}

fn flag() -> &'static AtomicBool {
    Box::leak(Box::default())
}

fn connection(routes: &[&str]) -> Connection {
    Connection {
        session: Session { token: "t".into(), secret: "s".into() },
        routes: routes.iter().map(|route| route.parse().unwrap()).collect(),
        dns_domains: vec![],
    }
}

fn wait_for_state(path: &Path, state: &str) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = request(path, &Request::Status).unwrap();
        if status["state"] == state {
            return status;
        }
        assert!(Instant::now() < deadline, "expected {state}, got {status}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn foreground_instance_reports_status_and_accepts_down() {
    let path = socket_path("control");
    let stop = flag();
    let switch = Arc::new(Switch::foreground(stop));
    {
        let mut status = switch.status.lock().unwrap();
        status.state = "connected";
        status.mtu = 1420;
    }
    let server = serve(&path, switch).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o660);
    let status = request(&path, &Request::Status).unwrap();
    assert_eq!((status["state"].as_str(), status["mtu"].as_u64()), (Some("connected"), Some(1420)));
    assert_eq!(status["version"], env!("CARGO_PKG_VERSION"));
    assert!(request(&path, &Request::Up(connection(&[]))).is_err());
    assert!(!stop.load(Ordering::SeqCst));
    request(&path, &Request::Down).unwrap();
    assert!(stop.load(Ordering::SeqCst));
    drop(server);
    assert!(!path.exists());
}

#[test]
fn refuses_second_instance_but_replaces_stale_socket() {
    let path = socket_path("single");
    drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
    let server = serve(&path, Arc::new(Switch::foreground(flag()))).unwrap();
    assert!(serve(&path, Arc::new(Switch::foreground(flag()))).is_err());
    assert!(request(&path, &Request::Status).is_ok());
    drop(server);
}

#[test]
fn silent_client_does_not_block_others() {
    let path = socket_path("silent");
    let _server = serve(&path, Arc::new(Switch::foreground(flag()))).unwrap();
    let _silent = UnixStream::connect(&path).unwrap();
    assert!(request(&path, &Request::Status).is_ok());
}

#[test]
fn malformed_requests_are_answered_with_an_error() {
    let path = socket_path("malformed");
    let _server = serve(&path, Arc::new(Switch::daemon(flag()))).unwrap();
    let invalid_route = r#"{"command":"up","session":{"token":"t","secret":"s"},"routes":["1.2.3.4/99"],"dns_domains":[]}"#;
    for line in ["garbage", "{\"command\":\"fly\"}", invalid_route] {
        let mut stream = UnixStream::connect(&path).unwrap();
        writeln!(stream, "{line}").unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        assert!(reply.contains("\"error\""), "{line} -> {reply}");
    }
}

#[test]
fn daemon_connects_switches_and_disconnects_on_request() {
    let path = socket_path("daemon");
    let (stop, terminated) = (flag(), flag());
    let switch = Arc::new(Switch::daemon(stop));
    let _server = serve(&path, switch.clone()).unwrap();
    let seen = Arc::new(Mutex::new(vec![]));
    let log = seen.clone();
    let daemon = std::thread::spawn(move || {
        keep_connecting(&switch, terminated, |connection| {
            log.lock().unwrap().push(connection.routes.len());
            switch.status.lock().unwrap().state = "connected";
            while !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        });
    });
    wait_for_state(&path, "stopped");
    request(&path, &Request::Up(connection(&["10.0.0.0/8"]))).unwrap();
    wait_for_state(&path, "connected");
    request(&path, &Request::Up(connection(&[]))).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while seen.lock().unwrap().len() < 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(*seen.lock().unwrap(), [1, 0]);
    request(&path, &Request::Down).unwrap();
    wait_for_state(&path, "stopped");
    terminated.store(true, Ordering::SeqCst);
    stop.store(true, Ordering::SeqCst);
    daemon.join().unwrap();
}

#[test]
fn daemon_reports_failure_and_can_connect_again() {
    let path = socket_path("failure");
    let (stop, terminated) = (flag(), flag());
    let switch = Arc::new(Switch::daemon(stop));
    let _server = serve(&path, switch.clone()).unwrap();
    std::thread::spawn(move || keep_connecting(&switch, terminated, |_| Err("access refused".into())));
    for _ in 0..2 {
        request(&path, &Request::Up(connection(&[]))).unwrap();
        let status = wait_for_state(&path, "failed");
        assert_eq!(status["last_error"], "access refused");
        assert!(status["endpoint"].is_null());
    }
    request(&path, &Request::Down).unwrap();
    wait_for_state(&path, "stopped");
    terminated.store(true, Ordering::SeqCst);
}

#[test]
fn traffic_of_a_finished_session_is_kept_and_saved() {
    let path = socket_path("traffic");
    let file = std::env::temp_dir().join(format!("uniman-control-traffic-{}.json", std::process::id()));
    let switch = Arc::new(Switch::daemon(flag()));
    switch.keep_traffic_in(file.clone());
    let _server = serve(&path, switch.clone()).unwrap();
    for _ in 0..2 {
        {
            let mut status = switch.status.lock().unwrap();
            status.received_bytes = 700;
            status.sent_bytes = 70;
        }
        switch.reset("stopped", None);
    }
    let traffic = request(&path, &Request::Traffic).unwrap();
    assert_eq!((traffic["month"]["received"].as_u64(), traffic["month"]["sent"].as_u64()), (Some(1400), Some(140)));
    switch.save_traffic();
    let restarted = Switch::daemon(flag());
    restarted.keep_traffic_in(file.clone());
    restarted.status.lock().unwrap().received_bytes = 1;
    restarted.save_traffic();
    assert!(std::fs::read_to_string(&file).unwrap().contains("1401"));
    std::fs::remove_file(file).unwrap();
}
