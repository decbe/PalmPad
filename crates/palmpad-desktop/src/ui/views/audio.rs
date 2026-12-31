//! Audio processing page: master switch, preset, reorderable phone-mic
//! filter chain with expandable parameters, interactive 31-band EQ,
//! speech-recognition API configuration and loopback-only debug snapshot.

use gpui::prelude::*;
use gpui::{
    div, point, px, relative, rgb, Bounds, Context, DragMoveEvent, Entity, Focusable as _, Hsla,
    MouseButton, MouseDownEvent, PathBuilder, Pixels, Render, Window,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::slider::{SliderState, SliderValue};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::Slider;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::{Icon, StyledExt as _};

use super::shell::{store_audio_settings, ShellView};
use crate::ui::components::{
    card, card_hint, card_title, help_disclosure_custom, pill, segmented, setting_row,
};
use crate::ui::theme::{
    mono_font_family, Palette, RADIUS_LG, RADIUS_MD, RADIUS_SM, TEXT_BADGE, TEXT_BODY, TEXT_HINT,
};
use palmpad_audio::params::{
    AudioPreset, AudioSettings, EQ31_BANDS, EQ31_FREQS, EQ31_GAIN_MAX_DB, EQ31_GAIN_MIN_DB,
};
use palmpad_audio::stage::StageKind;

/// Height of the interactive 31-band bar in px.
const EQ31_BAR_HEIGHT: f32 = 132.0;
/// Vertical padding inside the bar reserved for the ±24 dB endpoints.
const EQ31_BAR_PAD: f32 = 10.0;
/// Height of the multi-stage real-time spectrum comparison plot in px.
const SPECTRUM_CHART_HEIGHT: f32 = 196.0;
const SPECTRUM_FREQ_TICKS: [f32; 9] = [
    50.0, 100.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0,
];
const SPECTRUM_DB_TICKS: [f32; 4] = [0.0, -30.0, -60.0, -90.0];

/// Shared window-space bounds of the 31-band bar, captured during prepaint.
#[derive(Clone, Default)]
pub struct Eq31BarBounds(std::rc::Rc<std::cell::RefCell<Option<Bounds<Pixels>>>>);

impl Eq31BarBounds {
    fn get(&self) -> Option<Bounds<Pixels>> {
        *self.0.borrow()
    }

    fn set(&self, bounds: Bounds<Pixels>) {
        *self.0.borrow_mut() = Some(bounds);
    }
}

/// All slider entities backing the Audio page. Created once in
/// `ShellView::new` because `SliderState` needs no Window but the page
/// re-renders on every meter tick.
pub struct AudioSliders {
    pub hpf_cutoff: Entity<SliderState>,
    pub denoise_strength: Entity<SliderState>,
    pub denoise_floor: Entity<SliderState>,
    pub denoise_dfn_atten_lim: Entity<SliderState>,
    pub denoise_dfn_pf_beta: Entity<SliderState>,
    pub agc_target: Entity<SliderState>,
    pub agc_gain: Entity<SliderState>,
    pub agc_attack: Entity<SliderState>,
    pub agc_release: Entity<SliderState>,
    pub agc_gate: Entity<SliderState>,
    pub limiter_ceiling: Entity<SliderState>,
    pub limiter_release: Entity<SliderState>,
    pub gate_close: Entity<SliderState>,
    pub gate_open: Entity<SliderState>,
    pub gate_attack: Entity<SliderState>,
    pub gate_hold: Entity<SliderState>,
    pub gate_release: Entity<SliderState>,
    pub comp_ratio: Entity<SliderState>,
    pub comp_threshold: Entity<SliderState>,
    pub comp_attack: Entity<SliderState>,
    pub comp_release: Entity<SliderState>,
    pub comp_gain: Entity<SliderState>,
    pub expander_ratio: Entity<SliderState>,
    pub expander_threshold: Entity<SliderState>,
    pub expander_attack: Entity<SliderState>,
    pub expander_release: Entity<SliderState>,
    pub expander_gain: Entity<SliderState>,
    pub upward_ratio: Entity<SliderState>,
    pub upward_threshold: Entity<SliderState>,
    pub upward_attack: Entity<SliderState>,
    pub upward_release: Entity<SliderState>,
    pub upward_gain: Entity<SliderState>,
    pub eq3_low_gain: Entity<SliderState>,
    pub eq3_mid_gain: Entity<SliderState>,
    pub eq3_high_gain: Entity<SliderState>,
    pub eq3_low_freq: Entity<SliderState>,
    pub eq3_mid_freq: Entity<SliderState>,
    pub eq3_high_freq: Entity<SliderState>,
    pub eq31_low_cut: Entity<SliderState>,
    pub eq31_high_cut: Entity<SliderState>,
}

impl AudioSliders {
    pub fn new(audio: &AudioSettings, cx: &mut Context<ShellView>) -> Self {
        let mut make = |value: f32, min: f32, max: f32| {
            cx.new(|_| {
                gpui_kit::base::slider::SliderState::new()
                    .default_value(value)
                    .min(min)
                    .max(max)
            })
        };
        Self {
            hpf_cutoff: make(audio.hpf.cutoff_hz, 20.0, 300.0),
            denoise_strength: make(audio.denoise.strength * 100.0, 0.0, 100.0),
            denoise_floor: make(audio.denoise.floor_preserve * 100.0, 0.0, 100.0),
            denoise_dfn_atten_lim: make(audio.denoise.dfn_atten_lim_db, 6.0, 100.0),
            denoise_dfn_pf_beta: make(audio.denoise.dfn_post_filter_beta, 0.0, 0.05),
            agc_target: make(audio.agc.target_dbfs, -36.0, -6.0),
            agc_gain: make(audio.agc.max_gain_db, 0.0, 30.0),
            agc_attack: make(audio.agc.attack_ms, 1.0, 200.0),
            agc_release: make(audio.agc.release_ms, 20.0, 2000.0),
            agc_gate: make(audio.agc.silence_gate_dbfs, -80.0, -20.0),
            limiter_ceiling: make(audio.limiter.ceiling_dbfs, -12.0, 0.0),
            limiter_release: make(audio.limiter.release_ms, 5.0, 500.0),
            gate_close: make(audio.gate.close_threshold_dbfs, -60.0, -10.0),
            gate_open: make(audio.gate.open_threshold_dbfs, -60.0, -10.0),
            gate_attack: make(audio.gate.attack_ms, 1.0, 1000.0),
            gate_hold: make(audio.gate.hold_ms, 1.0, 1000.0),
            gate_release: make(audio.gate.release_ms, 1.0, 1000.0),
            comp_ratio: make(audio.comp.ratio, 1.0, 32.0),
            comp_threshold: make(audio.comp.threshold_dbfs, -60.0, 0.0),
            comp_attack: make(audio.comp.attack_ms, 1.0, 200.0),
            comp_release: make(audio.comp.release_ms, 20.0, 1000.0),
            comp_gain: make(audio.comp.output_gain_db, -32.0, 32.0),
            expander_ratio: make(audio.expander.ratio, 1.0, 32.0),
            expander_threshold: make(audio.expander.threshold_dbfs, -60.0, 0.0),
            expander_attack: make(audio.expander.attack_ms, 1.0, 200.0),
            expander_release: make(audio.expander.release_ms, 20.0, 1000.0),
            expander_gain: make(audio.expander.output_gain_db, -32.0, 32.0),
            upward_ratio: make(audio.upward.ratio, 1.0, 32.0),
            upward_threshold: make(audio.upward.threshold_dbfs, -60.0, 0.0),
            upward_attack: make(audio.upward.attack_ms, 1.0, 200.0),
            upward_release: make(audio.upward.release_ms, 20.0, 1000.0),
            upward_gain: make(audio.upward.output_gain_db, -32.0, 32.0),
            eq3_low_gain: make(audio.eq3.low_gain_db, -20.0, 20.0),
            eq3_mid_gain: make(audio.eq3.mid_gain_db, -20.0, 20.0),
            eq3_high_gain: make(audio.eq3.high_gain_db, -20.0, 20.0),
            eq3_low_freq: make(audio.eq3.low_freq_hz, 40.0, 500.0),
            eq3_mid_freq: make(audio.eq3.mid_freq_hz, 200.0, 5000.0),
            eq3_high_freq: make(audio.eq3.high_freq_hz, 2000.0, 16000.0),
            eq31_low_cut: make(audio.eq31.low_cut_hz, 20.0, 2000.0),
            eq31_high_cut: make(audio.eq31.high_cut_hz, 2000.0, 20000.0),
        }
    }

    pub fn all(&self) -> [Entity<SliderState>; 40] {
        [
            self.hpf_cutoff.clone(),
            self.denoise_strength.clone(),
            self.denoise_floor.clone(),
            self.denoise_dfn_atten_lim.clone(),
            self.denoise_dfn_pf_beta.clone(),
            self.agc_target.clone(),
            self.agc_gain.clone(),
            self.agc_attack.clone(),
            self.agc_release.clone(),
            self.agc_gate.clone(),
            self.limiter_ceiling.clone(),
            self.limiter_release.clone(),
            self.gate_close.clone(),
            self.gate_open.clone(),
            self.gate_attack.clone(),
            self.gate_hold.clone(),
            self.gate_release.clone(),
            self.comp_ratio.clone(),
            self.comp_threshold.clone(),
            self.comp_attack.clone(),
            self.comp_release.clone(),
            self.comp_gain.clone(),
            self.expander_ratio.clone(),
            self.expander_threshold.clone(),
            self.expander_attack.clone(),
            self.expander_release.clone(),
            self.expander_gain.clone(),
            self.upward_ratio.clone(),
            self.upward_threshold.clone(),
            self.upward_attack.clone(),
            self.upward_release.clone(),
            self.upward_gain.clone(),
            self.eq3_low_gain.clone(),
            self.eq3_mid_gain.clone(),
            self.eq3_high_gain.clone(),
            self.eq3_low_freq.clone(),
            self.eq3_mid_freq.clone(),
            self.eq3_high_freq.clone(),
            self.eq31_low_cut.clone(),
            self.eq31_high_cut.clone(),
        ]
    }

    /// Map a slider entity back onto the audio settings. Returns false when
    /// the entity is not one of ours.
    pub fn apply(
        &self,
        slider: &Entity<SliderState>,
        value: f32,
        audio: &mut AudioSettings,
    ) -> bool {
        if *slider == self.hpf_cutoff {
            audio.hpf.cutoff_hz = value;
        } else if *slider == self.denoise_strength {
            audio.denoise.strength = value / 100.0;
        } else if *slider == self.denoise_floor {
            audio.denoise.floor_preserve = value / 100.0;
        } else if *slider == self.denoise_dfn_atten_lim {
            audio.denoise.dfn_atten_lim_db = value;
        } else if *slider == self.denoise_dfn_pf_beta {
            audio.denoise.dfn_post_filter_beta = value;
        } else if *slider == self.agc_target {
            audio.agc.target_dbfs = value;
        } else if *slider == self.agc_gain {
            audio.agc.max_gain_db = value;
        } else if *slider == self.agc_attack {
            audio.agc.attack_ms = value;
        } else if *slider == self.agc_release {
            audio.agc.release_ms = value;
        } else if *slider == self.agc_gate {
            audio.agc.silence_gate_dbfs = value;
        } else if *slider == self.limiter_ceiling {
            audio.limiter.ceiling_dbfs = value;
        } else if *slider == self.limiter_release {
            audio.limiter.release_ms = value;
        } else if *slider == self.gate_close {
            audio.gate.close_threshold_dbfs = value;
        } else if *slider == self.gate_open {
            audio.gate.open_threshold_dbfs = value;
        } else if *slider == self.gate_attack {
            audio.gate.attack_ms = value;
        } else if *slider == self.gate_hold {
            audio.gate.hold_ms = value;
        } else if *slider == self.gate_release {
            audio.gate.release_ms = value;
        } else if *slider == self.comp_ratio {
            audio.comp.ratio = value;
        } else if *slider == self.comp_threshold {
            audio.comp.threshold_dbfs = value;
        } else if *slider == self.comp_attack {
            audio.comp.attack_ms = value;
        } else if *slider == self.comp_release {
            audio.comp.release_ms = value;
        } else if *slider == self.comp_gain {
            audio.comp.output_gain_db = value;
        } else if *slider == self.expander_ratio {
            audio.expander.ratio = value;
        } else if *slider == self.expander_threshold {
            audio.expander.threshold_dbfs = value;
        } else if *slider == self.expander_attack {
            audio.expander.attack_ms = value;
        } else if *slider == self.expander_release {
            audio.expander.release_ms = value;
        } else if *slider == self.expander_gain {
            audio.expander.output_gain_db = value;
        } else if *slider == self.upward_ratio {
            audio.upward.ratio = value;
        } else if *slider == self.upward_threshold {
            audio.upward.threshold_dbfs = value;
        } else if *slider == self.upward_attack {
            audio.upward.attack_ms = value;
        } else if *slider == self.upward_release {
            audio.upward.release_ms = value;
        } else if *slider == self.upward_gain {
            audio.upward.output_gain_db = value;
        } else if *slider == self.eq3_low_gain {
            audio.eq3.low_gain_db = value;
        } else if *slider == self.eq3_mid_gain {
            audio.eq3.mid_gain_db = value;
        } else if *slider == self.eq3_high_gain {
            audio.eq3.high_gain_db = value;
        } else if *slider == self.eq3_low_freq {
            audio.eq3.low_freq_hz = value;
        } else if *slider == self.eq3_mid_freq {
            audio.eq3.mid_freq_hz = value;
        } else if *slider == self.eq3_high_freq {
            audio.eq3.high_freq_hz = value;
        } else if *slider == self.eq31_low_cut {
            audio.eq31.low_cut_hz = value;
        } else if *slider == self.eq31_high_cut {
            audio.eq31.high_cut_hz = value;
        } else {
            return false;
        }
        audio.preset = AudioPreset::Custom;
        true
    }

    /// Push the current settings into every slider entity.
    pub fn sync(&self, audio: &AudioSettings, window: &mut Window, cx: &mut Context<ShellView>) {
        let pairs: [(&Entity<SliderState>, f32); 40] = [
            (&self.hpf_cutoff, audio.hpf.cutoff_hz),
            (&self.denoise_strength, audio.denoise.strength * 100.0),
            (&self.denoise_floor, audio.denoise.floor_preserve * 100.0),
            (&self.denoise_dfn_atten_lim, audio.denoise.dfn_atten_lim_db),
            (
                &self.denoise_dfn_pf_beta,
                audio.denoise.dfn_post_filter_beta,
            ),
            (&self.agc_target, audio.agc.target_dbfs),
            (&self.agc_gain, audio.agc.max_gain_db),
            (&self.agc_attack, audio.agc.attack_ms),
            (&self.agc_release, audio.agc.release_ms),
            (&self.agc_gate, audio.agc.silence_gate_dbfs),
            (&self.limiter_ceiling, audio.limiter.ceiling_dbfs),
            (&self.limiter_release, audio.limiter.release_ms),
            (&self.gate_close, audio.gate.close_threshold_dbfs),
            (&self.gate_open, audio.gate.open_threshold_dbfs),
            (&self.gate_attack, audio.gate.attack_ms),
            (&self.gate_hold, audio.gate.hold_ms),
            (&self.gate_release, audio.gate.release_ms),
            (&self.comp_ratio, audio.comp.ratio),
            (&self.comp_threshold, audio.comp.threshold_dbfs),
            (&self.comp_attack, audio.comp.attack_ms),
            (&self.comp_release, audio.comp.release_ms),
            (&self.comp_gain, audio.comp.output_gain_db),
            (&self.expander_ratio, audio.expander.ratio),
            (&self.expander_threshold, audio.expander.threshold_dbfs),
            (&self.expander_attack, audio.expander.attack_ms),
            (&self.expander_release, audio.expander.release_ms),
            (&self.expander_gain, audio.expander.output_gain_db),
            (&self.upward_ratio, audio.upward.ratio),
            (&self.upward_threshold, audio.upward.threshold_dbfs),
            (&self.upward_attack, audio.upward.attack_ms),
            (&self.upward_release, audio.upward.release_ms),
            (&self.upward_gain, audio.upward.output_gain_db),
            (&self.eq3_low_gain, audio.eq3.low_gain_db),
            (&self.eq3_mid_gain, audio.eq3.mid_gain_db),
            (&self.eq3_high_gain, audio.eq3.high_gain_db),
            (&self.eq3_low_freq, audio.eq3.low_freq_hz),
            (&self.eq3_mid_freq, audio.eq3.mid_freq_hz),
            (&self.eq3_high_freq, audio.eq3.high_freq_hz),
            (&self.eq31_low_cut, audio.eq31.low_cut_hz),
            (&self.eq31_high_cut, audio.eq31.high_cut_hz),
        ];
        for (entity, value) in pairs {
            entity.update(cx, |state, cx| {
                state.set_value(SliderValue::Single(value), window, cx);
            });
        }
    }
}

/// Drag payload for reordering a stage row.
#[derive(Clone, Copy)]
struct StageDrag(StageKind);

struct StageDragPreview {
    label: &'static str,
    p: Palette,
}

impl Render for StageDragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(RADIUS_MD))
            .bg(self.p.surface)
            .border_1()
            .border_color(self.p.accent)
            .text_color(self.p.ink)
            .text_size(px(TEXT_BODY))
            .shadow(vec![gpui::BoxShadow {
                color: gpui::black().opacity(0.18),
                offset: gpui::point(px(0.), px(6.)),
                blur_radius: px(16.),
                spread_radius: px(0.),
                inset: false,
            }])
            .child(self.label)
    }
}

