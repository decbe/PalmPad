//! Dictionary and command pipeline.
//!
//! The phone sends raw recognised text. On the PC, before anything is typed:
//!
//! 1. **Dictionary** rewrites known recognition errors (`literal`, `whole`,
//!    `regex`, all case-insensitive).
//! 2. **Commands** match the rewritten text (`exact`, `prefix`, `regex`) and
//!    run a locally configured action (`key` sequence or `exec`).
//! 3. Anything that matches nothing is typed normally.
//!
//! Both lists come from the PC's own JSON files (`dictionary.json`,
//! `commands.json`, the same shape the original Python app used). A phone can
//! never create or edit a command; it can only trigger a pre-configured one,
//! and `exec` runs without a shell.

use std::collections::HashMap;
use std::process::Command;
use std::sync::{Arc, Mutex};

use palmpad_input::TextMode;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::devices::Device;
use crate::text::{TextOutcome, TextSink};

/// A dictionary rewrite rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictionaryEntry {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "matchType")]
    pub match_type: String,
    pub pattern: String,
    #[serde(default)]
    pub replacement: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// A locally configured voice command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceCommand {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "matchType")]
    pub match_type: String,
    #[serde(rename = "matchPattern")]
    pub match_pattern: String,
    #[serde(rename = "actionType")]
    pub action_type: String,
    #[serde(rename = "actionParams", default)]
    pub action_params: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// Result of a command match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandMatch {
    pub command: VoiceCommand,
    /// Text the prefix/regex rule consumed (for `{prefix}` / `{content}`).
    pub prefix: String,
    /// Remainder after the prefix (for `{content}`).
    pub content: String,
    /// Regex capture groups; `groups[0]` is the whole match.
    pub groups: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandOutcome {
    /// A command matched and its action ran.
    Ran { name: String },
    /// A command matched but running it failed.
    Failed { name: String, detail: String },
}

/// Compiled dictionary + command lists.
pub struct CommandPipeline {
    dictionary: Vec<CompiledDictionary>,
    commands: Vec<VoiceCommand>,
    /// Case-insensitive matching is the documented behaviour for both lists.
    ignore_case: bool,
}

struct CompiledDictionary {
    entry: DictionaryEntry,
    regex: Option<Regex>,
}

impl CommandPipeline {
    pub fn new(dictionary: Vec<DictionaryEntry>, commands: Vec<VoiceCommand>) -> Self {
        let dictionary = dictionary
            .into_iter()
            .filter(|entry| entry.enabled)
            .map(|entry| {
                let regex = match entry.match_type.as_str() {
                    "literal" => build_regex(&regex::escape(&entry.pattern), true).ok(),
                    "regex" => build_regex(&entry.pattern, true).ok(),
                    _ => None,
                };
                CompiledDictionary { entry, regex }
            })
            .collect();
        Self {
            dictionary,
            commands: commands.into_iter().filter(|cmd| cmd.enabled).collect(),
            ignore_case: true,
        }
    }

