//! App discovery and activation for the phone's shortcut row.
//!
//! The phone never sends a path or a command: it sends an id the PC registered.
//! On Linux the id is a `.desktop` file id and activation goes through
//! `gtk-launch` (which hands the request to the desktop's own launcher, so
//! single-instance apps like Nautilus raise their existing window), with a
//! direct `Exec=` spawn as a fallback. Windows launches `.lnk` shortcuts with
//! `ShellExecuteW`; macOS is not wired yet.
//!
//! Each entry may also carry the host's own icon as a small `data:` URI, read
//! from the platform icon theme, so the phone row shows the real app mark
//! instead of a letter.

use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    /// `data:image/...;base64,...` when the host could resolve an icon.
    pub icon: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("app is not registered: {0}")]
    NotFound(String),
    #[error("cannot launch app: {0}")]
    Launch(String),
}

pub trait AppControl: Send + Sync {
    fn discover(&self) -> Vec<AppEntry>;
    fn activate(&self, id: &str) -> Result<(), AppError>;
}

pub fn platform_app_control() -> Arc<dyn AppControl> {
    #[cfg(target_os = "linux")]
    {
        return Arc::new(linux::LinuxApps::new());
    }
    #[cfg(target_os = "windows")]
    {
        return Arc::new(windows::WindowsApps::new());
    }
    #[allow(unreachable_code)]
    Arc::new(UnsupportedApps)
}

/// Platforms without a discovery path expose nothing rather than guessing.
pub struct UnsupportedApps;

impl AppControl for UnsupportedApps {
    fn discover(&self) -> Vec<AppEntry> {
        Vec::new()
    }

