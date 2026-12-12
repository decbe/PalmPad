//! Linux AT-SPI field access.
//!
//! A dedicated thread owns the accessibility connection and a current-thread
//! Tokio runtime. The synchronous [`FieldAccess`] methods talk to it through
//! channels, so the server's live worker can block here without stalling the
//! WebSocket control lane.
//!
//! Focus events keep a small cache warm; every query still verifies the cached
//! object with `GetState`, and falls back to a bounded traversal when the cache
//! is stale. Accessibility registries retain entries for apps that already
//! exited, so every per-node call is fallible and skipped on error.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use atspi::connection::AccessibilityConnection;
use atspi::proxy::accessible::AccessibleProxy;
use atspi::proxy::proxy_ext::ProxyExt;
use atspi::zbus;
use atspi::{ObjectRefOwned, Role, State};

use crate::field::{FieldAccess, FieldInfo, FieldList, FieldSnapshot, MAX_FIELD_TEXT};
use crate::{ForegroundApp, InputError, InputResult};

const CALL_TIMEOUT: Duration = Duration::from_millis(500);
const INIT_TIMEOUT: Duration = Duration::from_secs(3);
const REPLY_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_NODES: usize = 4000;
const MAX_DEPTH: usize = 10;
const MAX_LISTED_FIELDS: usize = 32;
const FIELD_TTL: Duration = Duration::from_secs(600);
const MAX_FIELDS: usize = 256;

/// Synchronous handle to the accessibility worker.
pub struct AtspiAccess {
    tx: tokio::sync::mpsc::UnboundedSender<Request>,
    _thread: std::thread::JoinHandle<()>,
}

enum Request {
    Focused(std_mpsc::Sender<InputResult<FieldSnapshot>>),
    List(std_mpsc::Sender<InputResult<FieldList>>),
    Focus(String, std_mpsc::Sender<InputResult<FieldSnapshot>>),
    Read(String, std_mpsc::Sender<InputResult<Option<String>>>),
    Snapshot(String, std_mpsc::Sender<InputResult<FieldSnapshot>>),
}

impl AtspiAccess {
    /// Connect to the accessibility bus. Returns `None` when the bus is not
    /// available, the connection times out, or accessibility is disabled.
    pub fn new() -> Option<Self> {
        let (ready_tx, ready_rx) = std_mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("palmpad-atspi".into())
            .spawn(move || worker_main(ready_tx))
            .ok()?;
        match ready_rx.recv_timeout(INIT_TIMEOUT) {
            Ok(Some(tx)) => Some(Self {
                tx,
                _thread: thread,
            }),
            _ => None,
        }
    }

    fn call<T>(
        &self,
        make: impl FnOnce(std_mpsc::Sender<InputResult<T>>) -> Request,
    ) -> InputResult<T> {
        let (reply, rx) = std_mpsc::channel();
        self.tx
            .send(make(reply))
            .map_err(|_| InputError::Focus("accessibility worker stopped".into()))?;
        match rx.recv_timeout(REPLY_TIMEOUT) {
            Ok(result) => result,
            Err(_) => Err(InputError::Focus("accessibility worker timed out".into())),
        }
    }
}

impl FieldAccess for AtspiAccess {
    fn focused(&self) -> InputResult<FieldSnapshot> {
        self.call(Request::Focused)
    }

    fn list(&self) -> InputResult<FieldList> {
        self.call(Request::List)
    }

    fn focus(&self, id: &str) -> InputResult<FieldSnapshot> {
        self.call(|reply| Request::Focus(id.to_owned(), reply))
    }

    fn read(&self, id: &str) -> InputResult<Option<String>> {
        self.call(|reply| Request::Read(id.to_owned(), reply))
    }

