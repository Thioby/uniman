use crate::candidates::Candidate;
use crate::invite::device_token;
use crate::session::Session;
use crate::uplink::{self, Uplink};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use socket2::{Domain, Protocol, Socket, Type};
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, LazyBuffers, NextTimeout, RustlsConnector, Transport,
};

pub const PRODUCTION_URL: &str = "https://cloudaccess.svc.ui.com/teleport";
const REFUSALS: [&str; 7] = [
    "TOKEN_NOT_FOUND",
    "TOKEN_NOT_REGISTERED",
    "TOKEN_INVALID_FOR_REQUEST_TYPE",
    "TOKEN_EXPIRED",
    "TOKEN_REGISTRATION_ERROR",
    "TELEPORT_CLIENT_NOT_FOUND",
    "TELEPORT_DISABLED",
];
const MAX_RESPONSE: u64 = 1 << 20;
const MAX_TRANSIENT_ERRORS: u32 = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub enum Error {
    Rejected(u16),
    Refused(String),
    Insecure(String),
    Unavailable(String),
    Stopped,
}

impl Error {
    pub fn is_permanent(&self) -> bool {
        !matches!(self, Self::Unavailable(_))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Rejected(status) => write!(formatter, "broker rejected the request (HTTP {status})"),
            Self::Refused(reason) => write!(formatter, "access refused: {reason}; pair again or check the console"),
            Self::Insecure(reason) => write!(formatter, "TLS verification failed: {reason}"),
            Self::Unavailable(reason) => write!(formatter, "broker or console unavailable: {reason}"),
            Self::Stopped => write!(formatter, "stopped"),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct ConnectResponse {
    client_ip: Option<String>,
    #[serde(default)]
    pub dns_addrs: Option<Vec<IpAddr>>,
    pub server_info: ServerInfo,
}

#[derive(Debug, Deserialize)]
pub struct ServerInfo {
    pub wg_pub_key: String,
    #[serde(default)]
    tunnel_addr: Option<String>,
    #[serde(default)]
    tunnel_mask: Option<u8>,
    #[serde(default)]
    udp_echo_addr: Option<String>,
    #[serde(default)]
    udp_echo_port: Option<u16>,
    peer_desc: PeerDescription,
}

#[derive(Debug, Deserialize)]
struct PeerDescription {
    candidates: Vec<Value>,
}

impl ConnectResponse {
    /// The console may assign one address per family, separated by commas or spaces.
    pub fn client_addresses(&self) -> Vec<IpAddr> {
        let Some(text) = &self.client_ip else { return vec![] };
        text.split([',', ' ']).filter_map(|entry| entry.split('/').next()?.trim().parse().ok()).collect()
    }
}

impl ServerInfo {
    pub fn tunnel_address(&self) -> Option<(IpAddr, u8)> {
        Some((self.tunnel_addr.as_ref()?.parse().ok()?, self.tunnel_mask.unwrap_or(0)))
    }

    pub fn echo_service(&self) -> Option<(IpAddr, u16)> {
        Some((self.udp_echo_addr.as_ref()?.parse().ok()?, self.udp_echo_port.filter(|port| *port != 0)?))
    }

    pub fn candidates(&self) -> Vec<Candidate> {
        self.peer_desc.candidates.iter().filter_map(|json| Candidate::deserialize(json).ok()).collect()
    }
}

struct Polling<'a> {
    interval: Duration,
    attempts: u32,
    is_abandoned: &'a dyn Fn() -> bool,
}

#[derive(Clone)]
pub struct Broker {
    base_url: String,
    agent: ureq::Agent,
    stop: &'static AtomicBool,
    poll_interval: Option<Duration>,
}

impl Broker {
    pub fn new(base_url: &str, stop: &'static AtomicBool) -> Self {
        Self::through(Uplink::default(), base_url, stop)
    }

    pub fn through(uplink: Uplink, base_url: &str, stop: &'static AtomicBool) -> Self {
        let config = Config::builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .proxy(None)
            .build();
        let connector = PinnedConnector(uplink).chain(RustlsConnector::default());
        let agent = ureq::Agent::with_parts(config, connector, RememberingResolver);
        Self { base_url: base_url.trim_end_matches('/').to_owned(), agent, stop, poll_interval: None }
    }

