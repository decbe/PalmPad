//! `palmpad audit` end to end: status, export and rotate, without a
//! running server.
//!
//! The command works on the JSONL files directly, so these tests build a data
//! dir by hand (including a rotated segment) and check what the binary reports
//! and writes.

use std::path::{Path, PathBuf};
use std::process::Command;

fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_palmpad"))
}

fn temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "palmpad-audit-cli-{name}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn entry(event: &str) -> String {
    format!("{{\"ts\":1,\"event\":\"{event}\",\"device_name\":\"Pixel\",\"detail\":{{}}}}\n")
}

fn events_in(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            value["event"].as_str().unwrap().to_string()
        })
        .collect()
}

fn run(args: &[&str]) -> (bool, String, String) {
    let output = Command::new(binary())
        .args(args)
        .output()
        .expect("run palmpad");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn status_reports_the_path_policy_and_segments() {
    let dir = temp_dir("status");
    std::fs::write(dir.join("audit.1.jsonl"), entry("older")).unwrap();
    std::fs::write(dir.join("audit.jsonl"), entry("newer")).unwrap();

    let (ok, stdout, stderr) = run(&[
        "audit",
        "status",
        "--data-dir",
        dir.to_str().unwrap(),
        "--max-bytes",
        "1024",
        "--keep",
        "2",
    ]);
    assert!(ok, "audit status failed: {stderr}");
    assert!(stdout.contains("audit log:"), "{stdout}");
    assert!(
        stdout.contains(&dir.join("audit.jsonl").display().to_string()),
        "{stdout}"
    );
    assert!(stdout.contains("rotate at 1024 bytes, keep 2"), "{stdout}");
    assert!(stdout.contains("files:     2"), "{stdout}");
    // Oldest first: the rotated segment is listed before the live log.
    let older = stdout.find("audit.1.jsonl").unwrap();
    let newer = stdout.rfind("audit.jsonl").unwrap();
    assert!(older < newer, "segments must be oldest first: {stdout}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_writes_every_segment_oldest_first() {
    let dir = temp_dir("export");
    std::fs::write(dir.join("audit.2.jsonl"), entry("first")).unwrap();
    std::fs::write(dir.join("audit.1.jsonl"), entry("second")).unwrap();
    std::fs::write(dir.join("audit.jsonl"), entry("third")).unwrap();
    let target = dir.join("out/all.jsonl");

    let (ok, _, stderr) = run(&[
        "audit",
        "export",
        target.to_str().unwrap(),
        "--data-dir",
        dir.to_str().unwrap(),
    ]);
    assert!(ok, "audit export failed: {stderr}");
    assert!(stderr.contains("3 line(s) from 3 file(s)"), "{stderr}");
    assert_eq!(events_in(&target), vec!["first", "second", "third"]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_defaults_to_a_file_in_the_current_directory() {
    let dir = temp_dir("export-default");
    std::fs::write(dir.join("audit.jsonl"), entry("only")).unwrap();
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();

    let output = Command::new(binary())
        .args(["audit", "export", "--data-dir", dir.to_str().unwrap()])
        .current_dir(&work)
        .output()
        .expect("run palmpad");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(events_in(&work.join("audit-export.jsonl")), vec!["only"]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rotate_moves_the_live_log_and_is_idempotent() {
    let dir = temp_dir("rotate");
    std::fs::write(dir.join("audit.jsonl"), entry("live")).unwrap();

    let (ok, stdout, stderr) = run(&["audit", "rotate", "--data-dir", dir.to_str().unwrap()]);
    assert!(ok, "audit rotate failed: {stderr}");
    assert!(stdout.contains("rotated:"), "{stdout}");
    assert_eq!(events_in(&dir.join("audit.1.jsonl")), vec!["live"]);
    assert_eq!(std::fs::metadata(dir.join("audit.jsonl")).unwrap().len(), 0);

    let (ok, stdout, stderr) = run(&["audit", "rotate", "--data-dir", dir.to_str().unwrap()]);
    assert!(ok, "second rotate failed: {stderr}");
    assert!(stdout.contains("nothing to rotate"), "{stdout}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_without_a_log_fails_and_creates_nothing() {
    let dir = temp_dir("missing");

    let (ok, stdout, stderr) = run(&["audit", "status", "--data-dir", dir.to_str().unwrap()]);
    assert!(ok, "status of an empty dir should still succeed: {stderr}");
    assert!(stdout.contains("none"), "{stdout}");
    assert!(
        !dir.join("audit.jsonl").exists(),
        "status must not create an empty log"
    );

    let target = dir.join("out.jsonl");
    let (ok, _, stderr) = run(&[
        "audit",
        "export",
        target.to_str().unwrap(),
        "--data-dir",
        dir.to_str().unwrap(),
    ]);
    assert!(!ok, "export without a log must fail");
    assert!(stderr.contains("no audit log"), "{stderr}");
    assert!(!target.exists());
    assert!(!dir.join("audit.jsonl").exists());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn help_and_bad_command_are_explicit() {
    let (ok, stdout, _) = run(&["audit", "--help"]);
    assert!(ok);
    assert!(stdout.contains("status"), "{stdout}");
    assert!(stdout.contains("export"), "{stdout}");
    assert!(stdout.contains("rotate"), "{stdout}");

    let (ok, _, stderr) = run(&["audit", "nonsense"]);
    assert!(!ok);
    assert!(stderr.contains("unknown audit command"), "{stderr}");
}