    pub fn empty() -> Self {
        Self {
            dictionary: Vec::new(),
            commands: Vec::new(),
            ignore_case: true,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.dictionary.is_empty() && self.commands.is_empty()
    }

    pub fn dictionary_len(&self) -> usize {
        self.dictionary.len()
    }

    pub fn command_len(&self) -> usize {
        self.commands.len()
    }

    /// Apply every enabled dictionary rule in order.
    pub fn apply_dictionary(&self, text: &str) -> String {
        let mut current = text.to_owned();
        for compiled in &self.dictionary {
            let entry = &compiled.entry;
            current = match entry.match_type.as_str() {
                "literal" => match &compiled.regex {
                    // `replace_all` with a literal replacement; `$` in the
                    // replacement must not be read as a group reference.
                    Some(regex) => regex
                        .replace_all(&current, regex::NoExpand(&entry.replacement))
                        .into_owned(),
                    None => current,
                },
                "whole" => {
                    let same = if self.ignore_case {
                        current.to_lowercase() == entry.pattern.to_lowercase()
                    } else {
                        current == entry.pattern
                    };
                    if same {
                        entry.replacement.clone()
                    } else {
                        current
                    }
                }
                "regex" => match &compiled.regex {
                    Some(regex) => regex
                        .replace_all(&current, expand_backrefs(&entry.replacement).as_str())
                        .into_owned(),
                    None => current,
                },
                _ => current,
            };
        }
        current
    }

    /// First enabled command whose rule matches `text`.
    pub fn match_command(&self, text: &str) -> Option<CommandMatch> {
        for command in &self.commands {
            let pattern = &command.match_pattern;
            match command.match_type.as_str() {
                "exact" => {
                    if text.eq_ignore_ascii_case(pattern)
                        || text.to_lowercase() == pattern.to_lowercase()
                    {
                        return Some(CommandMatch {
                            command: command.clone(),
                            prefix: String::new(),
                            content: String::new(),
                            groups: Vec::new(),
                        });
                    }
                }
                "prefix" => {
                    let lowered = text.to_lowercase();
                    let pattern_lower = pattern.to_lowercase();
                    if lowered.starts_with(&pattern_lower) {
                        let cut = prefix_byte_len(text, pattern);
                        return Some(CommandMatch {
                            command: command.clone(),
                            prefix: pattern.clone(),
                            content: text[cut..].to_owned(),
                            groups: Vec::new(),
                        });
                    }
                }
                "regex" => {
                    let Ok(regex) = build_regex(pattern, self.ignore_case) else {
                        tracing::warn!(pattern, "invalid command regex; skipped");
                        continue;
                    };
                    if let Some(captures) = regex.captures(text) {
                        let groups = (0..captures.len())
                            .map(|index| {
                                captures
                                    .get(index)
                                    .map(|m| m.as_str())
                                    .unwrap_or("")
                                    .to_owned()
                            })
                            .collect();
                        return Some(CommandMatch {
                            command: command.clone(),
                            prefix: String::new(),
                            content: String::new(),
                            groups,
                        });
                    }
                }
                _ => {}
            }
        }
        None
    }
}

fn prefix_byte_len(text: &str, pattern: &str) -> usize {
    // Lowercasing can change byte lengths in exotic locales; walk chars so the
    // slice never splits a UTF-8 sequence.
    text.char_indices()
        .nth(pattern.chars().count())
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

fn build_regex(pattern: &str, ignore_case: bool) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pattern)
        .case_insensitive(ignore_case)
        .build()
}

/// Translate Python-style `\1` back-references to the `regex` crate's `${1}`.
pub fn expand_backrefs(replacement: &str) -> String {
    let mut out = String::with_capacity(replacement.len());
    let mut chars = replacement.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.peek().copied() {
                if next.is_ascii_digit() {
                    chars.next();
                    out.push_str("${");
                    out.push(next);
                    out.push('}');
                    continue;
                }
                // `\\` and `\n` keep their usual meaning for the regex crate.
                chars.next();
                out.push('\\');
                out.push(next);
                continue;
            }
        }
        out.push(ch);
    }
    out
}

/// Placeholder expansion shared by text and `exec` actions.
pub fn apply_template(
    template: &str,
    all_text: &str,
    prefix: &str,
    content: &str,
    groups: &[String],
) -> String {
    let now = time_parts();
    let mut out = template
        .replace("{time}", &now.0)
        .replace("{date}", &now.1)
        .replace("{all_text}", all_text)
        .replace("{prefix}", prefix)
        .replace("{content}", content);
    // `{0}`..`{9}` capture groups; unknown indices stay literal.
    let mut index = 0;
    while index < groups.len() {
        let token = format!("{{{index}}}");
        if out.contains(&token) {
            out = out.replace(&token, &groups[index]);
        }
        index += 1;
    }
    out
}

/// `(HH:MM:SS, YYYY-MM-DD)` without pulling in a date crate.
fn time_parts() -> (String, String) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let seconds_of_day = now % 86_400;
    let (year, month, day) = civil_from_days((now / 86_400) as i64);
    (
        format!(
            "{:02}:{:02}:{:02}",
            seconds_of_day / 3600,
            (seconds_of_day % 3600) / 60,
            seconds_of_day % 60
        ),
        format!("{year:04}-{month:02}-{day:02}"),
    )
}

