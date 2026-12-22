//! The console window frame: fixed sidebar, top bar, banners and the page
//! container. Mirrors the WebView shell's layout (232px sidebar, five tabs,
//! status pill, theme cycling) with the same Apple-minimal visual language.

use gpui::prelude::*;
use gpui::{div, px, Context, Render, Window};
use gpui_kit::base::slider::SliderState;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::StyledExt as _;

use crate::ui::components::card_hint;
use crate::ui::layout::{Layout, MAX_CONTENT};
use crate::ui::theme::{mono_font_family, palette, Palette};

/// How long the "已复制" feedback stays before reverting.
const COPIED_FOR: std::time::Duration = std::time::Duration::from_millis(1200);

/// The six navigation tabs, in sidebar order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Overview,
    Devices,
    Settings,
    Apps,
    Shortcuts,
    Audit,
}

impl Tab {
    pub const ALL: [Tab; 6] = [
        Tab::Overview,
        Tab::Devices,
        Tab::Settings,
        Tab::Apps,
        Tab::Shortcuts,
        Tab::Audit,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Overview => "概览与配对",
            Tab::Devices => "设备管理",
            Tab::Settings => "触控与显示",
            Tab::Apps => "应用快捷方式",
            Tab::Shortcuts => "快捷键映射",
            Tab::Audit => "诊断与审计",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Tab::Overview => "扫码配对手机，查看运行状态",
            Tab::Devices => "权限、在线状态与控制权",
            Tab::Settings => "上屏方式、触控手感与两块 HUD",
            Tab::Apps => "固定到手机快捷栏的应用",
            Tab::Shortcuts => "电脑下发给手机的快捷键按钮",
            Tab::Audit => "运行环境、发送历史与审计日志",
        }
    }

    /// Lucide icon from the bundled gpui-kit-assets catalog. SVGs are tinted
    /// with the row's text color, so macOS/Linux/Windows render identically.
    fn icon(self) -> gpui_kit::assets::IconName {
        use gpui_kit::assets::IconName;
        match self {
            Tab::Overview => IconName::LayoutDashboard,
            Tab::Devices => IconName::MonitorSmartphone,
            Tab::Settings => IconName::Settings,
            Tab::Apps => IconName::LayoutGrid,
            Tab::Shortcuts => IconName::Keyboard,
            Tab::Audit => IconName::ClipboardList,
        }
    }
}

/// Three-state theme preference persisted in settings.json (`extra`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemePref {
    Auto,
    Light,
    Dark,
}

impl ThemePref {
    pub fn as_str(self) -> &'static str {
        match self {
            ThemePref::Auto => "auto",
            ThemePref::Light => "light",
            ThemePref::Dark => "dark",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(ThemePref::Auto),
            "light" => Some(ThemePref::Light),
            "dark" => Some(ThemePref::Dark),
            _ => None,
        }
    }

    pub fn next(self) -> Self {
        match self {
            ThemePref::Auto => ThemePref::Light,
            ThemePref::Light => ThemePref::Dark,
            ThemePref::Dark => ThemePref::Auto,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemePref::Auto => "主题：自动",
            ThemePref::Light => "主题：浅色",
            ThemePref::Dark => "主题：深色",
        }
    }

    /// Lucide icon matching the preference: a monitor for auto, sun/moon for
    /// the explicit light/dark modes.
    pub fn icon(self) -> gpui_kit::assets::IconName {
        use gpui_kit::assets::IconName;
        match self {
            ThemePref::Auto => IconName::Monitor,
            ThemePref::Light => IconName::Sun,
            ThemePref::Dark => IconName::Moon,
        }
    }
}

