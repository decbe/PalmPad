//! Phone attachment policy: limits, validation and composition.
//!
//! The phone uploads a file with the `file_*` messages, receives its absolute
//! path in `file_result.path`, then sends that path in
//! `text_commit.attachments`. The host appends one path per line after the
//! typed text and inserts the result through the normal text pipeline. This
//! module owns the policy: what the phone is told it may send, which paths the
//! host accepts, and the exact text it builds.

use std::path::{Component, Path};

use serde_json::{json, Value};

use crate::devices::Device;

/// The phone composer sends at most this many files in one commit.
pub const MAX_FILES: usize = 3;
/// The phone composer refuses a larger single file. The transfer lane keeps
/// its own (larger) hard limit; this is the attachment policy advertised to
/// the phone and enforced again when the commit arrives.
pub const MAX_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_PATH_CHARS: usize = 4096;

/// Whether this device may use the attachment composer right now.
///
/// The composer needs `text` to insert the composed message and `files` to
/// upload the media; a host without a configured transfer root cannot return a
/// path at all.
pub fn availability(device: &Device, transfers_enabled: bool) -> (bool, Option<&'static str>) {
    if !device.has_scope("text") {
        (false, Some("电脑未授予文本权限"))
    } else if !device.has_scope("files") {
        (false, Some("电脑未授予文件权限"))
    } else if !transfers_enabled {
        (false, Some("电脑未开启文件接收"))
    } else {
        (true, None)
    }
}

/// The `config {key:"attachments"}` reply.
pub fn config_json(available: bool, detail: Option<&str>) -> Value {
    json!({
        "available": available,
        "max_files": MAX_FILES,
        "max_bytes": MAX_BYTES,
        "detail": detail,
    })
}

/// Validate the paths a phone wants to append to one commit.
///
/// The phone receives these strings verbatim from `file_result.path`, but they
/// are client input: they must stay inside the host's transfer root, be
/// absolute, and be one safe line so the composed message keeps its shape.
pub fn validate(paths: &[String], root: &Path) -> Result<(), String> {
    if paths.len() > MAX_FILES {
        return Err(format!("一次最多 {MAX_FILES} 个附件"));
    }
    for path in paths {
        if path.is_empty() {
            return Err("附件路径为空".into());
        }
        if path.chars().count() > MAX_PATH_CHARS {
            return Err("附件路径过长".into());
        }
        if path.chars().any(|ch| matches!(ch, '\r' | '\n' | '\0')) {
            return Err("附件路径包含非法字符".into());
        }
        let candidate = Path::new(path);
        if !candidate.is_absolute() {
            return Err("附件路径必须是绝对路径".into());
        }
        if candidate
            .components()
            .any(|part| matches!(part, Component::CurDir | Component::ParentDir))
        {
            return Err("附件路径不能包含 . 或 ..".into());
        }
        if candidate == root || !candidate.starts_with(root) {
            return Err("附件不在电脑的接收目录中".into());
        }
    }
    Ok(())
}

