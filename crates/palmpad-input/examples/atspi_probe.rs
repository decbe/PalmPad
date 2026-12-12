//! Read-only AT-SPI probe used to decide whether PalmPad can bind to a
//! specific input field on this desktop.
//!
//! Run with the `a11y` feature:
//!
//! ```bash
//! cargo run -p palmpad-input --features a11y --example atspi_probe -- all
//! ```
//!
//! It prints the focused accessible node, its caret/selection/value, and the
//! editable fields in the same window. It never writes to the accessibility
//! tree.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("atspi_probe is only available on Linux");
}

#[cfg(target_os = "linux")]
fn main() {
    linux::run();
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::VecDeque;
    use std::future::Future;
    use std::time::Duration;

    use atspi::connection::AccessibilityConnection;
    use atspi::proxy::accessible::AccessibleProxy;
    use atspi::proxy::proxy_ext::ProxyExt;
    use atspi::zbus;
    use atspi::{ObjectRefOwned, Role, State};

    const CALL_TIMEOUT: Duration = Duration::from_millis(600);
    const MAX_NODES: usize = 4000;
    const MAX_DEPTH: usize = 10;

    async fn timed<T>(future: impl Future<Output = zbus::Result<T>>) -> Option<T> {
        match tokio::time::timeout(CALL_TIMEOUT, future).await {
            Ok(Ok(value)) => Some(value),
            Ok(Err(error)) => {
                eprintln!("  atspi call failed: {error}");
                None
            }
            Err(_) => {
                eprintln!("  atspi call timed out");
                None
            }
        }
    }

    async fn proxy<'a>(
        conn: &'a zbus::Connection,
        object: &'a ObjectRefOwned,
    ) -> Option<AccessibleProxy<'a>> {
        let destination = object.name_as_str()?;
        let path = object.path_as_str();
        if path.ends_with("/null") || path.is_empty() {
            return None;
        }
        AccessibleProxy::builder(conn)
            .destination(destination)
            .ok()?
            .path(path)
            .ok()?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await
            .ok()
    }

    fn clean(text: &str, limit: usize) -> String {
        let mut out: String = text.chars().take(limit).collect();
        out = out
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t");
        if text.chars().count() > limit {
            out.push('…');
        }
        out
    }

    fn is_editable_role(role: Role) -> bool {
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

    async fn describe(proxy: &AccessibleProxy<'_>, app: &str, title: &str, focused: bool) {
        let role = timed(proxy.get_role()).await.unwrap_or(Role::Invalid);
        let name = timed(proxy.name()).await.unwrap_or_default();
        let description = timed(proxy.description()).await.unwrap_or_default();
        let state = timed(proxy.get_state()).await.unwrap_or_default();
        let interfaces = timed(proxy.get_interfaces()).await.unwrap_or_default();
        let attrs = timed(proxy.get_attributes()).await.unwrap_or_default();
        let secure = role == Role::PasswordText
            || attrs
                .get("text-input-type")
                .map(|value| value.eq_ignore_ascii_case("password"))
                .unwrap_or(false);

        println!(
            "{} role={} name={:?} description={:?} app={:?} title={:?} editable={} focused={} secure={}",
            if focused { "FOCUSED" } else { "field  " },
            role.name(),
            clean(&name, 60),
            clean(&description, 60),
            clean(app, 40),
            clean(title, 60),
            state.contains(State::Editable),
            state.contains(State::Focused) || focused,
            secure,
        );
        if interfaces.bits() != 0 {
            println!("         interfaces: {:?}", interfaces);
        }

        if let Ok(proxies) = proxy.proxies().await {
            if let Ok(text) = proxies.text().await {
                let count = timed(text.character_count()).await.unwrap_or(-1);
                let caret = timed(text.caret_offset()).await.unwrap_or(-1);
                let selections = timed(text.get_n_selections()).await.unwrap_or(-1);
                let selection = if selections > 0 {
                    timed(text.get_selection(0)).await
                } else {
                    None
                };
                println!(
                    "         text: chars={count} caret={caret} selections={selections} selection={selection:?}"
                );
                if !secure && count > 0 {
                    let end = count.min(120);
                    if let Some(value) = timed(text.get_text(0, end)).await {
                        println!("         value: {:?}", clean(&value, 120));
                    }
                }
            }
        }
        if let Some(value) = attrs.get("placeholder-text") {
            println!("         placeholder: {:?}", clean(value, 60));
        }
    }

    pub fn run() {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("cannot create tokio runtime: {error}");
                return;
            }
        };
        if let Err(error) = runtime.block_on(probe()) {
            eprintln!("atspi probe failed: {error}");
        }
    }

    async fn probe() -> Result<(), Box<dyn std::error::Error>> {
        let conn = AccessibilityConnection::new().await?;
        println!("connected to the accessibility bus");

        let root = conn.root_accessible_on_registry().await?;
        let apps = timed(root.get_children()).await.unwrap_or_default();
        println!("applications on the bus: {}", apps.len());

        let mut focused: Option<(String, String, Role)> = None;
        let mut editable: Vec<(String, String, String, Role, bool, bool)> = Vec::new();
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
            let Some(proxy) = proxy(conn.connection(), &object).await else {
                continue;
            };
            let role = timed(proxy.get_role()).await.unwrap_or(Role::Invalid);
            let name = timed(proxy.name()).await.unwrap_or_default();
            let state = timed(proxy.get_state()).await.unwrap_or_default();
            let app = if role == Role::Application {
                name.clone()
            } else {
                app
            };
            let title = if matches!(role, Role::Frame | Role::Window) {
                name.clone()
            } else {
                title
            };

            if state.contains(State::Focused) {
                println!("\n--- focused node ---");
                describe(&proxy, &app, &title, true).await;
                focused = Some((app.clone(), title.clone(), role));
            }

            let editable_here = state.contains(State::Editable) || is_editable_role(role);
            if editable_here && !matches!(role, Role::Application) {
                editable.push((
                    app.clone(),
                    title.clone(),
                    name.clone(),
                    role,
                    state.contains(State::Focused),
                    state.contains(State::Editable),
                ));
            }

            if let Some(children) = timed(proxy.get_children()).await {
                for child in children {
                    queue.push_back((child, depth + 1, app.clone(), title.clone()));
                }
            }
        }

        println!("\nvisited {visited} nodes");
        if let Some((app, title, role)) = &focused {
            println!("focused: app={app:?} title={title:?} role={}", role.name());
        } else {
            println!("no focused accessible node found");
        }

        println!("\n--- editable nodes ---");
        for (app, title, name, role, is_focused, is_editable) in editable {
            println!(
                "{} editable={} app={:?} title={:?} role={} name={:?}",
                if is_focused { "*" } else { "-" },
                is_editable,
                clean(&app, 40),
                clean(&title, 60),
                role.name(),
                clean(&name, 60),
            );
        }
        Ok(())
    }
}
