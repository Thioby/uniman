use crate::unix::{execute_each, remove_files, replace_file};
use std::path::Path;
use std::{fs, io};

const PROGRAM: &str = "/usr/local/bin/uniman";
const UNIT: &str = "/etc/systemd/system/uniman.service";
const UNIT_CONTENT: &str = include_str!("../../deploy/uniman.service");
pub const TRAFFIC_FILE: Option<&str> = None;

pub fn install() -> io::Result<()> {
    replace_file(Path::new(PROGRAM), &fs::read(std::env::current_exe()?)?, 0o755)?;
    replace_file(Path::new(UNIT), UNIT_CONTENT.as_bytes(), 0o644)?;
    execute_each("systemctl", &["daemon-reload"])?;
    execute_each("systemctl", &["enable", "uniman.service"])?;
    execute_each("systemctl", &["restart", "uniman.service"])
}

pub fn uninstall() -> io::Result<()> {
    let _ = execute_each("systemctl", &["disable", "--now", "uniman.service"]);
    remove_files(&[UNIT, PROGRAM])?;
    execute_each("systemctl", &["daemon-reload"])
}
