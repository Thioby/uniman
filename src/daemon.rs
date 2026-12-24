use crate::log::log;
use crate::control::{Connection, Switch};
use std::sync::atomic::AtomicBool;

pub fn keep_connecting(
    switch: &Switch,
    terminated: &AtomicBool,
    mut connect: impl FnMut(&Connection) -> Result<(), String>,
) {
    while let Some(connection) = switch.next_connection(terminated) {
        match connect(&connection) {
            Ok(()) => switch.reset("stopped", None),
            Err(error) => {
                log!("{error}");
                switch.reset("failed", Some(error));
            }
        }
    }
}