/// Drag payload for the 31-band EQ bar.
#[derive(Clone, Copy)]
struct Eq31BandDrag;

struct Eq31DragPreview {
    p: Palette,
}

impl Render for Eq31DragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size(px(14.))
            .rounded_full()
            .bg(self.p.accent)
            .border_2()
            .border_color(self.p.surface)
    }
}

pub fn render(
    shell: &mut ShellView,
    window: &mut Window,
    cx: &mut Context<ShellView>,
    p: &Palette,
    layout: &crate::ui::layout::Layout,
) -> gpui::AnyElement {
    // A preset replaces slider-backed params; sync the slider entities here
    // because only render carries a Window (set_value needs one).
    if shell.audio_sliders_dirty {
        shell.audio_sliders_dirty = false;
        sync_audio_sliders(shell, window, cx);
    }
    // `asr_api_card` takes `&mut ShellView`, so build it before the immutable
    // borrows below.
    let asr = asr_api_card(shell, window, cx, p, layout);
    let recording = shell.audio_recording.clone();
    let settings = &shell.audio_settings;
    let meter = shell.audio_meter.clone();
    let debug = &shell.audio_debug;

    div()
        .w_full()
        .v_flex()
        .gap_3()
        .child(master_card(shell, cx, settings, &meter, p))
        .child(spectrum_card(shell, cx, settings, &meter, debug, p))
        .child(recording_card(shell, cx, &recording, p))
        .child(chain_card(shell, cx, settings, debug, p))
        .child(asr)
        .child(advanced_card(shell, cx, p))
        .into_any_element()
}

fn sync_audio_sliders(shell: &mut ShellView, window: &mut Window, cx: &mut Context<ShellView>) {
    shell.audio_sliders.sync(&shell.audio_settings, window, cx);
}

fn commit<F>(shell: &mut ShellView, cx: &mut Context<ShellView>, mutate: F)
where
    F: FnOnce(&mut AudioSettings),
{
    let mut audio = shell.audio_settings.clone();
    mutate(&mut audio);
    shell.commit_audio_settings(audio, cx);
}

// ---- speech recognition API ----------------------------------------------

fn asr_api_card(
    shell: &mut ShellView,
    window: &mut Window,
    cx: &mut Context<ShellView>,
    p: &Palette,
    layout: &crate::ui::layout::Layout,
) -> gpui::AnyElement {
    // The Audio page re-renders at ~30 fps while the meter timer runs, so
    // `<data>/asr.json` is loaded once into `asr_saved` and reused afterwards.
    if shell.asr_saved.is_none() {
        shell.asr_saved = Some(cx.global::<crate::app::DesktopApp>().shell.asr_config());
    }
    let saved = shell.asr_saved.clone().unwrap_or_default();
    let status = cx
        .global::<crate::app::DesktopApp>()
        .shell
        .app_state
        .asr_status();

    let configured = !saved.is_empty();
    let summary = if status.available {
        format!("已就绪 · {}", saved.model)
    } else if configured {
        "配置不完整".to_string()
    } else {
        "未配置".to_string()
    };
    let status_pill = if status.available {
        pill(format!("已就绪 · {}", saved.model), p.ok_soft, p.ok).into_any_element()
    } else if configured {
        pill("配置不完整", p.warn_soft, p.warn).into_any_element()
    } else {
        pill("未配置", p.fill, p.muted).into_any_element()
    };
    let open = shell.audio_asr_open;
    let header_toggle = div()
        .id("audio-asr-toggle")
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .flex_1()
        .min_w(px(0.))
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|shell, _, _, cx| shell.toggle_audio_asr_open(cx)),
        )
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(px(14.))
            .text_color(p.muted),
        )
        .child(card_title("语音识别 API", p))
        .child(
            div()
                .text_size(px(TEXT_HINT))
                .text_color(p.muted)
                .child(summary),
        );
    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_3()
        .flex_wrap()
        .w_full()
        .child(header_toggle)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .flex_wrap()
                .child(status_pill)
                .when(shell.saved_recently(), |row| {
                    row.child(pill("设置已保存 · 已同步至在线设备", p.ok_soft, p.ok))
                }),
        );
    if !open {
        return card(p).v_flex().gap_3().child(header).into_any_element();
    }

    if shell.asr_base_url.is_none() {
        let base_url = saved.base_url.clone();
        shell.asr_base_url = Some(cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://api.openai.com/v1")
                .default_value(base_url)
        }));
        let model = saved.model.clone();
        shell.asr_model = Some(cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("whisper-1 / gpt-4o-mini-transcribe")
                .default_value(model)
        }));
        let api_key = saved.api_key.clone();
        shell.asr_api_key = Some(cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("sk-…")
                .masked(true)
                .default_value(api_key)
        }));
        let language = saved.language.clone();
        shell.asr_language = Some(cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("自动识别（可填 zh、en 等）")
                .default_value(language)
        }));
    }

    let field = |label: &'static str, input: &gpui::Entity<InputState>, masked: bool| {
        let mut control = Input::new(input).w_full();
        if masked {
            control = control.mask_toggle();
        }
        div()
            .v_flex()
            .min_w(px(0.))
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(TEXT_HINT))
                    .text_color(p.muted)
                    .child(label),
            )
            .child(control)
    };

    let cols = if layout.narrow { 1 } else { 2 };
    let fields = div()
        .grid()
        .grid_cols(cols)
        .gap_3()
        .child(field(
            "接口地址",
            shell.asr_base_url.as_ref().unwrap(),
            false,
        ))
        .child(field("模型", shell.asr_model.as_ref().unwrap(), false))
        .child(field("API Key", shell.asr_api_key.as_ref().unwrap(), true))
        .child(field(
            "语言（可选）",
            shell.asr_language.as_ref().unwrap(),
            false,
        ));

    let clear = Button::new("asr-clear")
        .label("清空配置")
        .disabled(!configured)
        .on_click(cx.listener(|shell, _, window, cx| {
            clear_asr_api(shell, window, cx);
        }));
    let save = Button::new("asr-save")
        .primary()
        .label("保存并应用")
        .on_click(cx.listener(|shell, _, window, cx| {
            save_asr_api(shell, window, cx);
        }));

    let mut body = card(p)
        .v_flex()
        .gap_3()
        .child(header)
        .child(div().h(px(1.)).w_full().bg(p.line))
        .child(card_hint(
            "手机语音输入通过 OpenAI 兼容的 /audio/transcriptions 接口转写，支持任意兼容服务",
            p,
        ));

    if configured && !status.available {
        body = body.child(
            div()
                .rounded(px(RADIUS_MD))
                .bg(p.warn_soft)
                .px(px(12.))
                .py(px(8.))
                .text_size(px(TEXT_HINT))
                .text_color(p.warn)
                .child(
                    status
                        .detail
                        .clone()
                        .unwrap_or_else(|| "配置不可用，请检查后重新保存".into()),
                ),
        );
    }

    body.child(fields)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_3()
                .flex_wrap()
                .child(
                    div()
                        .text_size(px(TEXT_HINT))
                        .line_height(px(17.))
                        .text_color(p.muted)
                        .child("API Key 仅保存在本机 asr.json（仅当前用户可读），不会下发给手机，也不写入审计日志"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(clear)
                        .child(save),
                ),
        )
        .into_any_element()
}

fn read_asr_input(input: &Option<gpui::Entity<InputState>>, cx: &Context<ShellView>) -> String {
    input
        .as_ref()
        .map(|input| input.read(cx).value().to_string())
        .unwrap_or_default()
}

fn write_asr_input(
    input: &Option<gpui::Entity<InputState>>,
    value: String,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) {
    if let Some(input) = input {
        input.update(cx, |state, cx| state.set_value(value, window, cx));
    }
}