/// Howard Hinnant's days-to-civil algorithm.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// One segment of a `key` action: either a key combo or literal text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySegment {
    Key(String),
    Text(String),
}

/// Parse `ctrl+a, "hello, world", enter` into key/text segments.
pub fn parse_key_sequence(params: &str) -> Vec<KeySegment> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let chars = params.chars().peekable();
    let push_key = |segments: &mut Vec<KeySegment>, buffer: &mut String| {
        let trimmed = buffer.trim();
        if !trimmed.is_empty() {
            segments.push(KeySegment::Key(trimmed.to_owned()));
        }
        buffer.clear();
    };
    for ch in chars {
        if let Some(active) = quote {
            if escaped {
                current.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == active {
                segments.push(KeySegment::Text(std::mem::take(&mut current)));
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                push_key(&mut segments, &mut current);
                quote = Some(ch);
            }
            ',' => push_key(&mut segments, &mut current),
            _ => current.push(ch),
        }
    }
    if quote.is_some() {
        // Unterminated quote: treat the rest as text rather than dropping it.
        segments.push(KeySegment::Text(current));
    } else {
        push_key(&mut segments, &mut current);
    }
    segments
}

/// Modifier bitfield used by `InputBackend::inject_key`.
pub fn split_modifiers(combo: &str) -> (String, u8) {
    modifier_bits(combo)
}

fn modifier_bits(combo: &str) -> (String, u8) {
    let mut bits = 0u8;
    let mut key = combo.trim().to_owned();
    loop {
        let lower = key.to_lowercase();
        let stripped = if let Some(rest) = lower.strip_prefix("ctrl+") {
            bits |= 1;
            rest
        } else if let Some(rest) = lower.strip_prefix("alt+") {
            bits |= 2;
            rest
        } else if let Some(rest) = lower.strip_prefix("shift+") {
            bits |= 4;
            rest
        } else if let Some(rest) = lower.strip_prefix("meta+") {
            bits |= 8;
            rest
        } else if let Some(rest) = lower.strip_prefix("win+") {
            bits |= 8;
            rest
        } else {
            break;
        };
        key = stripped.to_owned();
    }
    (key, bits)
}

/// Executes matched commands against the PC.
pub struct CommandRunner {
    backend: Arc<dyn palmpad_input::InputBackend>,
    /// Working directory for `exec` actions.
    workdir: Option<std::path::PathBuf>,
}

impl CommandRunner {
    pub fn new(backend: Arc<dyn palmpad_input::InputBackend>) -> Self {
        Self {
            backend,
            workdir: None,
        }
    }

