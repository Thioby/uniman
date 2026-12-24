use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

const LABEL: &str = "com.uniman.daemon";
const PROGRAM: &str = "/Library/PrivilegedHelperTools/com.uniman.daemon";
const PLIST: &str = "/Library/LaunchDaemons/com.uniman.daemon.plist";
const PLIST_CONTENT: &str = include_str!("../deploy/com.uniman.daemon.plist");

pub fn install() -> io::Result<()> {
    unload();
    replace(Path::new(PROGRAM), &fs::read(std::env::current_exe()?)?, 0o755)?;
    replace(Path::new(PLIST), PLIST_CONTENT.as_bytes(), 0o644)?;
    launchctl(&["bootstrap", "system", PLIST])
}

pub fn uninstall() -> io::Result<()> {
    unload();
    for path in [PLIST, PROGRAM] {
        match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

fn unload() {
    let _ = launchctl(&["bootout", &format!("system/{LABEL}")]);
}

fn replace(path: &Path, content: &[u8], mode: u32) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    let temporary = path.with_extension("new");
    fs::write(&temporary, content)?;
    fs::set_permissions(&temporary, Permissions::from_mode(mode))?;
    fs::rename(&temporary, path)
}

fn launchctl(arguments: &[&str]) -> io::Result<()> {
    let output = Command::new("/bin/launchctl").args(arguments).stdin(Stdio::null()).output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(String::from_utf8_lossy(&output.stderr).trim().to_owned()))
}