fn save_asr_api(shell: &mut ShellView, window: &mut Window, cx: &mut Context<ShellView>) {
    let config = palmpad_server::AsrApiConfig {
        base_url: read_asr_input(&shell.asr_base_url, cx),
        api_key: read_asr_input(&shell.asr_api_key, cx),
        model: read_asr_input(&shell.asr_model, cx),
        language: read_asr_input(&shell.asr_language, cx),
    };
    let result = cx
        .global_mut::<crate::app::DesktopApp>()
        .shell
        .store_asr_config(config);
    match result {
        Ok(saved) => {
            shell.error = None;
            shell.asr_saved = Some(saved.clone());
            write_asr_input(&shell.asr_base_url, saved.base_url, window, cx);
            write_asr_input(&shell.asr_model, saved.model, window, cx);
            write_asr_input(&shell.asr_api_key, saved.api_key, window, cx);
            write_asr_input(&shell.asr_language, saved.language, window, cx);
            shell.saved_until =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(1800));
        }
        Err(error) => shell.error = Some(format!("语音识别 API 保存失败：{error}")),
    }
    cx.notify();
}

fn clear_asr_api(shell: &mut ShellView, window: &mut Window, cx: &mut Context<ShellView>) {
    let result = cx
        .global_mut::<crate::app::DesktopApp>()
        .shell
        .store_asr_config(palmpad_server::AsrApiConfig::default());
    match result {
        Ok(saved) => {
            shell.error = None;
            shell.asr_saved = Some(saved);
            write_asr_input(&shell.asr_base_url, String::new(), window, cx);
            write_asr_input(&shell.asr_model, String::new(), window, cx);
            write_asr_input(&shell.asr_api_key, String::new(), window, cx);
            write_asr_input(&shell.asr_language, String::new(), window, cx);
            shell.saved_until =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(1800));
        }
        Err(error) => shell.error = Some(format!("语音识别 API 清除失败：{error}")),
    }
    cx.notify();
}

fn slider_row(
    label: &str,
    value: impl Into<String>,
    state: &Entity<SliderState>,
    min: &str,
    max: &str,
    cx: &Context<ShellView>,
    p: &Palette,
) -> gpui::Div {
    div()
        .v_flex()
        .gap_1()
        .child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .child(
                    div()
                        .text_size(px(TEXT_BODY))
                        .text_color(p.ink)
                        .child(label.to_string()),
                )
                .child(
                    div()
                        .font_family(mono_font_family(cx))
                        .text_size(px(TEXT_HINT))
                        .text_color(p.muted)
                        .child(value.into()),
                ),
        )
        .child(Slider::new(state).w_full())
        .child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .text_size(px(TEXT_BADGE))
                .text_color(p.muted)
                .child(min.to_string())
                .child(max.to_string()),
        )
}

fn stage_title(kind: StageKind) -> &'static str {
    match kind {
        StageKind::Polarity => "极性反转",
        StageKind::Hpf => "高通滤波",
        StageKind::Gate => "噪声门",
        StageKind::Expander => "扩展器",
        StageKind::Denoise => "AI 降噪",
        StageKind::Eq3 => "三段均衡",
        StageKind::Eq31 => "31 段均衡",
        StageKind::Comp => "压缩器",
        StageKind::Upward => "向上压缩",
        StageKind::Agc => "AGC 自动增益",
        StageKind::Limiter => "峰值限制器",
    }
}

fn stage_summary(kind: StageKind, settings: &AudioSettings, dfn_model_ready: bool) -> String {
    match kind {
        StageKind::Polarity => "反相 -1×".to_string(),
        StageKind::Hpf => format!("{:.0} Hz", settings.hpf.cutoff_hz),
        StageKind::Gate => format!(
            "开 {:.0} / 关 {:.0} dBFS",
            settings.gate.open_threshold_dbfs, settings.gate.close_threshold_dbfs
        ),
        StageKind::Expander => format!(
            "{:.1}:1 · {:.0} dBFS",
            settings.expander.ratio, settings.expander.threshold_dbfs
        ),
        StageKind::Denoise => {
            if settings.denoise.high_quality && !dfn_model_ready {
                "未下载模型 · nnnoiseless".to_string()
            } else if settings.denoise.high_quality {
                let atten = if settings.denoise.dfn_atten_lim_db >= 99.5 {
                    "不限衰减".to_string()
                } else {
                    format!("上限 {:.0} dB", settings.denoise.dfn_atten_lim_db)
                };
                if settings.denoise.dfn_post_filter_beta >= 0.001 {
                    format!(
                        "DFN3 · {atten} · PF {:.2}",
                        settings.denoise.dfn_post_filter_beta
                    )
                } else {
                    format!("DFN3 · {atten}")
                }
            } else {
                format!(
                    "{:.0}% · 底噪 {:.0}%",
                    settings.denoise.strength * 100.0,
                    settings.denoise.floor_preserve * 100.0
                )
            }
        }
        StageKind::Eq3 => format!(
            "低 {:+.0} / 中 {:+.0} / 高 {:+.0} dB",
            settings.eq3.low_gain_db, settings.eq3.mid_gain_db, settings.eq3.high_gain_db
        ),
        StageKind::Eq31 => {
            let active = settings
                .eq31
                .gains_db
                .iter()
                .filter(|gain| gain.abs() >= 0.05)
                .count();
            if active == 0 {
                "平坦".to_string()
            } else {
                format!("{active} 段非平坦")
            }
        }
        StageKind::Comp => format!(
            "{:.1}:1 · {:.0} dBFS · 输出 {:+.0} dB",
            settings.comp.ratio, settings.comp.threshold_dbfs, settings.comp.output_gain_db
        ),
        StageKind::Upward => format!(
            "{:.1}:1 · {:.0} dBFS",
            settings.upward.ratio, settings.upward.threshold_dbfs
        ),
        StageKind::Agc => format!(
            "目标 {:.0} dBFS · 最大 +{:.0} dB",
            settings.agc.target_dbfs, settings.agc.max_gain_db
        ),
        StageKind::Limiter => format!(
            "上限 {:.1} dBFS · {:.0} ms",
            settings.limiter.ceiling_dbfs, settings.limiter.release_ms
        ),
    }
}

fn master_card(
    shell: &ShellView,
    cx: &mut Context<ShellView>,
    settings: &AudioSettings,
    meter: &palmpad_audio::AudioMeterSnapshot,
    p: &Palette,
) -> gpui::AnyElement {
    let open = shell.audio_master_open;
    let summary = if settings.enabled {
        format!(
            "已开启 · 延迟 {:.1} ms · CPU {:.1}%",
            meter.latency_ms, meter.cpu_load_pct
        )
    } else {
        "已关闭".to_string()
    };

    let header_toggle = div()
        .id("audio-master-toggle")
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .flex_1()
        .min_w(px(0.))
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|shell, _, _, cx| shell.toggle_audio_master_open(cx)),
        )
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(px(14.))
            .text_color(p.muted),
        )
        .child(card_title("手机麦克风处理", p))
        .child(
            div()
                .text_size(px(TEXT_HINT))
                .text_color(p.muted)
                .child(summary),
        );

    let toggle = Switch::new("audio-master-switch")
        .checked(settings.enabled)
        .on_click(cx.listener(|shell, _, _, cx| {
            let enabled = !shell.audio_settings.enabled;
            commit(shell, cx, |audio| audio.enabled = enabled);
        }));

    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .w_full()
        .child(header_toggle)
        .child(toggle);

    if !open {
        return card(p).v_flex().gap_3().child(header).into_any_element();
    }

    card(p)
        .v_flex()
        .gap_3()
        .child(header)
        .child(div().h(px(1.)).w_full().bg(p.line))
        .child(card_hint(
            "默认关闭；开启后手机麦克风在写入虚拟麦前实时处理，关闭时零拷贝直通（仅作用于手机麦克风 → 虚拟麦克风链路）",
            p,
        ))
        .child(
            div()
                .flex()
                .flex_row()
                .gap_2()
                .child(pill(
                    format!("处理延迟 {:.1} ms", meter.latency_ms),
                    p.fill,
                    p.ink_2,
                ))
                .child(pill(
                    format!("CPU {:.1}%", meter.cpu_load_pct),
                    p.fill,
                    p.ink_2,
                )),
        )
        .into_any_element()
}

fn spectrum_freq_norm(freq_hz: f32) -> f32 {
    let min_ln = 20.0f32.ln();
    let max_ln = 20_000.0f32.ln();
    ((freq_hz.clamp(20.0, 20_000.0).ln() - min_ln) / (max_ln - min_ln)).clamp(0.0, 1.0)
}

fn spectrum_slot(kind: Option<StageKind>) -> usize {
    match kind {
        None => 0,
        Some(kind) => 1 + kind.index(),
    }
}

fn spectrum_line_color(kind: Option<StageKind>, dark: bool) -> Hsla {
    let hex = match (kind, dark) {
        (None, false) => 0x6E6E73,
        (None, true) => 0xA1A1AA,
        (Some(StageKind::Hpf), false) => 0xD97706,
        (Some(StageKind::Hpf), true) => 0xF59E0B,
        (Some(StageKind::Denoise), false) => 0x0066CC,
        (Some(StageKind::Denoise), true) => 0x409CFF,
        (Some(StageKind::Agc), false) => 0x16A34A,
        (Some(StageKind::Agc), true) => 0x34D399,
        (Some(StageKind::Limiter), false) => 0xDC2626,
        (Some(StageKind::Limiter), true) => 0xF87171,
        (Some(StageKind::Gate), false) => 0x7C3AED,
        (Some(StageKind::Gate), true) => 0xA78BFA,
        (Some(StageKind::Expander), false) => 0x0D9488,
        (Some(StageKind::Expander), true) => 0x2DD4BF,
        (Some(StageKind::Eq3), false) => 0xDB2777,
        (Some(StageKind::Eq3), true) => 0xF472B6,
        (Some(StageKind::Eq31), false) => 0x4F46E5,
        (Some(StageKind::Eq31), true) => 0x818CF8,
        (Some(StageKind::Comp), false) => 0x0284C7,
        (Some(StageKind::Comp), true) => 0x38BDF8,
        (Some(StageKind::Upward), false) => 0x65A30D,
        (Some(StageKind::Upward), true) => 0xA3E635,
        (Some(StageKind::Polarity), false) => 0x9F1239,
        (Some(StageKind::Polarity), true) => 0xFB7185,
    };
    rgb(hex).into()
}

#[allow(clippy::too_many_arguments)]
fn spectrum_legend_chip(
    id: String,
    label: String,
    color: Hsla,
    dashed: bool,
    hidden: bool,
    slot: usize,
    p: &Palette,
    cx: &mut Context<ShellView>,
) -> gpui::AnyElement {
    let swatch = if dashed {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.))
            .child(div().w(px(6.)).h(px(2.)).rounded_full().bg(color))
            .child(div().w(px(4.)).h(px(2.)).rounded_full().bg(color))
            .into_any_element()
    } else {
        div()
            .w(px(12.))
            .h(px(2.5))
            .rounded_full()
            .bg(color)
            .into_any_element()
    };
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .px(px(8.))
        .py(px(3.))
        .rounded_full()
        .bg(if hidden { p.bg } else { p.fill })
        .border_1()
        .border_color(if hidden { p.line } else { color.opacity(0.45) })
        .opacity(if hidden { 0.4 } else { 1.0 })
        .cursor_pointer()
        .hover(|s| s.bg(p.surface_3))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |shell, _, _, cx| shell.toggle_audio_spectrum_line(slot, cx)),
        )
        .child(swatch)
        .child(
            div()
                .text_size(px(TEXT_BADGE))
                .text_color(if hidden { p.muted } else { p.ink })
                .child(label),
        )
        .into_any_element()
}

fn active_stage_count(
    settings: &AudioSettings,
    debug: &palmpad_audio::AudioDebugSnapshot,
) -> usize {
    settings
        .chain
        .iter()
        .copied()
        .filter(|&kind| {
            settings.stage_enabled(kind)
                && !debug
                    .stages
                    .iter()
                    .any(|stage| stage.kind == kind && stage.bypassed)
        })
        .count()
}

