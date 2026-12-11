//! `palmpad diagnose` end to end: text output, `--json`, `--export`, and
//! the guarantee that the report can be shared — recognised text, clipboard
//! content and full device keys never appear in it.
//!
//! These live in the CLI crate so `CARGO_BIN_EXE_palmpad` gives the path of
//! the binary Cargo just built.

use std::path::{Path, PathBuf};
use std::process::Command;

use palmpad_server::DeviceStore;

fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_palmpad"))
}

fn temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "palmpad-diag-cli-{name}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_fixture(dir: &Path) {
    std::fs::write(
        dir.join("dictionary.json"),
        r#"[{"id":"d1","name":"泥号","matchType":"literal","pattern":"泥号","replacement":"你好","enabled":true}]"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("commands.json"),
        r#"[{"id":"c1","name":"保存","matchType":"exact","matchPattern":"保存","actionType":"key","actionParams":"ctrl+s","enabled":true}]"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("settings.json"),
        r#"{"insert_mode":"direct","send_mode":"manual","max_records":20,
            "quick_actions":[{"keys":"ctrl+z"}],"hud_font_size":18}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("audit.jsonl"),
        concat!(
            r#"{"ts":1765324800,"event":"pair","device_name":"Pixel","detail":{}}"#,
            "\n",
            r#"{"ts":1765324801,"event":"text_commit","device_name":"Pixel","detail":{"text":"秘密内容","chars":4}}"#,
            "\n"
        ),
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
fn text_mode_summarises_and_redacts() {
    let dir = temp_dir("text");
    write_fixture(&dir);

    let (ok, stdout, stderr) = run(&["diagnose", "--data-dir", dir.to_str().unwrap()]);
    assert!(ok, "diagnose failed: {stderr}");
    assert!(stdout.contains("palmpad"), "{stdout}");
    assert!(stdout.contains("platform"), "{stdout}");
    assert!(
        stdout.contains("config     1 dictionary, 1 commands"),
        "{stdout}"
    );
    assert!(stdout.contains("insert=direct"), "{stdout}");
    assert!(stdout.contains("send=manual"), "{stdout}");
    assert!(stdout.contains("text_commit"), "{stdout}");
    assert!(stdout.contains("[redacted]"), "{stdout}");
    assert!(
        !stdout.contains("秘密内容"),
        "recognised text must never appear: {stdout}"
    );
    // A fresh directory has no registry, which is a warning, not a failure.
    assert!(stdout.contains("no device registry"), "{stdout}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn json_mode_is_machine_readable() {
    let dir = temp_dir("json");
    write_fixture(&dir);

    let (ok, stdout, stderr) = run(&["diagnose", "--data-dir", dir.to_str().unwrap(), "--json"]);
    assert!(ok, "diagnose --json failed: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("stdout is JSON");

    assert_eq!(value["app"]["name"], "palmpad");
    assert_eq!(value["app"]["protocol"], 4);
    assert!(value["platform"]["os"].is_string());
    assert_eq!(value["config"]["dictionary"], 1);
    assert_eq!(value["config"]["commands"], 1);
    assert_eq!(value["settings"]["insert_mode"], "direct");
    assert_eq!(value["settings"]["send_mode"], "manual");
    assert_eq!(
        value["settings"]["unknown_keys"],
        serde_json::json!(["hud_font_size"])
    );
    assert_eq!(value["audit"]["total_lines"], 2);
    assert_eq!(value["audit"]["tail"][1]["event"], "text_commit");
    assert_eq!(value["audit"]["tail"][1]["detail"]["text"], "[redacted]");
    assert_eq!(value["devices"], serde_json::json!([]));
    assert!(value["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|warning| warning.as_str().unwrap().contains("no device registry")));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_writes_a_shareable_bundle() {
    let dir = temp_dir("export");
    write_fixture(&dir);
    let target = dir.join("nested/bundle.json");

    let (ok, _stdout, stderr) = run(&[
        "diagnose",
        "--data-dir",
        dir.to_str().unwrap(),
        "--export",
        target.to_str().unwrap(),
    ]);
    assert!(ok, "diagnose --export failed: {stderr}");
    assert!(
        target.is_file(),
        "the export must create its parent directory"
    );

    let text = std::fs::read_to_string(&target).unwrap();
    assert!(
        !text.contains("秘密内容"),
        "the bundle must be safe to share"
    );
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["config"]["dictionary"], 1);
    assert_eq!(value["audit"]["tail"][1]["detail"]["text"], "[redacted]");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_audit_tail_length_follows_the_flag() {
    let dir = temp_dir("tail");
    let mut text = String::new();
    for index in 1..=30u64 {
        text.push_str(&format!(
            "{{\"ts\":{index},\"event\":\"e{index}\",\"detail\":{{}}}}\n"
        ));
    }
    std::fs::write(dir.join("audit.jsonl"), text).unwrap();

    let (ok, stdout, stderr) = run(&[
        "diagnose",
        "--data-dir",
        dir.to_str().unwrap(),
        "--json",
        "--audit-tail",
        "3",
    ]);
    assert!(ok, "diagnose failed: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["audit"]["total_lines"], 30);
    assert_eq!(value["audit"]["tail"].as_array().unwrap().len(), 3);
    assert_eq!(value["audit"]["tail"][2]["event"], "e30");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn paired_devices_are_listed_without_their_keys() {
    let dir = temp_dir("devices");
    {
        let store = palmpad_server::SqliteDeviceStore::open(dir.join("devices.db")).unwrap();
        store.insert(palmpad_server::Device::new("Pixel", vec![0xab; 32]));
    }

    let (ok, stdout, stderr) = run(&["diagnose", "--data-dir", dir.to_str().unwrap(), "--json"]);
    assert!(ok, "diagnose failed: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let devices = value["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0]["name"], "Pixel");
    assert_eq!(devices[0]["key_prefix"], "abababab");
    assert!(devices[0]["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s == "text"));
    assert!(
        !stdout.contains(&"ab".repeat(32)),
        "the full public key must not be printed"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn diagnosing_an_empty_directory_creates_nothing() {
    let dir = temp_dir("empty");
    let (ok, stdout, stderr) = run(&["diagnose", "--data-dir", dir.to_str().unwrap()]);
    assert!(ok, "diagnose on an empty dir failed: {stderr}");
    assert!(stdout.contains("no device registry"), "{stdout}");
    assert!(
        !dir.join("devices.db").exists(),
        "diagnose must not create a registry"
    );
    let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
    assert!(entries.is_empty(), "diagnose wrote files: {entries:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn help_and_bad_options_are_explicit() {
    let (ok, stdout, _stderr) = run(&["diagnose", "--help"]);
    assert!(ok);
    assert!(stdout.contains("palmpad diagnose"), "{stdout}");
    assert!(stdout.contains("--export"), "{stdout}");

    let (ok, _stdout, stderr) = run(&["diagnose", "--nope"]);
    assert!(!ok);
    assert!(stderr.contains("unknown diagnose option"), "{stderr}");

    let (ok, _stdout, stderr) = run(&["diagnose", "--audit-tail", "many"]);
    assert!(!ok);
    assert!(stderr.contains("--audit-tail needs a number"), "{stderr}");
}
