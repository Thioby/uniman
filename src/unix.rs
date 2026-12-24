use crate::candidates::local_addresses;
use crate::platform::{open_route_events, time_asleep};
use std::ffi::CString;
use std::io;
use std::mem::zeroed;
use std::net::IpAddr;
use std::num::NonZeroU32;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::time::Duration;

const SLEEP_THRESHOLD: Duration = Duration::from_secs(2);

pub struct NetworkWatch {
    route_events: Option<OwnedFd>,
    addresses: Vec<IpAddr>,
    asleep: Duration,
}

impl Default for NetworkWatch {
    fn default() -> Self {
        Self { route_events: open_route_events().ok(), addresses: local_addresses(), asleep: time_asleep() }
    }
}

impl NetworkWatch {
    pub fn has_changed(&mut self) -> bool {
        let asleep = time_asleep();
        let has_woken = asleep.saturating_sub(self.asleep) > SLEEP_THRESHOLD;
        self.asleep = asleep;
        if !self.has_route_events() {
            return has_woken;
        }
        let addresses = local_addresses();
        let has_moved = addresses != self.addresses;
        self.addresses = addresses;
        has_woken || has_moved
    }

    fn has_route_events(&self) -> bool {
        let Some(events) = &self.route_events else { return true };
        let mut buffer = [0u8; 8192];
        let mut has_events = false;
        while unsafe { libc::read(events.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) } > 0 {
            has_events = true;
        }
        has_events
    }
}

pub fn check(result: libc::c_int) -> io::Result<libc::c_int> {
    if result == -1 { Err(io::Error::last_os_error()) } else { Ok(result) }
}

pub fn open_descriptor(domain: i32, kind: i32, protocol: i32) -> io::Result<OwnedFd> {
    unsafe {
        let descriptor = OwnedFd::from_raw_fd(check(libc::socket(domain, kind, protocol))?);
        check(libc::fcntl(descriptor.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC))?;
        check(libc::fcntl(descriptor.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK))?;
        Ok(descriptor)
    }
}

pub fn execute(program: &str, arguments: &str) -> io::Result<()> {
    execute_each(program, &arguments.split(' ').collect::<Vec<_>>())
}

pub fn execute_each(program: &str, arguments: &[&str]) -> io::Result<()> {
    let output = Command::new(program).args(arguments).stdin(Stdio::null()).output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(String::from_utf8_lossy(&output.stderr).trim().to_owned()))
}

pub fn interface_index(name: &str) -> Option<NonZeroU32> {
    let name = CString::new(name).ok()?;
    NonZeroU32::new(unsafe { libc::if_nametoindex(name.as_ptr()) })
}

pub fn interface_request(name: &str) -> libc::ifreq {
    let mut request: libc::ifreq = unsafe { zeroed() };
    let longest = libc::IFNAMSIZ - 1;
    request.ifr_name.iter_mut().zip(name.bytes().take(longest)).for_each(|(slot, byte)| *slot = byte as libc::c_char);
    request
}

pub fn interface_mtu(name: &str) -> io::Result<usize> {
    let socket = open_descriptor(libc::AF_INET, libc::SOCK_DGRAM, 0)?;
    let mut request = interface_request(name);
    check(unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCGIFMTU as _, &mut request) })?;
    Ok(unsafe { request.ifr_ifru.ifru_mtu } as usize)
}

pub fn set_interface_mtu(name: &str, mtu: usize) -> io::Result<()> {
    let socket = open_descriptor(libc::AF_INET, libc::SOCK_DGRAM, 0)?;
    let mut request = interface_request(name);
    request.ifr_ifru.ifru_mtu = mtu as libc::c_int;
    check(unsafe { libc::ioctl(socket.as_raw_fd(), libc::SIOCSIFMTU as _, &request) }).map(drop)
}

pub fn clock(id: libc::clockid_t) -> Duration {
    let mut time: libc::timespec = unsafe { zeroed() };
    unsafe { libc::clock_gettime(id, &mut time) };
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

pub fn local_time() -> libc::tm {
    unsafe {
        let mut time = zeroed();
        libc::localtime_r(&libc::time(std::ptr::null_mut()), &mut time);
        time
    }
}

pub fn replace_file(path: &std::path::Path, content: &[u8], mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    let temporary = path.with_extension("new");
    std::fs::write(&temporary, content)?;
    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(mode))?;
    std::fs::rename(&temporary, path)
}

pub fn remove_files(paths: &[&str]) -> io::Result<()> {
    for path in paths {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}