    fn snapshot(&self, id: &str) -> InputResult<FieldSnapshot> {
        self.call(|reply| Request::Snapshot(id.to_owned(), reply))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ObjectKey {
    bus: String,
    path: String,
}

impl ObjectKey {
    fn from_ref(object: &ObjectRefOwned) -> Option<Self> {
        let bus = object.name_as_str()?.to_owned();
        let path = object.path_as_str();
        if path.is_empty() || path.ends_with("/null") {
            return None;
        }
        Some(Self {
            bus,
            path: path.to_owned(),
        })
    }
}

struct StoredField {
    key: ObjectKey,
    app: String,
    title: String,
    at: Instant,
}

#[derive(Default)]
struct Inner {
    focused: Option<ObjectKey>,
    by_id: HashMap<String, StoredField>,
    by_key: HashMap<(String, String), String>,
    next_id: u64,
}

type Shared = Arc<Mutex<Inner>>;

fn worker_main(ready: std_mpsc::SyncSender<Option<tokio::sync::mpsc::UnboundedSender<Request>>>) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(_) => {
            let _ = ready.send(None);
            return;
        }
    };
    runtime.block_on(async move {
        let connection = match AccessibilityConnection::new().await {
            Ok(connection) => connection,
            Err(_) => {
                let _ = ready.send(None);
                return;
            }
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        if ready.send(Some(tx)).is_err() {
            return;
        }
        let inner: Shared = Arc::new(Mutex::new(Inner::default()));
        // Focus events are not registered: a global `object:state-changed`
        // subscription floods the bus and delays ordinary method replies.
        // Every query verifies the object's live state instead, and the server
        // polls while paused, so the traversal cache is enough.
        while let Some(request) = rx.recv().await {
            handle(&connection, &inner, request).await;
        }
    });
}

async fn handle(connection: &AccessibilityConnection, inner: &Shared, request: Request) {
    match request {
        Request::Focused(reply) => {
            let _ = reply.send(focused(connection, inner).await);
        }
        Request::List(reply) => {
            let _ = reply.send(list_fields(connection, inner).await);
        }
        Request::Focus(id, reply) => {
            let _ = reply.send(focus_field(connection, inner, &id).await);
        }
        Request::Read(id, reply) => {
            let _ = reply.send(read_field(connection, inner, &id).await);
        }
        Request::Snapshot(id, reply) => {
            let _ = reply.send(snapshot_field(connection, inner, &id).await);
        }
    }
}

async fn timed<T>(future: impl Future<Output = zbus::Result<T>>) -> Option<T> {
    tokio::time::timeout(CALL_TIMEOUT, future).await.ok()?.ok()
}

async fn proxy<'a>(
    connection: &'a zbus::Connection,
    key: &'a ObjectKey,
) -> Option<AccessibleProxy<'a>> {
    AccessibleProxy::builder(connection)
        .destination(key.bus.as_str())
        .ok()?
        .path(key.path.as_str())
        .ok()?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
        .ok()
}

fn is_field_role(role: Role) -> bool {
    matches!(
        role,
        Role::Entry
            | Role::PasswordText
            | Role::Text
            | Role::DocumentText
            | Role::DocumentWeb
            | Role::ComboBox
    )
}

fn ignored_app(app: &str) -> bool {
    let app = app.to_ascii_lowercase();
    app.is_empty()
        || app.contains("palmpad")
        || app == "gnome-shell"
        || app.starts_with("gsd-")
        || app.contains("mutter-x11-frames")
        || app.contains("ibus-extension")
        || app.contains("xdg-desktop-portal")
}

fn secure_role(role: Role, attrs: &HashMap<String, String>) -> bool {
    role == Role::PasswordText
        || attrs
            .get("text-input-type")
            .map(|value| value.eq_ignore_ascii_case("password"))
            .unwrap_or(false)
}

async fn focused(
    connection: &AccessibilityConnection,
    inner: &Shared,
) -> InputResult<FieldSnapshot> {
    let cached = inner.lock().unwrap().focused.clone();
    if let Some(key) = cached {
        if let Ok(snapshot) = snapshot_key(connection, inner, &key).await {
            if !ignored_app(&snapshot.app.app)
                && snapshot.info.focused
                && snapshot.info.editable
                && is_field_role_name(&snapshot.info.role)
            {
                return Ok(snapshot);
            }
        }
    }
    let (key, app, title) = find_focused(connection, inner, true)
        .await
        .ok_or_else(|| InputError::Focus("current focus is not an editable text field".into()))?;
    snapshot_key_with(connection, inner, &key, &app, &title).await
}