    pub fn with_workdir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.workdir = Some(dir.into());
        self
    }

    pub fn run(&self, matched: &CommandMatch) -> CommandOutcome {
        let name = matched.command.name.clone();
        let params = apply_template(
            &matched.command.action_params,
            &matched.command.match_pattern,
            &matched.prefix,
            &matched.content,
            &matched.groups,
        );
        let result = match matched.command.action_type.as_str() {
            "key" => self.run_keys(&params),
            "exec" => self.run_exec(&params),
            other => Err(format!("unknown action type: {other}")),
        };
        match result {
            Ok(()) => CommandOutcome::Ran { name },
            Err(detail) => CommandOutcome::Failed { name, detail },
        }
    }

    fn run_keys(&self, params: &str) -> Result<(), String> {
        let segments = parse_key_sequence(params);
        if segments.is_empty() {
            return Err("key sequence is empty".into());
        }
        for segment in segments {
            match segment {
                KeySegment::Key(combo) => {
                    let (key, modifiers) = modifier_bits(&combo);
                    if key.is_empty() {
                        continue;
                    }
                    self.backend
                        .inject_key(&key, modifiers)
                        .map_err(|error| error.to_string())?;
                }
                KeySegment::Text(text) => {
                    self.backend
                        .inject_text(&text, palmpad_input::TextMode::Type)
                        .map_err(|error| error.to_string())?;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        Ok(())
    }

    fn run_exec(&self, params: &str) -> Result<(), String> {
        let (params, cwd) = strip_cwd_marker(params);
        let tokens = parse_exec_args(&params);
        let Some((program, args)) = tokens.split_first() else {
            return Err("command is empty".into());
        };
        let mut command = Command::new(program);
        command.args(args);
        if let Some(dir) = cwd.or_else(|| self.workdir.clone()) {
            command.current_dir(dir);
        }
        // Never inherit the phone's text as environment or shell input.
        command
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("cannot start {program}: {error}"))
    }
}

/// Pull a leading `{cwd:...}` marker out of an `exec` action.
fn strip_cwd_marker(params: &str) -> (String, Option<std::path::PathBuf>) {
    let trimmed = params.trim_start();
    if let Some(rest) = trimmed.strip_prefix("{cwd:") {
        if let Some(end) = rest.find('}') {
            let path = rest[..end].trim().trim_matches('"').trim_matches('\'');
            let expanded = expand_home(path);
            return (rest[end + 1..].trim_start().to_owned(), Some(expanded));
        }
    }
    (params.to_owned(), None)
}

fn expand_home(path: &str) -> std::path::PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return std::path::PathBuf::from(home).join(rest);
        }
    }
    std::path::PathBuf::from(path)
}

/// Parse an `exec` argument string: quotes group, backslashes are literal.
pub fn parse_exec_args(params: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut has_token = false;
    let mut chars = params.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some(active) if ch == active => {
                if chars.peek() == Some(&active) {
                    chars.next();
                    current.push(active);
                } else {
                    quote = None;
                }
            }
            Some(_) => current.push(ch),
            None => match ch {
                '"' | '\'' => {
                    quote = Some(ch);
                    has_token = true;
                }
                ch if ch.is_whitespace() => {
                    if has_token {
                        tokens.push(std::mem::take(&mut current));
                        has_token = false;
                    }
                }
                _ => {
                    current.push(ch);
                    has_token = true;
                }
            },
        }
    }
    if has_token {
        tokens.push(current);
    }
    tokens
}

/// Text sink that rewrites text with the dictionary and runs commands before
/// delegating to the real insertion sink.
pub struct CommandTextSink {
    pipeline: Arc<Mutex<CommandPipeline>>,
    runner: Arc<CommandRunner>,
    inner: Arc<dyn TextSink>,
}

impl CommandTextSink {
    pub fn new(
        pipeline: Arc<Mutex<CommandPipeline>>,
        runner: Arc<CommandRunner>,
        inner: Arc<dyn TextSink>,
    ) -> Self {
        Self {
            pipeline,
            runner,
            inner,
        }
    }
}

impl TextSink for CommandTextSink {
    fn preview(&self, device: &Device, id: &str, text: &str) {
        self.inner.preview(device, id, text);
    }

    fn insert_mode(&self) -> Option<TextMode> {
        self.inner.insert_mode()
    }

    fn commit(&self, device: &Device, text: &str) -> TextOutcome {
        let pipeline = match self.pipeline.lock() {
            Ok(pipeline) => pipeline,
            Err(_) => return self.inner.commit(device, text),
        };
        let rewritten = pipeline.apply_dictionary(text);
        // Running a command can inject keys or start a process, so a device
        // without the `commands` scope gets the dictionary rewrite only; the
        // text is still committed instead of being dropped.
        let matched = if device.has_scope("commands") {
            pipeline.match_command(&rewritten)
        } else {
            None
        };
        drop(pipeline);

        if let Some(matched) = matched {
            tracing::info!(
                device = %device.id,
                command = %matched.command.name,
                action = %matched.command.action_type,
                "command matched"
            );
            return match self.runner.run(&matched) {
                CommandOutcome::Ran { .. } => TextOutcome::Command,
                CommandOutcome::Failed { name, detail } => {
                    TextOutcome::Failed(format!("command {name} failed: {detail}"))
                }
            };
        }
        self.inner.commit(device, &rewritten)
    }