    pub fn with_poll_interval(mut self, interval: Duration) -> Self {
        self.poll_interval = Some(interval);
        self
    }

    pub fn pair(&self, invite: &str, client_name: &str) -> Result<Session, Error> {
        let payload = json!({
            "request_type": "REQUEST_ACCESS",
            "secret": invite,
            "client_id": random_uuid(),
            "client_name": client_name,
        });
        let polling = Polling { interval: Duration::from_secs(2), attempts: 60, is_abandoned: &|| false };
        decode(self.exchange(&device_token(invite), payload, "ACCESS_GRANTED", polling)?)
    }

    pub fn ice_configuration(&self, session: &Session) -> Result<Value, Error> {
        let payload = json!({"request_type": "GET_ICE_CONFIGURATION", "secret": session.secret});
        let polling = Polling { interval: Duration::from_millis(600), attempts: 100, is_abandoned: &|| false };
        let mut response = self.exchange(&session.token, payload, "ICE_CONFIGURATION", polling)?;
        Ok(response["ice_configuration"].take())
    }

    pub fn connect(
        &self,
        session: &Session,
        client_name: &str,
        client_info: Value,
        is_abandoned: &dyn Fn() -> bool,
    ) -> Result<ConnectResponse, Error> {
        let payload = json!({
            "request_type": "CONNECT",
            "secret": session.secret,
            "client_name": client_name,
            "client_info": client_info,
        });
        let polling = Polling { interval: Duration::from_millis(600), attempts: 200, is_abandoned };
        decode(self.exchange(&session.token, payload, "CONNECT_RESPONSE", polling)?)
    }

    fn exchange(&self, token: &str, payload: Value, wanted: &str, polling: Polling) -> Result<Value, Error> {
        let envelope = json!({"token": token, "payload": payload}).to_string();
        let request = self.agent.post(format!("{}/", self.base_url)).header("Content-Type", "application/json");
        let accepted = read(request.send(envelope))?;
        let id = accepted["teleportRequestId"]
            .as_str()
            .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte)))
            .ok_or_else(|| Error::Unavailable("missing teleportRequestId".into()))?;
        let url = format!("{}/{id}", self.base_url);
        let outcome = self.poll(&url, token, wanted, polling);
        let _ = self.agent.delete(&url).query("token", token).call();
        outcome
    }

    fn poll(&self, url: &str, token: &str, wanted: &str, polling: Polling) -> Result<Value, Error> {
        let mut transient_errors = 0;
        for _ in 0..polling.attempts {
            match read(self.agent.get(url).query("token", token).call()) {
                Ok(response) if response["response_type"] == wanted => return Ok(response),
                Ok(response) if response["response_type"].is_string() => return Err(explain(&response["response_type"])),
                Ok(_) => transient_errors = 0,
                Err(error) if error.is_permanent() || transient_errors == MAX_TRANSIENT_ERRORS => return Err(error),
                Err(_) => transient_errors += 1,
            }
            self.pause(self.poll_interval.unwrap_or(polling.interval))?;
            if (polling.is_abandoned)() {
                return Err(Error::Stopped);
            }
        }
        Err(Error::Unavailable(format!("console did not answer with {wanted}")))
    }

    pub fn pause(&self, duration: Duration) -> Result<(), Error> {
        if pause(duration, self.stop) { Ok(()) } else { Err(Error::Stopped) }
    }
}

pub fn pause(duration: Duration, stop: &AtomicBool) -> bool {
    let deadline = Instant::now() + duration;
    while !stop.load(Ordering::Relaxed) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
    false
}

fn read(result: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, Error> {
    let mut response = result.map_err(classify)?;
    match response.status().as_u16() {
        200..=299 => {}
        status @ (429 | 500..) => return Err(Error::Unavailable(format!("HTTP {status}"))),
        status => return Err(Error::Rejected(status)),
    }
    let body = response.body_mut().with_config().limit(MAX_RESPONSE).read_to_vec().map_err(classify)?;
    if body.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&body).map_err(|error| Error::Unavailable(error.to_string()))
}