fn spectrum_card(
    shell: &ShellView,
    cx: &mut Context<ShellView>,
    settings: &AudioSettings,
    meter: &palmpad_audio::AudioMeterSnapshot,
    debug: &palmpad_audio::AudioDebugSnapshot,
    p: &Palette,
) -> gpui::AnyElement {
    let open = shell.audio_spectrum_open;
    let spec_enabled = shell.audio_spectrum_enabled;
    let node_count = if open && spec_enabled && settings.enabled {
        meter.stage_spectra.len()
    } else {
        active_stage_count(settings, debug)
    };
    let summary = if !spec_enabled {
        "已关闭".to_string()
    } else if !settings.enabled {
        "已开启 · 等待总开关开启".to_string()
    } else {
        format!("原音 + {node_count} 节点（共 {} 条）", node_count + 1)
    };

    let header_toggle = div()
        .id("audio-spectrum-toggle")
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .flex_1()
        .min_w(px(0.))
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|shell, _, _, cx| shell.toggle_audio_spectrum_open(cx)),
        )
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(px(14.))
            .text_color(p.muted),
        )
        .child(card_title("实时频谱对比", p))
        .child(
            div()
                .text_size(px(TEXT_HINT))
                .text_color(p.muted)
                .child(summary),
        );

    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .w_full()
        .child(header_toggle)
        .child(
            Switch::new("audio-spectrum-switch")
                .checked(spec_enabled)
                .on_click(cx.listener(|shell, _, _, cx| {
                    shell.set_audio_spectrum_enabled(!shell.audio_spectrum_enabled, cx);
                })),
        );

    if !open {
        return card(p).v_flex().gap_3().child(header).into_any_element();
    }

    let mut body = card(p)
        .v_flex()
        .gap_3()
        .child(header)
        .child(div().h(px(1.)).w_full().bg(p.line))
        .child(card_hint(
            "仅在开启且展开时于内存中实时计算频谱，不写磁盘；关闭或折叠后停止采集与 FFT 计算。点击图例可单独显隐",
            p,
        ));

    if !spec_enabled {
        return body
            .child(
                div()
                    .w_full()
                    .rounded(px(RADIUS_MD))
                    .bg(p.bg)
                    .border_1()
                    .border_color(p.line)
                    .px(px(12.))
                    .py(px(14.))
                    .text_size(px(TEXT_HINT))
                    .text_color(p.muted)
                    .child("实时频谱采集已关闭，打开右上角开关后即可实时对比原音与各节点频谱"),
            )
            .into_any_element();
    }

    let dark = matches!(
        gpui_kit::component::theme::Theme::global(cx).mode,
        gpui_kit::component::theme::ThemeMode::Dark
    );
    let level_pill = if !settings.enabled {
        div().into_any_element()
    } else if meter.input_rms > 1e-4 || meter.output_rms > 1e-4 {
        let in_db = 20.0 * meter.input_rms.max(1e-5).log10();
        let out_db = 20.0 * meter.output_rms.max(1e-5).log10();
        pill(
            format!("输入 {in_db:+.0} → 输出 {out_db:+.0} dBFS"),
            p.fill,
            p.ink_2,
        )
        .into_any_element()
    } else {
        pill("等待手机麦克风音频", p.fill, p.muted).into_any_element()
    };

    let raw_color = spectrum_line_color(None, dark);
    let mut legend = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.));
    let mut any_hidden = false;
    if settings.enabled {
        let raw_hidden = shell.audio_spectrum_hidden[0];
        any_hidden |= raw_hidden;
        legend = legend.child(spectrum_legend_chip(
            "audio-spec-legend-raw".to_string(),
            "原音".to_string(),
            raw_color,
            true,
            raw_hidden,
            0,
            p,
            cx,
        ));
        for (i, stage) in meter.stage_spectra.iter().enumerate() {
            let slot = spectrum_slot(Some(stage.kind));
            let hidden = shell.audio_spectrum_hidden[slot];
            any_hidden |= hidden;
            legend = legend.child(spectrum_legend_chip(
                format!("audio-spec-legend-{}", stage.kind.as_str()),
                format!("{} {}", i + 1, stage_title(stage.kind)),
                spectrum_line_color(Some(stage.kind), dark),
                false,
                hidden,
                slot,
                p,
                cx,
            ));
        }
        if any_hidden {
            legend = legend.child(
                div()
                    .id("audio-spec-legend-reset")
                    .px(px(8.))
                    .py(px(3.))
                    .rounded_full()
                    .bg(p.accent_soft)
                    .text_size(px(TEXT_BADGE))
                    .text_color(p.accent_text)
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|shell, _, _, cx| shell.show_all_audio_spectrum_lines(cx)),
                    )
                    .child("全部显示"),
            );
        }
    }

    let mut curves: Vec<(Hsla, f32, bool, [f32; palmpad_audio::meter::SPECTRUM_BINS])> =
        Vec::with_capacity(1 + node_count);
    if settings.enabled {
        if !shell.audio_spectrum_hidden[0] {
            curves.push((raw_color, 1.6, true, shell.audio_spectrum_display[0]));
        }
        for (i, stage) in meter.stage_spectra.iter().enumerate() {
            let slot = spectrum_slot(Some(stage.kind));
            if shell.audio_spectrum_hidden[slot] {
                continue;
            }
            let primary = stage.kind == StageKind::Denoise || i + 1 == node_count;
            let width = if primary { 2.1 } else { 1.6 };
            curves.push((
                spectrum_line_color(Some(stage.kind), dark),
                width,
                false,
                shell.audio_spectrum_display[slot],
            ));
        }
    }

    let grid_color = p.line;
    let plot_canvas = gpui::canvas(
        |_bounds, _window, _cx| (),
        move |bounds, _state, window, _cx| {
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y);
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            if w <= 2.0 || h <= 2.0 {
                return;
            }

            // Grid lines (4 dB levels + 9 logarithmic frequency marks).
            let mut grid = PathBuilder::stroke(px(1.0));
            for i in 0..SPECTRUM_DB_TICKS.len() {
                let y = y0 + (i as f32 / (SPECTRUM_DB_TICKS.len() - 1) as f32) * h;
                grid.move_to(point(px(x0), px(y)));
                grid.line_to(point(px(x0 + w), px(y)));
            }
            for &freq in &SPECTRUM_FREQ_TICKS {
                let x = x0 + spectrum_freq_norm(freq) * w;
                grid.move_to(point(px(x), px(y0)));
                grid.line_to(point(px(x), px(y0 + h)));
            }
            if let Ok(path) = grid.build() {
                window.paint_path(path, grid_color);
            }

            let bins_len = palmpad_audio::meter::SPECTRUM_BINS;
            if bins_len < 2 {
                return;
            }
            for (color, width, is_raw, bins) in &curves {
                let x_at = |idx: usize| x0 + (idx as f32 / (bins_len - 1) as f32) * w;
                let y_at = |val: f32| {
                    let v = if val.is_finite() {
                        val.clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    y0 + (1.0 - v) * h
                };
                if *is_raw {
                    let mut fill = PathBuilder::fill();
                    fill.move_to(point(px(x0), px(y0 + h)));
                    for (idx, &val) in bins.iter().enumerate() {
                        fill.line_to(point(px(x_at(idx)), px(y_at(val))));
                    }
                    fill.line_to(point(px(x0 + w), px(y0 + h)));
                    fill.close();
                    if let Ok(path) = fill.build() {
                        window.paint_path(path, color.opacity(0.08));
                    }
                }
                let mut stroke = PathBuilder::stroke(px(*width));
                if *is_raw {
                    stroke = stroke.dash_array(&[px(5.0), px(3.0)]);
                }
                stroke.move_to(point(px(x_at(0)), px(y_at(bins[0]))));
                for (idx, &val) in bins.iter().enumerate().skip(1) {
                    stroke.line_to(point(px(x_at(idx)), px(y_at(val))));
                }
                if let Ok(path) = stroke.build() {
                    window.paint_path(path, *color);
                }
            }
        },
    )
    .size_full();

    let mut plot_area = div()
        .relative()
        .flex_1()
        .min_w(px(0.))
        .h(px(SPECTRUM_CHART_HEIGHT))
        .child(plot_canvas);
    if !settings.enabled {
        plot_area = plot_area.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(TEXT_HINT))
                .text_color(p.muted)
                .child("开启「启用手机麦克风处理」后实时对比原音与各节点频谱"),
        );
    }

    let y_axis = div()
        .w(px(36.))
        .h(px(SPECTRUM_CHART_HEIGHT))
        .v_flex()
        .justify_between()
        .items_end()
        .pr(px(6.))
        .children(SPECTRUM_DB_TICKS.iter().map(|&db| {
            div()
                .text_size(px(TEXT_BADGE))
                .text_color(p.muted)
                .child(format!("{db:.0}"))
        }));

    let mut x_axis = div()
        .relative()
        .flex_1()
        .min_w(px(0.))
        .h(px(18.))
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .text_size(px(TEXT_BADGE))
                .text_color(p.muted)
                .child("20"),
        )
        .child(
            div()
                .absolute()
                .right_0()
                .top_0()
                .text_size(px(TEXT_BADGE))
                .text_color(p.muted)
                .child("20k Hz"),
        );
    for &freq in &SPECTRUM_FREQ_TICKS {
        x_axis = x_axis.child(
            div()
                .absolute()
                .left(relative(spectrum_freq_norm(freq)))
                .top_0()
                .w(px(36.))
                .ml(px(-18.))
                .flex()
                .justify_center()
                .text_size(px(TEXT_BADGE))
                .text_color(p.muted)
                .child(eq31_freq_label(freq)),
        );
    }

    if settings.enabled {
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .flex_wrap()
                .child(legend)
                .child(level_pill),
        );
    }
    body.child(
        div()
            .v_flex()
            .gap_1()
            .w_full()
            .rounded(px(RADIUS_MD))
            .bg(p.bg)
            .border_1()
            .border_color(p.line)
            .p(px(10.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .child(y_axis)
                    .child(plot_area),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .child(div().w(px(36.)))
                    .child(x_axis),
            ),
    )
    .into_any_element()
}

fn bypass_warning(
    debug: &palmpad_audio::AudioDebugSnapshot,
    kind: StageKind,
    p: &Palette,
) -> gpui::AnyElement {
    let found = debug.stages.iter().find(|s| s.kind == kind);
    if let Some(stage) = found.filter(|s| s.bypassed) {
        div()
            .text_size(px(TEXT_HINT))
            .text_color(p.warn)
            .child(format!(
                "已自动旁路：{}",
                stage.bypass_reason.as_deref().unwrap_or("异常")
            ))
            .into_any_element()
    } else {
        div().into_any_element()
    }
}

fn recording_card(
    shell: &ShellView,
    cx: &mut Context<ShellView>,
    status: &palmpad_audio::record::RecordingStatus,
    p: &Palette,
) -> gpui::AnyElement {
    let open = shell.audio_recording_open;
    let toggle = Switch::new("audio-record-switch")
        .checked(status.armed)
        .on_click(cx.listener(|shell, _, _, cx| {
            let armed = !shell.audio_recording.armed;
            let status = {
                let desktop = cx.global::<crate::app::DesktopApp>();
                desktop.audio_engine().set_recording_enabled(armed);
                desktop.audio_engine().recording_status()
            };
            shell.audio_recording = status;
            shell.audio_recording_open = armed;
            cx.notify();
        }));

    let state = if status.active {
        let elapsed = if status.started_unix_ms == 0 {
            String::new()
        } else {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            let secs = now_ms.saturating_sub(status.started_unix_ms) / 1000;
            format!("{:.0} 秒", secs)
        };
        let size_mb = status.bytes_written as f64 / (1024.0 * 1024.0);
        if status.dropped_hops == 0 {
            format!("正在录制 · {elapsed} · {size_mb:.1} MB")
        } else {
            format!(
                "正在录制 · {elapsed} · {size_mb:.1} MB · 丢 {} 个 hop",
                status.dropped_hops
            )
        }
    } else if status.armed {
        "已待命，等待手机麦克风".to_owned()
    } else {
        "已关闭".to_owned()
    };

    let header_toggle = div()
        .id("audio-record-toggle")
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .flex_1()
        .min_w(px(0.))
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|shell, _, _, cx| shell.toggle_audio_recording_open(cx)),
        )
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(px(14.))
            .text_color(p.muted),
        )
        .child(card_title("链路录音", p))
        .child(
            div()
                .text_size(px(TEXT_HINT))
                .text_color(p.muted)
                .child(state.clone()),
        );

    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .w_full()
        .child(header_toggle)
        .child(toggle);

    if !open {
        return card(p).v_flex().gap_3().child(header).into_any_element();
    }

    let saved = status
        .session_dir
        .as_ref()
        .map(|path| path.display().to_string())
        .or_else(|| {
            status
                .root_dir
                .as_ref()
                .map(|path| path.display().to_string())
        })
        .unwrap_or_else(|| "尚未配置录音目录".to_owned());
    let can_open = status
        .session_dir
        .as_ref()
        .map(|path| path.exists())
        .unwrap_or(false)
        || status
            .root_dir
            .as_ref()
            .map(|path| path.exists())
            .unwrap_or(false);

    let mut card_view = card(p)
        .v_flex()
        .gap_3()
        .child(header)
        .child(div().h(px(1.)).w_full().bg(p.line))
        .child(card_hint(
            "桌面端专用，需开启“启用手机麦克风处理”：每条手机麦克风流使用一个时间目录，开关录音会在同一目录内新增分段；保存 raw、实际启用并执行的节点和最终输出，停用或旁路的节点不生成文件",
            p,
        ))
        .child(pill(state, p.fill, p.ink_2))
        .child(
            div()
                .text_size(px(TEXT_HINT))
                .text_color(p.ink_2)
                .font_family(mono_font_family(cx))
                .child(saved),
        );
    if can_open {
        card_view = card_view.child(
            Button::new("audio-record-open")
                .label("打开录音目录")
                .icon(IconName::FolderOpen)
                .on_click(cx.listener(|shell, _, _, _cx| {
                    if let Some(path) = shell
                        .audio_recording
                        .session_dir
                        .as_ref()
                        .filter(|path| path.exists())
                        .or_else(|| {
                            shell
                                .audio_recording
                                .root_dir
                                .as_ref()
                                .filter(|path| path.exists())
                        })
                        .cloned()
                    {
                        crate::app::open_local_path(&path);
                    }
                })),
        );
    }
    card_view.into_any_element()
}