fn is_field_role_name(role: &str) -> bool {
    matches!(
        role,
        "entry" | "password text" | "text" | "document text" | "document web" | "combo box"
    )
}

/// Bounded traversal for the focused node. With `require_editable`, only an
/// editable text field is accepted; otherwise any focused node works (used to
/// locate the window before listing its fields).
async fn find_focused(
    connection: &AccessibilityConnection,
    inner: &Shared,
    require_editable: bool,
) -> Option<(ObjectKey, String, String)> {
    let root = connection.root_accessible_on_registry().await.ok()?;
    let apps = timed(root.get_children()).await?;
    let mut queue: VecDeque<(ObjectRefOwned, usize, String, String)> = VecDeque::new();
    for app in apps {
        queue.push_back((app, 0, String::new(), String::new()));
    }
    let mut visited = 0usize;
    while let Some((object, depth, app, title)) = queue.pop_front() {
        if depth > MAX_DEPTH || visited >= MAX_NODES {
            continue;
        }
        visited += 1;
        let Some(key) = ObjectKey::from_ref(&object) else {
            continue;
        };
        let Some(proxy) = proxy(connection.connection(), &key).await else {
            continue;
        };
        let role = timed(proxy.get_role()).await.unwrap_or(Role::Invalid);
        let state = timed(proxy.get_state()).await.unwrap_or_default();
        let name = if matches!(role, Role::Application | Role::Frame | Role::Window) {
            timed(proxy.name()).await.unwrap_or_default()
        } else {
            String::new()
        };
        let app = if role == Role::Application {
            name.clone()
        } else {
            app
        };
        if ignored_app(&app) {
            continue;
        }
        let title = if matches!(role, Role::Frame | Role::Window) {
            name
        } else {
            title
        };
        if state.contains(State::Focused)
            && (!require_editable || (state.contains(State::Editable) && is_field_role(role)))
        {
            inner.lock().unwrap().focused = Some(key.clone());
            return Some((key, app, title));
        }
        if let Some(children) = timed(proxy.get_children()).await {
            for child in children {
                queue.push_back((child, depth + 1, app.clone(), title.clone()));
            }
        }
    }
    let _ = visited;
    None
}

async fn snapshot_key(
    connection: &AccessibilityConnection,
    inner: &Shared,
    key: &ObjectKey,
) -> InputResult<FieldSnapshot> {
    let (mut app, mut title) = stored_context(inner, key);
    if app.is_empty() {
        if let Some((found_app, found_title)) = context_for_key(connection, key).await {
            app = found_app;
            title = found_title;
        }
    }
    snapshot_key_with(connection, inner, key, &app, &title).await
}

/// Resolve the app and window title for an object by walking its parent chain.
/// Used only when an event-cached field has no stored context yet.
async fn context_for_key(
    connection: &AccessibilityConnection,
    key: &ObjectKey,
) -> Option<(String, String)> {
    let mut current = key.clone();
    let mut app = String::new();
    let mut title = String::new();
    for _ in 0..MAX_DEPTH {
        let proxy = proxy(connection.connection(), &current).await?;
        let role = timed(proxy.get_role()).await.unwrap_or(Role::Invalid);
        let name = timed(proxy.name()).await.unwrap_or_default();
        match role {
            Role::Application => {
                app = name;
                break;
            }
            Role::Frame | Role::Window if title.is_empty() => {
                title = name;
            }
            _ => {}
        }
        let parent = timed(proxy.parent()).await?;
        current = ObjectKey::from_ref(&parent)?;
    }
    if app.is_empty() {
        None
    } else {
        Some((app, title))
    }
}

async fn snapshot_key_with(
    connection: &AccessibilityConnection,
    inner: &Shared,
    key: &ObjectKey,
    app: &str,
    title: &str,
) -> InputResult<FieldSnapshot> {
    let proxy = proxy(connection.connection(), key)
        .await
        .ok_or_else(|| InputError::Focus("field is gone".into()))?;
    snapshot_proxy(&proxy, key, app, title, inner, None).await
}

