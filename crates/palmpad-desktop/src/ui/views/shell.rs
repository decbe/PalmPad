//! The console window frame: fixed sidebar, top bar, banners and the page
//! container. Mirrors the WebView shell's layout (232px sidebar, five tabs,
//! status pill, theme cycling) with the same Apple-minimal visual language.

use gpui::prelude::*;
use gpui::{div, px, Anchor, Context, Render, Window};
use gpui_kit::assets::IconName;
use gpui_kit::base::slider::{SliderEvent, SliderState};
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::StyledExt as _;
use palmpad_audio::stage::StageKind;

use crate::ui::components::{
    brand_mark, compact_nav_chip, icon_button, label_button, modal_overlay, modal_title, nav_row,
    section_label,
};
use crate::ui::layout::{Layout, MAX_CONTENT, SIDEBAR_WIDTH};
use crate::ui::motion::reveal;
use crate::ui::theme::{
    mono_font_family, palette, AccentTheme, Palette, RADIUS_MD, RADIUS_SM, TEXT_BADGE, TEXT_BODY,
    TEXT_HINT,
};
use std::sync::atomic::Ordering;

/// How long the "已复制" feedback stays before reverting.
const COPIED_FOR: std::time::Duration = std::time::Duration::from_millis(1200);

/// The seven navigation tabs, in sidebar order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Overview,
    Devices,
    Audio,
    Settings,
    Apps,
    Shortcuts,
    Audit,
}