    fn commit_with_attachments(
        &self,
        device: &Device,
        text: &str,
        attachments: &[String],
    ) -> TextOutcome {
        if attachments.is_empty() {
            return self.commit(device, text);
        }
        // A command action replaces the whole commit and would silently drop
        // the media, so attachment commits never run commands. The dictionary
        // still applies, but only to the typed text: paths are appended
        // verbatim afterwards and must not be rewritten.
        let rewritten = match self.pipeline.lock() {
            Ok(pipeline) => pipeline.apply_dictionary(text),
            Err(_) => text.to_owned(),
        };
        let combined = crate::attachments::compose(&rewritten, attachments);
        self.inner.commit(device, &combined)
    }
}

/// Load `dictionary.json` and `commands.json` from `dir` when present.
pub fn load_from_dir(dir: &std::path::Path) -> CommandPipeline {
    let dictionary =
        read_json::<Vec<DictionaryEntry>>(&dir.join("dictionary.json")).unwrap_or_default();
    let commands = read_json::<Vec<VoiceCommand>>(&dir.join("commands.json")).unwrap_or_default();
    CommandPipeline::new(dictionary, commands)
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &std::path::Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "config file is invalid; ignoring it");
            None
        }
    }
}

/// A snapshot of the loaded rules, for the admin API and logs.
pub fn summary(pipeline: &CommandPipeline) -> HashMap<&'static str, usize> {
    let mut map = HashMap::new();
    map.insert("dictionary", pipeline.dictionary_len());
    map.insert("commands", pipeline.command_len());
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use palmpad_input::{FocusFingerprint, InputBackend, InputError, TextMode};

    fn dictionary(entries: &[(&str, &str, &str)]) -> Vec<DictionaryEntry> {
        entries
            .iter()
            .map(|(kind, pattern, replacement)| DictionaryEntry {
                id: "d".into(),
                name: "d".into(),
                match_type: (*kind).into(),
                pattern: (*pattern).into(),
                replacement: (*replacement).into(),
                enabled: true,
            })
            .collect()
    }

    fn command(kind: &str, pattern: &str, action: &str, params: &str) -> VoiceCommand {
        VoiceCommand {
            id: "c".into(),
            name: "cmd".into(),
            match_type: kind.into(),
            match_pattern: pattern.into(),
            action_type: action.into(),
            action_params: params.into(),
            enabled: true,
        }
    }

    #[test]
    fn dictionary_literal_replaces_case_insensitively() {
        let pipeline = CommandPipeline::new(dictionary(&[("literal", "扣的", "Code")]), vec![]);
        assert_eq!(pipeline.apply_dictionary("打开扣的"), "打开Code");
        assert_eq!(pipeline.apply_dictionary("再开一次扣的"), "再开一次Code");
        assert_eq!(pipeline.apply_dictionary("无关"), "无关");
    }

    #[test]
    fn dictionary_whole_only_rewrites_an_exact_match() {
        let pipeline = CommandPipeline::new(dictionary(&[("whole", "hello", "Hi")]), vec![]);
        assert_eq!(pipeline.apply_dictionary("HELLO"), "Hi");
        assert_eq!(pipeline.apply_dictionary("hello there"), "hello there");
    }

    #[test]
    fn dictionary_regex_supports_backreferences() {
        let pipeline = CommandPipeline::new(
            dictionary(&[("regex", r"(\d{3})-(\d{4})", r"\2-\1")]),
            vec![],
        );
        assert_eq!(
            pipeline.apply_dictionary("call 123-4567 now"),
            "call 4567-123 now"
        );
    }

    #[test]
    fn invalid_regex_is_ignored() {
        let pipeline = CommandPipeline::new(dictionary(&[("regex", "(", "x")]), vec![]);
        assert_eq!(pipeline.apply_dictionary("abc"), "abc");
    }

    #[test]
    fn dictionary_runs_before_commands() {
        let pipeline = CommandPipeline::new(
            dictionary(&[("literal", "扣的", "code")]),
            vec![command("exact", "code", "key", "enter")],
        );
        let rewritten = pipeline.apply_dictionary("扣的");
        assert_eq!(rewritten, "code");
        assert!(pipeline.match_command(&rewritten).is_some());
    }

    #[test]
    fn exact_prefix_and_regex_commands_match() {
        let pipeline = CommandPipeline::new(
            vec![],
            vec![
                command("exact", "save", "key", "ctrl+s"),
                command("prefix", "打开 ", "key", "\"opened\""),
                command("regex", r"音量\s*(\d+)", "key", "\"vol {1}\""),
            ],
        );

        let exact = pipeline
            .match_command("SAVE")
            .expect("exact match is case-insensitive");
        assert_eq!(exact.command.action_params, "ctrl+s");

        let prefix = pipeline.match_command("打开 文件").expect("prefix match");
        assert_eq!(prefix.prefix, "打开 ");
        assert_eq!(prefix.content, "文件");

        let regex = pipeline
            .match_command("音量 30")
            .expect("regex match with a space");
        assert_eq!(regex.groups[1], "30");
        assert!(pipeline.match_command("nothing").is_none());
    }

    #[test]
    fn templates_expand_placeholders() {
        let out = apply_template(
            "{prefix}|{content}|{all_text}|{1}|{time}|{date}",
            "all",
            "pre",
            "body",
            &["whole".to_string(), "group".to_string()],
        );
        assert!(out.starts_with("pre|body|all|group|"));
        assert_eq!(out.matches(':').count(), 2);
        assert_eq!(out.matches('-').count(), 2);
    }

    #[test]
    fn key_sequences_split_quoted_text() {
        let segments = parse_key_sequence("ctrl+a, \"hello, world\", enter");
        assert_eq!(
            segments,
            vec![
                KeySegment::Key("ctrl+a".into()),
                KeySegment::Text("hello, world".into()),
                KeySegment::Key("enter".into()),
            ]
        );
    }

    #[test]
    fn modifiers_are_stripped_from_the_key() {
        assert_eq!(modifier_bits("ctrl+shift+t"), ("t".into(), 1 | 4));
        assert_eq!(modifier_bits("enter"), ("enter".into(), 0));
    }

    #[test]
    fn exec_arguments_keep_windows_paths() {
        assert_eq!(
            parse_exec_args(r#"python "C:\Users\me\script.py" --flag"#),
            vec![r"python", r"C:\Users\me\script.py", "--flag"]
        );
    }

    #[test]
    fn cwd_marker_is_extracted() {
        let (rest, cwd) = strip_cwd_marker("{cwd:/tmp} echo hi");
        assert_eq!(rest, "echo hi");
        assert_eq!(cwd.unwrap(), std::path::PathBuf::from("/tmp"));
    }

    struct RecordingBackend {
        calls: Mutex<Vec<String>>,
    }

    impl InputBackend for RecordingBackend {
        fn inject_text(&self, text: &str, mode: TextMode) -> Result<(), InputError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("text:{mode:?}:{text}"));
            Ok(())
        }
        fn inject_key(&self, key: &str, modifiers: u8) -> Result<(), InputError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("key:{key}:{modifiers}"));
            Ok(())
        }
        fn mouse_move(&self, _: i16, _: i16) -> Result<(), InputError> {
            Ok(())
        }
        fn mouse_button(&self, _: u8, _: bool) -> Result<(), InputError> {
            Ok(())
        }
        fn scroll(&self, _: i16) -> Result<(), InputError> {
            Ok(())
        }
        fn clipboard_get_text(&self) -> Result<String, InputError> {
            Err(InputError::Unsupported)
        }
        fn clipboard_set_text(&self, _: &str) -> Result<(), InputError> {
            Ok(())
        }
        fn focus(&self) -> Result<FocusFingerprint, InputError> {
            Err(InputError::Unsupported)
        }
    }

    #[test]
    fn matched_command_runs_through_the_backend() {
        let backend = Arc::new(RecordingBackend {
            calls: Mutex::new(Vec::new()),
        });
        let runner = CommandRunner::new(backend.clone());
        let pipeline = CommandPipeline::new(
            vec![],
            vec![command("prefix", "say ", "key", "\"{content}\", enter")],
        );
        let matched = pipeline.match_command("say hello").unwrap();
        assert_eq!(
            runner.run(&matched),
            CommandOutcome::Ran { name: "cmd".into() }
        );
        assert_eq!(
            backend.calls.lock().unwrap().clone(),
            vec!["text:Type:hello".to_string(), "key:enter:0".to_string()]
        );
    }

    #[test]
    fn unmatched_text_is_typed_after_the_dictionary() {
        use crate::text::RecordingTextSink;
        let backend = Arc::new(RecordingBackend {
            calls: Mutex::new(Vec::new()),
        });
        let inner = Arc::new(RecordingTextSink::new());
        let sink = CommandTextSink::new(
            Arc::new(Mutex::new(CommandPipeline::new(
                dictionary(&[("literal", "扣的", "code")]),
                vec![],
            ))),
            Arc::new(CommandRunner::new(backend)),
            inner.clone(),
        );
        let device = Device::new("phone", vec![1u8; 32]);
        assert_eq!(sink.commit(&device, "写扣的"), TextOutcome::Inserted);
        assert_eq!(inner.commits(), vec!["写code"]);
    }

    #[test]
    fn attachments_skip_commands_and_keep_paths_verbatim() {
        use crate::text::RecordingTextSink;
        let backend = Arc::new(RecordingBackend {
            calls: Mutex::new(Vec::new()),
        });
        let inner = Arc::new(RecordingTextSink::new());
        let sink = CommandTextSink::new(
            Arc::new(Mutex::new(CommandPipeline::new(
                dictionary(&[("literal", "扣的", "code")]),
                vec![command("prefix", "say ", "key", "\"{content}\", enter")],
            ))),
            Arc::new(CommandRunner::new(backend.clone())),
            inner.clone(),
        );
        let device = Device::new("phone", vec![2u8; 32]);
        let paths = vec!["/home/me/Downloads/PalmPad/say hello.png".to_owned()];

        assert_eq!(
            sink.commit_with_attachments(&device, "say 扣的", &paths),
            TextOutcome::Inserted
        );

        // The dictionary rewrote the typed text, the prefix command did not
        // run, and the path (which itself starts with "say ") stayed raw.
        assert_eq!(
            inner.commits(),
            vec!["say code\n/home/me/Downloads/PalmPad/say hello.png"]
        );
        assert!(backend.calls.lock().unwrap().is_empty());

        // Without attachments the same text still runs the command.
        assert_eq!(sink.commit(&device, "say 扣的"), TextOutcome::Command);
    }

    #[test]
    fn exec_with_an_empty_command_fails_cleanly() {
        let backend = Arc::new(RecordingBackend {
            calls: Mutex::new(Vec::new()),
        });
        let runner = CommandRunner::new(backend);
        let matched = CommandMatch {
            command: command("exact", "x", "exec", "   "),
            prefix: String::new(),
            content: String::new(),
            groups: Vec::new(),
        };
        match runner.run(&matched) {
            CommandOutcome::Failed { detail, .. } => assert!(detail.contains("empty")),
            other => panic!("expected failure, got {other:?}"),
        }
    }

    #[test]
    fn config_files_are_loaded_from_a_directory() {
        let dir = std::env::temp_dir().join(format!(
            "palmpad-cmd-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("dictionary.json"),
            r#"[{"id":"1","name":"n","matchType":"literal","pattern":"a","replacement":"b","enabled":true}]"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("commands.json"),
            r#"[{"id":"1","name":"n","matchType":"exact","matchPattern":"b","actionType":"key","actionParams":"enter","enabled":true}]"#,
        )
        .unwrap();
        let pipeline = load_from_dir(&dir);
        assert_eq!(pipeline.dictionary_len(), 1);
        assert_eq!(pipeline.command_len(), 1);
        assert!(pipeline.match_command("b").is_some());

        std::fs::write(dir.join("commands.json"), "{not json").unwrap();
        let broken = load_from_dir(&dir);
        assert_eq!(broken.command_len(), 0, "invalid JSON is ignored");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