fn chain_card(
    shell: &ShellView,
    cx: &mut Context<ShellView>,
    settings: &AudioSettings,
    debug: &palmpad_audio::AudioDebugSnapshot,
    p: &Palette,
) -> gpui::AnyElement {
    let presets = segmented(
        "audio-preset",
        &[
            ("meeting", "会议", settings.preset == AudioPreset::Meeting),
            ("stream", "直播", settings.preset == AudioPreset::Stream),
            ("quiet", "安静", settings.preset == AudioPreset::Quiet),
            ("custom", "自定义", settings.preset == AudioPreset::Custom),
        ],
        p,
        cx,
        |shell, choice: &'static str, cx| {
            let preset = match choice {
                "stream" => AudioPreset::Stream,
                "quiet" => AudioPreset::Quiet,
                "custom" => AudioPreset::Custom,
                _ => AudioPreset::Meeting,
            };
            shell.audio_eq31_drag = None;
            shell.audio_eq31_dirty = false;
            shell.audio_eq31_edit = None;
            shell.audio_eq31_input = None;
            commit(shell, cx, |audio| audio.apply_preset(preset));
            shell.audio_sliders_dirty = true;
        },
    );

    let total = settings.chain.len();
    let mut list = div().v_flex().gap_2();
    for (index, &kind) in settings.chain.iter().enumerate() {
        list = list.child(stage_row(shell, cx, kind, index, total, settings, debug, p));
    }
    card(p)
        .v_flex()
        .gap_3()
        .child(card_title("手机麦克风处理链", p))
        .child(card_hint(
            "按列表顺序实时处理；拖动左侧手柄或点击 ↑ ↓ 调整顺序，点击标题展开参数",
            p,
        ))
        .child(
            div()
                .v_flex()
                .gap_2()
                .child(
                    div()
                        .text_size(px(TEXT_BODY))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child("预设"),
                )
                .child(presets),
        )
        .child(div().h(px(1.)).w_full().bg(p.line))
        .child(list)
        .into_any_element()
}

fn stage_move_button(
    id: String,
    icon: IconName,
    enabled: bool,
    p: &Palette,
    cx: &mut Context<ShellView>,
    kind: StageKind,
    delta: isize,
) -> gpui::AnyElement {
    let mut button = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(px(RADIUS_SM));
    if enabled {
        button = button
            .cursor_pointer()
            .hover(|s| s.bg(p.surface_3))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |shell, _, _, cx| shell.move_audio_stage(kind, delta, cx)),
            );
    } else {
        button = button.opacity(0.35);
    }
    button
        .child(
            Icon::new(icon)
                .size(px(14.))
                .text_color(if enabled { p.ink_2 } else { p.muted }),
        )
        .into_any_element()
}

fn hint_line(text: &str, p: &Palette) -> gpui::Div {
    div()
        .text_size(px(TEXT_HINT))
        .line_height(px(17.))
        .text_color(p.muted)
        .child(text.to_string())
}