impl Tab {
    pub const ALL: [Tab; 7] = [
        Tab::Overview,
        Tab::Devices,
        Tab::Audio,
        Tab::Settings,
        Tab::Apps,
        Tab::Shortcuts,
        Tab::Audit,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Overview => "概览与配对",
            Tab::Devices => "设备管理",
            Tab::Audio => "音频处理",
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
            Tab::Audio => "AI 降噪、滤镜链、语音识别 API 与路由混音",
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
            Tab::Audio => IconName::AudioLines,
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

    /// Short menu label for the appearance picker (no "主题" prefix; the
    /// menu title carries the context).
    pub fn label(self) -> &'static str {
        match self {
            ThemePref::Auto => "跟随系统",
            ThemePref::Light => "浅色",
            ThemePref::Dark => "深色",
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
    pub accent_theme: AccentTheme,
    pub sync_accent: bool,
    /// Devices page status filter (all / online / offline / revoked).
    pub device_filter: crate::ui::views::devices::DeviceFilter,
    /// Revoked devices section starts collapsed.
    pub device_revoked_expanded: bool,
    /// Shortcuts page: undo record for the last delete (list + deadline).
    pub shortcut_undo: Option<(Vec<palmpad_server::ShortcutBinding>, std::time::Instant)>,
    /// Shortcuts editor: capture the next key combination directly.
    pub shortcut_recording: bool,
    /// Audit page history search box and visible count.
    pub history_search: Option<gpui::Entity<gpui_kit::component::input::InputState>>,
    pub history_visible: usize,
    /// Audit page: confirm turning history retention off.
    pub history_off_pending: bool,
    /// Audit page: expand the recent audit log preview.
    pub audit_log_open: bool,
    /// Audit page log filter (all / pairing / permissions / media / errors).
    pub audit_filter: crate::ui::views::audit::AuditFilter,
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
    pub ttl_deadline: Option<std::time::Instant>,
    /// Live counters for the overview tiles.
    pub pointer_frames: u64,
    pub pointer_errors: u64,
    /// Last observed screen-sharing state; changes must repaint the overview
    /// even when no counter changed (manual toggle, portal start, idle stop).
    pub video_snapshot: (bool, bool, bool, Option<String>),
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
    pub apps_search: Option<gpui::Entity<gpui_kit::component::input::InputState>>,
    pub apps_view: crate::ui::views::apps::AppsView,
    pub apps_error: Option<String>,
    /// Shortcuts page inline add/edit form; `None` means the list is showing.
    pub shortcut_editor: Option<crate::ui::views::shortcuts::ShortcutEditorState>,
    /// Which ⓘ help disclosures are expanded, keyed by their static id.
    pub help_open: std::collections::HashMap<&'static str, bool>,
    /// Audio page ASR API fields (lazily created — InputState needs a Window).
    pub asr_base_url: Option<gpui::Entity<gpui_kit::component::input::InputState>>,
    pub asr_api_key: Option<gpui::Entity<gpui_kit::component::input::InputState>>,
    pub asr_model: Option<gpui::Entity<gpui_kit::component::input::InputState>>,
    pub asr_language: Option<gpui::Entity<gpui_kit::component::input::InputState>>,
    /// Cached `<data>/asr.json` for the Audio page: loaded once on first render
    /// and refreshed after save/clear; the Audio page re-renders at ~30 fps
    /// while the meter timer runs, so render must not read disk.
    pub asr_saved: Option<palmpad_server::AsrApiConfig>,
    /// 30 fps audio meter snapshot (pulled by the lightweight timer in app.rs).
    pub audio_meter: palmpad_audio::AudioMeterSnapshot,
    /// Smoothed per-line display spectra (slot 0 = raw, slot 1+idx = stage).
    pub audio_spectrum_display: [[f32; palmpad_audio::meter::SPECTRUM_BINS]; StageKind::COUNT + 1],
    /// Hidden toggle per spectrum line (slot 0 = raw, slot 1+idx = stage).
    pub audio_spectrum_hidden: [bool; StageKind::COUNT + 1],
    /// Whether the Audio page's real-time spectrum comparison is enabled.
    pub audio_spectrum_enabled: bool,
    /// Whether the Audio page's real-time spectrum comparison card is expanded.
    pub audio_spectrum_open: bool,
    /// Whether the Audio page's master, recording, and ASR cards are expanded.
    pub audio_master_open: bool,
    pub audio_recording_open: bool,
    pub audio_asr_open: bool,
    /// Whether the local DeepFilterNet3 model directory contains valid files.
    pub audio_dfn_model_ready: bool,
    /// Current on-demand DeepFilterNet3 download state mirrored for the Audio page.
    pub audio_dfn_download: DfnDownloadUiState,
    /// Pipeline recorder state, refreshed by the same audio timer.
    pub audio_recording: palmpad_audio::record::RecordingStatus,
    /// Debug snapshot refreshed at most once per second on the Audio page.
    pub audio_debug: palmpad_audio::AudioDebugSnapshot,
    /// Audio settings mirror and slider entities (Audio page).
    pub audio_settings: palmpad_audio::AudioSettings,
    pub audio_sliders: crate::ui::views::audio::AudioSliders,
    /// Set when a preset replaces slider-backed params; the Audio page syncs
    /// its sliders on the next render (render is the only place with a Window).
    pub audio_sliders_dirty: bool,
    /// Which chain stage rows are expanded on the Audio page.
    pub audio_stage_open: [bool; StageKind::COUNT],
    /// 31-band EQ bar interaction: band being dragged, pending persist,
    /// double-click numeric editor and shared bar bounds.
    pub audio_eq31_drag: Option<usize>,
    pub audio_eq31_dirty: bool,
    pub audio_eq31_edit: Option<usize>,
    pub audio_eq31_input: Option<gpui::Entity<gpui_kit::component::input::InputState>>,
    pub audio_eq31_bar: crate::ui::views::audio::Eq31BarBounds,
}

/// UI mirror of the on-demand DeepFilterNet3 model downloader.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DfnDownloadUiState {
    #[default]
    Idle,
    Downloading {
        downloaded: u64,
        total: Option<u64>,
    },
    Extracting,
    Failed(String),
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

/// Determine which spectrum capture mode should be active for the current UI state.
pub fn desired_audio_spectrum_capture(
    window_visible: bool,
    engine_enabled: bool,
    tab: Tab,
    spectrum_enabled: bool,
    spectrum_open: bool,
) -> palmpad_audio::SpectrumCapture {
    if !window_visible || !engine_enabled {
        palmpad_audio::SpectrumCapture::Off
    } else if tab == Tab::Overview {
        palmpad_audio::SpectrumCapture::PrePost
    } else if tab == Tab::Audio && spectrum_enabled && spectrum_open {
        palmpad_audio::SpectrumCapture::AllStages
    } else {
        palmpad_audio::SpectrumCapture::Off
    }
}

/// Persist the audio settings and hot-reload the engine.
pub fn store_audio_settings(
    shell: &crate::runtime::Shell,
    mut audio: palmpad_audio::AudioSettings,
) -> Result<(), String> {
    audio = audio.sanitized();
    let mut settings = shell.settings();
    settings.audio = audio.clone();
    shell.store_settings(settings)?;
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
        let audio = settings.audio.sanitized();
        let audio_sliders = crate::ui::views::audio::AudioSliders::new(&audio, cx);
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
        for entity in audio_sliders.all() {
            cx.subscribe(&entity, Self::on_audio_slider).detach();
        }
        let desktop = cx.global::<crate::app::DesktopApp>();
        let audio_debug = desktop.audio_engine().debug_snapshot();
        let audio_dfn_model_ready = desktop.audio_engine().has_dfn_model();
        let audio_meter = palmpad_audio::AudioMeterSnapshot {
            enabled: desktop.audio_engine().is_enabled(),
            denoise_active: desktop.audio_engine().is_denoise_active(),
            latency_ms: desktop.audio_engine().latency_ms(),
            denoise_backend: audio_debug.denoise.backend,
            dfn_status: audio_debug.denoise.status,
            dfn_lsnr_db: audio_debug.denoise.last_lsnr_db,
            ..Default::default()
        };
        Self {
            tab: Tab::Overview,
            theme_pref: ThemePref::Auto,
            accent_theme: desktop.accent_theme,
            sync_accent: desktop.sync_accent,
            device_filter: crate::ui::views::devices::DeviceFilter::All,
            device_revoked_expanded: false,
            shortcut_undo: None,
            shortcut_recording: false,
            history_search: None,
            history_visible: 20,
            history_off_pending: false,
            audit_log_open: false,
            audit_filter: crate::ui::views::audit::AuditFilter::All,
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
            ttl: 120,
            ttl_deadline: None,
            pointer_frames: 0,
            pointer_errors: 0,
            video_snapshot: (false, false, false, None),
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
            apps_search: None,
            apps_view: crate::ui::views::apps::AppsView::All,
            apps_error: None,
            shortcut_editor: None,
            asr_base_url: None,
            asr_api_key: None,
            asr_model: None,
            asr_language: None,
            asr_saved: None,
            audio_meter,
            audio_spectrum_display: [[0.0; palmpad_audio::meter::SPECTRUM_BINS];
                StageKind::COUNT + 1],
            audio_spectrum_hidden: [false; StageKind::COUNT + 1],
            audio_spectrum_enabled: false,
            audio_spectrum_open: false,
            audio_master_open: false,
            audio_recording_open: false,
            audio_asr_open: false,
            audio_dfn_model_ready,
            audio_dfn_download: DfnDownloadUiState::Idle,
            audio_recording: palmpad_audio::record::RecordingStatus::default(),
            audio_debug,
            audio_settings: audio,
            audio_sliders,
            audio_sliders_dirty: false,
            audio_stage_open: [false; StageKind::COUNT],
            audio_eq31_drag: None,
            audio_eq31_dirty: false,
            audio_eq31_edit: None,
            audio_eq31_input: None,
            audio_eq31_bar: crate::ui::views::audio::Eq31BarBounds::default(),
        }
    }

    /// Sync the audio engine's spectrum capture mode to the current window/tab/toggle state.
    pub fn sync_audio_spectrum_capture(&self, cx: &Context<Self>) {
        let Some(desktop) = cx.try_global::<crate::app::DesktopApp>() else {
            return;
        };
        let desired = desired_audio_spectrum_capture(
            desktop.main_window_visible,
            desktop.audio_engine().is_enabled(),
            self.tab,
            self.audio_spectrum_enabled,
            self.audio_spectrum_open,
        );
        if desktop.audio_engine().spectrum_capture() != desired {
            desktop.audio_engine().set_spectrum_capture(desired);
        }
    }

    /// Enable or disable the Audio page's real-time spectrum comparison.
    /// Enabling expands the card immediately; disabling collapses and stops capture.
    pub fn set_audio_spectrum_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.audio_spectrum_enabled = enabled;
        self.audio_spectrum_open = enabled;
        if !enabled {
            self.audio_spectrum_display =
                [[0.0; palmpad_audio::meter::SPECTRUM_BINS]; StageKind::COUNT + 1];
        }
        self.sync_audio_spectrum_capture(cx);
        if let Some(desktop) = cx.try_global::<crate::app::DesktopApp>() {
            let meter = desktop.audio_engine().meter_snapshot();
            self.update_audio_meter(meter);
        }
        cx.notify();
    }

