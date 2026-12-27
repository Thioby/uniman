#[test]
fn fingerprint_is_the_start_of_the_binary_sha256() {
    let file = std::env::temp_dir().join(format!("uniman-fingerprint-{}", std::process::id()));
    std::fs::write(&file, "uniman").unwrap();
    assert_eq!(uniman::fingerprint(&file).as_deref(), Some("8f48a67faaabb18d7ebcec54bec85c3b"));
    std::fs::remove_file(&file).unwrap();
    assert_eq!(uniman::fingerprint(&file), None);
}

#[test]
fn status_reports_the_running_binary() {
    let running = std::env::current_exe().unwrap();
    let status = uniman::client::Status::idle("stopped", None);
    assert_eq!(status.build, uniman::fingerprint(&running).as_deref());
    assert!(status.build.is_some());
}