pub struct ShellView {
    pub tab: Tab,
    pub theme_pref: ThemePref,
    /// Bind address for the sidebar status pill, e.g. `0.0.0.0:12000`.
    pub bind: String,
    pub running: bool,
    pub error: Option<String>,
    pub input_warning: Option<String>,
    pub online_count: usize,
    pub paired_count: usize,
    /// The SAS request awaiting the user's decision, if any.
    pub pending_pairing: Option<crate::bridge::PairingRequest>,
    /// When the current SAS request arrived, for the 120 s countdown.
    pub pending_pairing_at: Option<std::time::Instant>,
    /// Pairing card state (QR, addresses, TTL countdown).
    pub pairing: Option<palmpad_server::PairingInfo>,
    pub pairing_addresses: Vec<String>,
    /// HTTPS pairing URLs aligned with `pairing_addresses`; empty when the
    /// TLS listener is unavailable.
    pub pairing_tls_addresses: Vec<String>,
    /// CA mobileconfig download URLs aligned with `pairing_addresses`.
    pub pairing_ca_urls: Vec<String>,
    /// Whether the HTTPS listener is active for the current pairing.
    pub pairing_tls: bool,
    /// The user picked the HTTPS variant (default when TLS is available).
    pub pairing_tls_selected: bool,
    /// Interface labels aligned with `pairing_addresses`, for the compact
    /// address picker (the full URL is never shown on screen).
    pub pairing_endpoints: Vec<crate::runtime::AdvertisedEndpoint>,
    pub pairing_selected: usize,
    pub ttl: u32,
    pub ttl_generation: u64,
    /// Live counters for the overview tiles.
    pub pointer_frames: u64,
    pub pointer_errors: u64,
    /// "已复制" feedback deadline for the pairing URL box.
    pub copied_until: Option<std::time::Instant>,
    /// "已复制" feedback deadline for the CA download URL.
    pub copied_ca_until: Option<std::time::Instant>,
    /// Devices page search box (lazily created — InputState needs a Window).
    pub device_search: Option<gpui::Entity<gpui_kit::component::input::InputState>>,
    /// Device pending revoke confirmation: (id, name).
    pub pending_revoke: Option<(String, String)>,
    /// Settings page sliders — created once, wired in ShellView::new.
    pub sensitivity: gpui::Entity<SliderState>,
    pub acceleration: gpui::Entity<SliderState>,
    pub inertia: gpui::Entity<SliderState>,
    pub hud_opacity: gpui::Entity<SliderState>,
    /// Live mirror of the pointer feel (slider labels + preset highlight).
    pub pointer_sensitivity: f32,
    pub pointer_acceleration: f32,
    pub pointer_inertia: f32,
    pub pointer_gestures: bool,
    /// "已同步至在线设备" feedback deadline (1.8 s after a save).
    pub saved_until: Option<std::time::Instant>,
    /// Phone HUD preview state mirror.
    pub hud_mode: palmpad_server::HudMode,
    pub hud_opacity_value: f32,
    /// Phone screen magnifier size (small/medium/large).
    pub magnifier_size: palmpad_server::MagnifierSize,
    /// Apps page cache: discovered entries + current selection.
    pub apps: Option<AppPageState>,
    /// Audit page: pending "clear history" confirmation.
    pub history_clear_pending: bool,
    /// Audit page: transient note after export / rotate.
    pub audit_note: Option<String>,
    pub apps_search: Option<gpui::Entity<gpui_kit::component::input::InputState>>,
    pub apps_view: crate::ui::views::apps::AppsView,
    pub apps_error: Option<String>,
    /// Shortcuts page inline add/edit form; `None` means the list is showing.
    pub shortcut_editor: Option<crate::ui::views::shortcuts::ShortcutEditorState>,
    /// Which ⓘ help disclosures are expanded, keyed by their static id.
    pub help_open: std::collections::HashMap<&'static str, bool>,
}

/// What the apps page works on between rescans.
pub struct AppPageState {
    pub discovered: Vec<palmpad_input::AppEntry>,
    pub selected: Vec<String>,
}

/// Persist the touchpad feel and push it to every live phone.
pub fn store_pointer(
    shell: &crate::runtime::Shell,
    sensitivity: f32,
    acceleration: f32,
    inertia: f32,
    gestures: bool,
) -> Result<(), String> {
    let mut settings = shell.settings();
    settings.pointer.sensitivity = sensitivity;
    settings.pointer.acceleration = acceleration;
    settings.pointer.inertia = inertia;
    settings.pointer.gestures = gestures;
    let settings = shell.store_settings(settings)?;
    shell
        .app_state
        .broadcast(palmpad_core::ControlMessage::Config(palmpad_core::Config {
            key: "pointer".into(),
            value: serde_json::json!({
                "sensitivity": settings.pointer.sensitivity,
                "acceleration": settings.pointer.acceleration,
                "inertia": settings.pointer.inertia,
                "gestures": settings.pointer.gestures,
            }),
        }));
    Ok(())
}

/// Persist the phone magnifier size and push it to every live phone.
pub fn store_magnifier_size(
    shell: &crate::runtime::Shell,
    size: palmpad_server::MagnifierSize,
) -> Result<(), String> {
    let mut settings = shell.settings();
    settings.magnifier.size = size;
    let settings = shell.store_settings(settings)?;
    shell
        .app_state
        .broadcast(palmpad_core::ControlMessage::Config(palmpad_core::Config {
            key: "magnifier".into(),
            value: serde_json::json!({
                "size": settings.magnifier.size,
            }),
        }));
    Ok(())
}

/// Persist the PC shortcut list and push it to every live phone.
pub fn store_shortcuts(
    shell: &crate::runtime::Shell,
    next: Vec<palmpad_server::ShortcutBinding>,
) -> Result<Vec<palmpad_server::ShortcutBinding>, String> {
    let mut settings = shell.settings();
    settings.shortcuts = next;
    let settings = shell.store_settings(settings)?;
    shell
        .app_state
        .broadcast(palmpad_core::ControlMessage::Config(palmpad_core::Config {
            key: "shortcuts".into(),
            value: palmpad_server::settings::shortcuts_json(&settings.shortcuts),
        }));
    Ok(settings.shortcuts)
}