#[allow(clippy::too_many_arguments)]
fn stage_row(
    shell: &ShellView,
    cx: &mut Context<ShellView>,
    kind: StageKind,
    index: usize,
    total: usize,
    settings: &AudioSettings,
    debug: &palmpad_audio::AudioDebugSnapshot,
    p: &Palette,
) -> gpui::AnyElement {
    let open = shell.audio_stage_open[kind.index()];
    let enabled = settings.stage_enabled(kind);
    let bypassed = debug
        .stages
        .iter()
        .find(|stage| stage.kind == kind)
        .is_some_and(|stage| stage.bypassed);
    let summary = if enabled {
        stage_summary(kind, settings, shell.audio_dfn_model_ready)
    } else {
        "已关闭".to_string()
    };

    let preview_palette = *p;
    let drag_handle = div()
        .id(format!("audio-stage-drag-{}", kind.as_str()))
        .cursor_pointer()
        .p(px(2.))
        .rounded(px(RADIUS_SM))
        .hover(|s| s.bg(p.surface_3))
        .on_drag(StageDrag(kind), move |drag, _offset, _window, cx| {
            cx.new(|_| StageDragPreview {
                label: stage_title(drag.0),
                p: preview_palette,
            })
        })
        .child(
            Icon::new(IconName::GripVertical)
                .size(px(14.))
                .text_color(p.muted),
        );

    let toggle = div()
        .id(format!("audio-stage-toggle-{}", kind.as_str()))
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .flex_1()
        .min_w(px(0.))
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |shell, _, _, cx| shell.toggle_audio_stage_open(kind, cx)),
        )
        .child(
            Icon::new(if open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(px(14.))
            .text_color(p.muted),
        )
        .child(
            div()
                .text_size(px(TEXT_BODY))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(stage_title(kind)),
        )
        .child(
            div()
                .text_size(px(TEXT_HINT))
                .text_color(p.muted)
                .child(summary),
        )
        .when(bypassed, |row| {
            row.child(pill("已旁路", p.warn_soft, p.warn))
        });

    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .w_full()
        .child(drag_handle)
        .child(toggle)
        .child(stage_move_button(
            format!("audio-stage-up-{}", kind.as_str()),
            IconName::ArrowUp,
            index > 0,
            p,
            cx,
            kind,
            -1,
        ))
        .child(stage_move_button(
            format!("audio-stage-down-{}", kind.as_str()),
            IconName::ArrowDown,
            index + 1 < total,
            p,
            cx,
            kind,
            1,
        ))
        .child(
            Switch::new(format!("audio-stage-switch-{}", kind.as_str()))
                .checked(enabled)
                .on_click(cx.listener(move |shell, _, _, cx| {
                    let next = !shell.audio_settings.stage_enabled(kind);
                    shell.set_audio_stage_enabled(kind, next, cx);
                })),
        );

    let row = div()
        .id(format!("audio-stage-row-{}", kind.as_str()))
        .v_flex()
        .gap_2()
        .w_full()
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(if open { p.line_2 } else { p.line })
        .bg(p.fill)
        .p(px(10.))
        .drag_over::<StageDrag>({
            let accent_soft = p.accent_soft;
            move |style, drag, _, _| {
                if drag.0 != kind {
                    style.bg(accent_soft)
                } else {
                    style
                }
            }
        })
        .on_drop(cx.listener(move |shell, drag: &StageDrag, _window, cx| {
            shell.reorder_audio_stage(drag.0, kind, cx);
        }))
        .child(header)
        .when(open, |row| {
            row.child(div().h(px(1.)).w_full().bg(p.line))
                .child(stage_params(shell, cx, kind, settings, debug, p))
        });
    row.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn stage_params(
    shell: &ShellView,
    cx: &mut Context<ShellView>,
    kind: StageKind,
    settings: &AudioSettings,
    debug: &palmpad_audio::AudioDebugSnapshot,
    p: &Palette,
) -> gpui::AnyElement {
    let s = &shell.audio_sliders;
    let body = match kind {
        StageKind::Polarity => div().v_flex().gap_2().child(hint_line(
            "开启后对波形做 -1× 极性反转；切换时 10 ms 平滑过渡，避免爆音。",
            p,
        )),
        StageKind::Hpf => div()
            .v_flex()
            .gap_3()
            .child(slider_row(
                "截止频率",
                format!("{:.0} Hz", settings.hpf.cutoff_hz),
                &s.hpf_cutoff,
                "20 Hz",
                "300 Hz",
                cx,
                p,
            ))
            .child(bypass_warning(debug, kind, p)),
        StageKind::Gate => div()
            .v_flex()
            .gap_3()
            .child(slider_row(
                "开启阈值",
                format!("{:.0} dBFS", settings.gate.open_threshold_dbfs),
                &s.gate_open,
                "-60 dBFS",
                "-10 dBFS",
                cx,
                p,
            ))
            .child(slider_row(
                "关闭阈值",
                format!("{:.0} dBFS", settings.gate.close_threshold_dbfs),
                &s.gate_close,
                "-60 dBFS",
                "-10 dBFS",
                cx,
                p,
            ))
            .child(slider_row(
                "起音时间",
                format!("{:.0} ms", settings.gate.attack_ms),
                &s.gate_attack,
                "1 ms",
                "1000 ms",
                cx,
                p,
            ))
            .child(slider_row(
                "保持时间",
                format!("{:.0} ms", settings.gate.hold_ms),
                &s.gate_hold,
                "1 ms",
                "1000 ms",
                cx,
                p,
            ))
            .child(slider_row(
                "释放时间",
                format!("{:.0} ms", settings.gate.release_ms),
                &s.gate_release,
                "1 ms",
                "1000 ms",
                cx,
                p,
            ))
            .child(bypass_warning(debug, kind, p)),
        StageKind::Expander => div()
            .v_flex()
            .gap_3()
            .child(slider_row(
                "扩展比",
                format!("{:.1}:1", settings.expander.ratio),
                &s.expander_ratio,
                "1:1",
                "32:1",
                cx,
                p,
            ))
            .child(slider_row(
                "阈值",
                format!("{:.0} dBFS", settings.expander.threshold_dbfs),
                &s.expander_threshold,
                "-60 dBFS",
                "0 dBFS",
                cx,
                p,
            ))
            .child(slider_row(
                "起音时间",
                format!("{:.0} ms", settings.expander.attack_ms),
                &s.expander_attack,
                "1 ms",
                "200 ms",
                cx,
                p,
            ))
            .child(slider_row(
                "释放时间",
                format!("{:.0} ms", settings.expander.release_ms),
                &s.expander_release,
                "20 ms",
                "1000 ms",
                cx,
                p,
            ))
            .child(slider_row(
                "输出增益",
                format!("{:+.1} dB", settings.expander.output_gain_db),
                &s.expander_gain,
                "-32 dB",
                "+32 dB",
                cx,
                p,
            ))
            .child(bypass_warning(debug, kind, p)),
        StageKind::Denoise => {
            let hq_available = palmpad_audio::DFN_AVAILABLE;
            let model_ready = hq_available && shell.audio_dfn_model_ready;
            let hq_active = model_ready && settings.denoise.high_quality;
            let hq_switch = Switch::new("audio-denoise-hq")
                .checked(hq_active)
                .disabled(!model_ready)
                .on_click(cx.listener(|shell, _, _, cx| {
                    if !shell.audio_dfn_model_ready {
                        return;
                    }
                    let next = !shell.audio_settings.denoise.high_quality;
                    commit(shell, cx, |audio| {
                        audio.denoise.high_quality = next;
                        audio.preset = AudioPreset::Custom;
                    });
                }));
            let hq_hint = if !hq_available {
                "当前构建未启用 dfn 特性，始终使用 nnnoiseless 离线模型"
            } else if !model_ready {
                "不随安装包内置；需先下载 DeepFilterNet3 模型（约 7.7 MB）后才可启用"
            } else {
                "DeepFilterNet3 纯 Rust 离线推理（30 ms）；后台异步加载本地模型，连续超时自动回退 nnnoiseless"
            };
            let mut body = div().v_flex().gap_3().child(slider_row(
                "降噪强度",
                format!("{:.0}%", settings.denoise.strength * 100.0),
                &s.denoise_strength,
                "0%",
                "100%",
                cx,
                p,
            ));
            if !hq_active {
                body = body.child(slider_row(
                    "底噪保留",
                    format!("{:.0}%", settings.denoise.floor_preserve * 100.0),
                    &s.denoise_floor,
                    "0%",
                    "100%",
                    cx,
                    p,
                ));
            }
            body = body.child(setting_row(
                "高质量降噪（DeepFilterNet3）",
                hq_hint,
                hq_switch.into_any_element(),
                p,
            ));
            if hq_available && !model_ready {
                let model_dir_display = crate::runtime::data_dir()
                    .join("models")
                    .join("DeepFilterNet3")
                    .display()
                    .to_string();
                let mut notice = div()
                    .v_flex()
                    .gap_2()
                    .rounded(px(RADIUS_MD))
                    .bg(if settings.denoise.high_quality {
                        p.warn_soft
                    } else {
                        p.bg
                    })
                    .border_1()
                    .border_color(if settings.denoise.high_quality {
                        p.warn.opacity(0.45)
                    } else {
                        p.line
                    })
                    .p(px(12.));
                if settings.denoise.high_quality {
                    notice = notice.child(
                        div()
                            .text_size(px(TEXT_HINT))
                            .text_color(p.warn)
                            .child("当前配置启用了 DeepFilterNet3，但尚未下载模型文件，已自动使用 nnnoiseless。"),
                    );
                } else {
                    notice =
                        notice.child(div().text_size(px(TEXT_HINT)).text_color(p.ink_2).child(
                            "需先下载 DeepFilterNet3 模型（约 7.7 MB）后才可启用，不随安装包内置。",
                        ));
                }
                match &shell.audio_dfn_download {
                    crate::ui::views::shell::DfnDownloadUiState::Idle => {
                        notice = notice.child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(
                                    Button::new("audio-dfn-download")
                                        .primary()
                                        .label("下载模型（7.7 MB）")
                                        .on_click(cx.listener(|shell, _, _, cx| {
                                            shell.start_dfn_download(cx);
                                        })),
                                )
                                .child(
                                    Button::new("audio-dfn-open-dir")
                                        .label("打开模型目录")
                                        .icon(IconName::FolderOpen)
                                        .on_click(cx.listener(|shell, _, _, cx| {
                                            shell.open_dfn_model_dir(cx);
                                        })),
                                )
                                .child(
                                    Button::new("audio-dfn-redetect")
                                        .label("重新检测")
                                        .on_click(cx.listener(|shell, _, _, cx| {
                                            shell.redetect_dfn_model(cx);
                                        })),
                                ),
                        );
                    }
                    crate::ui::views::shell::DfnDownloadUiState::Downloading {
                        downloaded,
                        total,
                    } => {
                        let total_bytes = total.unwrap_or(8_047_479).max(1);
                        let ratio = (*downloaded as f32 / total_bytes as f32).clamp(0.0, 1.0);
                        let pct = (ratio * 100.0).round() as u32;
                        let dl_mb = *downloaded as f64 / (1024.0 * 1024.0);
                        let total_mb = total_bytes as f64 / (1024.0 * 1024.0);
                        notice = notice
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(div().text_size(px(TEXT_HINT)).text_color(p.ink).child(
                                        format!(
                                            "正在下载模型… {dl_mb:.1} / {total_mb:.1} MB ({pct}%)"
                                        ),
                                    ))
                                    .child(
                                        Button::new("audio-dfn-cancel").label("取消下载").on_click(
                                            cx.listener(|shell, _, _, cx| {
                                                shell.cancel_dfn_download(cx);
                                            }),
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(6.))
                                    .rounded_full()
                                    .bg(p.fill)
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(ratio))
                                            .rounded_full()
                                            .bg(p.accent),
                                    ),
                            );
                    }
                    crate::ui::views::shell::DfnDownloadUiState::Extracting => {
                        notice = notice.child(pill(
                            "正在校验 SHA-256 并解压模型…".to_string(),
                            p.accent_soft,
                            p.accent_text,
                        ));
                    }
                    crate::ui::views::shell::DfnDownloadUiState::Failed(err) => {
                        notice = notice
                            .child(
                                div()
                                    .text_size(px(TEXT_HINT))
                                    .text_color(p.warn)
                                    .child(format!("下载失败：{err}")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("audio-dfn-retry-download")
                                            .primary()
                                            .label("重试下载")
                                            .on_click(cx.listener(|shell, _, _, cx| {
                                                shell.start_dfn_download(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("audio-dfn-open-dir-err")
                                            .label("打开模型目录")
                                            .icon(IconName::FolderOpen)
                                            .on_click(cx.listener(|shell, _, _, cx| {
                                                shell.open_dfn_model_dir(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("audio-dfn-redetect-err")
                                            .label("重新检测")
                                            .on_click(cx.listener(|shell, _, _, cx| {
                                                shell.redetect_dfn_model(cx);
                                            })),
                                    ),
                            )
                            .child(hint_line(
                                "可手动下载 DeepFilterNet3_onnx.tar.gz（github.com/Rikorose/DeepFilterNet v0.5.6）并解压 config.ini / enc.onnx / erb_dec.onnx / df_dec.onnx 至下方目录。",
                                p,
                            ));
                    }
                }
                notice = notice.child(hint_line(&format!("模型目录：{model_dir_display}"), p));
                body = body.child(notice);
            } else if hq_active {
                let dfn_status = if matches!(
                    shell.audio_meter.dfn_status,
                    palmpad_audio::DfnStatus::Active | palmpad_audio::DfnStatus::Loading
                ) {
                    shell.audio_meter.dfn_status
                } else {
                    debug.denoise.status
                };
                let lsnr_suffix = shell
                    .audio_meter
                    .dfn_lsnr_db
                    .or(debug.denoise.last_lsnr_db)
                    .map(|db| format!(" · LSNR {db:+.0} dB"))
                    .unwrap_or_default();
                let status_row = match dfn_status {
                    palmpad_audio::DfnStatus::Loading => div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(pill(
                            "正在后台加载 DeepFilterNet3 模型…".to_string(),
                            p.accent_soft,
                            p.accent_text,
                        ))
                        .into_any_element(),
                    palmpad_audio::DfnStatus::Active => div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .flex_wrap()
                        .child(pill(
                            format!("DeepFilterNet3 运行中 · 本地模型 · 30 ms{lsnr_suffix}"),
                            p.ok_soft,
                            p.ok,
                        ))
                        .into_any_element(),
                    palmpad_audio::DfnStatus::Fallback | palmpad_audio::DfnStatus::Error => {
                        let reason = debug
                            .denoise
                            .fallback_reason
                            .as_deref()
                            .unwrap_or("已自动回退 nnnoiseless");
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .flex_wrap()
                            .child(pill(
                                format!("已回退 nnnoiseless：{reason}"),
                                p.warn_soft,
                                p.warn,
                            ))
                            .child(
                                Button::new("audio-denoise-dfn-retry")
                                    .label("重试 DeepFilterNet3")
                                    .on_click(cx.listener(|shell, _, _, cx| {
                                        shell.retry_audio_dfn(cx);
                                    })),
                            )
                            .into_any_element()
                    }
                    _ => div().into_any_element(),
                };
                let atten_label = if settings.denoise.dfn_atten_lim_db >= 99.5 {
                    "不限制".to_string()
                } else {
                    format!("{:.0} dB", settings.denoise.dfn_atten_lim_db)
                };
                let pf_label = if settings.denoise.dfn_post_filter_beta < 0.001 {
                    "关闭".to_string()
                } else {
                    format!("{:.2}", settings.denoise.dfn_post_filter_beta)
                };
                body = body
                    .child(status_row)
                    .child(slider_row(
                        "衰减上限",
                        atten_label,
                        &s.denoise_dfn_atten_lim,
                        "6 dB",
                        "不限制",
                        cx,
                        p,
                    ))
                    .child(slider_row(
                        "后置滤波",
                        pf_label,
                        &s.denoise_dfn_pf_beta,
                        "关闭",
                        "0.05",
                        cx,
                        p,
                    ))
                    .child(hint_line(
                        "DFN3 模式由「衰减上限」在频域保留底噪（不与底噪保留叠加）；轻度开启后置滤波（如 0.02）可抑制残余音乐噪声。",
                        p,
                    ));
            }
            if model_ready {
                body = body.child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .pt(px(2.))
                        .child(pill("本地模型已就绪".to_string(), p.ok_soft, p.ok))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    Button::new("audio-dfn-open-ready")
                                        .label("打开模型目录")
                                        .icon(IconName::FolderOpen)
                                        .on_click(cx.listener(|shell, _, _, cx| {
                                            shell.open_dfn_model_dir(cx);
                                        })),
                                )
                                .child(Button::new("audio-dfn-delete").label("删除模型").on_click(
                                    cx.listener(|shell, _, _, cx| {
                                        shell.delete_dfn_model(cx);
                                    }),
                                )),
                        ),
                );
            }
            body.child(bypass_warning(debug, kind, p))
        }
        StageKind::Eq3 => div()
            .v_flex()
            .gap_3()
            .child(slider_row(
                "低频增益",
                format!("{:+.1} dB", settings.eq3.low_gain_db),
                &s.eq3_low_gain,
                "-20 dB",
                "+20 dB",
                cx,
                p,
            ))
            .child(slider_row(
                "低频频率",
                format!("{:.0} Hz", settings.eq3.low_freq_hz),
                &s.eq3_low_freq,
                "40 Hz",
                "500 Hz",
                cx,
                p,
            ))
            .child(slider_row(
                "中频增益",
                format!("{:+.1} dB", settings.eq3.mid_gain_db),
                &s.eq3_mid_gain,
                "-20 dB",
                "+20 dB",
                cx,
                p,
            ))
            .child(slider_row(
                "中频频率",
                format!("{:.0} Hz", settings.eq3.mid_freq_hz),
                &s.eq3_mid_freq,
                "200 Hz",
                "5 kHz",
                cx,
                p,
            ))
            .child(slider_row(
                "高频增益",
                format!("{:+.1} dB", settings.eq3.high_gain_db),
                &s.eq3_high_gain,
                "-20 dB",
                "+20 dB",
                cx,
                p,
            ))
            .child(slider_row(
                "高频频率",
                format!("{:.0} Hz", settings.eq3.high_freq_hz),
                &s.eq3_high_freq,
                "2 kHz",
                "16 kHz",
                cx,
                p,
            ))
            .child(bypass_warning(debug, kind, p)),
        StageKind::Eq31 => eq31_editor(shell, cx, settings, debug, p),
        StageKind::Comp => div()
            .v_flex()
            .gap_3()
            .child(slider_row(
                "压缩比",
                format!("{:.1}:1", settings.comp.ratio),
                &s.comp_ratio,
                "1:1",
                "32:1",
                cx,
                p,
            ))
            .child(slider_row(
                "阈值",
                format!("{:.0} dBFS", settings.comp.threshold_dbfs),
                &s.comp_threshold,
                "-60 dBFS",
                "0 dBFS",
                cx,
                p,
            ))
            .child(slider_row(
                "起音时间",
                format!("{:.0} ms", settings.comp.attack_ms),
                &s.comp_attack,
                "1 ms",
                "200 ms",
                cx,
                p,
            ))
            .child(slider_row(
                "释放时间",
                format!("{:.0} ms", settings.comp.release_ms),
                &s.comp_release,
                "20 ms",
                "1000 ms",
                cx,
                p,
            ))
            .child(slider_row(
                "输出增益",
                format!("{:+.1} dB", settings.comp.output_gain_db),
                &s.comp_gain,
                "-32 dB",
                "+32 dB",
                cx,
                p,
            ))
            .child(bypass_warning(debug, kind, p)),
        StageKind::Upward => div()
            .v_flex()
            .gap_3()
            .child(slider_row(
                "比例",
                format!("{:.1}:1", settings.upward.ratio),
                &s.upward_ratio,
                "1:1",
                "32:1",
                cx,
                p,
            ))
            .child(slider_row(
                "阈值",
                format!("{:.0} dBFS", settings.upward.threshold_dbfs),
                &s.upward_threshold,
                "-60 dBFS",
                "0 dBFS",
                cx,
                p,
            ))
            .child(slider_row(
                "起音时间",
                format!("{:.0} ms", settings.upward.attack_ms),
                &s.upward_attack,
                "1 ms",
                "200 ms",
                cx,
                p,
            ))
            .child(slider_row(
                "释放时间",
                format!("{:.0} ms", settings.upward.release_ms),
                &s.upward_release,
                "20 ms",
                "1000 ms",
                cx,
                p,
            ))
            .child(slider_row(
                "输出增益",
                format!("{:+.1} dB", settings.upward.output_gain_db),
                &s.upward_gain,
                "-32 dB",
                "+32 dB",
                cx,
                p,
            ))
            .child(bypass_warning(debug, kind, p)),
        StageKind::Agc => div()
            .v_flex()
            .gap_3()
            .child(slider_row(
                "目标电平",
                format!("{:.0} dBFS", settings.agc.target_dbfs),
                &s.agc_target,
                "-36 dBFS",
                "-6 dBFS",
                cx,
                p,
            ))
            .child(slider_row(
                "最大增益",
                format!("{:.0} dB", settings.agc.max_gain_db),
                &s.agc_gain,
                "0 dB",
                "30 dB",
                cx,
                p,
            ))
            .child(slider_row(
                "起音时间",
                format!("{:.0} ms", settings.agc.attack_ms),
                &s.agc_attack,
                "1 ms",
                "200 ms",
                cx,
                p,
            ))
            .child(slider_row(
                "释放时间",
                format!("{:.0} ms", settings.agc.release_ms),
                &s.agc_release,
                "20 ms",
                "2000 ms",
                cx,
                p,
            ))
            .child(slider_row(
                "静音门限",
                format!("{:.0} dBFS", settings.agc.silence_gate_dbfs),
                &s.agc_gate,
                "-80 dBFS",
                "-20 dBFS",
                cx,
                p,
            ))
            .child(bypass_warning(debug, kind, p)),
        StageKind::Limiter => div()
            .v_flex()
            .gap_3()
            .child(slider_row(
                "上限",
                format!("{:.1} dBFS", settings.limiter.ceiling_dbfs),
                &s.limiter_ceiling,
                "-12 dBFS",
                "0 dBFS",
                cx,
                p,
            ))
            .child(slider_row(
                "释放时间",
                format!("{:.0} ms", settings.limiter.release_ms),
                &s.limiter_release,
                "5 ms",
                "500 ms",
                cx,
                p,
            ))
            .child(bypass_warning(debug, kind, p)),
    };
    body.into_any_element()
}

fn eq31_editor(
    shell: &ShellView,
    cx: &mut Context<ShellView>,
    settings: &AudioSettings,
    debug: &palmpad_audio::AudioDebugSnapshot,
    p: &Palette,
) -> gpui::Div {
    let low_cut = shell.audio_sliders.eq31_low_cut.clone();
    let high_cut = shell.audio_sliders.eq31_high_cut.clone();

    let low_cut_switch = Switch::new("audio-eq31-low-cut-switch")
        .checked(settings.eq31.low_cut_enabled)
        .on_click(cx.listener(|shell, _, _, cx| {
            let next = !shell.audio_settings.eq31.low_cut_enabled;
            commit(shell, cx, |audio| {
                audio.eq31.low_cut_enabled = next;
                audio.preset = AudioPreset::Custom;
            });
        }));
    let high_cut_switch = Switch::new("audio-eq31-high-cut-switch")
        .checked(settings.eq31.high_cut_enabled)
        .on_click(cx.listener(|shell, _, _, cx| {
            let next = !shell.audio_settings.eq31.high_cut_enabled;
            commit(shell, cx, |audio| {
                audio.eq31.high_cut_enabled = next;
                audio.preset = AudioPreset::Custom;
            });
        }));

    let active_preset = eq31_active_preset(&settings.eq31.gains_db);
    let presets = segmented(
        "audio-eq31-preset",
        &[
            ("flat", "平坦", active_preset == "flat"),
            ("voice", "人声", active_preset == "voice"),
            ("bass", "低音", active_preset == "bass"),
            ("treble", "高音", active_preset == "treble"),
        ],
        p,
        cx,
        eq31_preset_picked,
    );

    // Interactive band bar: drag a dot to ±24 dB, double-click to type a value.
    let bounds_handle = shell.audio_eq31_bar.clone();
    let bounds_for_canvas = bounds_handle.clone();
    let preview_palette = *p;
    let mut bar = div()
        .id("audio-eq31-bar")
        .relative()
        .w_full()
        .h(px(EQ31_BAR_HEIGHT))
        .rounded(px(RADIUS_MD))
        .bg(p.bg)
        .border_1()
        .border_color(p.line)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|shell, event: &MouseDownEvent, window, cx| {
                shell.eq31_bar_mouse_down(event, window, cx)
            }),
        )
        .on_drag(Eq31BandDrag, move |_, _, _, cx| {
            cx.new(|_| Eq31DragPreview { p: preview_palette })
        })
        .on_drag_move(
            cx.listener(|shell, event: &DragMoveEvent<Eq31BandDrag>, _window, cx| {
                shell.eq31_bar_drag(event, cx)
            }),
        )
        .on_drop(cx.listener(|shell, _drag: &Eq31BandDrag, _window, cx| shell.finish_eq31_drag(cx)))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|shell, _, _, cx| shell.finish_eq31_drag(cx)),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|shell, _, _, cx| shell.finish_eq31_drag(cx)),
        )
        .child(
            div()
                .absolute()
                .left(px(0.))
                .right(px(0.))
                .top(px(EQ31_BAR_HEIGHT / 2.0))
                .h(px(1.))
                .bg(p.line_2),
        );
    for (index, gain) in settings.eq31.gains_db.iter().enumerate() {
        let gain = *gain;
        let y = eq31_dot_y(gain);
        let selected = shell.audio_eq31_drag == Some(index) || shell.audio_eq31_edit == Some(index);
        let dot_color = if gain.abs() < 0.05 {
            p.muted
        } else if gain > 0.0 {
            p.accent
        } else {
            p.warn
        };
        let dot_size = if selected { 12.0 } else { 10.0 };
        bar = bar.child(
            div()
                .flex_1()
                .h_full()
                .relative()
                .child(
                    div()
                        .absolute()
                        .top(px(EQ31_BAR_PAD))
                        .bottom(px(EQ31_BAR_PAD))
                        .left(px(0.))
                        .right(px(0.))
                        .flex()
                        .justify_center()
                        .child(div().w(px(1.)).h_full().bg(p.line)),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .justify_center()
                        .items_start()
                        .child(
                            div()
                                .mt(px(y))
                                .size(px(dot_size))
                                .rounded_full()
                                .bg(dot_color)
                                .border_1()
                                .border_color(p.surface),
                        ),
                ),
        );
    }
    bar = bar.child(
        gpui::canvas(
            move |bounds, _window, _cx| {
                bounds_for_canvas.set(bounds);
            },
            |_bounds, _state, _window, _app| {},
        )
        .absolute()
        .inset_0(),
    );

    let mut labels = div().flex().flex_row().w_full();
    for (index, freq) in EQ31_FREQS.iter().enumerate() {
        let show = matches!(index, 0 | 5 | 8 | 11 | 14 | 17 | 20 | 23 | 27 | 30);
        labels = labels.child(
            div().flex_1().min_w(px(0.)).flex().justify_center().child(
                div()
                    .text_size(px(TEXT_BADGE))
                    .text_color(p.muted)
                    .child(if show {
                        eq31_freq_label(*freq)
                    } else {
                        String::new()
                    }),
            ),
        );
    }

    let edit_row = if let (Some(band), Some(input)) =
        (shell.audio_eq31_edit, shell.audio_eq31_input.clone())
    {
        let apply = Button::new("audio-eq31-apply")
            .small()
            .label("应用")
            .on_click(cx.listener(|shell, _, _, cx| shell.apply_eq31_edit(cx)));
        let cancel = Button::new("audio-eq31-cancel")
            .small()
            .label("取消")
            .on_click(cx.listener(|shell, _, _, cx| shell.cancel_eq31_edit(cx)));
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_size(px(TEXT_HINT))
                    .text_color(p.ink_2)
                    .child(format!("{} Hz 增益", eq31_freq_label(EQ31_FREQS[band]))),
            )
            .child(Input::new(&input).w(px(110.)))
            .child(
                div()
                    .text_size(px(TEXT_HINT))
                    .text_color(p.muted)
                    .child("dB"),
            )
            .child(apply)
            .child(cancel)
            .into_any_element()
    } else {
        div().into_any_element()
    };

    div()
        .v_flex()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(px(TEXT_BODY))
                        .text_color(p.ink_2)
                        .child("预设"),
                )
                .child(presets),
        )
        .child(hint_line("拖动圆点调整 ±24 dB；双击圆点输入数值", p))
        .child(bar)
        .child(labels)
        .child(edit_row)
        .child(setting_row(
            "低切",
            "切除低频隆隆声（20 Hz–2 kHz 高通）",
            low_cut_switch.into_any_element(),
            p,
        ))
        .child(slider_row(
            "低切频率",
            format!("{:.0} Hz", settings.eq31.low_cut_hz),
            &low_cut,
            "20 Hz",
            "2 kHz",
            cx,
            p,
        ))
        .child(setting_row(
            "高切",
            "切除高频嘶声（2–20 kHz 低通）",
            high_cut_switch.into_any_element(),
            p,
        ))
        .child(slider_row(
            "高切频率",
            format!("{:.0} Hz", settings.eq31.high_cut_hz),
            &high_cut,
            "2 kHz",
            "20 kHz",
            cx,
            p,
        ))
        .child(bypass_warning(debug, StageKind::Eq31, p))
}

