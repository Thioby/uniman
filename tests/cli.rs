use uniman::cli::{Command, parse};
use uniman::system::Routing;

fn parsed(line: &str) -> Result<Command, String> {
    parse(line.split_whitespace().map(str::to_owned))
}

#[test]
fn up_defaults_to_full_tunnel() {
    let Ok(Command::Up(options)) = parsed("up") else { panic!() };
    assert!(matches!(options.routing, Routing::Full));
}

#[test]
fn routes_switch_to_split_tunnel() {
    let line = "up --route 192.168.1.0/24 --route 10.0.0.0/8 --dns home.arpa --session /tmp/s.json";
    let Ok(Command::Up(options)) = parsed(line) else { panic!() };
    let Routing::Split(networks) = options.routing else { panic!() };
    assert_eq!(networks.len(), 2);
    assert_eq!(options.dns_domains, ["home.arpa"]);
    assert_eq!(options.session.unwrap().to_str(), Some("/tmp/s.json"));
}

#[test]
fn split_dns_requires_a_route() {
    assert!(parsed("up --dns home.arpa").is_err());
}

#[test]
fn pair_validates_invite() {
    assert!(parsed("pair").is_err());
    assert!(parsed("pair nonsense").is_err());
    let link = "pair https://teleport.ui.link/123E4567-e89b-12d3-a456-426614174000";
    let Ok(Command::Pair { invite, .. }) = parsed(link) else { panic!() };
    assert_eq!(invite, "123e4567-e89b-12d3-a456-426614174000");
}

#[test]
fn rejects_unknown_input() {
    assert!(parsed("up --bogus").is_err());
    assert!(parsed("up --route").is_err());
    assert!(parsed("up --route 1.2.3.4/99").is_err());
    assert!(parsed("fly").is_err());
    assert!(parsed("down now").is_err());
}

#[test]
fn no_arguments_show_help() {
    assert!(matches!(parsed(""), Ok(Command::Help)));
}

#[test]
fn service_commands_take_no_arguments() {
    assert!(matches!(parsed("daemon"), Ok(Command::Daemon)));
    assert!(matches!(parsed("install"), Ok(Command::Install)));
    assert!(matches!(parsed("uninstall"), Ok(Command::Uninstall)));
    assert!(parsed("install here").is_err());
}

#[test]
fn private_networks_combine_with_routes() {
    let line = "up --private-ipv4 --private-ipv6 --route 100.64.0.0/10 --dns home.arpa";
    let Ok(Command::Up(options)) = parsed(line) else { panic!() };
    let Routing::Split(networks) = options.routing else { panic!() };
    let names: Vec<String> = networks.iter().map(ToString::to_string).collect();
    assert_eq!(names, ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "fd00::/8", "100.64.0.0/10"]);
    let Ok(Command::Up(options)) = parsed("up --private-ipv6") else { panic!() };
    let Routing::Split(networks) = options.routing else { panic!() };
    assert_eq!(networks.iter().map(ToString::to_string).collect::<Vec<_>>(), ["fd00::/8"]);
    assert!(parsed("down --private-ipv4").is_err());
}