async fn snapshot_proxy(
    proxy: &AccessibleProxy<'_>,
    key: &ObjectKey,
    app: &str,
    title: &str,
    inner: &Shared,
    value_limit: Option<usize>,
) -> InputResult<FieldSnapshot> {
    let role = timed(proxy.get_role())
        .await
        .ok_or_else(|| InputError::Focus("role is unavailable".into()))?;
    let state = timed(proxy.get_state()).await.unwrap_or_default();
    let name = timed(proxy.name()).await.unwrap_or_default();
    let description = timed(proxy.description()).await.unwrap_or_default();
    let attrs = timed(proxy.get_attributes()).await.unwrap_or_default();
    let secure = secure_role(role, &attrs);

    let mut readable = false;
    let mut value = None;
    let mut caret = None;
    let mut selection = None;
    if let Ok(proxies) = proxy.proxies().await {
        if let Ok(text) = proxies.text().await {
            if let Some(count) = timed(text.character_count()).await {
                let count = usize::try_from(count).unwrap_or(0);
                let limit = value_limit.unwrap_or(MAX_FIELD_TEXT);
                if !secure && count <= MAX_FIELD_TEXT {
                    readable = true;
                    if count > 0 {
                        let end = count.min(limit).min(i32::MAX as usize) as i32;
                        value = timed(text.get_text(0, end)).await;
                    } else {
                        value = Some(String::new());
                    }
                }
                if let Some(offset) = timed(text.caret_offset()).await {
                    if offset >= 0 {
                        caret = Some(offset as u32);
                    }
                }
                if let Some(selections) = timed(text.get_n_selections()).await {
                    if selections > 0 {
                        if let Some((start, end)) = timed(text.get_selection(0)).await {
                            if start >= 0 && end >= 0 {
                                selection = Some((start as u32, end as u32));
                            }
                        }
                    }
                }
            }
        }
    }

    let label = if !name.is_empty() {
        Some(name)
    } else if !description.is_empty() {
        Some(description)
    } else {
        attrs.get("placeholder-text").cloned()
    };
    let id = register(inner, key, app, title);
    Ok(FieldSnapshot {
        info: FieldInfo {
            id,
            role: role.name().to_string(),
            label,
            value,
            secure,
            editable: state.contains(State::Editable),
            focused: state.contains(State::Focused),
        },
        app: ForegroundApp {
            app: app.to_owned(),
            title: if title.is_empty() {
                None
            } else {
                Some(title.to_owned())
            },
        },
        readable,
        caret,
        selection,
    })
}

async fn focus_field(
    connection: &AccessibilityConnection,
    inner: &Shared,
    id: &str,
) -> InputResult<FieldSnapshot> {
    let (key, app, title) = stored(inner, id)?;
    let proxy = proxy(connection.connection(), &key)
        .await
        .ok_or_else(|| InputError::Focus("field is gone".into()))?;
    let Some(proxies) = proxy.proxies().await.ok() else {
        return Err(InputError::Focus("field cannot be focused".into()));
    };
    let component = proxies
        .component()
        .await
        .map_err(|_| InputError::Focus("field cannot be focused".into()))?;
    let _ = timed(component.grab_focus()).await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    let snapshot = snapshot_key_with(connection, inner, &key, &app, &title).await?;
    if !snapshot.info.focused {
        return Err(InputError::Focus(
            "the field did not take keyboard focus".into(),
        ));
    }
    inner.lock().unwrap().focused = Some(key);
    Ok(snapshot)
}