fn classify(error: ureq::Error) -> Error {
    match error {
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => Error::Insecure(error.to_string()),
        ureq::Error::Io(ref cause) if cause.kind() == io::ErrorKind::InvalidData => Error::Insecure(error.to_string()),
        error => Error::Unavailable(error.to_string()),
    }
}

fn explain(response_type: &Value) -> Error {
    let reason = response_type.as_str().unwrap_or_default();
    if REFUSALS.contains(&reason) { Error::Refused(reason.into()) } else { Error::Unavailable(reason.into()) }
}

fn decode<T: DeserializeOwned>(response: Value) -> Result<T, Error> {
    serde_json::from_value(response).map_err(|error| Error::Unavailable(format!("unexpected response: {error}")))
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).expect("system randomness is available");
    bytes
}

fn random_uuid() -> String {
    let mut bytes: [u8; 16] = random_bytes();
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

#[derive(Debug)]
struct PinnedConnector(Uplink);

impl<In: Transport> Connector<In> for PinnedConnector {
    type Out = PinnedStream;

    fn connect(&self, details: &ConnectionDetails, _: Option<In>) -> Result<Option<PinnedStream>, ureq::Error> {
        let mut failure = ureq::Error::ConnectionFailed;
        for address in &details.addrs {
            match self.open(*address) {
                Ok(stream) => {
                    let config = details.config;
                    let buffers = LazyBuffers::new(config.input_buffer_size(), config.output_buffer_size());
                    return Ok(Some(PinnedStream { stream, buffers }));
                }
                Err(error) => failure = error.into(),
            }
        }
        Err(failure)
    }
}

impl PinnedConnector {
    fn open(&self, address: SocketAddr) -> io::Result<TcpStream> {
        let socket = Socket::new(Domain::for_address(address), Type::STREAM, Some(Protocol::TCP))?;
        self.0.pin(&socket, address.is_ipv4())?;
        socket.set_tcp_nodelay(true)?;
        socket.connect_timeout(&address.into(), CONNECT_TIMEOUT)?;
        Ok(socket.into())
    }
}

#[derive(Debug)]
struct PinnedStream {
    stream: TcpStream,
    buffers: LazyBuffers,
}

impl Transport for PinnedStream {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        self.stream.set_write_timeout(timeout.not_zero().map(|limit| *limit))?;
        self.stream.write_all(&self.buffers.output()[..amount]).map_err(|error| timed_out(error, &timeout))
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        self.stream.set_read_timeout(timeout.not_zero().map(|limit| *limit))?;
        let amount = loop {
            match self.stream.read(self.buffers.input_append_buf()) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => break result.map_err(|error| timed_out(error, &timeout))?,
            }
        };
        self.buffers.input_appended(amount);
        Ok(amount > 0)
    }

    fn is_open(&mut self) -> bool {
        let is_idle = self.stream.set_nonblocking(true).is_ok()
            && matches!(self.stream.peek(&mut [0]), Err(error) if error.kind() == io::ErrorKind::WouldBlock);
        is_idle && self.stream.set_nonblocking(false).is_ok()
    }
}

fn timed_out(error: io::Error, timeout: &NextTimeout) -> ureq::Error {
    match error.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => ureq::Error::Timeout(timeout.reason),
        _ => error.into(),
    }
}

#[derive(Debug)]
struct RememberingResolver;

impl Resolver for RememberingResolver {
    fn resolve(&self, uri: &Uri, _: &Config, _: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let authority = uri.authority().ok_or(ureq::Error::HostNotFound)?;
        let port = authority.port_u16().unwrap_or(443);
        let addresses =
            uplink::resolve(&format!("{}:{port}", authority.host())).map_err(|_| ureq::Error::HostNotFound)?;
        let mut resolved = self.empty();
        addresses.into_iter().take(16).for_each(|address| resolved.push(address));
        Ok(resolved)
    }
}
