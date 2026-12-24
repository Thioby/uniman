use crate::unix::{local_time, replace_file};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io};

const SECONDS_PER_SAMPLE: u64 = 10;
const SAMPLES: u64 = 360;
const KEPT_DAYS: usize = 62;
const MONTH_LENGTH: usize = "2026-12".len();

pub type Days = BTreeMap<String, Amount>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Amount {
    pub received: u64,
    pub sent: u64,
}

impl Amount {
    fn add(&mut self, other: Amount) {
        self.received += other.received;
        self.sent += other.sent;
    }

    fn since(self, earlier: Amount) -> Amount {
        Amount {
            received: self.received.saturating_sub(earlier.received),
            sent: self.sent.saturating_sub(earlier.sent),
        }
    }
}

pub struct Moment {
    pub seconds: u64,
    pub day: String,
}

impl Moment {
    pub fn now() -> Self {
        let seconds = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        let time = local_time();
        let day = format!("{:04}-{:02}-{:02}", time.tm_year + 1900, time.tm_mon + 1, time.tm_mday);
        Self { seconds, day }
    }

    fn sample(&self) -> u64 {
        self.seconds / SECONDS_PER_SAMPLE
    }
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub today: Amount,
    pub month: Amount,
    pub seconds_per_sample: u64,
    pub received: Vec<u64>,
    pub sent: Vec<u64>,
}

#[derive(Default)]
pub struct Traffic {
    days: Days,
    samples: BTreeMap<u64, Amount>,
    counted: Amount,
    is_unsaved: bool,
}

impl Traffic {
    pub fn with_days(days: Days) -> Self {
        Self { days, ..Self::default() }
    }

    pub fn observe(&mut self, session: Amount, now: &Moment) {
        let added = session.since(self.counted);
        self.counted = session;
        if added == Amount::default() {
            return;
        }
        self.days.entry(now.day.clone()).or_default().add(added);
        while self.days.len() > KEPT_DAYS {
            self.days.pop_first();
        }
        let current = now.sample();
        self.samples.retain(|sample, _| (current.saturating_sub(SAMPLES)..=current).contains(sample));
        self.samples.entry(current).or_default().add(added);
        self.is_unsaved = true;
    }

    pub fn end_session(&mut self) {
        self.counted = Amount::default();
    }

    pub fn report(&self, now: &Moment) -> Report {
        let mut month = Amount::default();
        let this_month = &now.day[..MONTH_LENGTH];
        self.days.iter().filter(|(day, _)| day.starts_with(this_month)).for_each(|(_, amount)| month.add(*amount));
        let finished = now.sample().saturating_sub(SAMPLES)..now.sample();
        let samples = finished.map(|sample| self.samples.get(&sample).copied().unwrap_or_default());
        let (received, sent) = samples.map(|amount| (amount.received, amount.sent)).unzip();
        Report {
            today: self.days.get(&now.day).copied().unwrap_or_default(),
            month,
            seconds_per_sample: SECONDS_PER_SAMPLE,
            received,
            sent,
        }
    }

    pub fn unsaved_days(&mut self) -> Option<Days> {
        std::mem::take(&mut self.is_unsaved).then(|| self.days.clone())
    }
}

pub fn load(path: &Path) -> io::Result<Days> {
    match fs::read(path) {
        Ok(content) => Ok(serde_json::from_slice(&content)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Days::new()),
        Err(error) => Err(error),
    }
}

pub fn save(path: &Path, days: &Days) -> io::Result<()> {
    replace_file(path, &serde_json::to_vec(days)?, 0o600)
}