    /// Expand or collapse the Audio page's real-time spectrum card.
    /// Collapsing clears display buffers and halts spectrum capture/FFT.
    pub fn toggle_audio_spectrum_open(&mut self, cx: &mut Context<Self>) {
        self.audio_spectrum_open = !self.audio_spectrum_open;
        if !self.audio_spectrum_open {
            self.audio_spectrum_display =
                [[0.0; palmpad_audio::meter::SPECTRUM_BINS]; StageKind::COUNT + 1];
        }
        self.sync_audio_spectrum_capture(cx);
        if self.audio_spectrum_open && self.audio_spectrum_enabled {
            if let Some(desktop) = cx.try_global::<crate::app::DesktopApp>() {
                let meter = desktop.audio_engine().meter_snapshot();
                self.update_audio_meter(meter);
            }
        }
        cx.notify();
    }

    pub fn toggle_audio_master_open(&mut self, cx: &mut Context<Self>) {
        self.audio_master_open = !self.audio_master_open;
        cx.notify();
    }

    pub fn toggle_audio_recording_open(&mut self, cx: &mut Context<Self>) {
        self.audio_recording_open = !self.audio_recording_open;
        cx.notify();
    }

    pub fn toggle_audio_asr_open(&mut self, cx: &mut Context<Self>) {
        self.audio_asr_open = !self.audio_asr_open;
        cx.notify();
    }

