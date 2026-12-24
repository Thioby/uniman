#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

pub type Handler = dyn FnMut(&str, &str, &str) -> (u16, String) + Send;

pub struct FakeBroker {
    pub url: String,
    pub requests: Arc<Mutex<Vec<String>>>,
}

pub fn fake_broker(mut handler: Box<Handler>) -> FakeBroker {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/teleport", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(vec![]));
    let log = requests.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut start = String::new();
            if reader.read_line(&mut start).unwrap_or(0) == 0 {
                continue;
            }
            let mut length = 0;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header.trim().is_empty() {
                    break;
                }
                if let Some(value) = header.to_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let mut parts = start.split(' ');
            let (method, path) = (parts.next().unwrap(), parts.next().unwrap());
            log.lock().unwrap().push(format!("{method} {path}"));
            let (status, reply) = handler(method, path, std::str::from_utf8(&body).unwrap());
            let _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
        }
    });
    FakeBroker { url, requests }
}
