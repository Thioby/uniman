use std::fmt::Arguments;

pub fn write(message: Arguments) {
    let mut time: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&libc::time(std::ptr::null_mut()), &mut time) };
    eprintln!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} uniman: {message}",
        time.tm_year + 1900,
        time.tm_mon + 1,
        time.tm_mday,
        time.tm_hour,
        time.tm_min,
        time.tm_sec
    );
}

macro_rules! log {
    ($($argument:tt)*) => { $crate::log::write(format_args!($($argument)*)) };
}

pub(crate) use log;
