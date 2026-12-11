//! `palmpad migrate` end to end: converts a legacy Python config directory
//! into the Rust format, refuses to clobber, and writes a machine-readable
//! report.
//!
//! These live in the CLI crate so `CARGO_BIN_EXE_palmpad` gives the path of
//! the binary Cargo just built.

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
    let dir =
        std::env::temp_dir().join(format!("palmpad-m4-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_legacy(dir: &Path) {
    std::fs::write(
        dir.join("dictionary.json"),
        r#"[
            {"id":"d1","name":"泥号","matchType":"literal","pattern":"泥号","replacement":"你好","enabled":true},
            {"id":"d1","name":"重复","matchType":"whole","pattern":"打开","replacement":"打开。","enabled":true}
        ]"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("commands.json"),
        r#"[
            {"id":"c1","name":"保存","matchType":"exact","matchPattern":"保存","actionType":"key","actionParams":"ctrl+s","enabled":true},
            {"id":"c2","name":"时间","matchType":"prefix","matchPattern":"几点了","actionType":"key","actionParams":"\"{time}\", enter","enabled":true}
        ]"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("settings.json"),
        r#"{
            "text_input_mode": "direct",
            "mobile_send_mode": "manual",
            "mobile_max_records": 99,
            "mobile_show_quick_bar": true,
            "mobile_quick_actions": [{"keys":"ctrl+a, delete","label":"清空"},{"keys":"ctrl+z"}],
            "hud_timeout_sec": 5,
            "auth_method": "tofu"
        }"#,
    )
    .unwrap();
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
fn dry_run_reports_without_writing() {
    let legacy = temp_dir("dry-src");
    write_legacy(&legacy);
    let target = temp_dir("dry-dst");
    let target_str = target.to_str().unwrap();

    let (ok, stdout, stderr) = run(&[
        "migrate",
        "--from",
        legacy.to_str().unwrap(),
        "--to",
        target_str,
        "--dry-run",
    ]);
    assert!(ok, "dry run failed: {stderr}");
    assert!(stdout.contains("dry run"), "{stdout}");
    assert!(stdout.contains("dictionary: 2 kept"), "{stdout}");
    assert!(stdout.contains("commands:   2 kept"), "{stdout}");
    // Nothing was written.
    assert!(!target.join("dictionary.json").exists());
    assert!(!target.join("commands.json").exists());
    assert!(!target.join("settings.json").exists());

    let _ = std::fs::remove_dir_all(&legacy);
    let _ = std::fs::remove_dir_all(&target);
}

#[test]
fn import_writes_loadable_files_and_protects_them() {
    let legacy = temp_dir("run-src");
    write_legacy(&legacy);
    let target = temp_dir("run-dst");
    let target_str = target.to_str().unwrap();
    let report = target.join("report.json");

    let (ok, stdout, stderr) = run(&[
        "migrate",
        "--from",
        legacy.to_str().unwrap(),
        "--to",
        target_str,
        "--report",
        report.to_str().unwrap(),
    ]);
    assert!(ok, "import failed: {stderr}");
    assert!(stdout.contains("wrote:"), "{stdout}");

    // Files exist and load back into the real pipeline.
    let pipeline = palmpad_server::commands::load_from_dir(&target);
    assert_eq!(pipeline.dictionary_len(), 2);
    assert_eq!(pipeline.command_len(), 2);
    assert_eq!(pipeline.apply_dictionary("泥号"), "你好");
    assert_eq!(pipeline.apply_dictionary("打开"), "打开。");

    let settings = palmpad_server::Settings::load(&target.join("settings.json"));
    assert_eq!(settings.insert_mode, palmpad_server::InsertMode::Direct);
    assert_eq!(settings.send_mode, palmpad_server::SendMode::Manual);
    assert_eq!(settings.max_records, 50, "clamped to the legacy maximum");
    assert!(settings.show_quick_bar);
    assert_eq!(settings.quick_actions.len(), 2);
    assert_eq!(
        settings.quick_actions[0].label.as_deref(),
        Some("清空"),
        "a user-chosen label survives"
    );

    // The JSON report is machine-readable and records the dropped keys.
    let text = std::fs::read_to_string(&report).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["dictionary"], 2);
    assert_eq!(value["commands"], 2);
    let notes = value["notes"].as_array().unwrap();
    assert!(notes
        .iter()
        .any(|note| note["name"] == "hud_timeout_sec" && note["fate"] == "dropped"));
    assert!(notes
        .iter()
        .any(|note| note["name"] == "auth_method" && note["fate"] == "dropped"));

    // A second run without --replace refuses instead of overwriting.
    let (ok, _stdout, stderr) = run(&[
        "migrate",
        "--from",
        legacy.to_str().unwrap(),
        "--to",
        target_str,
    ]);
    assert!(!ok, "a second import must refuse to clobber");
    assert!(stderr.contains("--replace"), "{stderr}");

    // With --replace it succeeds.
    let (ok, _stdout, stderr) = run(&[
        "migrate",
        "--from",
        legacy.to_str().unwrap(),
        "--to",
        target_str,
        "--replace",
    ]);
    assert!(ok, "replace run failed: {stderr}");

    let _ = std::fs::remove_dir_all(&legacy);
    let _ = std::fs::remove_dir_all(&target);
}

#[test]
fn a_missing_legacy_directory_fails_clearly() {
    let missing = temp_dir("missing").join("nope");
    let (ok, _stdout, stderr) = run(&["migrate", "--from", missing.to_str().unwrap()]);
    assert!(!ok);
    assert!(stderr.contains("not found"), "{stderr}");
    assert!(stderr.contains("--from"), "{stderr}");
}
