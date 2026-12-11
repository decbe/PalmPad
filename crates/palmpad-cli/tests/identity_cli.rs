//! The PC identity survives a restart.
//!
//! Every paired phone stores the PC public key from the QR and reconnects with
//! Noise `IK` against it. If the server generated a fresh key on each boot, a
//! reboot would silently invalidate every pairing. This drives the real binary
//! twice against one data dir and compares the `pk=` in the printed pairing URI.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_palmpad"))
}

fn temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "palmpad-identity-cli-{name}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Start the server on an ephemeral port and return the `pk=` from its pairing
/// URI, plus the still-running child so the caller can stop it.
fn start_and_read_pk(dir: &Path) -> (String, Child) {
    let mut child = Command::new(binary())
        .arg("127.0.0.1:0")
        .env("PALMPAD_DATA_DIR", dir)
        .env("PALMPAD_AUTO_APPROVE", "1")
        .env("PALMPAD_TEXT_SINK", "log")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn palmpad");

    let stdout = child.stdout.take().expect("stdout is piped");
    let mut lines = BufReader::new(stdout).lines();
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let Some(line) = lines.next() else {
            break;
        };
        let line = line.expect("read server stdout");
        if let Some(rest) = line.trim().strip_prefix("pair:") {
            let uri = rest.trim();
            let pk = uri
                .split(['&', '?'])
                .find_map(|part| part.strip_prefix("pk="))
                .unwrap_or_else(|| panic!("no pk= in {uri}"))
                .to_string();
            return (pk, child);
        }
    }
    stop(child);
    panic!("server never printed a pairing URI");
}

fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn the_pc_public_key_is_the_same_after_a_restart() {
    let dir = temp_dir("restart");

    let (first, child) = start_and_read_pk(&dir);
    stop(child);
    assert!(!first.is_empty(), "the QR must carry a public key");

    let key_path = dir.join("identity.key");
    assert!(
        key_path.is_file(),
        "the first run must persist the identity"
    );
    let text = std::fs::read_to_string(&key_path).unwrap();
    assert_eq!(
        text.trim().len(),
        64,
        "the file holds one 32-byte hex private key"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the private key must not be world-readable");
    }

    let (second, child) = start_and_read_pk(&dir);
    stop(child);
    assert_eq!(
        first, second,
        "a restart must reuse the key a paired phone already stored"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn two_data_dirs_are_two_different_pcs() {
    let one = temp_dir("one");
    let two = temp_dir("two");

    let (first, child) = start_and_read_pk(&one);
    stop(child);
    let (second, child) = start_and_read_pk(&two);
    stop(child);
    assert_ne!(
        first, second,
        "separate installs must not share an identity"
    );

    let _ = std::fs::remove_dir_all(&one);
    let _ = std::fs::remove_dir_all(&two);
}

#[test]
fn a_corrupt_key_file_stops_the_server_instead_of_rekeying() {
    let dir = temp_dir("corrupt");
    std::fs::write(dir.join("identity.key"), "not a key\n").unwrap();

    let output = Command::new(binary())
        .arg("127.0.0.1:0")
        .env("PALMPAD_DATA_DIR", &dir)
        .env("PALMPAD_TEXT_SINK", "log")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .expect("run palmpad");

    assert!(
        !output.status.success(),
        "a broken identity must be an error, not a silent new key"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("identity.key"), "{stderr}");
    assert!(
        stderr.contains("delete it to re-pair"),
        "the message must say how to recover: {stderr}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