impl ShellView {
    pub fn new(bind: String, cx: &mut Context<Self>) -> Self {
        let settings = cx.global::<crate::app::DesktopApp>().shell.settings();
        let mut sliders = |value: f32, min: f32, max: f32| {
            cx.new(|_| {
                gpui_kit::base::slider::SliderState::new()
                    .default_value(value)
                    .min(min)
                    .max(max)
            })
        };
        let sensitivity = sliders(settings.pointer.sensitivity, 0.5, 3.0);
        let acceleration = sliders(settings.pointer.acceleration, 0., 2.0);
        let inertia = sliders(settings.pointer.inertia, 0., 1.5);
        let hud_opacity = sliders(
            settings.hud.opacity,
            palmpad_server::settings::HUD_OPACITY_MIN,
            palmpad_server::settings::HUD_OPACITY_MAX,
        );
        // Slider events drive the settings page: live labels while dragging,
        // persist + broadcast on release.
        cx.subscribe(&sensitivity, Self::on_pointer_slider).detach();
        cx.subscribe(&acceleration, Self::on_pointer_slider)
            .detach();
        cx.subscribe(&inertia, Self::on_pointer_slider).detach();
        cx.subscribe(&hud_opacity, |_, _, _, _| {
            // Opacity preview only persists on release (settings.rs owns it).
        })
        .detach();
        Self {
            tab: Tab::Overview,
            theme_pref: ThemePref::Auto,
            bind,
            running: true,
            error: None,
            input_warning: None,
            online_count: 0,
            paired_count: 0,
            pending_pairing: None,
            pending_pairing_at: None,
            pairing: None,
            pairing_addresses: Vec::new(),
            pairing_tls_addresses: Vec::new(),
            pairing_ca_urls: Vec::new(),
            pairing_tls: false,
            pairing_tls_selected: false,
            pairing_endpoints: Vec::new(),
            pairing_selected: 0,
            ttl: 0,
            ttl_generation: 0,
            pointer_frames: 0,
            pointer_errors: 0,
            copied_until: None,
            copied_ca_until: None,
            device_search: None,
            pending_revoke: None,
            help_open: std::collections::HashMap::new(),
            sensitivity,
            acceleration,
            inertia,
            hud_opacity,
            pointer_sensitivity: settings.pointer.sensitivity,
            pointer_acceleration: settings.pointer.acceleration,
            pointer_inertia: settings.pointer.inertia,
            pointer_gestures: settings.pointer.gestures,
            saved_until: None,
            hud_mode: settings.hud.mode,
            hud_opacity_value: settings.hud.opacity,
            magnifier_size: settings.magnifier.size,
            apps: None,
            history_clear_pending: false,
            audit_note: None,
            apps_search: None,
            apps_view: crate::ui::views::apps::AppsView::All,
            apps_error: None,
            shortcut_editor: None,
        }
    }

    /// Change the history retention limit; 0 turns history off and clears.
    pub fn set_history_limit(&mut self, limit: i64, cx: &mut Context<Self>) {
        let desktop = cx.global_mut::<crate::app::DesktopApp>();
        let mut settings = desktop.shell.settings();
        settings.history_limit = limit;
        if let Err(error) = desktop.shell.store_settings(settings) {
            self.error = Some(error);
        }
        cx.notify();
    }

    /// Rescan installed apps and refresh the selection from settings.
    pub fn rescan_apps(&mut self, cx: &mut Context<Self>) {
        let desktop = cx.global::<crate::app::DesktopApp>();
        let settings = desktop.shell.settings();
        let registry =
            palmpad_server::AppRegistry::new(palmpad_input::platform_app_control(), &settings.apps);
        let discovered = registry.discovered();
        let selected = registry.list().into_iter().map(|app| app.id).collect();
        self.apps = Some(AppPageState {
            discovered,
            selected,
        });
        self.apps_error = None;
        cx.notify();
    }

    /// Any of the three pointer sliders moved: mirror values live, persist
    /// and broadcast once the user lets go.
    fn on_pointer_slider(
        &mut self,
        _slider: gpui::Entity<SliderState>,
        event: &gpui_kit::base::slider::SliderEvent,
        cx: &mut Context<Self>,
    ) {
        // Read the three current values straight from the entities.
        let read = |entity: &gpui::Entity<SliderState>, cx: &mut Context<Self>| match entity
            .read(cx)
            .value()
        {
            gpui_kit::base::slider::SliderValue::Single(value) => value,
            gpui_kit::base::slider::SliderValue::Range(start, _) => start,
        };
        self.pointer_sensitivity = read(&self.sensitivity, cx);
        self.pointer_acceleration = read(&self.acceleration, cx);
        self.pointer_inertia = read(&self.inertia, cx);
        match event {
            gpui_kit::base::slider::SliderEvent::Change(_) => {}
            gpui_kit::base::slider::SliderEvent::Release(_) => {
                let (sensitivity, acceleration, inertia) = (
                    self.pointer_sensitivity,
                    self.pointer_acceleration,
                    self.pointer_inertia,
                );
                let gestures = self.pointer_gestures;
                {
                    let desktop = cx.global_mut::<crate::app::DesktopApp>();
                    let result =
                        store_pointer(&desktop.shell, sensitivity, acceleration, inertia, gestures);
                    if let Err(error) = result {
                        self.error = Some(error);
                    } else {
                        self.saved_until = Some(
                            std::time::Instant::now() + std::time::Duration::from_millis(1800),
                        );
                    }
                }
            }
        }
        cx.notify();
    }