/// Build the text a commit inserts. With no attachments the caller's text is
/// passed through untouched, so text-only commits keep their old byte-for-byte
/// behavior. With attachments, one path per line follows the typed text; a
/// trailing newline in the text does not create a blank line.
pub fn compose(text: &str, paths: &[String]) -> String {
    if paths.is_empty() {
        return text.to_owned();
    }
    let head = text.trim_end();
    let joined = paths.join("\n");
    if head.is_empty() {
        return joined;
    }
    let mut out = String::with_capacity(head.len() + 1 + joined.len());
    out.push_str(head);
    out.push('\n');
    out.push_str(&joined);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(scopes: &[&str]) -> Device {
        let mut device = Device::new("phone", vec![7u8; 32]);
        device.scopes = scopes.iter().map(|scope| (*scope).to_owned()).collect();
        device
    }

    #[test]
    fn availability_needs_text_files_and_a_transfer_root() {
        assert_eq!(
            availability(&device(&["text", "files"]), true),
            (true, None)
        );
        assert_eq!(
            availability(&device(&["files"]), true),
            (false, Some("电脑未授予文本权限"))
        );
        assert_eq!(
            availability(&device(&["text"]), true),
            (false, Some("电脑未授予文件权限"))
        );
        assert_eq!(
            availability(&device(&["text", "files"]), false),
            (false, Some("电脑未开启文件接收"))
        );
        assert_eq!(
            availability(&device(&["files"]), false),
            (false, Some("电脑未授予文本权限")),
            "a missing scope is reported before a disabled transfer root"
        );
    }

    #[test]
    fn config_carries_the_limits_and_reason() {
        let value = config_json(false, Some("电脑未授予文件权限"));
        assert_eq!(value["available"], json!(false));
        assert_eq!(value["max_files"], json!(MAX_FILES));
        assert_eq!(value["max_bytes"], json!(MAX_BYTES));
        assert_eq!(value["detail"], json!("电脑未授予文件权限"));
        assert_eq!(config_json(true, None)["detail"], Value::Null);
    }

    fn transfer_root(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("palmpad-attachments-{tag}"))
    }

    #[test]
    fn accepts_paths_inside_the_transfer_root() {
        let root = transfer_root("accept");
        let paths = vec![
            root.join("a.png").to_string_lossy().into_owned(),
            root.join("b (1).jpg").to_string_lossy().into_owned(),
        ];
        assert!(validate(&paths, &root).is_ok());
    }

    #[test]
    fn rejects_paths_outside_or_relative_to_the_root() {
        let root = transfer_root("reject");
        let outside = transfer_root("outside").join("passwd");
        let traversal = root.join("..").join("secret.txt");
        let relative = std::path::PathBuf::from("Downloads/PalmPad/a.png");
        let sibling = root
            .with_file_name("palmpad-attachments-other")
            .join("a.png");
        for path in [outside, traversal, relative, root.clone(), sibling] {
            let path = path.to_string_lossy().into_owned();
            assert!(
                validate(std::slice::from_ref(&path), &root).is_err(),
                "{path} must be refused"
            );
        }
    }

    #[test]
    fn rejects_more_than_the_limit_and_multiline_paths() {
        let root = transfer_root("limits");
        let paths: Vec<String> = (0..=MAX_FILES)
            .map(|index| {
                root.join(format!("{index}.bin"))
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert!(validate(&paths, &root).is_err());
        let multiline = format!("{}\nnext", root.join("a").to_string_lossy());
        assert!(validate(&[multiline], &root).is_err());
        assert!(validate(&["".into()], &root).is_err());
        let too_long = root
            .join("x".repeat(MAX_PATH_CHARS))
            .to_string_lossy()
            .into_owned();
        assert!(validate(&[too_long], &root).is_err());
    }

    #[test]
    fn compose_appends_one_path_per_line() {
        let paths = vec![
            "/home/me/Downloads/PalmPad/a.png".to_owned(),
            "/home/me/Downloads/PalmPad/b.pdf".to_owned(),
        ];
        assert_eq!(
            compose("看看这两个", &paths),
            "看看这两个\n/home/me/Downloads/PalmPad/a.png\n/home/me/Downloads/PalmPad/b.pdf"
        );
        assert_eq!(
            compose("看看这两个\n", &paths),
            "看看这两个\n/home/me/Downloads/PalmPad/a.png\n/home/me/Downloads/PalmPad/b.pdf"
        );
        assert_eq!(
            compose("", &paths),
            "/home/me/Downloads/PalmPad/a.png\n/home/me/Downloads/PalmPad/b.pdf"
        );
        assert_eq!(
            compose("  ", &paths),
            "/home/me/Downloads/PalmPad/a.png\n/home/me/Downloads/PalmPad/b.pdf"
        );
    }

    #[test]
    fn compose_without_attachments_is_byte_for_byte_unchanged() {
        assert_eq!(compose("hello\n", &[]), "hello\n");
        assert_eq!(compose("", &[]), "");
    }
}
