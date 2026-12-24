use std::path::PathBuf;
use uniman::traffic::{Amount, Moment, Traffic, load, save};

const START: u64 = 1_800_000_000;

fn at(seconds: u64, day: &str) -> Moment {
    Moment { seconds: START + seconds, day: day.into() }
}

fn amount(received: u64, sent: u64) -> Amount {
    Amount { received, sent }
}

fn file(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("uniman-traffic-{name}-{}.json", std::process::id()))
}

#[test]
fn counts_only_what_was_added_since_the_last_look() {
    let mut traffic = Traffic::default();
    traffic.observe(amount(100, 10), &at(0, "2026-12-24"));
    traffic.observe(amount(150, 30), &at(1, "2026-12-24"));
    assert_eq!(traffic.report(&at(1, "2026-12-24")).today, amount(150, 30));
}

#[test]
fn a_new_session_adds_to_the_same_day() {
    let mut traffic = Traffic::default();
    traffic.observe(amount(100, 10), &at(0, "2026-12-24"));
    traffic.end_session();
    traffic.observe(amount(120, 5), &at(60, "2026-12-24"));
    assert_eq!(traffic.report(&at(60, "2026-12-24")).today, amount(220, 15));
}

#[test]
fn days_add_up_to_a_month_and_the_next_month_starts_from_zero() {
    let mut traffic = Traffic::default();
    traffic.observe(amount(100, 1), &at(0, "2026-12-30"));
    traffic.observe(amount(300, 3), &at(86_400, "2026-12-31"));
    let report = traffic.report(&at(86_400, "2026-12-31"));
    assert_eq!((report.today, report.month), (amount(200, 2), amount(300, 3)));
    let report = traffic.report(&at(172_800, "2027-01-01"));
    assert_eq!((report.today, report.month), (amount(0, 0), amount(0, 0)));
}

#[test]
fn last_hour_ends_with_the_newest_finished_sample() {
    let mut traffic = Traffic::default();
    traffic.observe(amount(1000, 100), &at(0, "2026-12-24"));
    traffic.observe(amount(1500, 100), &at(9, "2026-12-24"));
    traffic.observe(amount(1700, 200), &at(20, "2026-12-24"));
    let unfinished = traffic.report(&at(9, "2026-12-24"));
    assert_eq!(unfinished.received, vec![0; 360]);
    let report = traffic.report(&at(30, "2026-12-24"));
    assert_eq!(report.seconds_per_sample, 10);
    assert_eq!((report.received.len(), report.sent.len()), (360, 360));
    assert_eq!(report.received[357..], [1500, 0, 200]);
    assert_eq!(report.sent[357..], [100, 0, 100]);
}

#[test]
fn samples_older_than_an_hour_disappear_but_still_count_for_the_day() {
    let mut traffic = Traffic::default();
    traffic.observe(amount(500, 0), &at(0, "2026-12-24"));
    traffic.observe(amount(500, 0), &at(3_620, "2026-12-24"));
    let report = traffic.report(&at(3_620, "2026-12-24"));
    assert_eq!(report.received.iter().sum::<u64>(), 0);
    assert_eq!(report.today, amount(500, 0));
}

#[test]
fn a_clock_moved_back_does_not_lose_the_totals() {
    let mut traffic = Traffic::default();
    traffic.observe(amount(500, 0), &at(7_200, "2026-12-24"));
    traffic.observe(amount(800, 0), &at(0, "2026-12-24"));
    let report = traffic.report(&at(10, "2026-12-24"));
    assert_eq!(report.received[359], 300);
    assert_eq!(report.today, amount(800, 0));
}

#[test]
fn totals_survive_a_restart() {
    let path = file("restart");
    let mut traffic = Traffic::default();
    traffic.observe(amount(500, 50), &at(0, "2026-12-24"));
    save(&path, &traffic.unsaved_days().unwrap()).unwrap();
    assert!(traffic.unsaved_days().is_none());
    let mut restored = Traffic::with_days(load(&path).unwrap());
    restored.observe(amount(10, 1), &at(60, "2026-12-24"));
    assert_eq!(restored.report(&at(60, "2026-12-24")).month, amount(510, 51));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn keeps_two_months_of_days() {
    let mut traffic = Traffic::default();
    for day in 0..100 {
        traffic.observe(amount(day + 1, 0), &at(day * 86_400, &format!("2026-{:02}-{:02}", day / 28 + 1, day % 28 + 1)));
    }
    assert_eq!(traffic.unsaved_days().unwrap().len(), 62);
}

#[test]
fn a_missing_file_is_empty_and_a_broken_one_is_an_error() {
    assert!(load(&file("missing")).unwrap().is_empty());
    let path = file("broken");
    std::fs::write(&path, "{").unwrap();
    assert!(load(&path).is_err());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn today_is_a_calendar_date() {
    let now = Moment::now();
    assert!(now.seconds > START - 86_400 * 365);
    assert_eq!((now.day.len(), &now.day[4..5], &now.day[7..8]), (10, "-", "-"));
}