    pub fn saved_recently(&self) -> bool {
        self.saved_until
            .is_some_and(|until| std::time::Instant::now() < until)
    }

    pub fn copied(&self) -> bool {
        self.copied_until
            .is_some_and(|until| std::time::Instant::now() < until)
    }

    /// Rotate the pairing token and rebuild the per-address URL list. One
    /// token is shared by every address, exactly like the old shell. Keep the
    /// user's selected network across refreshes when it still exists.
    pub fn rotate_pairing(&mut self, cx: &mut Context<Self>) {
        let selected_before = if self.pairing.is_some() {
            self.pairing_selected
        } else {
            0
        };
        let had_pairing = self.pairing.is_some();
        let tls_was_selected = self.pairing_tls && self.pairing_tls_selected;
        let desktop = cx.global_mut::<crate::app::DesktopApp>();
        let state = &desktop.shell.app_state;
        let info = state.rotate_pairing_token();
        let port = desktop.shell.port;
        let tls_port = desktop.shell.tls_port;
        let token = info.token.clone();
        let endpoints = crate::runtime::advertised_endpoints();
        let addresses: Vec<String> = endpoints
            .iter()
            .map(|endpoint| format!("http://{}:{port}/#token={token}", endpoint.host))
            .collect();
        let tls_addresses: Vec<String> = match tls_port {
            Some(tls_port) => endpoints
                .iter()
                .map(|endpoint| format!("https://{}:{tls_port}/#token={token}", endpoint.host))
                .collect(),
            None => Vec::new(),
        };
        let ca_urls: Vec<String> = endpoints
            .iter()
            .map(|endpoint| format!("http://{}:{port}/palm-pad-ca.mobileconfig", endpoint.host))
            .collect();
        self.pairing = Some(info);
        self.pairing_tls = tls_port.is_some();
        self.pairing_tls_selected = self.pairing_tls && (!had_pairing || tls_was_selected);
        self.pairing_addresses = addresses;
        self.pairing_tls_addresses = tls_addresses;
        self.pairing_ca_urls = ca_urls;
        self.pairing_endpoints = endpoints;
        self.pairing_selected = selected_before.min(self.pairing_addresses.len().saturating_sub(1));
        self.start_ttl_countdown(cx);
        cx.notify();
    }

    /// Whether the selected pairing link uses HTTPS/WSS.
    pub fn pairing_selected_tls(&self) -> bool {
        self.pairing_tls && self.pairing_tls_selected
    }

    /// The selected address as a complete copy/open URL (never shown on the
    /// pairing card, because it embeds the one-time token).
    pub fn pairing_selected_url(&self) -> Option<&str> {
        if self.pairing_selected_tls() {
            self.pairing_tls_addresses
                .get(self.pairing_selected)
                .map(String::as_str)
        } else {
            self.pairing_addresses
                .get(self.pairing_selected)
                .map(String::as_str)
        }
    }

    /// CA configuration-profile URL for the selected network (HTTP works
    /// before the phone trusts the CA).
    pub fn pairing_ca_url(&self) -> Option<&str> {
        if !self.pairing_tls {
            return None;
        }
        self.pairing_ca_urls
            .get(self.pairing_selected)
            .map(String::as_str)
    }

    pub fn ca_copied(&self) -> bool {
        self.copied_ca_until
            .is_some_and(|until| std::time::Instant::now() < until)
    }

    /// Toggle the pairing link between HTTPS (voice input) and HTTP (legacy).
    pub fn set_pairing_scheme(&mut self, tls: bool, cx: &mut Context<Self>) {
        if !self.pairing_tls || self.pairing_tls_selected == tls {
            return;
        }
        self.pairing_tls_selected = tls;
        self.copied_until = None;
        cx.notify();
    }