async fn read_field(
    connection: &AccessibilityConnection,
    inner: &Shared,
    id: &str,
) -> InputResult<Option<String>> {
    let (key, _app, _title) = stored(inner, id)?;
    let proxy = proxy(connection.connection(), &key)
        .await
        .ok_or_else(|| InputError::Focus("field is gone".into()))?;
    let role = timed(proxy.get_role()).await.unwrap_or(Role::Invalid);
    let attrs = timed(proxy.get_attributes()).await.unwrap_or_default();
    if secure_role(role, &attrs) {
        return Ok(None);
    }
    let Some(proxies) = proxy.proxies().await.ok() else {
        return Ok(None);
    };
    let Ok(text) = proxies.text().await else {
        return Ok(None);
    };
    let Some(count) = timed(text.character_count()).await else {
        return Ok(None);
    };
    if count < 0 || count as usize > MAX_FIELD_TEXT {
        return Ok(None);
    }
    Ok(timed(text.get_text(0, count)).await)
}

async fn snapshot_field(
    connection: &AccessibilityConnection,
    inner: &Shared,
    id: &str,
) -> InputResult<FieldSnapshot> {
    let (key, app, title) = stored(inner, id)?;
    snapshot_key_with(connection, inner, &key, &app, &title).await
}

async fn list_fields(
    connection: &AccessibilityConnection,
    inner: &Shared,
) -> InputResult<FieldList> {
    // Prefer the focused editable field; otherwise use whatever holds focus
    // (often a window) so the picker still works right after app activation.
    let (focused_key, focused_app, focused_title) =
        match find_focused(connection, inner, true).await {
            Some(found) => found,
            None => find_focused(connection, inner, false)
                .await
                .ok_or_else(|| InputError::Focus("no focused window to list".into()))?,
        };
    let frame = walk_to_frame(connection, &focused_key).await;

    let mut fields = Vec::new();
    let mut queue: VecDeque<(ObjectRefOwned, usize)> = VecDeque::new();
    // The frame key is not an ObjectRefOwned; rebuild from the key.
    if let Some(proxy) = proxy(connection.connection(), &frame).await {
        if let Some(children) = timed(proxy.get_children()).await {
            for child in children {
                queue.push_back((child, 0));
            }
        }
    }
    // Include the frame itself if it is an entry-like widget (rare).
    let mut visited = 0usize;
    while let Some((object, depth)) = queue.pop_front() {
        if depth > MAX_DEPTH || visited >= MAX_NODES || fields.len() >= MAX_LISTED_FIELDS {
            continue;
        }
        visited += 1;
        let Some(key) = ObjectKey::from_ref(&object) else {
            continue;
        };
        let Some(proxy) = proxy(connection.connection(), &key).await else {
            continue;
        };
        let role = timed(proxy.get_role()).await.unwrap_or(Role::Invalid);
        let state = timed(proxy.get_state()).await.unwrap_or_default();
        if state.contains(State::Editable) && is_field_role(role) {
            if let Ok(snapshot) =
                snapshot_proxy(&proxy, &key, &focused_app, &focused_title, inner, Some(120)).await
            {
                fields.push(snapshot.info);
            }
        }
        if let Some(children) = timed(proxy.get_children()).await {
            for child in children {
                queue.push_back((child, depth + 1));
            }
        }
    }

    Ok(FieldList {
        app: ForegroundApp {
            app: focused_app,
            title: if focused_title.is_empty() {
                None
            } else {
                Some(focused_title)
            },
        },
        fields,
    })
}

async fn walk_to_frame(connection: &AccessibilityConnection, key: &ObjectKey) -> ObjectKey {
    let mut current = key.clone();
    for _ in 0..MAX_DEPTH {
        let Some(proxy) = proxy(connection.connection(), &current).await else {
            break;
        };
        let role = timed(proxy.get_role()).await.unwrap_or(Role::Invalid);
        if matches!(role, Role::Frame | Role::Window) {
            return current;
        }
        let Some(parent) = timed(proxy.parent()).await else {
            break;
        };
        let Some(next) = ObjectKey::from_ref(&parent) else {
            break;
        };
        current = next;
    }
    current
}

fn stored(inner: &Shared, id: &str) -> InputResult<(ObjectKey, String, String)> {
    let inner = inner.lock().unwrap();
    let field = inner
        .by_id
        .get(id)
        .ok_or_else(|| InputError::Focus("unknown or expired field".into()))?;
    Ok((field.key.clone(), field.app.clone(), field.title.clone()))
}