    /// Smooth and store the latest meter snapshot for the multi-stage spectrum chart.
    pub fn update_audio_meter(&mut self, meter: palmpad_audio::AudioMeterSnapshot) {
        let hide_spectra = !meter.enabled
            || (self.tab == Tab::Audio
                && (!self.audio_spectrum_enabled || !self.audio_spectrum_open));
        if hide_spectra {
            self.audio_spectrum_display =
                [[0.0; palmpad_audio::meter::SPECTRUM_BINS]; StageKind::COUNT + 1];
            self.audio_meter = meter;
            return;
        }
        let smooth_slot = |dst: &mut [f32; palmpad_audio::meter::SPECTRUM_BINS], src: &[f32]| {
            for (d, s) in dst.iter_mut().zip(src.iter()) {
                let target = if s.is_finite() {
                    s.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let alpha = if target > *d { 0.65 } else { 0.28 };
                let next = *d + (target - *d) * alpha;
                *d = if next < 0.001 { 0.0 } else { next };
            }
        };
        smooth_slot(&mut self.audio_spectrum_display[0], &meter.spectrum_pre);
        let mut active = [false; StageKind::COUNT];
        for stage in &meter.stage_spectra {
            let idx = stage.kind.index();
            active[idx] = true;
            smooth_slot(&mut self.audio_spectrum_display[1 + idx], &stage.bins);
        }
        for (idx, &is_active) in active.iter().enumerate() {
            if !is_active {
                self.audio_spectrum_display[1 + idx] = [0.0; palmpad_audio::meter::SPECTRUM_BINS];
            }
        }
        self.audio_meter = meter;
    }

    pub fn toggle_audio_spectrum_line(&mut self, slot: usize, cx: &mut Context<Self>) {
        if let Some(hidden) = self.audio_spectrum_hidden.get_mut(slot) {
            *hidden = !*hidden;
            cx.notify();
        }
    }

    pub fn show_all_audio_spectrum_lines(&mut self, cx: &mut Context<Self>) {
        self.audio_spectrum_hidden.fill(false);
        cx.notify();
    }

    /// Clear a DeepFilterNet3 fallback/error state and retry loading/resetting.
    pub fn retry_audio_dfn(&mut self, cx: &mut Context<Self>) {
        let Some(desktop) = cx.try_global::<crate::app::DesktopApp>() else {
            return;
        };
        desktop.audio_engine().retry_dfn();
        desktop.shell.app_state.broadcast_audio_fx_config();
        let meter = desktop.audio_engine().meter_snapshot();
        let debug = desktop.audio_engine().debug_snapshot();
        self.audio_dfn_model_ready = desktop.audio_engine().has_dfn_model();
        self.update_audio_meter(meter);
        self.audio_debug = debug;
        cx.notify();
    }

    pub fn start_dfn_download(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "dfn")]
        if let Some(desktop) = cx.try_global::<crate::app::DesktopApp>() {
            let models_dir = crate::runtime::data_dir().join("models");
            desktop.dfn_downloader.clear_error();
            desktop.dfn_downloader.start(models_dir);
            self.audio_dfn_download = DfnDownloadUiState::Downloading {
                downloaded: 0,
                total: Some(palmpad_server::dfn_model::DFN3_APPROX_SIZE_BYTES),
            };
            self.error = None;
            cx.notify();
        }
        #[cfg(not(feature = "dfn"))]
        let _ = cx;
    }

    pub fn cancel_dfn_download(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "dfn")]
        if let Some(desktop) = cx.try_global::<crate::app::DesktopApp>() {
            desktop.dfn_downloader.cancel();
            self.audio_dfn_download = DfnDownloadUiState::Idle;
            cx.notify();
        }
        #[cfg(not(feature = "dfn"))]
        let _ = cx;
    }

    pub fn redetect_dfn_model(&mut self, cx: &mut Context<Self>) {
        let Some(desktop) = cx.try_global::<crate::app::DesktopApp>() else {
            return;
        };
        desktop.audio_engine().refresh_dfn_model_status();
        desktop.shell.app_state.broadcast_audio_fx_config();
        self.audio_dfn_model_ready = desktop.audio_engine().has_dfn_model();
        if self.audio_dfn_model_ready {
            self.audio_dfn_download = DfnDownloadUiState::Idle;
        }
        let meter = desktop.audio_engine().meter_snapshot();
        let debug = desktop.audio_engine().debug_snapshot();
        self.update_audio_meter(meter);
        self.audio_debug = debug;
        cx.notify();
    }

    pub fn open_dfn_model_dir(&mut self, _cx: &mut Context<Self>) {
        let dir = crate::runtime::data_dir()
            .join("models")
            .join("DeepFilterNet3");
        let _ = std::fs::create_dir_all(&dir);
        crate::app::open_local_path(&dir);
    }

    pub fn delete_dfn_model(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "dfn")]
        {
            let mut audio = self.audio_settings.clone();
            audio.denoise.high_quality = false;
            audio = audio.sanitized();
            let models_dir = crate::runtime::data_dir().join("models");
            let remove_result = {
                let desktop = cx.global_mut::<crate::app::DesktopApp>();
                let save_result = store_audio_settings(&desktop.shell, audio.clone());
                desktop.audio_engine().unload_dfn();
                desktop.dfn_downloader.clear_error();
                let rm = palmpad_server::dfn_model::remove_local_model(&models_dir);
                save_result.and(rm)
            };
            let desktop = cx.global::<crate::app::DesktopApp>();
            desktop.shell.app_state.broadcast_audio_fx_config();
            self.audio_dfn_model_ready = desktop.audio_engine().has_dfn_model();
            self.audio_dfn_download = DfnDownloadUiState::Idle;
            let meter = desktop.audio_engine().meter_snapshot();
            let debug = desktop.audio_engine().debug_snapshot();
            self.audio_settings = audio;
            self.update_audio_meter(meter);
            self.audio_debug = debug;
            match remove_result {
                Ok(()) => self.error = None,
                Err(error) => self.error = Some(format!("删除 DeepFilterNet3 模型失败：{error}")),
            }
            cx.notify();
        }
        #[cfg(not(feature = "dfn"))]
        let _ = cx;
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
        event: &SliderEvent,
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

    /// Audio slider moved: mirror live values on Change, persist on Release.
    fn on_audio_slider(
        &mut self,
        slider: gpui::Entity<SliderState>,
        event: &SliderEvent,
        cx: &mut Context<Self>,
    ) {
        let value = match slider.read(cx).value() {
            gpui_kit::base::slider::SliderValue::Single(value) => value,
            gpui_kit::base::slider::SliderValue::Range(start, _) => start,
        };
        let mut audio = self.audio_settings.clone();
        if !self.audio_sliders.apply(&slider, value, &mut audio) {
            return;
        }
        let sanitized = audio.clone().sanitized();
        if sanitized != audio {
            // Sanitizing changed the value (e.g. gate hysteresis); sync the
            // slider entities back to the clamped value on the next render.
            self.audio_sliders_dirty = true;
        }
        let audio = sanitized;
        match event {
            gpui_kit::base::slider::SliderEvent::Change(_) => {
                self.audio_settings = audio;
                cx.notify();
            }
            gpui_kit::base::slider::SliderEvent::Release(_) => {
                let desktop = cx.global_mut::<crate::app::DesktopApp>();
                match crate::ui::views::shell::store_audio_settings(&desktop.shell, audio.clone()) {
                    Ok(()) => {
                        self.audio_settings = audio;
                        self.error = None;
                    }
                    Err(error) => {
                        self.error = Some(format!("音频设置保存失败：{error}"));
                        self.audio_sliders_dirty = true;
                    }
                }
                cx.notify();
            }
        }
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

    /// Start the 120 s one-time-token window. The remaining seconds are
    /// derived from the deadline by `refresh_live` (no dedicated 1 Hz timer).
    fn start_ttl_countdown(&mut self, _cx: &mut Context<Self>) {
        self.ttl = 120;
        self.ttl_deadline = Some(std::time::Instant::now() + std::time::Duration::from_secs(120));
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
            self.sync_audio_spectrum_capture(cx);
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
    /// Only notifies when a displayed value actually changes, so the 1.5 s
    /// tick does not repaint the whole shell on every cycle.
    pub fn refresh_live(&mut self, cx: &mut Context<Self>) {
        // The approver auto-denies after 120 s; drop the dialog to match.
        // This is a state change in its own right, independent of the counters.
        let pairing_expired = self.pending_pairing.is_some() && self.pending_pairing_expired();
        if pairing_expired {
            self.pending_pairing = None;
            self.pending_pairing_at = None;
        }

        // Pairing TTL is derived from a deadline (no dedicated 1 Hz timer);
        // refresh the cached seconds so the overview can render them.
        let ttl = self.ttl_deadline.map_or(0, |deadline| {
            deadline
                .saturating_duration_since(std::time::Instant::now())
                .as_secs()
                .min(120) as u32
        });
        let ttl_changed = ttl != self.ttl;
        self.ttl = ttl;

        use palmpad_server::state::ControlOwner;
        let desktop = cx.global_mut::<crate::app::DesktopApp>();
        let state = &desktop.shell.app_state;
        let pointer_frames = state.pointer_frames();
        let pointer_errors = state.pointer_errors();
        let input_warning = state.input_warning();
        let devices = state.devices.all();
        let online = devices
            .iter()
            .filter(|device| !device.revoked && state.is_online(&device.id))
            .count();
        let paired_count = devices.iter().filter(|d| !d.revoked).count();

        let video_status = state.video_status();
        let rtc_config = state.rtc_config_json();
        let video_snapshot = (
            video_status.enabled,
            video_status.capturing,
            rtc_config["active"].as_bool().unwrap_or(false),
            video_status.detail.clone(),
        );
        let controlling = matches!(state.control_state(), ControlOwner::Device(_));
        let video_enabled = video_status.enabled;
        desktop.tray_online.store(online, Ordering::Relaxed);
        desktop
            .tray_controlling
            .store(controlling, Ordering::Relaxed);
        desktop
            .tray_video_enabled
            .store(video_enabled, Ordering::Relaxed);
        #[cfg(target_os = "windows")]
        crate::tray::refresh(
            online,
            controlling,
            video_enabled,
            desktop.hud_enabled.load(Ordering::SeqCst),
        );

        let pairing_ticking = self.pending_pairing.is_some();
        let changed = pairing_expired
            || ttl_changed
            || pairing_ticking
            || self.pointer_frames != pointer_frames
            || self.pointer_errors != pointer_errors
            || self.input_warning != input_warning
            || self.online_count != online
            || self.paired_count != paired_count
            || self.video_snapshot != video_snapshot;
        self.pointer_frames = pointer_frames;
        self.pointer_errors = pointer_errors;
        self.input_warning = input_warning;
        self.online_count = online;
        self.paired_count = paired_count;
        self.video_snapshot = video_snapshot;
        if changed {
            cx.notify();
        }
    }

    /// Cycle auto → light → dark, for the sidebar shortcut.
    pub fn cycle_theme(&mut self, cx: &mut Context<Self>) {
        self.set_theme_pref(self.theme_pref.next(), cx);
    }

    /// Switch the appearance preference, persist it and re-apply the theme.
    pub fn set_theme_pref(&mut self, pref: ThemePref, cx: &mut Context<Self>) {
        self.theme_pref = pref;
        {
            let desktop = cx.global_mut::<crate::app::DesktopApp>();
            desktop.persist_theme(pref);
        }
        self.apply_current_theme(cx);
        cx.notify();
    }

    /// Switch the accent palette (6 WCAG-AA options), persist and re-apply.
    pub fn set_accent_theme(&mut self, accent: AccentTheme, cx: &mut Context<Self>) {
        self.accent_theme = accent;
        {
            let desktop = cx.global_mut::<crate::app::DesktopApp>();
            desktop.persist_accent(accent);
        }
        self.apply_current_theme(cx);
        cx.notify();
    }

    /// Toggle mirroring the desktop accent to connected phones.
    pub fn set_sync_accent(&mut self, sync: bool, cx: &mut Context<Self>) {
        self.sync_accent = sync;
        {
            let desktop = cx.global_mut::<crate::app::DesktopApp>();
            desktop.persist_sync_accent(sync);
        }
        cx.notify();
    }

    fn apply_current_theme(&self, cx: &mut Context<Self>) {
        let mode = match self.theme_pref {
            ThemePref::Light => ThemeMode::Light,
            ThemePref::Dark => ThemeMode::Dark,
            ThemePref::Auto => {
                Theme::sync_system_appearance(None, cx);
                Theme::global(cx).mode
            }
        };
        crate::ui::theme::apply_theme(mode, self.accent_theme, cx);
    }

    /// Seconds left on the SAS pairing prompt (0..=120).
    pub fn pairing_remaining(&self) -> u64 {
        self.pending_pairing_at
            .map(|at| 120u64.saturating_sub(at.elapsed().as_secs()).min(120))
            .unwrap_or(0)
    }
}

impl Render for ShellView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let p = palette(Theme::global(cx).mode, self.accent_theme);
        let layout = Layout::from_viewport(f32::from(window.viewport_size().width));
        let compact = layout.compact;

        let content = match self.tab {
            Tab::Overview => crate::ui::views::overview::render(self, window, cx, &p, &layout),
            Tab::Devices => crate::ui::views::devices::render(self, window, cx, &p, &layout),
            Tab::Audio => crate::ui::views::audio::render(self, window, cx, &p, &layout),
            Tab::Settings => crate::ui::views::settings::render(self, window, cx, &p, &layout),
            Tab::Apps => crate::ui::views::apps::render(self, window, cx, &p, &layout),
            Tab::Shortcuts => crate::ui::views::shortcuts::render(self, window, cx, &p, &layout),
            Tab::Audit => crate::ui::views::audit::render(self, window, cx, &p, &layout),
        };
        let content = reveal(
            gpui::ElementId::Name(format!("page-{}", self.tab.title()).into()),
            div().w_full().child(content),
            cx,
        );
        let revoke_overlay = crate::ui::views::devices::revoke_overlay(self, cx, &p);
        let audit_overlays = crate::ui::views::audit::history_overlays(self, cx, &p);

        let page_column = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .v_flex()
            // In compact mode the shell renders the topbar once above the
            // navigation strip; the page column must not render a duplicate.
            .when(!compact, |col| {
                col.child(self.render_topbar(&p, cx, &layout))
            })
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
            );

        let page_column = if compact {
            page_column.relative()
        } else {
            page_column
        };

        let shell = if compact {
            div()
                .id("shell")
                .size_full()
                .bg(p.bg)
                .text_color(p.ink)
                .text_size(px(13.))
                .flex()
                .flex_col()
                .relative()
                .child(self.render_topbar(&p, cx, &layout))
                .child(self.render_compact_nav(&p, cx))
                .child(page_column)
        } else {
            div()
                .id("shell")
                .size_full()
                .bg(p.bg)
                .text_color(p.ink)
                .text_size(px(13.))
                .flex()
                .flex_row()
                .relative()
                .child(self.render_sidebar(&p, cx))
                .child(page_column)
        };
        let shell = shell
            .children(revoke_overlay)
            .children(audit_overlays)
            .children(self.sas_overlay(&p, cx));

        // Windows draws its own title bar so the window keeps native
        // move/resize/caption controls while the main window uses
        // DirectComposition (which leaves the native non-client frame
        // un-hittable there).
        #[cfg(target_os = "windows")]
        {
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(p.bg)
                .text_color(p.ink)
                .child(self.render_titlebar(&p))
                .child(div().flex_1().min_h_0().child(shell))
        }
        #[cfg(not(target_os = "windows"))]
        {
            shell
        }
    }
}