    pub fn copy_pairing_url(&mut self, cx: &mut Context<Self>) {
        if let Some(url) = self.pairing_selected_url().map(str::to_owned) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
            self.copied_until = Some(std::time::Instant::now() + COPIED_FOR);
            cx.notify();
            cx.spawn(async move |shell, cx| {
                cx.background_executor().timer(COPIED_FOR).await;
                let _ = shell.update(cx, |shell, cx| {
                    if shell
                        .copied_until
                        .is_some_and(|until| std::time::Instant::now() >= until)
                    {
                        shell.copied_until = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Copy the CA download URL for the selected address.
    pub fn copy_ca_url(&mut self, cx: &mut Context<Self>) {
        if let Some(url) = self.pairing_ca_url().map(str::to_owned) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
            self.copied_ca_until = Some(std::time::Instant::now() + COPIED_FOR);
            cx.notify();
            cx.spawn(async move |shell, cx| {
                cx.background_executor().timer(COPIED_FOR).await;
                let _ = shell.update(cx, |shell, cx| {
                    if shell
                        .copied_ca_until
                        .is_some_and(|until| std::time::Instant::now() >= until)
                    {
                        shell.copied_ca_until = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Rotate the token and open the currently selected address in the
    /// system browser.
    pub fn open_pairing_in_browser(&mut self, cx: &mut Context<Self>) {
        self.rotate_pairing(cx);
        if let Some(url) = self.pairing_selected_url().map(str::to_owned) {
            crate::app::open_browser(&url);
        }
    }

    /// 120 s countdown for the one-time token, restarted on every rotation.
    fn start_ttl_countdown(&mut self, cx: &mut Context<Self>) {
        self.ttl = 120;
        self.ttl_generation += 1;
        let generation = self.ttl_generation;
        cx.spawn(async move |shell, cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
            let stop = shell.update(cx, |shell, cx| {
                if shell.ttl_generation != generation {
                    return true;
                }
                if shell.ttl > 0 {
                    shell.ttl -= 1;
                    cx.notify();
                }
                shell.ttl == 0
            });
            if matches!(stop, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    pub fn switch_pairing_address(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.pairing_addresses.len() && self.pairing_selected != index {
            self.pairing_selected = index;
            self.copied_until = None;
            cx.notify();
        }
    }

    pub fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            cx.notify();
        }
    }

    /// Select a tab by sidebar index (used by the shared nav row components).
    pub fn nav_select(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(&tab) = Tab::ALL.get(index) {
            self.set_tab(tab, cx);
        }
    }

    /// Whether the ⓘ disclosure with this id is expanded.
    pub fn help_is_open(&self, id: &str) -> bool {
        self.help_open.get(id).copied().unwrap_or(false)
    }

    /// Flip an ⓘ disclosure and remember it for the session.
    pub fn toggle_help(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let open = self.help_open.entry(id).or_insert(false);
        *open = !*open;
        cx.notify();
    }

    /// A phone wants to pair; the SAS dialog renders from this state.
    pub fn show_pairing_request(
        &mut self,
        request: crate::bridge::PairingRequest,
        cx: &mut Context<Self>,
    ) {
        self.pending_pairing = Some(request);
        self.pending_pairing_at = Some(std::time::Instant::now());
        cx.notify();
    }

    fn pending_pairing_expired(&self) -> bool {
        self.pending_pairing_at
            .is_some_and(|at| at.elapsed() > std::time::Duration::from_secs(120))
    }

    /// The HUD switch changed somewhere else (tray); reflect it in settings.
    pub fn on_input_hud_changed(&mut self, _enabled: bool, cx: &mut Context<Self>) {
        cx.notify();
    }

    /// Device list changed (connect, scopes, revoke).
    pub fn refresh_devices(&mut self, _cx: &mut Context<Self>) {
        // Data is pulled fresh on the next render; the notify is what matters.
        _cx.notify();
    }

    /// The control lease changed hands.
    pub fn refresh_control(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    /// Force keyboard/pointer control back to the desktop. The phone stays
    /// connected; its input is silently ignored until it takes control back.
    pub fn reclaim_control(&mut self, cx: &mut Context<Self>) {
        let desktop = cx.global::<crate::app::DesktopApp>();
        desktop.shell.app_state.reclaim_control_for_desktop();
        self.refresh_control(cx);
    }

    /// Release the desktop's lease so a phone may take control again.
    pub fn release_desktop_control(&mut self, cx: &mut Context<Self>) {
        use palmpad_server::state::ControlOwner;
        let desktop = cx.global::<crate::app::DesktopApp>();
        let state = &desktop.shell.app_state;
        if state.control_state() == ControlOwner::Desktop {
            // No device id owns it; release via a synthetic reset is exposed
            // through the state directly.
            state.set_control_free();
            state.broadcast_control_config();
        }
        self.refresh_control(cx);
    }

    /// Low-frequency counters (pointer frames, presence) for the overview.
    pub fn refresh_live(&mut self, cx: &mut Context<Self>) {
        // The approver auto-denies after 120 s; drop the dialog to match.
        if self.pending_pairing.is_some() && self.pending_pairing_expired() {
            self.pending_pairing = None;
            self.pending_pairing_at = None;
        }
        let desktop = cx.global_mut::<crate::app::DesktopApp>();
        let state = &desktop.shell.app_state;
        self.pointer_frames = state.pointer_frames();
        self.pointer_errors = state.pointer_errors();
        self.input_warning = state.input_warning();
        let devices = state.devices.all();
        let online = devices
            .iter()
            .filter(|device| !device.revoked && state.is_online(&device.id))
            .count();
        self.paired_count = devices.iter().filter(|d| !d.revoked).count();
        self.online_count = online;
        cx.notify();
    }

    /// Cycle auto → light → dark and persist through the app state.
    pub fn cycle_theme(&mut self, cx: &mut Context<Self>) {
        self.theme_pref = self.theme_pref.next();
        let pref = self.theme_pref;
        {
            let desktop = cx.global_mut::<crate::app::DesktopApp>();
            desktop.persist_theme(pref);
        }
        match self.theme_pref {
            ThemePref::Light => crate::ui::theme::apply_theme(ThemeMode::Light, cx),
            ThemePref::Dark => crate::ui::theme::apply_theme(ThemeMode::Dark, cx),
            ThemePref::Auto => {
                Theme::sync_system_appearance(None, cx);
                let mode = Theme::global(cx).mode;
                crate::ui::theme::apply_theme(mode, cx);
            }
        }
        cx.notify();
    }
}

impl Render for ShellView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let p = palette(Theme::global(cx).mode);
        let layout = Layout::from_viewport(f32::from(window.viewport_size().width));
        let compact = layout.compact;

        let content = match self.tab {
            Tab::Overview => crate::ui::views::overview::render(self, window, cx, &p, &layout),
            Tab::Devices => crate::ui::views::devices::render(self, window, cx, &p, &layout),
            Tab::Settings => crate::ui::views::settings::render(self, window, cx, &p, &layout),
            Tab::Apps => crate::ui::views::apps::render(self, window, cx, &p, &layout),
            Tab::Shortcuts => crate::ui::views::shortcuts::render(self, window, cx, &p, &layout),
            Tab::Audit => crate::ui::views::audit::render(self, window, cx, &p, &layout),
        };
        let revoke_overlay = crate::ui::views::devices::revoke_overlay(self, cx, &p);

        div()
            .id("shell")
            .size_full()
            .bg(p.bg)
            .text_color(p.ink)
            .text_size(px(13.))
            .flex()
            .flex_col()
            .relative()
            .when(compact, |shell| {
                shell.child(self.render_compact_nav(&p, cx))
            })
            .when(!compact, |shell| {
                shell.flex_row().child(self.render_sidebar(&p, cx))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .v_flex()
                    .child(self.render_topbar(&p, cx, &layout))
                    .when(self.input_warning.is_some(), |col| {
                        col.child(self.render_banner(
                            self.input_warning.clone().unwrap_or_default(),
                            Banner::Warn,
                            &p,
                        ))
                    })
                    .when(self.error.is_some(), |col| {
                        col.child(self.render_banner(
                            self.error.clone().unwrap_or_default(),
                            Banner::Error,
                            &p,
                        ))
                    })
                    .child(
                        div()
                            .id("page-scroll")
                            .flex_1()
                            .min_w_0()
                            // Flex items default to min-height:auto, which lets
                            // tall page content grow the row instead of
                            // scrolling inside it. With min_h_0 the scroll
                            // container is bounded by the window height, so
                            // every page scrolls on small screens.
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(28.))
                            .pt(px(18.))
                            .pb(px(28.))
                            .child(
                                // Keep the page column from growing past a
                                // comfortable reading width on ultrawide
                                // monitors; narrow windows still fill it.
                                div()
                                    .w_full()
                                    .max_w(px(MAX_CONTENT))
                                    .mx_auto()
                                    .child(content),
                            ),
                    ),
            )
            .children(revoke_overlay)
            .children(self.sas_overlay(&p, cx))
    }
}

impl ShellView {
    fn render_sidebar(&self, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut nav = div().v_flex().gap_1().px(px(12.));
        for tab in Tab::ALL {
            let active = tab == self.tab;
            nav = nav.child(
                div()
                    .id(gpui::ElementId::Name(format!("nav-{}", tab.title()).into()))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .h(px(38.))
                    .px(px(12.))
                    .rounded(px(10.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .when(active, |item| {
                        item.bg(p.accent_soft)
                            .text_color(p.accent)
                            .font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .when(!active, |item| {
                        item.hover(|s| s.bg(p.fill)).text_color(p.ink_2)
                    })
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |shell, _, _, cx| shell.set_tab(tab, cx)),
                    )
                    .child(
                        div()
                            .w(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                gpui_kit::component::Icon::new(tab.icon())
                                    .size(px(16.))
                                    .text_color(if active { p.accent } else { p.ink_2 }),
                            ),
                    )
                    .child(tab.title())
                    .when(tab == Tab::Devices && self.online_count > 0, |item| {
                        item.child(
                            div()
                                .ml_auto()
                                .px(px(7.))
                                .rounded_full()
                                .bg(p.accent_soft)
                                .text_color(p.accent)
                                .text_size(px(11.))
                                .child(format!("{}", self.online_count)),
                        )
                    })
                    .when(tab == Tab::Apps, |item| {
                        let count = crate::app::selected_apps(cx).len();
                        item.when(count > 0, |item| {
                            item.child(
                                div()
                                    .ml_auto()
                                    .text_color(p.muted)
                                    .text_size(px(11.))
                                    .child(format!("{count}/12")),
                            )
                        })
                    })
                    .when(tab == Tab::Shortcuts, |item| {
                        let count = crate::app::shortcut_count(cx);
                        item.child(
                            div()
                                .ml_auto()
                                .text_color(p.muted)
                                .text_size(px(11.))
                                .child(format!("{count}/12")),
                        )
                    }),
            );
        }

        div()
            .w(px(232.))
            .h_full()
            .flex_none()
            .border_r_1()
            .border_color(p.line)
            .v_flex()
            .justify_between()
            .py(px(18.))
            .child(
                div()
                    .v_flex()
                    .gap_4()
                    .child(
                        div()
                            .v_flex()
                            .px(px(20.))
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .size(px(28.))
                                            .rounded(px(9.))
                                            .bg(p.accent)
                                            .text_color(p.accent_ink)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                gpui_kit::component::Icon::new(
                                                    gpui_kit::assets::IconName::Menu,
                                                )
                                                .size(px(16.))
                                                .text_color(p.accent_ink),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(17.))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child("PalmPad"),
                                    ),
                            )
                            .child(
                                div()
                                    .px(px(40.))
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .child("桌面控制台"),
                            ),
                    )
                    .child(nav),
            )
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .px(px(20.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(8.)).rounded_full().bg(if self.running {
                                p.ok
                            } else {
                                p.danger
                            }))
                            .child(if self.running {
                                "服务运行中".to_string()
                            } else {
                                "运行异常".to_string()
                            })
                            .child(
                                div()
                                    .text_color(p.muted)
                                    .text_size(px(11.))
                                    .font_family(mono_font_family(cx))
                                    .child(self.bind.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id("theme-toggle")
                            .cursor_pointer()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .h(px(30.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .bg(p.fill)
                            .text_size(px(12.))
                            .text_color(p.ink_2)
                            .hover(|s| s.bg(p.surface_3))
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|shell, _, _, cx| shell.cycle_theme(cx)),
                            )
                            .child(
                                gpui_kit::component::Icon::new(self.theme_pref.icon())
                                    .size(px(14.))
                                    .text_color(p.ink_2),
                            )
                            .child(self.theme_pref.label()),
                    ),
            )
            .into_any_element()
    }

    fn render_compact_nav(&self, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap_1()
            .px(px(12.))
            .py(px(8.))
            .border_b_1()
            .border_color(p.line);
        for tab in Tab::ALL {
            let active = tab == self.tab;
            bar = bar.child(
                div()
                    .id(gpui::ElementId::Name(
                        format!("ctab-{}", tab.title()).into(),
                    ))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .text_size(px(12.))
                    .cursor_pointer()
                    .when(active, |item| item.bg(p.accent_soft).text_color(p.accent))
                    .when(!active, |item| item.hover(|s| s.bg(p.fill)))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |shell, _, _, cx| shell.set_tab(tab, cx)),
                    )
                    .child(tab.title()),
            );
        }
        let _ = cx;
        bar.into_any_element()
    }

    fn tab_subtitle(&self, cx: &gpui::App) -> String {
        match self.tab {
            Tab::Apps => format!(
                "固定到手机快捷栏的应用（{}/12）",
                crate::app::selected_apps(cx).len()
            ),
            Tab::Shortcuts => format!(
                "电脑下发给手机的快捷键按钮（{}/12）",
                crate::app::shortcut_count(cx)
            ),
            other => other.subtitle().to_owned(),
        }
    }

    fn render_topbar(
        &self,
        p: &Palette,
        cx: &mut Context<Self>,
        layout: &Layout,
    ) -> gpui::AnyElement {
        let _ = cx;
        div()
            .flex()
            .flex_row()
            .items_end()
            .justify_between()
            .flex_wrap()
            .gap_3()
            .px(px(28.))
            .pt(px(16.))
            .pb(px(14.))
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w(px(if layout.narrow { 140. } else { 180. }))
                    .child(
                        div()
                            .text_size(px(22.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(self.tab.title()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(self.tab_subtitle(cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_none()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(5.))
                            .rounded_full()
                            .bg(p.fill)
                            .text_size(px(11.))
                            .text_color(p.ink_2)
                            .child(format!(
                                "控制权：{}",
                                cx.global::<crate::app::DesktopApp>()
                                    .shell
                                    .app_state
                                    .control_owner_display()
                            )),
                    )
                    .child(
                        div()
                            .id("reclaim-control")
                            .cursor_pointer()
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(10.))
                            .bg(p.accent)
                            .text_color(p.accent_ink)
                            .text_size(px(12.))
                            .hover(|s| s.bg(p.accent_hover))
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|shell, _, _, cx| shell.reclaim_control(cx)),
                            )
                            .child("收回控制权"),
                    )
                    .child(
                        div()
                            .id("release-control")
                            .cursor_pointer()
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(10.))
                            .bg(p.fill)
                            .text_color(p.ink_2)
                            .text_size(px(12.))
                            .hover(|s| s.bg(p.surface_3))
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|shell, _, _, cx| shell.release_desktop_control(cx)),
                            )
                            .child("释放桌面控制"),
                    )
                    .child(
                        div()
                            .id("restart-app")
                            .cursor_pointer()
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(10.))
                            .bg(p.fill)
                            .text_color(p.ink_2)
                            .text_size(px(12.))
                            .hover(|s| s.bg(p.surface_3))
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|shell, _, _, cx| {
                                    crate::app::save_console_now(cx);
                                    if let Err(error) = crate::restart::restart() {
                                        shell.error = Some(error);
                                        cx.notify();
                                    }
                                }),
                            )
                            .child("重启应用"),
                    )
                    .child(
                        div()
                            .id("open-browser")
                            .cursor_pointer()
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(10.))
                            .bg(p.accent)
                            .text_color(p.accent_ink)
                            .text_size(px(12.))
                            .hover(|s| s.bg(p.accent_hover))
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|shell, _, _, cx| {
                                    shell.open_pairing_in_browser(cx);
                                }),
                            )
                            .child("在浏览器打开"),
                    ),
            )
            .into_any_element()
    }

