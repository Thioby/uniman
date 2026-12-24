use crate::log::log;
use crate::broker::random_bytes;
use crate::uplink::Uplink;
use socket2::{Domain, Protocol, SockRef, Socket, Type};
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

const BUFFER_SIZES: [usize; 3] = [4 << 20, 2 << 20, 1 << 20];
const FIRST_PORT: u16 = 49_152;

pub struct Sockets {
    pub ipv4: UdpSocket,
    pub ipv6: Option<UdpSocket>,
    pub port: u16,
    reported_failure: AtomicI32,
}

impl Sockets {
    pub fn open(uplink: Uplink) -> io::Result<Self> {
        let mut attempts = 0;
        loop {
            let port = FIRST_PORT | u16::from_ne_bytes(random_bytes());
            match bind((Ipv4Addr::UNSPECIFIED, port).into(), uplink) {
                Ok(ipv4) => {
                    let ipv6 = bind((Ipv6Addr::UNSPECIFIED, port).into(), uplink).ok();
                    return Ok(Self { ipv4, ipv6, port, reported_failure: AtomicI32::default() });
                }
                Err(error) if attempts == 20 => return Err(error),
                Err(_) => attempts += 1,
            }
        }
    }

    pub fn pin(&self, uplink: Uplink) {
        let _ = uplink.pin(&SockRef::from(&self.ipv4), true);
        if let Some(ipv6) = &self.ipv6 {
            let _ = uplink.pin(&SockRef::from(ipv6), false);
        }
    }

    pub fn all(&self) -> impl Iterator<Item = &UdpSocket> {
        std::iter::once(&self.ipv4).chain(self.ipv6.as_ref())
    }

    #[inline]
    pub fn send(&self, datagram: &[u8], destination: SocketAddr) {
        let socket = match (destination, &self.ipv6) {
            (SocketAddr::V4(_), _) => &self.ipv4,
            (SocketAddr::V6(_), Some(ipv6)) => ipv6,
            _ => return,
        };
        let mut outcome = socket.send_to(datagram, destination);
        if matches!(&outcome, Err(error) if error.kind() == io::ErrorKind::WouldBlock) {
            wait_for(&[(socket.as_raw_fd(), libc::POLLOUT)], Duration::from_millis(5));
            outcome = socket.send_to(datagram, destination);
        }
        if let Err(error) = outcome {
            self.report(&error, destination);
        }
    }

    #[cold]
    fn report(&self, error: &io::Error, destination: SocketAddr) {
        let code = error.raw_os_error().unwrap_or(-1);
        if self.reported_failure.swap(code, Ordering::Relaxed) != code {
            log!("cannot send to {destination}: {error}");
        }
    }

    pub fn wait_readable(&self, timeout: Duration) {
        let interests: Vec<_> = self.all().map(|socket| (socket.as_raw_fd(), libc::POLLIN)).collect();
        wait_for(&interests, timeout);
    }
}

fn wait_for(interests: &[(i32, i16)], timeout: Duration) {
    let mut descriptors: Vec<_> =
        interests.iter().map(|&(fd, events)| libc::pollfd { fd, events, revents: 0 }).collect();
    unsafe { libc::poll(descriptors.as_mut_ptr(), descriptors.len() as libc::nfds_t, timeout.as_millis() as i32) };
}

fn bind(address: SocketAddr, uplink: Uplink) -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::for_address(address), Type::DGRAM, Some(Protocol::UDP))?;
    if address.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    uplink.pin(&socket, address.is_ipv4())?;
    let _ = BUFFER_SIZES.iter().find(|size| socket.set_recv_buffer_size(**size).is_ok());
    let _ = BUFFER_SIZES.iter().find(|size| socket.set_send_buffer_size(**size).is_ok());
    forbid_fragmentation(&socket, address.is_ipv4());
    socket.set_nonblocking(true)?;
    socket.bind(&address.into())?;
    Ok(socket.into())
}

fn forbid_fragmentation(socket: &Socket, is_ipv4: bool) {
    let (level, option) = if is_ipv4 {
        (libc::IPPROTO_IP, libc::IP_DONTFRAG)
    } else {
        (libc::IPPROTO_IPV6, libc::IPV6_DONTFRAG)
    };
    let enabled: libc::c_int = 1;
    unsafe { libc::setsockopt(socket.as_raw_fd(), level, option, (&raw const enabled).cast(), 4) };
}