fn eq31_dot_y(gain: f32) -> f32 {
    let usable = EQ31_BAR_HEIGHT - 2.0 * EQ31_BAR_PAD;
    let normalized = (EQ31_GAIN_MAX_DB - gain.clamp(EQ31_GAIN_MIN_DB, EQ31_GAIN_MAX_DB))
        / (EQ31_GAIN_MAX_DB - EQ31_GAIN_MIN_DB);
    EQ31_BAR_PAD + normalized * usable
}

fn eq31_gain_from_y(bounds: Bounds<Pixels>, y: Pixels) -> f32 {
    let height = f32::from(bounds.size.height);
    let center = f32::from(bounds.origin.y) + height / 2.0;
    let half = (height / 2.0 - EQ31_BAR_PAD).max(1.0);
    (((center - f32::from(y)) / half) * EQ31_GAIN_MAX_DB).clamp(EQ31_GAIN_MIN_DB, EQ31_GAIN_MAX_DB)
}

fn eq31_band_at(bounds: Bounds<Pixels>, x: Pixels) -> Option<usize> {
    let width = f32::from(bounds.size.width);
    if width <= 0.0 {
        return None;
    }
    let relative = ((f32::from(x) - f32::from(bounds.origin.x)) / width).clamp(0.0, 0.999_999);
    Some(((relative * EQ31_BANDS as f32) as usize).min(EQ31_BANDS - 1))
}

fn eq31_freq_label(freq: f32) -> String {
    if freq >= 1000.0 {
        let k = freq / 1000.0;
        if (k - k.round()).abs() < 0.05 {
            format!("{:.0}k", k)
        } else {
            format!("{k:.1}k")
        }
    } else {
        format!("{freq:.0}")
    }
}

