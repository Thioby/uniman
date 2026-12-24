use std::collections::HashMap;
use std::net::SocketAddr;

const WAIT_SEQUENCE: [u32; 5] = [2000, 1000, 500, 250, 125];

#[derive(Default)]
pub struct Nomination {
    completed_steps: HashMap<SocketAddr, usize>,
    selected: Option<SocketAddr>,
    first_inbound: Option<SocketAddr>,
}

impl Nomination {
    pub fn observe(&mut self, from: SocketAddr, wait: Option<u32>) {
        self.first_inbound.get_or_insert(from);
        let step = self.completed_steps.entry(from).or_default();
        if wait.is_some() && WAIT_SEQUENCE.get(*step).copied() == wait {
            *step += 1;
            if *step == WAIT_SEQUENCE.len() {
                self.selected.get_or_insert(from);
            }
        }
    }

    pub fn selected(&self) -> Option<SocketAddr> {
        self.selected
    }

    pub fn first_inbound(&self) -> Option<SocketAddr> {
        self.first_inbound
    }
}

pub fn parse_wait(data: &[u8]) -> Option<u32> {
    let json: serde_json::Value = serde_json::from_slice(data).ok()?;
    json["wait"].as_u64()?.try_into().ok()
}
