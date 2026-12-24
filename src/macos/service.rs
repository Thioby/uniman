use crate::unix::{execute_each, remove_files, replace_file};
use std::path::Path;
use std::{fs, io};

const LABEL: &str = "com.uniman.daemon";
const PROGRAM: &str = "/Library/PrivilegedHelperTools/com.uniman.daemon";
const PLIST: &str = "/Library/LaunchDaemons/com.uniman.daemon.plist";
const PLIST_CONTENT: &str = include_str!("../../deploy/com.uniman.daemon.plist");
pub const TRAFFIC_FILE: Option<&str> = Some(TRAFFIC);
const TRAFFIC: &str = "/var/db/uniman-traffic.json";
const LAUNCHCTL: &str = "/bin/launchctl";

pub fn install() -> io::Result<()> {
    unload();
    replace_file(Path::new(PROGRAM), &fs::read(std::env::current_exe()?)?, 0o755)?;
    replace_file(Path::new(PLIST), PLIST_CONTENT.as_bytes(), 0o644)?;
    execute_each(LAUNCHCTL, &["bootstrap", "system", PLIST])
}

pub fn uninstall() -> io::Result<()> {
    unload();
    remove_files(&[PLIST, PROGRAM, TRAFFIC])
}

fn unload() {
    let _ = execute_each(LAUNCHCTL, &["bootout", &format!("system/{LABEL}")]);
}
