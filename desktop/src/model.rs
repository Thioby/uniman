use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, ErrorKind};

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Missing,
    Forbidden,
    Outdated,
    Ready,
}

impl Service {
    pub fn from_answer(answer: &io::Result<Value>) -> Self {
        match answer {
            Ok(status) if status["version"] == uniman::VERSION => Self::Ready,
            Ok(_) => Self::Outdated,
            Err(error) if error.kind() == ErrorKind::PermissionDenied => Self::Forbidden,
            Err(_) => Self::Missing,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preferences {
    pub routes_everything: bool,
    pub networks: String,
    pub domains: String,
}

impl Preferences {
    pub fn arguments(&self) -> Result<Vec<String>, String> {
        let mut arguments = vec!["up".to_owned()];
        if self.routes_everything {
            return Ok(arguments);
        }
        for (option, text) in [("--route", &self.networks), ("--dns", &self.domains)] {
            for item in items(text) {
                arguments.extend([option.to_owned(), item.to_owned()]);
            }
        }
        if items(&self.networks).next().is_none() {
            return Err("Podaj co najmniej jedną sieć".into());
        }
        Ok(arguments)
    }
}

fn items(text: &str) -> impl Iterator<Item = &str> {
    text.split(|character: char| character == ',' || character.is_whitespace()).filter(|item| !item.is_empty())
}

pub fn last_line(output: &[u8]) -> String {
    let output = String::from_utf8_lossy(output);
    let last = output.lines().rfind(|line| !line.trim().is_empty());
    last.unwrap_or("Polecenie nie powiodło się").to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    fn preferences(routes_everything: bool, networks: &str, domains: &str) -> Preferences {
        Preferences { routes_everything, networks: networks.into(), domains: domains.into() }
    }

    #[test]
    fn selected_networks_become_arguments() {
        assert_eq!(
            preferences(false, "192.168.1.0/24, 10.0.0.0/8\n", "home.arpa").arguments().unwrap(),
            ["up", "--route", "192.168.1.0/24", "--route", "10.0.0.0/8", "--dns", "home.arpa"]
        );
    }

    #[test]
    fn full_routing_ignores_networks_and_domains() {
        assert_eq!(preferences(true, "192.168.1.0/24", "home.arpa").arguments().unwrap(), ["up"]);
    }

    #[test]
    fn empty_selection_never_turns_into_full_routing() {
        assert!(preferences(false, " , ", "").arguments().is_err());
    }

    #[test]
    fn recognises_service_from_its_answer() {
        let running = |version: &str| Ok(serde_json::json!({"version": version, "state": "stopped"}));
        assert_eq!(Service::from_answer(&running(uniman::VERSION)), Service::Ready);
        assert_eq!(Service::from_answer(&running("0.0.1")), Service::Outdated);
        assert_eq!(Service::from_answer(&Err(Error::from(ErrorKind::NotFound))), Service::Missing);
        assert_eq!(Service::from_answer(&Err(Error::from(ErrorKind::ConnectionRefused))), Service::Missing);
        assert_eq!(Service::from_answer(&Err(Error::from(ErrorKind::PermissionDenied))), Service::Forbidden);
    }

    #[test]
    fn reports_only_the_last_line_of_errors() {
        assert_eq!(last_line(b"uniman: waiting for the console...\nuniman: access refused\n\n"), "uniman: access refused");
        assert_eq!(last_line(b""), "Polecenie nie powiodło się");
    }
}
