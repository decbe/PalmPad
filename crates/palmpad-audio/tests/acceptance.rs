//! Counting global allocator + P1 acceptance tests.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use palmpad_audio::frame::{FrameAdapter, HOP_SAMPLES, SAMPLE_RATE};
use palmpad_audio::params::{AudioSettings, DenoiseParams};
use palmpad_audio::stage::{Stage, StageError, StageKind};
use palmpad_audio::AudioEngine;

struct CountingAllocator;

thread_local! { static COUNTING: Cell<bool> = const { Cell::new(false) }; }
static ALLOCS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.with(|c| c.get()) {
            ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

struct AllocGuard;

impl AllocGuard {
    fn start() -> Self {
        ALLOCS.store(0, Ordering::Relaxed);
        COUNTING.with(|c| c.set(true));
        Self
    }
}

impl Drop for AllocGuard {
    fn drop(&mut self) {
        COUNTING.with(|c| c.set(false));
    }
}

fn allocs() -> usize {
    ALLOCS.load(Ordering::Relaxed)
}

#[test]
fn process_hop_and_frame_adapter_are_zero_allocation() {
    // Enable the complete P2 chain so every stage (including the 31-band EQ
    // coefficient smoothing) runs inside the allocation counter.
    let mut settings = AudioSettings {
        enabled: true,
        ..Default::default()
    };
    settings.polarity.enabled = true;
    settings.gate.enabled = true;
    settings.expander.enabled = true;
    settings.eq3.enabled = true;
    settings.eq3.mid_gain_db = 6.0;
    settings.eq31.enabled = true;
    settings.eq31.gains_db[10] = 6.0;
    settings.eq31.gains_db[17] = -6.0;
    settings.eq31.low_cut_enabled = true;
    settings.eq31.high_cut_enabled = true;
    settings.comp.enabled = true;
    settings.upward.enabled = true;
    let engine = AudioEngine::new(&settings);
    engine.reset();
    // Prime easyfft thread-local caches before measuring the hot path.
    let mut warm = [0.0f32; HOP_SAMPLES];
    engine.process_hop(&mut warm);
    // Queue a coefficient glide (hot parameter change) before measuring so
    // the smoothing path is covered as well.
    let mut changed = settings.clone();
    changed.eq31.gains_db[10] = -12.0;
    changed.eq3.low_gain_db = 4.0;
    changed.comp.threshold_dbfs = -24.0;
    engine.apply_settings(&changed);
    let mut hop = [0.1f32; HOP_SAMPLES];
    let mut adapter = FrameAdapter::new();
    let mut pcm = [0i16; 960];

    let guard = AllocGuard::start();
    engine.process_hop(&mut hop);
    engine.process_phone_mic_i16(&mut pcm);
    adapter.process_i16_in_place(&mut pcm, |h| engine.process_hop(h));
    let n = allocs();
    drop(guard);
    assert_eq!(n, 0, "hot path performed {n} heap allocations");
}

#[test]
fn debug_snapshot_lists_every_stage_with_enabled_flags() {
    let mut settings = AudioSettings {
        enabled: true,
        ..Default::default()
    };
    settings.comp.enabled = true;
    settings.eq31.enabled = true;
    let engine = AudioEngine::new(&settings);
    engine.apply_settings(&settings);
    let mut hop = [0.05f32; HOP_SAMPLES];
    engine.process_hop(&mut hop);
    let snapshot = engine.debug_snapshot();
    assert_eq!(snapshot.stages.len(), StageKind::COUNT);
    let by_kind = |kind: StageKind| {
        snapshot
            .stages
            .iter()
            .find(|stage| stage.kind == kind)
            .unwrap_or_else(|| panic!("missing stage {kind:?}"))
    };
    assert!(by_kind(StageKind::Comp).enabled);
    assert!(by_kind(StageKind::Eq31).enabled);
    assert!(!by_kind(StageKind::Gate).enabled);
    assert!(snapshot.stages.iter().all(|stage| !stage.bypassed));
    assert_eq!(snapshot.frames_in, 1);
    assert_eq!(snapshot.frames_out, 1);
}

#[test]
fn nan_input_and_faulty_stage_bypass_without_silencing() {
    // NaN input must never propagate into the output as NaN. Feed two non-DC
    // hops so the denoiser's exact 1-hop causal delay delivers hop 0 on hop 1.
    let settings = AudioSettings {
        enabled: true,
        ..Default::default()
    };
    let engine = AudioEngine::new(&settings);
    engine.apply_settings(&settings);
    let make_hop = |hop: usize| -> [f32; HOP_SAMPLES] {
        std::array::from_fn(|i| {
            let t = (hop * HOP_SAMPLES + i) as f32 / SAMPLE_RATE as f32;
            0.25 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin()
        })
    };
    let mut hop0 = make_hop(0);
    hop0[3] = f32::NAN;
    let mut hop1 = make_hop(1);
    engine.process_hop(&mut hop0);
    engine.process_hop(&mut hop1);
    assert!(
        hop0.iter().all(|s| s.is_finite()) && hop1.iter().all(|s| s.is_finite()),
        "NaN leaked through chain"
    );
    assert!(
        hop1.iter().any(|s| s.abs() > 0.05),
        "chain silenced the frame"
    );

    // A faulty stage returning Err must be bypassed with the input restored.
    struct Faulty;
    impl Stage for Faulty {
        fn kind(&self) -> StageKind {
            StageKind::Denoise
        }
        fn name(&self) -> &'static str {
            "faulty"
        }
        fn latency_samples(&self) -> usize {
            0
        }
        fn reset(&mut self) {}
        fn process(
            &mut self,
            buf: &mut [f32; HOP_SAMPLES],
            _aux: Option<&[f32; HOP_SAMPLES]>,
        ) -> Result<(), StageError> {
            buf.fill(0.0);
            Err(StageError::Failed("injected fault"))
        }
    }
    let mut guard = palmpad_audio::stage::HopGuard::new();
    let mut state = palmpad_audio::stage::StageGuardState {
        enabled: true,
        ..Default::default()
    };
    let original = [0.3f32; HOP_SAMPLES];
    let mut work = original;
    assert!(guard.run(&mut Faulty, &mut state, &mut work, None).is_err());
    assert!(state.bypassed);
    assert_eq!(work, original, "bypass must restore input, never silence");
}