    /// The SAS pairing approval modal: big monospace six-digit code over a
    /// dimmed overlay. Rendered whenever a pairing request is pending.
    fn sas_overlay(&self, p: &Palette, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let request = self.pending_pairing.as_ref()?;
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(gpui::black().opacity(0.35))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {})
                .child(
                    div()
                        .w_full()
                        .max_w(px(440.))
                        .mx(px(24.))
                        .v_flex()
                        .gap_4()
                        .items_center()
                        .rounded(px(22.))
                        .bg(p.surface)
                        .p(px(24.))
                        .shadow(vec![gpui::BoxShadow {
                            color: gpui::black().opacity(0.18),
                            offset: gpui::point(gpui::px(0.), gpui::px(12.)),
                            blur_radius: gpui::px(32.),
                            spread_radius: gpui::px(0.),
                            inset: false,
                        }])
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {})
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(p.muted)
                                .child(format!("「{}」请求配对到这台电脑", request.name)),
                        )
                        .child(
                            div()
                                .text_size(px(40.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .font_family(mono_font_family(cx))
                                .text_color(p.accent)
                                .child(request.sas.clone()),
                        )
                        .child(card_hint(
                            "请在手机上核对相同的 6 位验证码，120 秒内有效",
                            p,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_2()
                                .child(
                                    gpui_kit::component::button::Button::new("deny-pairing")
                                        .label("拒绝")
                                        .on_click(cx.listener(|shell, _, _, cx| {
                                            let bridge = cx
                                                .global::<crate::app::DesktopApp>()
                                                .bridge
                                                .clone();
                                            bridge.decide(false);
                                            shell.pending_pairing = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    gpui_kit::component::button::Button::new("approve-pairing")
                                        .primary()
                                        .label("确认并允许")
                                        .on_click(cx.listener(|shell, _, _, cx| {
                                            let bridge = cx
                                                .global::<crate::app::DesktopApp>()
                                                .bridge
                                                .clone();
                                            bridge.decide(true);
                                            shell.pending_pairing = None;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_banner(&self, text: String, kind: Banner, p: &Palette) -> gpui::AnyElement {
        let (bg, border, fg) = match kind {
            Banner::Warn => (p.warn_soft, p.warn_line, p.warn),
            Banner::Error => (p.danger_soft, p.danger_line, p.danger),
        };
        div()
            .mx(px(28.))
            .mt(px(4.))
            .px(px(14.))
            .py(px(10.))
            .rounded(px(12.))
            .bg(bg)
            .border_1()
            .border_color(border)
            .text_color(fg)
            .text_size(px(12.))
            .child(text)
            .into_any_element()
    }
}

enum Banner {
    Warn,
    Error,
}

#[cfg(test)]
mod tests {
    use super::ThemePref;

    #[test]
    fn theme_pref_round_trips_through_settings() {
        for pref in [ThemePref::Auto, ThemePref::Light, ThemePref::Dark] {
            assert_eq!(ThemePref::parse(pref.as_str()), Some(pref));
        }
        assert_eq!(ThemePref::parse("solarized"), None);
    }

    #[test]
    fn theme_pref_cycles_through_all_three() {
        assert_eq!(ThemePref::Auto.next(), ThemePref::Light);
        assert_eq!(ThemePref::Light.next(), ThemePref::Dark);
        assert_eq!(ThemePref::Dark.next(), ThemePref::Auto);
    }
}