fn eq31_preset_gains(key: &str) -> [f32; EQ31_BANDS] {
    let mut gains = [0.0f32; EQ31_BANDS];
    for (index, freq) in EQ31_FREQS.iter().enumerate() {
        gains[index] = match key {
            "voice" => {
                if *freq < 80.0 {
                    -6.0
                } else if *freq < 200.0 {
                    -2.0
                } else if *freq <= 4000.0 {
                    3.0
                } else if *freq <= 10000.0 {
                    1.0
                } else {
                    -2.0
                }
            }
            "bass" => {
                if *freq <= 120.0 {
                    6.0
                } else if *freq <= 250.0 {
                    3.0
                } else {
                    0.0
                }
            }
            "treble" => {
                if *freq >= 8000.0 {
                    6.0
                } else if *freq >= 4000.0 {
                    3.0
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };
    }
    gains
}

fn eq31_active_preset(gains: &[f32; EQ31_BANDS]) -> &'static str {
    for key in ["flat", "voice", "bass", "treble"] {
        if *gains == eq31_preset_gains(key) {
            return key;
        }
    }
    "custom"
}

fn eq31_preset_picked(shell: &mut ShellView, key: &'static str, cx: &mut Context<ShellView>) {
    let mut audio = shell.audio_settings.clone();
    audio.preset = AudioPreset::Custom;
    audio.eq31.gains_db = eq31_preset_gains(key);
    shell.commit_audio_settings(audio, cx);
}

impl ShellView {
    /// Persist the audio settings, update the in-memory mirror and notify.
    pub fn commit_audio_settings(&mut self, mut audio: AudioSettings, cx: &mut Context<Self>) {
        audio = audio.sanitized();
        let desktop = cx.global_mut::<crate::app::DesktopApp>();
        match store_audio_settings(&desktop.shell, audio.clone()) {
            Ok(()) => {
                self.audio_settings = audio;
                self.sync_audio_spectrum_capture(cx);
                let desktop = cx.global::<crate::app::DesktopApp>();
                let meter = desktop.audio_engine().meter_snapshot();
                let debug = desktop.audio_engine().debug_snapshot();
                let model_ready = desktop.audio_engine().has_dfn_model();
                self.audio_dfn_model_ready = model_ready;
                self.audio_debug = debug;
                self.update_audio_meter(meter);
                self.error = None;
            }
            Err(error) => self.error = Some(format!("音频设置保存失败：{error}")),
        }
        cx.notify();
    }

    pub fn toggle_audio_stage_open(&mut self, kind: StageKind, cx: &mut Context<Self>) {
        let index = kind.index();
        self.audio_stage_open[index] = !self.audio_stage_open[index];
        cx.notify();
    }

    pub fn set_audio_stage_enabled(
        &mut self,
        kind: StageKind,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let mut audio = self.audio_settings.clone();
        audio.preset = AudioPreset::Custom;
        match kind {
            StageKind::Polarity => audio.polarity.enabled = enabled,
            StageKind::Hpf => audio.hpf.enabled = enabled,
            StageKind::Gate => audio.gate.enabled = enabled,
            StageKind::Expander => audio.expander.enabled = enabled,
            StageKind::Denoise => audio.denoise.enabled = enabled,
            StageKind::Eq3 => audio.eq3.enabled = enabled,
            StageKind::Eq31 => audio.eq31.enabled = enabled,
            StageKind::Comp => audio.comp.enabled = enabled,
            StageKind::Upward => audio.upward.enabled = enabled,
            StageKind::Agc => audio.agc.enabled = enabled,
            StageKind::Limiter => audio.limiter.enabled = enabled,
        }
        self.commit_audio_settings(audio, cx);
    }

    /// Move `from` to `to`'s position in the processing chain.
    pub fn reorder_audio_stage(&mut self, from: StageKind, to: StageKind, cx: &mut Context<Self>) {
        if from == to {
            return;
        }
        let mut audio = self.audio_settings.clone();
        let Some(from_index) = audio.chain.iter().position(|kind| *kind == from) else {
            return;
        };
        let Some(to_index) = audio.chain.iter().position(|kind| *kind == to) else {
            return;
        };
        audio.chain.remove(from_index);
        // Removing shifts later indices down, so inserting at the target's
        // original index makes the dragged stage take the target's slot in
        // both directions (up inserts before, down inserts after).
        let insert_at = to_index.min(audio.chain.len());
        audio.chain.insert(insert_at, from);
        audio.preset = AudioPreset::Custom;
        self.commit_audio_settings(audio, cx);
    }

    /// Move a stage by `delta` slots (-1 up, +1 down).
    pub fn move_audio_stage(&mut self, kind: StageKind, delta: isize, cx: &mut Context<Self>) {
        let mut audio = self.audio_settings.clone();
        let Some(index) = audio.chain.iter().position(|candidate| *candidate == kind) else {
            return;
        };
        let target = index as isize + delta;
        if target < 0 || target as usize >= audio.chain.len() {
            return;
        }
        audio.chain.swap(index, target as usize);
        audio.preset = AudioPreset::Custom;
        self.commit_audio_settings(audio, cx);
    }

    fn eq31_bar_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bounds) = self.audio_eq31_bar.get() else {
            return;
        };
        let Some(band) = eq31_band_at(bounds, event.position.x) else {
            return;
        };
        if event.click_count >= 2 {
            self.begin_eq31_edit(band, window, cx);
            return;
        }
        if self.audio_eq31_dirty {
            self.finish_eq31_drag(cx);
        }
        self.audio_eq31_drag = Some(band);
        let gain = eq31_gain_from_y(bounds, event.position.y);
        self.set_eq31_gain_live(band, gain, cx);
    }

    fn eq31_bar_drag(&mut self, event: &DragMoveEvent<Eq31BandDrag>, cx: &mut Context<Self>) {
        let Some(band) = self.audio_eq31_drag else {
            return;
        };
        let Some(bounds) = self.audio_eq31_bar.get() else {
            return;
        };
        let gain = eq31_gain_from_y(bounds, event.event.position.y);
        self.set_eq31_gain_live(band, gain, cx);
    }

    fn set_eq31_gain_live(&mut self, band: usize, gain: f32, cx: &mut Context<Self>) {
        if band >= EQ31_BANDS {
            return;
        }
        let mut audio = self.audio_settings.clone();
        audio.eq31.gains_db[band] = gain.clamp(EQ31_GAIN_MIN_DB, EQ31_GAIN_MAX_DB);
        audio.preset = AudioPreset::Custom;
        self.audio_settings = audio.sanitized();
        self.audio_eq31_dirty = true;
        cx.notify();
    }

    fn finish_eq31_drag(&mut self, cx: &mut Context<Self>) {
        let was_dragging = self.audio_eq31_drag.is_some();
        self.audio_eq31_drag = None;
        if !was_dragging && !self.audio_eq31_dirty {
            return;
        }
        if self.audio_eq31_dirty {
            self.audio_eq31_dirty = false;
            let audio = self.audio_settings.clone();
            self.commit_audio_settings(audio, cx);
        } else {
            cx.notify();
        }
    }

    fn begin_eq31_edit(&mut self, band: usize, window: &mut Window, cx: &mut Context<Self>) {
        if band >= EQ31_BANDS {
            return;
        }
        if self.audio_eq31_dirty {
            self.finish_eq31_drag(cx);
        }
        let value = format!("{:.1}", self.audio_settings.eq31.gains_db[band]);
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("-24.0 ~ 24.0")
                .default_value(value)
        });
        cx.subscribe(&input, Self::on_eq31_input_event).detach();
        let focus = input.focus_handle(cx);
        window.focus(&focus, cx);
        self.audio_eq31_drag = None;
        self.audio_eq31_edit = Some(band);
        self.audio_eq31_input = Some(input);
        cx.notify();
    }

    fn on_eq31_input_event(
        &mut self,
        _input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::PressEnter { .. }) {
            self.apply_eq31_edit(cx);
        }
    }

    fn apply_eq31_edit(&mut self, cx: &mut Context<Self>) {
        let (Some(band), Some(input)) = (self.audio_eq31_edit, self.audio_eq31_input.clone())
        else {
            return;
        };
        let text = input.read(cx).value().trim().to_string();
        self.audio_eq31_edit = None;
        self.audio_eq31_input = None;
        match text.parse::<f32>() {
            Ok(value) if value.is_finite() => {
                let mut audio = self.audio_settings.clone();
                audio.eq31.gains_db[band] = value.clamp(EQ31_GAIN_MIN_DB, EQ31_GAIN_MAX_DB);
                audio.preset = AudioPreset::Custom;
                self.commit_audio_settings(audio, cx);
            }
            _ => cx.notify(),
        }
    }

    fn cancel_eq31_edit(&mut self, cx: &mut Context<Self>) {
        self.audio_eq31_edit = None;
        self.audio_eq31_input = None;
        cx.notify();
    }
}

fn advanced_card(shell: &ShellView, cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
    let open = *shell.help_open.get("audio-advanced").unwrap_or(&false);
    let url = format!(
        "http://127.0.0.1:{}/debug/audio",
        cx.global::<crate::app::DesktopApp>().shell.port
    );
    let debug_url = url.clone();
    let copy = Button::new("audio-copy-debug")
        .label(if shell.copied() {
            "已复制"
        } else {
            "复制调试快照"
        })
        .on_click(cx.listener(move |shell, _, _window, cx| {
            let snapshot = cx
                .global::<crate::app::DesktopApp>()
                .shell
                .app_state
                .audio_debug_snapshot();
            let text = serde_json::to_string_pretty(&snapshot).unwrap_or_default();
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            shell.copied_until =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(1200));
            cx.notify();
        }));

    let extra = div()
        .v_flex()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family(mono_font_family(cx))
                        .text_size(px(TEXT_HINT))
                        .text_color(p.ink_2)
                        .child(debug_url),
                )
                .child(copy),
        )
        .child(
            div()
                .text_size(px(TEXT_HINT))
                .text_color(p.muted)
                .child("仅本机回环地址可访问；不包含设备名称或路径"),
        );
    card(p)
        .v_flex()
        .gap_2()
        .child(card_title("高级", p))
        .child(help_disclosure_custom(
            "audio-advanced",
            "本机调试接口与旁路诊断（点击展开）",
            open,
            p,
            cx,
            ShellView::toggle_help,
            extra.into_any_element(),
        ))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq31_gain_maps_round_trip_across_bar_height() {
        let bounds = Bounds {
            origin: gpui::point(px(100.), px(200.)),
            size: gpui::size(px(620.), px(EQ31_BAR_HEIGHT)),
        };
        let top = bounds.origin.y + px(EQ31_BAR_PAD);
        let bottom = bounds.origin.y + px(EQ31_BAR_HEIGHT - EQ31_BAR_PAD);
        assert!((eq31_gain_from_y(bounds, top) - EQ31_GAIN_MAX_DB).abs() < 0.01);
        assert!((eq31_gain_from_y(bounds, bottom) - EQ31_GAIN_MIN_DB).abs() < 0.01);
        let center = bounds.center().y;
        assert!(eq31_gain_from_y(bounds, center).abs() < 0.01);
        // Clamps beyond the bar.
        assert_eq!(
            eq31_gain_from_y(bounds, bounds.origin.y - px(50.)),
            EQ31_GAIN_MAX_DB
        );
        assert_eq!(eq31_gain_from_y(bounds, bottom + px(50.)), EQ31_GAIN_MIN_DB);
    }

    #[test]
    fn eq31_band_lookup_maps_columns() {
        let bounds = Bounds {
            origin: gpui::point(px(100.), px(200.)),
            size: gpui::size(px(620.), px(EQ31_BAR_HEIGHT)),
        };
        let cell = 620.0 / EQ31_BANDS as f32;
        assert_eq!(eq31_band_at(bounds, bounds.origin.x + px(1.)), Some(0));
        assert_eq!(
            eq31_band_at(bounds, bounds.origin.x + px(cell * 10.5)),
            Some(10)
        );
        assert_eq!(
            eq31_band_at(bounds, bounds.origin.x + px(620. - 0.5)),
            Some(EQ31_BANDS - 1)
        );
    }

    #[test]
    fn eq31_presets_are_detected() {
        assert_eq!(eq31_active_preset(&eq31_preset_gains("flat")), "flat");
        for key in ["voice", "bass", "treble"] {
            let gains = eq31_preset_gains(key);
            assert!(gains.iter().any(|gain| gain.abs() > 0.0));
            assert!(gains.iter().all(|gain| gain.abs() <= EQ31_GAIN_MAX_DB));
            assert_eq!(eq31_active_preset(&gains), key);
        }
        let mut custom = eq31_preset_gains("flat");
        custom[0] = 1.5;
        assert_eq!(eq31_active_preset(&custom), "custom");
    }

    #[test]
    fn spectrum_freq_norm_matches_log_bounds() {
        assert!((spectrum_freq_norm(20.0) - 0.0).abs() < 1e-5);
        assert!((spectrum_freq_norm(20_000.0) - 1.0).abs() < 1e-5);
        // Geometric midpoint of [20, 20000] is sqrt(400_000) ≈ 632.4555 Hz.
        assert!((spectrum_freq_norm(632.4555) - 0.5).abs() < 1e-3);
        assert!(spectrum_freq_norm(1_000.0) > spectrum_freq_norm(100.0));
    }

    #[test]
    fn spectrum_slots_and_colors_cover_raw_and_every_stage() {
        let mut seen = std::collections::HashSet::new();
        let raw_slot = spectrum_slot(None);
        assert!(raw_slot <= StageKind::COUNT);
        assert!(seen.insert(raw_slot));
        for dark in [false, true] {
            let c = spectrum_line_color(None, dark);
            assert!(c.a > 0.9);
        }
        for kind in StageKind::ALL {
            let slot = spectrum_slot(Some(kind));
            assert!(slot <= StageKind::COUNT);
            assert!(seen.insert(slot), "duplicate spectrum slot for {kind:?}");
            for dark in [false, true] {
                let c = spectrum_line_color(Some(kind), dark);
                assert!(c.a > 0.9);
            }
        }
        assert_eq!(seen.len(), StageKind::COUNT + 1);
    }

    #[test]
    fn eq31_dot_position_is_inverse_of_gain_lookup() {
        let bounds = Bounds {
            origin: gpui::point(px(0.), px(0.)),
            size: gpui::size(px(620.), px(EQ31_BAR_HEIGHT)),
        };
        for gain in [-24.0f32, -12.0, 0.0, 6.0, 24.0] {
            let y = px(eq31_dot_y(gain));
            assert!((eq31_gain_from_y(bounds, y) - gain).abs() < 0.01);
        }
    }
}