#[test]
fn denoise_improves_snr_on_harmonic_speech_plus_white_noise() {
    // Deterministic PRNG for white noise.
    let mut seed = 0x1234_5678_9abc_def0u64;
    let mut next_noise = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        ((seed % 2000) as f32 / 1000.0) - 1.0
    };

    let frames = 120; // 1.2 s
    let mut clean: Vec<f32> = Vec::with_capacity(frames * HOP_SAMPLES);
    let mut noisy: Vec<f32> = Vec::with_capacity(frames * HOP_SAMPLES);
    // Voiced speech harmonics with a slowly varying envelope, plus white noise.
    // Use continuous time across hops so the denoiser's 1-hop delay is tested honestly.
    for hop in 0..frames {
        for i in 0..HOP_SAMPLES {
            let t = (hop * HOP_SAMPLES + i) as f32 / SAMPLE_RATE as f32;
            let env = 0.5 + 0.5 * (2.0 * std::f32::consts::PI * 2.0 * t).sin();
            let speech = env
                * (0.22 * (2.0 * std::f32::consts::PI * 180.0 * t).sin()
                    + 0.11 * (2.0 * std::f32::consts::PI * 360.0 * t).sin()
                    + 0.06 * (2.0 * std::f32::consts::PI * 540.0 * t).sin()
                    + 0.04 * (2.0 * std::f32::consts::PI * 720.0 * t).sin()
                    + 0.02 * (2.0 * std::f32::consts::PI * 900.0 * t).sin()
                    + 0.02 * (2.0 * std::f32::consts::PI * 1080.0 * t).sin());
            let noise = 0.30 * next_noise();
            clean.push(speech);
            noisy.push((speech + noise).clamp(-1.0, 1.0));
        }
    }

    let settings = AudioSettings {
        enabled: true,
        chain: vec![StageKind::Denoise],
        denoise: DenoiseParams {
            enabled: true,
            strength: 1.0,
            floor_preserve: 0.0,
            high_quality: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let engine = AudioEngine::new(&settings);
    engine.apply_settings(&settings);
    engine.reset();

    // Spectrum pre/post must differ when suppression is active on noisy input.
    let mut probe = [0.0f32; HOP_SAMPLES];
    probe.copy_from_slice(&noisy[20 * HOP_SAMPLES..21 * HOP_SAMPLES]);
    engine.process_hop(&mut probe);
    let meter = engine.meter_snapshot();
    assert_eq!(meter.spectrum_pre.len(), 64);
    assert_eq!(meter.spectrum_post.len(), 64);
    assert_ne!(
        meter.spectrum_pre, meter.spectrum_post,
        "spectrum pre/post must differ when denoise is active"
    );
    engine.reset();

    let mut output: Vec<f32> = Vec::with_capacity(noisy.len());
    let mut total_us = 0u64;
    let mut hops = 0u64;
    for chunk in noisy.as_chunks::<HOP_SAMPLES>().0 {
        let mut hop = [0.0f32; HOP_SAMPLES];
        hop.copy_from_slice(chunk);
        let t0 = std::time::Instant::now();
        engine.process_hop(&mut hop);
        total_us += t0.elapsed().as_micros() as u64;
        hops += 1;
        output.extend_from_slice(&hop);
    }

    // Measure SNR over the steady-state portion (skip 100 ms warm-up), aligning
    // the denoiser's 1-hop causal delay against the clean reference.
    let start = 10 * HOP_SAMPLES;
    let snr = |signal: &[f32], lag: usize| -> f32 {
        let mut sig = 0.0f32;
        let mut err = 0.0f32;
        for i in start..signal.len() {
            let s = clean[i - lag];
            let e = signal[i] - s;
            sig += s * s;
            err += e * e;
        }
        10.0 * (sig / err.max(1e-12)).log10()
    };
    let snr_in = snr(&noisy, 0);
    let snr_out = snr(&output, HOP_SAMPLES);
    let gain = snr_out - snr_in;
    let avg_us = total_us as f32 / hops as f32;
    println!(
        "nnnoiseless SNR: {snr_in:.2} dB -> {snr_out:.2} dB (improvement {gain:+.2} dB), avg {avg_us:.1} us/hop"
    );
    assert!(gain > 3.0, "SNR improvement too small: {gain:.2} dB");
    assert!(snr_out > -5.0, "denoised output too noisy: {snr_out:.2} dB");
}

#[test]
fn meeting_and_stream_presets_preserve_speech_and_suppress_ambient_noise() {
    use palmpad_audio::params::AudioPreset;

    let rms_db = |slice: &[f32]| -> f32 {
        let r = (slice.iter().map(|s| s * s).sum::<f32>() / slice.len().max(1) as f32).sqrt();
        20.0 * r.max(1e-8).log10()
    };

    // Deterministic noise source.
    let mut seed = 0xfeed_face_cafe_beefu64;
    let mut next_white = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        ((seed % 2000) as f32 / 1000.0) - 1.0
    };

    // Build 6 seconds: 2 s silence floor (-75 dBFS), 2 s ambient noise (-42 dBFS),
    // 2 s speech (-14 dBFS RMS, non-periodic harmonics + faint noise).
    let seg_hops = 200; // 2 s per section
    let total_hops = seg_hops * 3;
    let mut input = vec![0.0f32; total_hops * HOP_SAMPLES];
    let mut pink_state = 0.0f32;
    for hop in 0..total_hops {
        let section = hop / seg_hops;
        for i in 0..HOP_SAMPLES {
            let idx = hop * HOP_SAMPLES + i;
            let t = idx as f32 / SAMPLE_RATE as f32;
            let w = next_white();
            pink_state = 0.92 * pink_state + 0.08 * w;
            let sample = match section {
                // ~-75 dBFS RMS silence floor
                0 => 0.0003 * w,
                // ~-42 dBFS RMS ambient noise (white + low-mid pink)
                1 => 0.010 * w + 0.015 * pink_state,
                // ~-14 dBFS RMS continuous speech-like harmonics
                _ => {
                    let mod_env = 0.8 + 0.2 * (2.0 * std::f32::consts::PI * 3.1 * t).sin();
                    mod_env
                        * (0.19 * (2.0 * std::f32::consts::PI * 193.0 * t).sin()
                            + 0.12 * (2.0 * std::f32::consts::PI * 386.0 * t).sin()
                            + 0.07 * (2.0 * std::f32::consts::PI * 579.0 * t).sin()
                            + 0.04 * (2.0 * std::f32::consts::PI * 772.0 * t).sin())
                        + 0.003 * w
                }
            };
            input[idx] = sample.clamp(-1.0, 1.0);
        }
    }

    let raw_sil = rms_db(&input[50 * HOP_SAMPLES..180 * HOP_SAMPLES]);
    let raw_amb = rms_db(&input[250 * HOP_SAMPLES..380 * HOP_SAMPLES]);
    let raw_sp = rms_db(&input[450 * HOP_SAMPLES..580 * HOP_SAMPLES]);
    let raw_snr = raw_sp - raw_amb;

    for preset in [AudioPreset::Meeting, AudioPreset::Stream] {
        let mut settings = AudioSettings {
            enabled: true,
            ..Default::default()
        };
        settings.apply_preset(preset);
        let engine = AudioEngine::new(&settings);
        let mut output = Vec::with_capacity(input.len());
        for chunk in input.as_chunks::<HOP_SAMPLES>().0 {
            let mut hop = [0.0f32; HOP_SAMPLES];
            hop.copy_from_slice(chunk);
            engine.process_hop(&mut hop);
            output.extend_from_slice(&hop);
        }
        let out_sil = rms_db(&output[51 * HOP_SAMPLES..181 * HOP_SAMPLES]);
        let out_amb = rms_db(&output[251 * HOP_SAMPLES..381 * HOP_SAMPLES]);
        let out_sp = rms_db(&output[451 * HOP_SAMPLES..581 * HOP_SAMPLES]);
        let out_snr = out_sp - out_amb;
        println!(
            "{preset:?}: sil {raw_sil:.1}->{out_sil:.1} dB, amb {raw_amb:.1}->{out_amb:.1} dB, sp {raw_sp:.1}->{out_sp:.1} dB, SNR {raw_snr:.1}->{out_snr:.1} dB"
        );
        assert!(
            out_sil < raw_sil - 3.0,
            "{preset:?} did not suppress silence floor: {raw_sil:.1} -> {out_sil:.1}"
        );
        assert!(
            out_amb < raw_amb - 3.0,
            "{preset:?} did not suppress ambient noise: {raw_amb:.1} -> {out_amb:.1}"
        );
        assert!(
            out_snr > raw_snr + 2.0,
            "{preset:?} did not improve speech-to-ambient SNR: {raw_snr:.1} -> {out_snr:.1}"
        );
    }
}