fn stored_context(inner: &Shared, key: &ObjectKey) -> (String, String) {
    let inner = inner.lock().unwrap();
    inner
        .by_key
        .get(&(key.bus.clone(), key.path.clone()))
        .and_then(|id| inner.by_id.get(id))
        .map(|field| (field.app.clone(), field.title.clone()))
        .unwrap_or_default()
}

fn register(inner: &Shared, key: &ObjectKey, app: &str, title: &str) -> String {
    let mut inner = inner.lock().unwrap();
    prune(&mut inner);
    let pair = (key.bus.clone(), key.path.clone());
    if let Some(id) = inner.by_key.get(&pair).cloned() {
        if let Some(field) = inner.by_id.get_mut(&id) {
            field.at = Instant::now();
            field.app = app.to_owned();
            field.title = title.to_owned();
        }
        return id;
    }
    let id = format!("f{}", inner.next_id);
    inner.next_id += 1;
    inner.by_key.insert(pair, id.clone());
    inner.by_id.insert(
        id.clone(),
        StoredField {
            key: key.clone(),
            app: app.to_owned(),
            title: title.to_owned(),
            at: Instant::now(),
        },
    );
    id
}

fn prune(inner: &mut Inner) {
    let now = Instant::now();
    let stale: Vec<String> = inner
        .by_id
        .iter()
        .filter(|(_, field)| now.duration_since(field.at) > FIELD_TTL)
        .map(|(id, _)| id.clone())
        .collect();
    for id in stale {
        if let Some(field) = inner.by_id.remove(&id) {
            inner.by_key.remove(&(field.key.bus, field.key.path));
        }
    }
    while inner.by_id.len() >= MAX_FIELDS {
        let oldest = inner
            .by_id
            .iter()
            .min_by_key(|(_, field)| field.at)
            .map(|(id, _)| id.clone());
        let Some(id) = oldest else { break };
        if let Some(field) = inner.by_id.remove(&id) {
            inner.by_key.remove(&(field.key.bus, field.key.path));
        }
    }
}

/// Read whether the session advertises accessibility. Used by the desktop
/// console to explain why field discovery is unavailable.
pub fn accessibility_enabled() -> Option<bool> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(2),
            atspi::connection::read_session_accessibility(),
        )
        .await
        .ok()?
        .ok()
    })
}

/// Ask the session to enable accessibility. Only call this after an explicit
/// user action; PalmPad never flips this silently.
pub fn set_accessibility(enabled: bool) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    runtime
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(3),
                atspi::connection::set_session_accessibility(enabled),
            )
            .await
        })
        .map_err(|_| "accessibility request timed out".to_string())?
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ChildGuard(std::process::Child);

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Live check against a real desktop. Ignored by default; run with:
    /// `cargo test -p palmpad-input --features a11y -- --ignored atspi_live`
    #[test]
    #[ignore]
    fn atspi_live_reads_a_focused_entry() {
        let Ok(child) = std::process::Command::new("zenity")
            .args(["--entry", "--title=palmpad-atspi-test", "--text=test"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            eprintln!("zenity is not installed; skipping");
            return;
        };
        let _child = ChildGuard(child);
        std::thread::sleep(Duration::from_millis(1200));
        let access = AtspiAccess::new().expect("accessibility bus");
        let snapshot = access.focused().expect("a focused entry");
        assert!(!snapshot.info.role.is_empty());
        assert!(snapshot.info.editable);
        assert!(snapshot.info.id.starts_with('f'));
        assert!(snapshot.readable);
        assert_eq!(snapshot.info.value.as_deref(), Some(""));
        assert_eq!(snapshot.caret, Some(0));
        assert!(snapshot.live_capable());

        let read = access.read(&snapshot.info.id).expect("read field");
        assert_eq!(read.as_deref(), Some(""));

        let list = access.list().expect("list fields");
        assert!(list.fields.iter().any(|field| field.id == snapshot.info.id));
    }
}