    fn activate(&self, id: &str) -> Result<(), AppError> {
        Err(AppError::NotFound(id.to_owned()))
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::Mutex;

    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine as _;

    use super::{AppControl, AppEntry, AppError};

    /// One icon file may not exceed this on the wire; the phone chip is roughly
    /// 20 px, so anything bigger is wasted bytes on the control lane.
    const ICON_MAX_BYTES: u64 = 64 * 1024;
    /// Raster icons larger than this are shrunk first; the cap stops a
    /// decompression bomb from being decoded.
    const ICON_DECODE_MAX_BYTES: u64 = 8 * 1024 * 1024;
    const ICON_NAMES_MAX: usize = 512;
    const ICON_SCAN_DEPTH: usize = 6;
    const ICON_SCAN_FILES: usize = 20_000;
    /// The chip is 19–20 logical px; a 48 px or 64 px theme icon is plenty on a
    /// 2x phone display. Candidates closer to this win, and oversized rasters
    /// are shrunk to it.
    const ICON_IDEAL_SIZE: u32 = 64;

    const ICON_EXTENSIONS: [&str; 5] = ["png", "svg", "webp", "jpg", "jpeg"];

    #[derive(Debug, Clone)]
    struct Target {
        desktop_id: String,
        exec: Option<(String, Vec<String>)>,
        /// Values an X11 window may advertise: StartupWMClass, desktop id,
        /// id's last segment and the Exec program basename.
        match_keys: Vec<String>,
    }

    impl Target {
        fn keys(&self) -> &[String] {
            &self.match_keys
        }
    }

    /// Everything that could identify this desktop entry's window. The phone
    /// sends the id back; the window manager knows the app by WM_CLASS, PID or
    /// executable, so all of those spellings are candidates.
    fn match_keys(
        desktop_id: &str,
        startup_wm_class: Option<&str>,
        exec: Option<&(String, Vec<String>)>,
    ) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        let mut push = |value: Option<&str>| {
            let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
                return;
            };
            if !keys.iter().any(|seen| seen.eq_ignore_ascii_case(value)) {
                keys.push(value.to_owned());
            }
        };
        push(startup_wm_class);
        push(Some(desktop_id));
        if let Some((_, last)) = desktop_id.rsplit_once('.') {
            push(Some(last));
        }
        if let Some((program, _)) = exec {
            let basename = Path::new(program)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(program.as_str());
            push(Some(basename));
        }
        keys
    }

    pub struct LinuxApps {
        targets: Mutex<HashMap<String, Target>>,
    }

    impl LinuxApps {
        pub fn new() -> Self {
            let apps = Self {
                targets: Mutex::new(HashMap::new()),
            };
            apps.refresh();
            apps
        }

        fn refresh(&self) -> Vec<AppEntry> {
            let dirs = application_dirs();
            let icons = IconIndex::load(&icon_dirs());
            self.scan_with(&dirs, &icons)
        }

        /// Scan `applications` directories in precedence order. Split from the
        /// platform environment so tests can pass temp dirs.
        #[cfg(test)]
        fn scan(&self, dirs: &[PathBuf]) -> Vec<AppEntry> {
            let icons = IconIndex::load(&icon_dirs());
            self.scan_with(dirs, &icons)
        }

        fn scan_with(&self, dirs: &[PathBuf], icons: &IconIndex) -> Vec<AppEntry> {
            let mut seen = HashSet::new();
            let mut entries = Vec::new();
            let mut targets = HashMap::new();
            for dir in dirs {
                let mut found = Vec::new();
                collect_desktop_files(dir, 0, &mut found);
                found.sort();
                for path in found {
                    let Some(desktop) = parse_desktop_file(&path) else {
                        continue;
                    };
                    let id = desktop_id(dir, &path);
                    if !seen.insert(id.clone()) {
                        continue;
                    }
                    let keys = match_keys(
                        &id,
                        desktop.startup_wm_class.as_deref(),
                        desktop.exec.as_ref(),
                    );
                    targets.insert(
                        id.clone(),
                        Target {
                            desktop_id: id.clone(),
                            exec: desktop.exec,
                            match_keys: keys,
                        },
                    );
                    entries.push(AppEntry {
                        id,
                        icon: desktop.icon.as_deref().and_then(|icon| icons.resolve(icon)),
                        name: desktop.name,
                    });
                }
            }
            *self.targets.lock().unwrap() = targets;
            entries
        }
    }

    impl Default for LinuxApps {
        fn default() -> Self {
            Self::new()
        }
    }

    impl AppControl for LinuxApps {
        fn discover(&self) -> Vec<AppEntry> {
            self.refresh()
        }

        fn activate(&self, id: &str) -> Result<(), AppError> {
            let mut target = {
                let targets = self.targets.lock().unwrap();
                targets.get(id).cloned()
            };
            if target.is_none() {
                // A newly installed app: rescan once before giving up.
                self.refresh();
                target = self.targets.lock().unwrap().get(id).cloned();
            }
            let target = target.ok_or_else(|| AppError::NotFound(id.to_owned()))?;

            // Prefer the window that already exists: `gtk-launch` alone starts
            // a second instance or does nothing for Electron apps, and never
            // guarantees the old window reaches the front. Only a window that
            // can actually be shown counts as handled; hidden helper windows
            // and withdrawn windows fall through to the launcher (which lets
            // PalmPad and other single-instance apps restore their real one).
            if let Some(window) = crate::linux::window::find_window(target.keys()) {
                match crate::linux::window::raise_window(window) {
                    Ok(()) => return Ok(()),
                    Err(error) => {
                        tracing::warn!(
                            %error,
                            id,
                            "cannot raise the existing app window; launching instead"
                        );
                    }
                }
            }

            // gtk-launch resolves the desktop id through the same XDG search
            // path and lets GApplication raise an existing window; the parsed
            // Exec is the fallback for hosts without gtk-launch.
            match Command::new("gtk-launch")
                .arg(&target.desktop_id)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(_) => {}
                Err(_) => match target.exec {
                    Some((program, args)) => spawn(&program, &args)?,
                    None => return Err(AppError::NotFound(id.to_owned())),
                },
            }

            // The window usually appears after the launcher returns (WeChat
            // takes a second or two). Poll briefly and raise it once it maps.
            if crate::linux::window::available() {
                crate::linux::window::raise_after_launch(target.match_keys.clone());
            } else {
                tracing::info!(
                    id,
                    "no DISPLAY; cannot raise an existing window, launch-only"
                );
            }
            Ok(())
        }
    }

    fn spawn(program: &str, args: &[String]) -> Result<(), AppError> {
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|error| AppError::Launch(format!("{program}: {error}")))
    }

    fn application_dirs() -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(home) = std::env::var_os("XDG_DATA_HOME") {
            dirs.push(PathBuf::from(home).join("applications"));
        } else if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".local/share/applications"));
        }
        let data_dirs = std::env::var("XDG_DATA_DIRS")
            .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_owned());
        for dir in data_dirs.split(':').filter(|dir| !dir.is_empty()) {
            dirs.push(Path::new(dir).join("applications"));
        }
        dirs.retain(|dir| dir.is_dir());
        dirs
    }

    /// Icon theme roots in the freedesktop search order. `pixmaps` is included
    /// because many hand-written desktop files still point there by name.
    fn icon_dirs() -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(home) = std::env::var_os("XDG_DATA_HOME") {
            dirs.push(PathBuf::from(home).join("icons"));
        } else if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".local/share/icons"));
        }
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".icons"));
        }
        let data_dirs = std::env::var("XDG_DATA_DIRS")
            .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_owned());
        for dir in data_dirs.split(':').filter(|dir| !dir.is_empty()) {
            dirs.push(Path::new(dir).join("icons"));
        }
        dirs.push(PathBuf::from("/usr/share/pixmaps"));
        dirs.retain(|dir| dir.is_dir());
        dirs
    }

    #[derive(Debug, Clone)]
    struct IconCandidate {
        path: PathBuf,
        /// Distance from [`ICON_IDEAL_SIZE`], so a 48 px file beats a 512 px one.
        size_distance: u32,
        /// Raster formats before SVG: theme SVGs are often symbolic (drawn in
        /// one flat colour) and can disappear against the phone's dark row.
        format_rank: u8,
    }

    impl IconCandidate {
        fn score(&self) -> (u8, u32) {
            (self.format_rank, self.size_distance)
        }
    }

    /// A flat `icon-name -> best file` index built once per discovery pass.
    /// Building it costs one walk of the theme directories; resolving twelve
    /// names against it is then free.
    #[derive(Default)]
    struct IconIndex {
        by_name: HashMap<String, IconCandidate>,
    }

    impl IconIndex {
        fn load(dirs: &[PathBuf]) -> Self {
            let mut index = Self::default();
            let mut budget = ICON_SCAN_FILES;
            for dir in dirs {
                index.collect(dir, 0, &mut budget);
            }
            index
        }

        /// Directories are kept sorted so two machines with the same theme
        /// produce the same pick; a candidate only replaces a worse one.
        fn collect(&mut self, dir: &Path, depth: usize, budget: &mut usize) {
            if depth > ICON_SCAN_DEPTH || *budget == 0 {
                return;
            }
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            let mut entries: Vec<_> = entries.flatten().collect();
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                if *budget == 0 {
                    return;
                }
                let path = entry.path();
                if path.is_dir() {
                    self.collect(&path, depth + 1, budget);
                    continue;
                }
                *budget -= 1;
                let Some(ext) = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext.to_ascii_lowercase())
                else {
                    continue;
                };
                let Some(format_rank) = ICON_EXTENSIONS
                    .iter()
                    .position(|known| *known == ext)
                    .map(|rank| rank as u8)
                else {
                    continue;
                };
                let Some(name) = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .map(str::to_owned)
                else {
                    continue;
                };
                let candidate = IconCandidate {
                    size_distance: size_distance(icon_size_hint(&path)),
                    format_rank,
                    path,
                };
                match self.by_name.get(&name) {
                    Some(existing) if existing.score() <= candidate.score() => {}
                    _ => {
                        self.by_name.insert(name, candidate);
                    }
                }
            }
        }

        /// Resolve a desktop file's `Icon=` value: an absolute path is read as
        /// is, anything else is looked up by theme file stem.
        fn resolve(&self, icon: &str) -> Option<String> {
            let icon = icon.trim();
            if icon.is_empty() || icon.len() > ICON_NAMES_MAX {
                return None;
            }
            if icon.starts_with('/') {
                return encode_icon(Path::new(icon));
            }
            let bare = match icon.rsplit_once('.') {
                Some((stem, ext))
                    if ICON_EXTENSIONS
                        .iter()
                        .any(|known| known.eq_ignore_ascii_case(ext)) =>
                {
                    stem
                }
                _ => icon,
            };
            self.by_name
                .get(bare)
                .or_else(|| self.by_name.get(icon))
                .and_then(|candidate| encode_icon(&candidate.path))
        }
    }

    fn icon_extension(name: &str) -> Option<&'static str> {
        let (_, ext) = name.rsplit_once('.')?;
        let ext = ext.to_ascii_lowercase();
        ICON_EXTENSIONS.iter().find(|known| **known == ext).copied()
    }

    fn icon_size_hint(path: &Path) -> Option<u32> {
        path.components().find_map(|part| {
            let text = part.as_os_str().to_string_lossy();
            let base = text.split('@').next()?;
            let (width, height) = base.split_once('x')?;
            let width: u32 = width.parse().ok()?;
            let height: u32 = height.parse().ok()?;
            (width == height && width > 0).then_some(width)
        })
    }

    fn size_distance(hint: Option<u32>) -> u32 {
        let size = hint.unwrap_or(ICON_IDEAL_SIZE);
        size.abs_diff(ICON_IDEAL_SIZE)
    }

    /// Read one icon file and inline it as a `data:` URI. Oversized PNG/JPEG
    /// files (common in `/usr/share/pixmaps`) are shrunk to chip size instead
    /// of being dropped. The phone renders the result with `<img>`, so nothing
    /// outside the file's bytes is interpreted.
    fn encode_icon(path: &Path) -> Option<String> {
        let mime = match icon_extension(&path.file_name()?.to_string_lossy())? {
            "png" => "image/png",
            "svg" => "image/svg+xml",
            "webp" => "image/webp",
            "jpg" | "jpeg" => "image/jpeg",
            _ => return None,
        };
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() == 0 {
            return None;
        }
        if meta.len() <= ICON_MAX_BYTES {
            let bytes = std::fs::read(path).ok()?;
            return Some(data_uri(mime, &bytes));
        }
        if !matches!(mime, "image/png" | "image/jpeg") || meta.len() > ICON_DECODE_MAX_BYTES {
            return None;
        }
        let bytes = shrink_raster(path)?;
        Some(data_uri("image/png", &bytes))
    }

    fn data_uri(mime: &str, bytes: &[u8]) -> String {
        format!("data:{mime};base64,{}", BASE64.encode(bytes))
    }

    /// Decode, downscale to [`ICON_IDEAL_SIZE`] and re-encode as PNG. The
    /// dimension check runs before the full decode so a small but enormous
    /// image cannot exhaust memory.
    fn shrink_raster(path: &Path) -> Option<Vec<u8>> {
        const MAX_EDGE: u32 = 8192;
        let reader = image::ImageReader::open(path)
            .ok()?
            .with_guessed_format()
            .ok()?;
        let (width, height) = reader.into_dimensions().ok()?;
        if width == 0 || height == 0 || width > MAX_EDGE || height > MAX_EDGE {
            return None;
        }
        let resized = image::open(path).ok()?.resize(
            ICON_IDEAL_SIZE,
            ICON_IDEAL_SIZE,
            image::imageops::FilterType::Triangle,
        );
        let mut out = Vec::new();
        resized
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .ok()?;
        Some(out)
    }

    fn collect_desktop_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if depth > 3 || out.len() > 500 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_desktop_files(&path, depth + 1, out);
            } else if path.extension().is_some_and(|ext| ext == "desktop") {
                out.push(path);
            }
        }
    }

    /// Desktop file id: the path below `applications/` with separators turned
    /// into dashes, minus the `.desktop` suffix (`org.gnome.Nautilus`).
    fn desktop_id(dir: &Path, path: &Path) -> String {
        desktop_id_for(dir, path)
    }

    fn desktop_id_for(dir: &Path, path: &Path) -> String {
        let relative = path.strip_prefix(dir).unwrap_or(path);
        let mut id = relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("-");
        if let Some(stripped) = id.strip_suffix(".desktop") {
            id = stripped.to_owned();
        }
        id
    }

    struct DesktopFile {
        name: String,
        exec: Option<(String, Vec<String>)>,
        icon: Option<String>,
        startup_wm_class: Option<String>,
    }

    fn parse_desktop_file(path: &Path) -> Option<DesktopFile> {
        let text = std::fs::read_to_string(path).ok()?;
        if text.len() > 256 * 1024 {
            return None;
        }
        let mut name = None;
        let mut exec = None;
        let mut icon = None;
        let mut startup_wm_class = None;
        let mut kind = None;
        let mut hidden = false;
        let mut no_display = false;
        let mut terminal = false;
        let mut in_entry = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_entry = line == "[Desktop Entry]";
                continue;
            }
            if !in_entry || line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            // Localised keys (`Name[zh_CN]`) are skipped: the compact phone row
            // uses one stable name.
            if key.contains('[') {
                continue;
            }
            match key {
                "Name" => name = Some(value.trim().to_owned()),
                "Type" => kind = Some(value.trim().to_owned()),
                "Exec" => exec = parse_exec(value),
                "Icon" => icon = Some(value.trim().to_owned()).filter(|icon| !icon.is_empty()),
                "StartupWMClass" => {
                    startup_wm_class = Some(value.trim().to_owned()).filter(|name| !name.is_empty())
                }
                "Hidden" => hidden = value.trim() == "true",
                "NoDisplay" => no_display = value.trim() == "true",
                "Terminal" => terminal = value.trim() == "true",
                _ => {}
            }
        }
        if kind.as_deref() != Some("Application") || hidden || no_display || terminal {
            return None;
        }
        let name = name.filter(|name| !name.is_empty())?;
        Some(DesktopFile {
            name,
            exec,
            icon,
            startup_wm_class,
        })
    }

    /// Split an `Exec=` command line and drop field codes (`%f`, `%U`, …).
    fn parse_exec(value: &str) -> Option<(String, Vec<String>)> {
        let tokens = shell_split(value)?;
        let mut cleaned = Vec::new();
        for token in tokens {
            let token = strip_field_codes(&token);
            if !token.is_empty() {
                cleaned.push(token);
            }
        }
        let mut parts = cleaned.into_iter();
        let program = parts.next()?;
        Some((program, parts.collect()))
    }

    fn strip_field_codes(token: &str) -> String {
        let mut out = String::with_capacity(token.len());
        let mut chars = token.chars();
        while let Some(ch) = chars.next() {
            if ch == '%' {
                // `%%` is a literal percent; every other field code expands to
                // nothing when the launcher has no file argument.
                if chars.clone().next() == Some('%') {
                    chars.next();
                    out.push('%');
                } else {
                    chars.next();
                }
            } else {
                out.push(ch);
            }
        }
        out
    }

    /// Minimal shell-style split: spaces separate, single/double quotes group,
    /// backslash escapes the next character.
    fn shell_split(input: &str) -> Option<Vec<String>> {
        let mut out = Vec::new();
        let mut current = String::new();
        let mut quote: Option<char> = None;
        let mut escaped = false;
        for ch in input.chars() {
            if escaped {
                current.push(ch);
                escaped = false;
                continue;
            }
            match quote {
                Some(q) => {
                    if ch == q {
                        quote = None;
                    } else if ch == '\\' && q == '"' {
                        escaped = true;
                    } else {
                        current.push(ch);
                    }
                }
                None => match ch {
                    '\'' | '"' => quote = Some(ch),
                    '\\' => escaped = true,
                    c if c.is_whitespace() => {
                        if !current.is_empty() {
                            out.push(std::mem::take(&mut current));
                        }
                    }
                    c => current.push(c),
                },
            }
        }
        if quote.is_some() {
            return None;
        }
        if !current.is_empty() {
            out.push(current);
        }
        Some(out)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn temp_dir(tag: &str) -> PathBuf {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir()
                .join(format!("palmpad-apps-{tag}-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn write_desktop(dir: &Path, name: &str, body: &str) {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(name), body).unwrap();
        }

        #[test]
        fn parses_exec_and_strips_field_codes() {
            let (program, args) = parse_exec("\"my app\" --flag %U /tmp/a%f --file=%f").unwrap();
            assert_eq!(program, "my app");
            assert_eq!(args, ["--flag", "/tmp/a", "--file="]);
        }

        #[test]
        fn splits_quoted_arguments() {
            assert_eq!(
                shell_split("one 'two three' \"four five\"").unwrap(),
                ["one", "two three", "four five"]
            );
            assert!(shell_split("unbalanced \"").is_none());
        }

        #[test]
        fn discovery_prefers_the_first_data_dir() {
            let home = temp_dir("home");
            let system = temp_dir("system");
            write_desktop(
                &home,
                "Editor.desktop",
                "[Desktop Entry]\nType=Application\nName=Home Editor\nExec=home-edit %U\n",
            );
            write_desktop(
                &system,
                "Editor.desktop",
                "[Desktop Entry]\nType=Application\nName=System Editor\nExec=sys-edit\n",
            );
            write_desktop(
                &system,
                "Hidden.desktop",
                "[Desktop Entry]\nType=Application\nName=Hidden\nExec=x\nNoDisplay=true\n",
            );
            write_desktop(
                &system,
                "Term.desktop",
                "[Desktop Entry]\nType=Application\nName=Term\nExec=x\nTerminal=true\n",
            );

            let apps = LinuxApps {
                targets: Mutex::new(HashMap::new()),
            };
            let found = apps.scan(&[home.clone(), system.clone()]);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].name, "Home Editor");
            assert_eq!(found[0].id, "Editor");

            let _ = std::fs::remove_dir_all(home);
            let _ = std::fs::remove_dir_all(system);
        }

        #[test]
        fn subdirectory_ids_use_dashes() {
            let dir = temp_dir("nested");
            write_desktop(
                &dir.join("sub"),
                "Tool.desktop",
                "[Desktop Entry]\nType=Application\nName=Tool\nExec=tool\n",
            );
            let apps = LinuxApps {
                targets: Mutex::new(HashMap::new()),
            };
            let found = apps.scan(std::slice::from_ref(&dir));
            assert_eq!(found[0].id, "sub-Tool");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn unknown_ids_are_not_activated() {
            let apps = LinuxApps {
                targets: Mutex::new(HashMap::new()),
            };
            assert!(apps.activate("nothing-here").is_err());
        }

        #[test]
        fn match_keys_cover_class_desktop_id_and_executable() {
            let exec = (
                "/usr/bin/nautilus".to_string(),
                vec!["--new-window".to_string()],
            );
            let keys = match_keys("org.gnome.Nautilus", Some("Nautilus"), Some(&exec));
            assert!(keys.contains(&"Nautilus".to_string()));
            assert!(keys.contains(&"org.gnome.Nautilus".to_string()));
            // The exec basename duplicates the class case-insensitively and is
            // de-duplicated; matching itself is case-insensitive.
            assert_eq!(
                keys.iter()
                    .filter(|key| key.eq_ignore_ascii_case("nautilus"))
                    .count(),
                1
            );
        }

        #[test]
        fn scanning_keeps_startup_wm_class_for_activation() {
            let dir = temp_dir("startup-class");
            write_desktop(
                &dir,
                "Tool.desktop",
                "[Desktop Entry]\nType=Application\nName=Tool\nExec=/opt/Tool/tool %U\nStartupWMClass=ToolWindow\n",
            );
            let apps = LinuxApps {
                targets: Mutex::new(HashMap::new()),
            };
            let found = apps.scan(std::slice::from_ref(&dir));
            assert_eq!(found.len(), 1);
            let targets = apps.targets.lock().unwrap();
            let target = targets.get("Tool").unwrap();
            assert!(target.match_keys.contains(&"ToolWindow".to_string()));
            assert_eq!(
                target
                    .match_keys
                    .iter()
                    .filter(|key| key.eq_ignore_ascii_case("tool"))
                    .count(),
                1
            );
            drop(targets);
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn blank_startup_wm_class_is_ignored() {
            let dir = temp_dir("blank-startup-class");
            write_desktop(
                &dir,
                "Tool.desktop",
                "[Desktop Entry]\nType=Application\nName=Tool\nExec=tool\nStartupWMClass=  \n",
            );
            let apps = LinuxApps {
                targets: Mutex::new(HashMap::new()),
            };
            let found = apps.scan(std::slice::from_ref(&dir));
            assert_eq!(found.len(), 1);
            let targets = apps.targets.lock().unwrap();
            assert!(!targets["Tool"]
                .match_keys
                .iter()
                .any(|key| key.trim().is_empty()));
            drop(targets);
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn desktop_icons_resolve_through_the_theme() {
            let icon_root = temp_dir("icons");
            let icon_path = icon_root.join("hicolor/48x48/apps/tool.png");
            std::fs::create_dir_all(icon_path.parent().unwrap()).unwrap();
            let bytes = b"\x89PNG\r\n\x1a\nfake-icon";
            std::fs::write(&icon_path, bytes).unwrap();

            let apps_dir = temp_dir("icon-apps");
            write_desktop(
                &apps_dir,
                "Tool.desktop",
                "[Desktop Entry]\nType=Application\nName=Tool\nExec=tool\nIcon=tool\n",
            );
            write_desktop(
                &apps_dir,
                "Bare.desktop",
                "[Desktop Entry]\nType=Application\nName=Bare\nExec=bare\n",
            );

            let apps = LinuxApps {
                targets: Mutex::new(HashMap::new()),
            };
            let icons = IconIndex::load(std::slice::from_ref(&icon_root));
            let found = apps.scan_with(std::slice::from_ref(&apps_dir), &icons);
            assert_eq!(found.len(), 2);

            let tool = found.iter().find(|app| app.id == "Tool").unwrap();
            let icon = tool.icon.as_deref().unwrap();
            let payload = icon.strip_prefix("data:image/png;base64,").unwrap();
            assert_eq!(BASE64.decode(payload).unwrap(), bytes);

            let bare = found.iter().find(|app| app.id == "Bare").unwrap();
            assert!(bare.icon.is_none());

            let _ = std::fs::remove_dir_all(icon_root);
            let _ = std::fs::remove_dir_all(apps_dir);
        }

        #[test]
        fn the_smallest_icon_close_to_the_chip_size_wins() {
            let root = temp_dir("icons-size");
            for (dir, bytes) in [
                ("hicolor/256x256/apps/tool.png", &b"big"[..]),
                ("hicolor/48x48/apps/tool.png", &b"small"[..]),
                ("hicolor/scalable/apps/tool.svg", b"<svg/>"),
            ] {
                let path = root.join(dir);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, bytes).unwrap();
            }
            let index = IconIndex::load(std::slice::from_ref(&root));
            let icon = index.resolve("tool").unwrap();
            let payload = icon.strip_prefix("data:image/png;base64,").unwrap();
            assert_eq!(BASE64.decode(payload).unwrap(), b"small");
            let _ = std::fs::remove_dir_all(root);
        }

        #[test]
        fn unreadable_and_unknown_icons_are_skipped() {
            let root = temp_dir("icons-big");
            let path = root.join("hicolor/512x512/apps/huge.png");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, vec![0u8; (ICON_MAX_BYTES + 1) as usize]).unwrap();
            let index = IconIndex::load(std::slice::from_ref(&root));
            assert!(index.resolve("huge").is_none());
            assert!(index.resolve("missing").is_none());
            let _ = std::fs::remove_dir_all(root);
        }

        #[test]
        fn oversized_raster_icons_are_shrunk_to_the_chip_size() {
            let root = temp_dir("icons-shrink");
            let path = root.join("pixmaps/big.png");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            // Noise defeats PNG's compression, so the file really is over the
            // cap and exercises the resize path.
            let mut pixels = image::RgbaImage::new(512, 512);
            let mut state = 0x1234_5678u32;
            for pixel in pixels.pixels_mut() {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *pixel = image::Rgba([
                    (state >> 24) as u8,
                    (state >> 16) as u8,
                    (state >> 8) as u8,
                    state as u8,
                ]);
            }
            pixels.save(&path).unwrap();
            assert!(std::fs::metadata(&path).unwrap().len() > ICON_MAX_BYTES);

            let index = IconIndex::load(std::slice::from_ref(&root));
            let icon = index.resolve("big").unwrap();
            let payload = icon.strip_prefix("data:image/png;base64,").unwrap();
            let shrunk = BASE64.decode(payload).unwrap();
            assert!(shrunk.len() as u64 <= ICON_MAX_BYTES);
            let decoded = image::load_from_memory(&shrunk).unwrap();
            assert_eq!(
                (decoded.width(), decoded.height()),
                (ICON_IDEAL_SIZE, ICON_IDEAL_SIZE)
            );
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use std::collections::{HashMap, HashSet};
    use std::path::Path;
    use std::sync::Mutex;

    use super::{AppControl, AppEntry, AppError};

    pub struct WindowsApps {
        targets: Mutex<HashMap<String, std::path::PathBuf>>,
    }

    impl WindowsApps {
        pub fn new() -> Self {
            let apps = Self {
                targets: Mutex::new(HashMap::new()),
            };
            apps.refresh();
            apps
        }

        fn refresh(&self) -> Vec<AppEntry> {
            let mut seen = HashSet::new();
            let mut entries = Vec::new();
            let mut targets = HashMap::new();
            for dir in start_menu_dirs() {
                let mut found = Vec::new();
                collect_shortcuts(&dir, 0, &mut found);
                found.sort();
                for path in found {
                    let Some(name) = path
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().to_string())
                    else {
                        continue;
                    };
                    if name.is_empty() {
                        continue;
                    }
                    let id = path
                        .strip_prefix(&dir)
                        .unwrap_or(&path)
                        .components()
                        .map(|part| part.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("-");
                    let id = id.trim_end_matches(".lnk").to_owned();
                    if !seen.insert(id.clone()) {
                        continue;
                    }
                    targets.insert(id.clone(), path.clone());
                    entries.push(AppEntry {
                        id,
                        name,
                        // Extracting an icon from a shell shortcut needs COM
                        // and a PNG encoder; icons are Linux-only for now.
                        icon: None,
                    });
                }
            }
            *self.targets.lock().unwrap() = targets;
            entries
        }
    }

    impl Default for WindowsApps {
        fn default() -> Self {
            Self::new()
        }
    }

    impl AppControl for WindowsApps {
        fn discover(&self) -> Vec<AppEntry> {
            self.refresh()
        }

        fn activate(&self, id: &str) -> Result<(), AppError> {
            let mut target = {
                let targets = self.targets.lock().unwrap();
                targets.get(id).cloned()
            };
            if target.is_none() {
                self.refresh();
                target = self.targets.lock().unwrap().get(id).cloned();
            }
            let target = target.ok_or_else(|| AppError::NotFound(id.to_owned()))?;
            shell_open(&target)
        }
    }

    fn start_menu_dirs() -> Vec<std::path::PathBuf> {
        let mut dirs = Vec::new();
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(
                std::path::PathBuf::from(appdata)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
        if let Some(programdata) = std::env::var_os("PROGRAMDATA") {
            dirs.push(
                std::path::PathBuf::from(programdata)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
        dirs.retain(|dir| dir.is_dir());
        dirs
    }

    fn collect_shortcuts(dir: &Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
        if depth > 5 || out.len() > 500 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_shortcuts(&path, depth + 1, out);
            } else if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
            {
                out.push(path);
            }
        }
    }

    fn shell_open(path: &Path) -> Result<(), AppError> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;

        let wide = |value: &std::ffi::OsStr| -> Vec<u16> {
            value.encode_wide().chain(std::iter::once(0)).collect()
        };
        let file = wide(path.as_os_str());
        let operation: Vec<u16> = "open\0".encode_utf16().collect();
        // SW_SHOWNORMAL = 1. ShellExecuteW returns a value > 32 on success.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                operation.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        } as isize;
        if result > 32 {
            Ok(())
        } else {
            Err(AppError::Launch(format!(
                "ShellExecuteW failed for {}",
                path.display()
            )))
        }
    }
}