impl ShellView {
    #[cfg(target_os = "windows")]
    fn render_titlebar(&self, p: &Palette) -> impl gpui::IntoElement {
        use gpui_kit::component::TitleBar;

        TitleBar::new()
            .bg(p.bg)
            .border_color(p.line)
            .text_color(p.ink)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(brand_mark(p, 18.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("PalmPad"),
                    ),
            )
    }

    fn render_sidebar(&self, p: &Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        // Three quiet semantic groups instead of a flat wall of rows.
        let groups: [(&'static str, &[Tab]); 3] = [
            ("连接", &[Tab::Overview, Tab::Devices]),
            (
                "体验与外设",
                &[Tab::Audio, Tab::Settings, Tab::Apps, Tab::Shortcuts],
            ),
            ("系统", &[Tab::Audit]),
        ];
        let mut nav = div().v_flex().gap_1().px(px(12.));
        for (group_index, (label, tabs)) in groups.iter().enumerate() {
            if group_index > 0 {
                nav = nav.child(div().h(px(10.)));
            }
            nav = nav.child(div().px(px(10.)).pb(px(2.)).child(section_label(label, p)));
            for tab in tabs.iter() {
                let index = Tab::ALL
                    .iter()
                    .position(|candidate| candidate == tab)
                    .unwrap_or(0);
                let active = *tab == self.tab;
                let badge = match *tab {
                    Tab::Devices if self.online_count > 0 => Some(
                        div()
                            .ml_auto()
                            .px(px(7.))
                            .rounded_full()
                            .bg(p.accent_soft)
                            .text_color(p.accent_text)
                            .text_size(px(TEXT_BADGE))
                            .child(format!("{}", self.online_count))
                            .into_any_element(),
                    ),
                    Tab::Apps => {
                        let count = crate::app::selected_apps(cx).len();
                        (count > 0).then(|| nav_count(&format!("{count}/12"), p))
                    }
                    Tab::Shortcuts => {
                        let count = crate::app::shortcut_count(cx);
                        Some(nav_count(&format!("{count}/12"), p))
                    }
                    _ => None,
                };
                nav = nav.child(nav_row(
                    tab.title(),
                    tab.icon(),
                    tab.title(),
                    index,
                    active,
                    badge,
                    p,
                    cx,
                    ShellView::nav_select,
                ));
            }
        }

        let port = self
            .bind
            .rsplit(':')
            .next()
            .filter(|part| !part.is_empty())
            .unwrap_or(&self.bind)
            .to_string();
        let ready_text = if self.running {
            format!("服务就绪 · {port}")
        } else {
            "服务异常".to_string()
        };

        div()
            .w(px(SIDEBAR_WIDTH))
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
                                    .child(brand_mark(p, 28.))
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
                    .px(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px(px(12.))
                            .child(div().size(px(8.)).rounded_full().bg(if self.running {
                                p.ok
                            } else {
                                p.danger
                            }))
                            .child(
                                div()
                                    .text_size(px(TEXT_HINT))
                                    .text_color(p.ink_2)
                                    .child(ready_text),
                            ),
                    )
                    .child(self.render_theme_picker(p)),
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
        for (index, tab) in Tab::ALL.iter().enumerate() {
            let active = *tab == self.tab;
            bar = bar.child(compact_nav_chip(
                tab.title(),
                index,
                active,
                p,
                cx,
                ShellView::nav_select,
            ));
        }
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

    /// Page header row. The window manager draws its own title bar; this is
    /// just the in-app page title + context actions.
    fn render_topbar(
        &self,
        p: &Palette,
        cx: &mut Context<Self>,
        layout: &Layout,
    ) -> gpui::AnyElement {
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
            .child(self.topbar_left(p, cx, layout))
            .child(self.topbar_right(p, cx))
            .into_any_element()
    }

    /// Page title + subtitle, the left half of the top bar.
    fn topbar_left(&self, p: &Palette, cx: &Context<Self>, layout: &Layout) -> gpui::Div {
        div()
            .v_flex()
            .flex_1()
            .min_w(px(if layout.narrow { 140. } else { 180. }))
            .child(
                div()
                    .text_size(px(crate::ui::theme::TEXT_PAGE))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.tab.title()),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .child(self.tab_subtitle(cx)),
            )
    }

    /// Status pill + context actions, the right half of the top bar.
    fn topbar_right(&self, p: &Palette, cx: &mut Context<Self>) -> gpui::Div {
        use palmpad_server::state::ControlOwner;
        let owner = cx
            .global::<crate::app::DesktopApp>()
            .shell
            .app_state
            .control_state();
        let owner_text = format!(
            "控制权 · {}",
            cx.global::<crate::app::DesktopApp>()
                .shell
                .app_state
                .control_owner_display()
        );
        let dot = match &owner {
            ControlOwner::Free => p.muted,
            ControlOwner::Desktop => p.ok,
            ControlOwner::Device(_) => p.accent,
        };

        let mut actions = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_none()
            .flex_wrap()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .py(px(5.))
                    .rounded_full()
                    .bg(p.fill)
                    .text_size(px(TEXT_BADGE))
                    .text_color(p.ink_2)
                    .child(div().size(px(7.)).rounded_full().bg(dot))
                    .child(owner_text),
            );
        if matches!(owner, ControlOwner::Device(_)) {
            actions = actions.child(
                label_button(
                    "reclaim-control",
                    "收回",
                    IconName::Lock,
                    "把键盘鼠标控制权收回电脑",
                )
                .danger()
                .on_click(cx.listener(|shell, _, _, cx| shell.reclaim_control(cx))),
            );
        }
        if self.tab == Tab::Overview {
            actions = actions.child(
                label_button(
                    "open-browser",
                    "在浏览器打开",
                    IconName::ExternalLink,
                    "在本机浏览器打开配对页",
                )
                .ghost()
                .on_click(cx.listener(|shell, _, _, cx| shell.open_pairing_in_browser(cx))),
            );
        }
        actions = actions.child(
            Popover::new("topbar-more")
                .anchor(Anchor::TopRight)
                .trigger(icon_button("more-actions", IconName::Ellipsis, "更多操作").ghost())
                .content(|_, _, cx| topbar_menu(cx)),
        );
        actions
    }

