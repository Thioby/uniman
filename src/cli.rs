use crate::invite::parse_invite;
use crate::system::{Cidr, PRIVATE_IPV4, PRIVATE_IPV6, Routing, parsed};
use std::path::PathBuf;

pub const HELP: &str = "\
uniman - fast UniFi Teleport client

  uniman pair <https://teleport.ui.link/UUID>   pair with a console (once, without sudo)
  sudo uniman install                           install the background service (once)
  uniman up                                     connect, all traffic through the tunnel
  uniman up --route <CIDR>...                   connect, only the given networks
  uniman up --private-ipv4 --private-ipv6       connect, only private networks
  uniman status                                 show the connection
  uniman down                                   disconnect
  sudo uniman uninstall                         remove the background service

Without the service, sudo uniman up keeps the tunnel in the terminal.

options:
  --route <CIDR>     network reached through the tunnel (repeatable)
  --private-ipv4     private IPv4 networks (10/8, 172.16/12, 192.168/16) through the tunnel
  --private-ipv6     private IPv6 networks (fd00::/8) through the tunnel
  --dns <domain>     with networks: resolve this domain through the console (repeatable)
  --session <path>   session file (default ~/.config/uniman/session.json)
";

#[derive(Debug)]
pub struct UpOptions {
    pub routing: Routing,
    pub dns_domains: Vec<String>,
    pub session: Option<PathBuf>,
}

#[derive(Debug)]
pub enum Command {
    Pair { invite: String, session: Option<PathBuf> },
    Up(UpOptions),
    Down,
    Status,
    Daemon,
    Install,
    Uninstall,
    Help,
    Version,
}

pub fn parse(mut arguments: impl Iterator<Item = String>) -> Result<Command, String> {
    let command = arguments.next();
    let is_up = command.as_deref() == Some("up");
    let accepts_session = is_up || command.as_deref() == Some("pair");
    let mut positional = vec![];
    let (mut networks, mut dns_domains, mut session) = (Vec::<Cidr>::new(), vec![], None);
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or_else(|| format!("{argument} needs a value"));
        match argument.as_str() {
            "--route" if is_up => networks.push(value()?.parse()?),
            "--private-ipv4" if is_up => networks.extend(parsed(&PRIVATE_IPV4)),
            "--private-ipv6" if is_up => networks.extend(parsed(&PRIVATE_IPV6)),
            "--dns" if is_up => dns_domains.push(value()?),
            "--session" if accepts_session => session = Some(value()?.into()),
            option if option.starts_with('-') => return Err(format!("unknown option {option}")),
            _ => positional.push(argument),
        }
    }
    match (command.as_deref(), positional.as_slice()) {
        (Some("pair"), [invite]) => Ok(Command::Pair { invite: parse_invite(invite)?, session }),
        (Some("pair"), _) => Err("pair needs exactly one invite link".into()),
        (Some("up"), []) if networks.is_empty() && !dns_domains.is_empty() => {
            Err("--dns only makes sense together with networks".into())
        }
        (Some("up"), []) => {
            let routing = if networks.is_empty() { Routing::Full } else { Routing::Split(networks) };
            Ok(Command::Up(UpOptions { routing, dns_domains, session }))
        }
        (Some("down"), []) => Ok(Command::Down),
        (Some("status"), []) => Ok(Command::Status),
        (Some("daemon"), []) => Ok(Command::Daemon),
        (Some("install"), []) => Ok(Command::Install),
        (Some("uninstall"), []) => Ok(Command::Uninstall),
        (None | Some("help" | "--help" | "-h"), []) => Ok(Command::Help),
        (Some("version" | "--version" | "-V"), []) => Ok(Command::Version),
        _ => Err("unknown command, see uniman help".into()),
    }
}