    /// Sidebar footer appearance & accent picker. The trigger shows the
    /// current appearance as text ("外观 · 浅色") so the entry is discoverable.
    /// It sits at the very bottom of the sidebar, so the menu opens upward
    /// (bottom-left anchored) instead of running off the bottom edge.
    fn render_theme_picker(&self, p: &Palette) -> gpui::AnyElement {
        Popover::new("theme-menu")
            .anchor(Anchor::BottomLeft)
            .trigger(
                gpui_kit::component::button::Button::new("theme-toggle")
                    .ghost()
                    .w_full()
                    .h(px(38.))
                    .px(px(12.))
                    .rounded(px(RADIUS_MD))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .text_size(px(TEXT_BODY))
                            .text_color(p.ink_2)
                            .child(
                                div()
                                    .w(px(20.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        gpui_kit::component::Icon::new(IconName::Palette)
                                            .size(px(16.))
                                            .text_color(p.ink_2),
                                    ),
                            )
                            .child(format!("外观 · {}", self.theme_pref.label())),
                    ),
            )
            .content(|_, _, cx| theme_menu(cx))
            .into_any_element()
    }

    /// The SAS pairing approval modal: big monospace six-digit code over a
    /// dimmed overlay. Rendered whenever a pairing request is pending.
    fn sas_overlay(&self, p: &Palette, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let request = self.pending_pairing.as_ref()?;
        let expired = self.pending_pairing_expired();
        let remaining = self.pairing_remaining();
        let bridge = cx.global::<crate::app::DesktopApp>().bridge.clone();
        let digits: Vec<char> = request.sas.chars().collect();
        let left: String = digits.iter().take(3).collect();
        let right: String = digits.iter().skip(3).collect();
        let digit_card = |text: String, p: &Palette| {
            div()
                .px(px(14.))
                .py(px(8.))
                .rounded(px(RADIUS_MD))
                .bg(p.fill)
                .border_1()
                .border_color(p.line)
                .text_size(px(36.))
                .line_height(px(44.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .font_family(mono_font_family(cx))
                .text_color(p.ink)
                .child(text)
        };
        Some(modal_overlay(
            "sas",
            p,
            div()
                .v_flex()
                .gap_4()
                .items_center()
                .child(modal_title("配对请求"))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .text_size(px(13.))
                        .text_color(p.ink_2)
                        .child(
                            gpui_kit::component::Icon::new(IconName::MonitorSmartphone)
                                .size(px(16.))
                                .text_color(p.muted),
                        )
                        .child(format!("「{}」想与这台电脑配对", request.name)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .child(digit_card(left, p))
                        .child(div().text_color(p.muted).child("·"))
                        .child(digit_card(right, p)),
                )
                .child(
                    div()
                        .w_full()
                        .v_flex()
                        .gap_2()
                        .child(
                            div().h(px(4.)).w_full().rounded_full().bg(p.fill).child(
                                div()
                                    .h_full()
                                    .w(gpui::relative((remaining as f32 / 120.).clamp(0., 1.)))
                                    .rounded_full()
                                    .bg(if expired { p.danger } else { p.accent }),
                            ),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_HINT))
                                .text_color(if expired { p.danger } else { p.muted })
                                .child(if expired {
                                    "验证码已过期，请让手机重新发起配对".to_string()
                                } else {
                                    format!("请确认手机显示同一组验证码 · {remaining}s 内有效")
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .w_full()
                        .justify_end()
                        .gap_2()
                        .child(
                            gpui_kit::component::button::Button::new("deny-pairing")
                                .label(if expired { "已过期" } else { "拒绝" })
                                .disabled(expired)
                                .on_click({
                                    let bridge = bridge.clone();
                                    cx.listener(move |shell, _, _, cx| {
                                        bridge.decide(false);
                                        shell.pending_pairing = None;
                                        shell.pending_pairing_at = None;
                                        cx.notify();
                                    })
                                }),
                        )
                        .child(
                            gpui_kit::component::button::Button::new("approve-pairing")
                                .primary()
                                .label("确认配对")
                                .disabled(expired)
                                .on_click(cx.listener(move |shell, _, _, cx| {
                                    bridge.decide(true);
                                    shell.pending_pairing = None;
                                    shell.pending_pairing_at = None;
                                    cx.notify();
                                })),
                        ),
                ),
        ))
    }

    fn render_banner(&self, text: String, kind: Banner, p: &Palette) -> gpui::AnyElement {
        let (bg, border, fg) = match kind {
            Banner::Warn => (p.warn_soft, p.warn_line, p.warn),
            Banner::Error => (p.danger_soft, p.danger_line, p.danger),
        };
        let icon = match kind {
            Banner::Warn | Banner::Error => IconName::CircleAlert,
        };
        div()
            .mx(px(28.))
            .mt(px(4.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap_2()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(RADIUS_MD))
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .text_color(fg)
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .child(
                        gpui_kit::component::Icon::new(icon)
                            .size(px(14.))
                            .flex_none()
                            .mt(px(1.5))
                            .text_color(fg),
                    )
                    .child(text),
            )
            .into_any_element()
    }
}

enum Banner {
    Warn,
    Error,
}

/// Trailing count badge for sidebar rows (`n/12` style), muted.
fn nav_count(text: &str, p: &Palette) -> gpui::AnyElement {
    div()
        .ml_auto()
        .text_color(p.muted)
        .text_size(px(TEXT_BADGE))
        .child(text.to_string())
        .into_any_element()
}

/// The ⋯ topbar menu: low-frequency maintenance actions kept off the main
/// bar. Items act through the ShellView entity, so they work from the
/// popover's own context.
fn topbar_menu(cx: &mut gpui::Context<gpui_kit::component::popover::PopoverState>) -> gpui::Div {
    use palmpad_server::state::ControlOwner;
    let desktop_owns = cx
        .global::<crate::app::DesktopApp>()
        .shell
        .app_state
        .control_state()
        == ControlOwner::Desktop;
    let view = cx
        .try_global::<crate::app::DesktopApp>()
        .and_then(|d| d.shell_view.clone());
    let mut menu = div().v_flex().gap(px(2.)).p(px(6.)).w(px(200.));
    menu = menu.child(
        gpui_kit::component::button::Button::new("menu-release-control")
            .label("释放桌面控制")
            .ghost()
            .disabled(!desktop_owns)
            .on_click(move |_, _, cx| {
                if let Some(view) = view.clone() {
                    view.update(cx, |shell, cx| shell.release_desktop_control(cx));
                }
            }),
    );
    menu = menu.child(
        gpui_kit::component::button::Button::new("menu-restart")
            .label("重启应用")
            .icon(IconName::RotateCw)
            .ghost()
            .on_click(|_, _, cx| {
                crate::app::save_console_now(cx);
                if let Err(error) = crate::restart::restart() {
                    tracing::warn!("restart failed: {error}");
                }
            }),
    );
    menu
}

/// The appearance & accent popover: 3-way appearance segmented row plus a
/// 2×3 swatch grid of the 6 accent themes. Clicking stays open so the user can
/// try palettes continuously.
fn theme_menu(cx: &mut gpui::Context<gpui_kit::component::popover::PopoverState>) -> gpui::Div {
    let view = cx
        .try_global::<crate::app::DesktopApp>()
        .and_then(|d| d.shell_view.clone());
    let (active_pref, active_accent) = view
        .as_ref()
        .map(|v| {
            let shell = v.read(cx);
            (shell.theme_pref, shell.accent_theme)
        })
        .unwrap_or((ThemePref::Auto, AccentTheme::Cupertino));
    let p = Palette::current(cx);
    let dark = matches!(Theme::global(cx).mode, ThemeMode::Dark);

    let mut appearance = div()
        .flex()
        .flex_row()
        .gap(px(2.))
        .p(px(3.))
        .rounded(px(RADIUS_MD))
        .bg(p.fill)
        .border_1()
        .border_color(p.line);
    for (pref, icon) in [
        (ThemePref::Auto, IconName::Monitor),
        (ThemePref::Light, IconName::Sun),
        (ThemePref::Dark, IconName::Moon),
    ] {
        let is_active = active_pref == pref;
        appearance = appearance.child(
            div()
                .id(gpui::ElementId::Name(
                    format!("theme-{}", pref.as_str()).into(),
                ))
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(RADIUS_SM))
                .text_size(px(TEXT_HINT))
                .when(is_active, |chip| {
                    chip.bg(p.surface)
                        .text_color(p.accent_text)
                        .font_weight(gpui::FontWeight::MEDIUM)
                })
                .when(!is_active, |chip| {
                    chip.text_color(p.ink_2).hover(|s| s.bg(p.surface_3))
                })
                .on_mouse_down(gpui::MouseButton::Left, {
                    let view = view.clone();
                    cx.listener(move |_, _, _, cx| {
                        if let Some(view) = &view {
                            view.update(cx, |shell, cx| shell.set_theme_pref(pref, cx));
                        }
                    })
                })
                .child(
                    gpui_kit::component::Icon::new(icon)
                        .size(px(13.))
                        .text_color(if is_active { p.accent_text } else { p.muted }),
                )
                .child(pref.label()),
        );
    }

    let mut swatches = div().flex().flex_row().flex_wrap().gap(px(6.)).w_full();
    for accent in AccentTheme::ALL {
        let is_active = active_accent == accent;
        swatches = swatches.child(
            div()
                .id(gpui::ElementId::Name(
                    format!("accent-{}", accent.as_str()).into(),
                ))
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .w(px(110.))
                .px(px(8.))
                .py(px(7.))
                .rounded(px(RADIUS_SM))
                .border_1()
                .border_color(if is_active { p.accent } else { p.line })
                .when(is_active, |item| item.bg(p.accent_soft))
                .when(!is_active, |item| item.hover(|s| s.bg(p.fill)))
                .on_mouse_down(gpui::MouseButton::Left, {
                    let view = view.clone();
                    cx.listener(move |_, _, _, cx| {
                        if let Some(view) = &view {
                            view.update(cx, |shell, cx| shell.set_accent_theme(accent, cx));
                        }
                    })
                })
                .child(
                    div()
                        .size(px(16.))
                        .rounded_full()
                        .bg(gpui::rgb(accent.swatch(dark)))
                        .border_1()
                        .border_color(p.line_2),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(TEXT_HINT))
                        .text_color(if is_active { p.accent_text } else { p.ink_2 })
                        .child(accent.label()),
                )
                .when(is_active, |item| {
                    item.child(
                        gpui_kit::component::Icon::new(IconName::Check)
                            .size(px(11.))
                            .text_color(p.accent_text),
                    )
                }),
        );
    }

    div()
        .v_flex()
        .gap_2()
        .p(px(10.))
        .w(px(260.))
        .child(
            div()
                .px(px(4.))
                .text_size(px(TEXT_BADGE))
                .text_color(p.muted)
                .child("外观"),
        )
        .child(appearance)
        .child(
            div()
                .px(px(4.))
                .pt(px(2.))
                .text_size(px(TEXT_BADGE))
                .text_color(p.muted)
                .child("配色方案"),
        )
        .child(swatches)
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
