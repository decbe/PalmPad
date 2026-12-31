//! Optional DeepFilterNet3 high-quality denoise engine (`feature = "dfn"`).
//!
//! Pure-Rust inference via `deep-filter-rt` (tract) at 48 kHz in 480-sample
//! hops with a 30 ms algorithmic delay. Models are **not** bundled in the
//! production binary: they must exist under `<data_dir>/models/DeepFilterNet3/`
//! (or directly under `<data_dir>/models/`).

use std::fmt;
use std::path::{Path, PathBuf};

use deep_filter_rt::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::Array2;

use crate::debug::DfnModelSource;
use crate::frame::{HOP_SAMPLES, SAMPLE_RATE};

/// Sub-directory under `<data_dir>/models/` holding `config.ini`, `enc.onnx`,
/// `erb_dec.onnx` and `df_dec.onnx`.
pub const MODEL_SUBDIR: &str = "DeepFilterNet3";

/// Required files inside a DeepFilterNet3 model directory.
pub const MODEL_FILES: [&str; 4] = ["config.ini", "enc.onnx", "erb_dec.onnx", "df_dec.onnx"];
const DEFAULT_ATTEN_LIM_DB: f32 = 100.0;
const DEFAULT_PF_BETA: f32 = 0.0;
const DENORMAL_EPS: f32 = 1e-20;
const WARMUP_HOPS: usize = 3;

/// Structured failure returned when loading a local DeepFilterNet3 model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DfnLoadFailure {
    ModelMissing,
    Invalid(String),
}

impl fmt::Display for DfnLoadFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ModelMissing => f.write_str("尚未下载 DeepFilterNet3 模型文件"),
            Self::Invalid(msg) => f.write_str(msg),
        }
    }
}

/// Resolve the local model directory: `<models_dir>/DeepFilterNet3` or
/// `<models_dir>` itself when it directly contains the four model files.
pub fn resolve_model_dir(models_dir: &Path) -> Option<PathBuf> {
    let has_files = |dir: &Path| MODEL_FILES.iter().all(|name| dir.join(name).is_file());
    let nested = models_dir.join(MODEL_SUBDIR);
    if has_files(&nested) {
        return Some(nested);
    }
    if has_files(models_dir) {
        return Some(models_dir.to_path_buf());
    }
    None
}

fn sanitize_atten_lim_db(db: f32) -> f32 {
    if db.is_finite() {
        db.clamp(6.0, 100.0)
    } else {
        DEFAULT_ATTEN_LIM_DB
    }
}

fn sanitize_pf_beta(beta: f32) -> f32 {
    if beta.is_finite() {
        beta.clamp(0.0, 0.05)
    } else {
        DEFAULT_PF_BETA
    }
}

fn runtime_params(atten_lim_db: f32, pf_beta: f32) -> RuntimeParams {
    let mut rp = RuntimeParams::default_with_ch(1).with_atten_lim(atten_lim_db);
    if pf_beta > 0.0 {
        rp = rp.with_post_filter(pf_beta);
    }
    rp
}

#[inline]
fn flush_denormal(value: f32) -> f32 {
    if !value.is_finite() || value.abs() < DENORMAL_EPS {
        0.0
    } else {
        value.clamp(-1.0, 1.0)
    }
}

pub struct DfnEngine {
    tract: DfTract,
    /// Clean initialized session cloned on `reset()` so reset never recompiles
    /// the ONNX graphs under the DSP lock.
    template: DfTract,
    noisy: Array2<f32>,
    enhanced: Array2<f32>,
    source: DfnModelSource,
    atten_lim_db: f32,
    post_filter_beta: f32,
}

impl DfnEngine {
    /// Load DeepFilterNet3 exclusively from a local directory under `models_dir`.
    /// Production builds never touch `DfParams::default()` so the 8.2 MB model
    /// embedded inside `deep-filter-rt` is dead-code-eliminated by the linker.
    pub fn load(models_dir: Option<&Path>) -> Result<Self, DfnLoadFailure> {
        let dir = models_dir
            .and_then(resolve_model_dir)
            .ok_or(DfnLoadFailure::ModelMissing)?;
        let params = DfParams::new(&dir)
            .map_err(|error| DfnLoadFailure::Invalid(format!("无法读取模型文件：{error}")))?;
        Self::from_params(params, DfnModelSource::Local).map_err(DfnLoadFailure::Invalid)
    }

    #[cfg(test)]
    pub(crate) fn load_for_tests() -> Result<Self, String> {
        Self::from_params(DfParams::default(), DfnModelSource::Local)
    }

    fn from_params(df_params: DfParams, source: DfnModelSource) -> Result<Self, String> {
        let mut tract = DfTract::new(
            df_params,
            &runtime_params(DEFAULT_ATTEN_LIM_DB, DEFAULT_PF_BETA),
        )
        .map_err(|error| format!("cannot initialise DeepFilterNet3: {error}"))?;
        if tract.sr != SAMPLE_RATE as usize || tract.hop_size != HOP_SAMPLES || tract.ch != 1 {
            return Err(format!(
                "unsupported DeepFilterNet3 model format (sr={}, hop={}, ch={})",
                tract.sr, tract.hop_size, tract.ch
            ));
        }
        // Snapshot the clean state before warming up, then run a few silent
        // hops off the audio thread to prime internal caches/planners.
        let template = tract.clone();
        let noisy = Array2::<f32>::zeros((1, HOP_SAMPLES));
        let mut enhanced = Array2::<f32>::zeros((1, HOP_SAMPLES));
        for _ in 0..WARMUP_HOPS {
            let _ = tract.process(noisy.view(), enhanced.view_mut());
        }
        tract = template.clone();
        enhanced.fill(0.0);
        Ok(Self {
            tract,
            template,
            noisy,
            enhanced,
            source,
            atten_lim_db: DEFAULT_ATTEN_LIM_DB,
            post_filter_beta: DEFAULT_PF_BETA,
        })
    }

    pub fn source(&self) -> DfnModelSource {
        self.source
    }

    /// Algorithmic latency in samples (30 ms for DeepFilterNet3).
    pub fn delay_samples(&self) -> usize {
        self.tract.delay()
    }

    pub fn attenuates(&self) -> bool {
        self.tract.attenuates()
    }

    /// Update native attenuation limit and post-filter beta in place without
    /// allocating or rebuilding the inference graph.
    pub fn set_runtime_params(&mut self, atten_lim_db: f32, post_filter_beta: f32) {
        let atten = sanitize_atten_lim_db(atten_lim_db);
        let beta = sanitize_pf_beta(post_filter_beta);
        if (atten - self.atten_lim_db).abs() > 1e-4 {
            self.tract.set_atten_lim(atten);
            self.atten_lim_db = atten;
        }
        if (beta - self.post_filter_beta).abs() > 1e-6 {
            self.tract.set_pf_beta(beta);
            self.post_filter_beta = beta;
        }
    }

    /// Process one 480-sample hop into `out`, returning the model's local SNR
    /// estimate (`lsnr`, in dB). The dry `input` is never modified and `out` is
    /// only written on success.
    pub fn process_hop(
        &mut self,
        input: &[f32; HOP_SAMPLES],
        out: &mut [f32; HOP_SAMPLES],
    ) -> Result<f32, &'static str> {
        for (i, &sample) in input.iter().enumerate() {
            self.noisy[[0, i]] = flush_denormal(sample);
        }
        let lsnr = self
            .tract
            .process(self.noisy.view(), self.enhanced.view_mut())
            .map_err(|_| "DeepFilterNet3 inference failed")?;
        for (i, slot) in out.iter_mut().enumerate() {
            let value = self.enhanced[[0, i]];
            if !value.is_finite() {
                return Err("DeepFilterNet3 produced a non-finite sample");
            }
            *slot = flush_denormal(value);
        }
        Ok(lsnr)
    }

    /// Cheaply restore clean inference state by cloning the cached template.
    pub fn reset(&mut self) {
        self.noisy.fill(0.0);
        self.enhanced.fill(0.0);
        self.tract = self.template.clone();
        self.tract.set_atten_lim(self.atten_lim_db);
        self.tract.set_pf_beta(self.post_filter_beta);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "palmpad-dfn-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_model_files(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        for name in MODEL_FILES {
            fs::write(dir.join(name), b"x").unwrap();
        }
    }

    fn speech_hop(hop: usize) -> [f32; HOP_SAMPLES] {
        std::array::from_fn(|i| {
            let t = (hop * HOP_SAMPLES + i) as f32 / SAMPLE_RATE as f32;
            0.22 * (2.0 * std::f32::consts::PI * 190.0 * t).sin()
                + 0.12 * (2.0 * std::f32::consts::PI * 380.0 * t).sin()
                + 0.06 * (2.0 * std::f32::consts::PI * 570.0 * t).sin()
        })
    }

    #[test]
    fn load_requires_valid_local_model() {
        assert!(matches!(
            DfnEngine::load(None),
            Err(DfnLoadFailure::ModelMissing)
        ));
        let empty = scratch_dir("empty");
        assert!(matches!(
            DfnEngine::load(Some(&empty)),
            Err(DfnLoadFailure::ModelMissing)
        ));
        let _ = fs::remove_dir_all(&empty);

        let corrupt = scratch_dir("corrupt");
        write_model_files(&corrupt.join(MODEL_SUBDIR));
        assert!(matches!(
            DfnEngine::load(Some(&corrupt)),
            Err(DfnLoadFailure::Invalid(_))
        ));
        let _ = fs::remove_dir_all(&corrupt);
    }

    #[test]
    fn local_model_dir_prefers_nested_then_direct() {
        let root = scratch_dir("models");
        assert_eq!(resolve_model_dir(&root), None);

        // Files directly under `<models>` are accepted.
        write_model_files(&root);
        assert_eq!(resolve_model_dir(&root), Some(root.clone()));

        // A nested `DeepFilterNet3/` directory wins.
        let nested = root.join(MODEL_SUBDIR);
        write_model_files(&nested);
        assert_eq!(resolve_model_dir(&root), Some(nested));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn incomplete_model_dir_is_ignored() {
        let root = scratch_dir("incomplete");
        let nested = root.join(MODEL_SUBDIR);
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("config.ini"), b"x").unwrap();
        assert_eq!(resolve_model_dir(&root), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn template_clone_reset_is_isolated_and_deterministic() {
        let mut engine = DfnEngine::load_for_tests().expect("test DeepFilterNet3");
        assert_eq!(engine.source(), DfnModelSource::Local);
        let mut first = Vec::new();
        let mut out = [0.0f32; HOP_SAMPLES];
        for hop in 0..10 {
            let input = speech_hop(hop);
            engine.process_hop(&input, &mut out).unwrap();
            first.push(out);
        }

        // Dirty the active session with loud pseudo-noise, then reset via clone.
        engine.reset();
        let mut seed = 0xdead_beef_u64;
        for _ in 0..5 {
            let noise: [f32; HOP_SAMPLES] = std::array::from_fn(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                0.8 * (((seed % 2000) as f32 / 1000.0) - 1.0)
            });
            engine.process_hop(&noise, &mut out).unwrap();
        }
        engine.reset();

        for (hop, expected) in first.iter().enumerate() {
            let input = speech_hop(hop);
            engine.process_hop(&input, &mut out).unwrap();
            for (i, (&got, &want)) in out.iter().zip(expected.iter()).enumerate() {
                assert!(
                    (got - want).abs() < 1e-6,
                    "hop {hop} sample {i} diverged after reset: got={got} want={want}"
                );
            }
        }
    }

    #[test]
    fn process_hop_returns_finite_lsnr_and_hot_updates_runtime_params() {
        let mut engine = DfnEngine::load_for_tests().expect("test DeepFilterNet3");
        let mut out = [0.0f32; HOP_SAMPLES];
        let silence = [0.0f32; HOP_SAMPLES];
        let mut silence_lsnr = 0.0f32;
        for _ in 0..10 {
            silence_lsnr = engine.process_hop(&silence, &mut out).unwrap();
        }
        assert!(silence_lsnr.is_finite());

        // Compare unlimited attenuation vs limited attenuation + post-filter on noisy speech.
        let mut seed = 0x1234_5678u64;
        let noisy_hops: Vec<[f32; HOP_SAMPLES]> = (0..12)
            .map(|hop| {
                let s = speech_hop(hop);
                std::array::from_fn(|i| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let n = 0.12 * (((seed % 2000) as f32 / 1000.0) - 1.0);
                    (s[i] + n).clamp(-1.0, 1.0)
                })
            })
            .collect();

        engine.reset();
        engine.set_runtime_params(100.0, 0.0);
        let mut full_out = Vec::new();
        let mut speech_lsnr = -100.0f32;
        for hop in &noisy_hops {
            let lsnr = engine.process_hop(hop, &mut out).unwrap();
            assert!(lsnr.is_finite());
            speech_lsnr = speech_lsnr.max(lsnr);
            full_out.push(out);
        }
        assert!(
            speech_lsnr > silence_lsnr,
            "speech lsnr ({speech_lsnr:.2}) should exceed silence lsnr ({silence_lsnr:.2})"
        );

        engine.reset();
        engine.set_runtime_params(18.0, 0.02);
        let mut diff_energy = 0.0f64;
        for (idx, hop) in noisy_hops.iter().enumerate() {
            let lsnr = engine.process_hop(hop, &mut out).unwrap();
            assert!(lsnr.is_finite());
            assert!(out.iter().all(|s| s.is_finite()));
            for (&a, &b) in out.iter().zip(full_out[idx].iter()) {
                diff_energy += ((a - b) as f64).powi(2);
            }
        }
        assert!(
            diff_energy > 1e-4,
            "runtime atten_lim/post_filter update had no effect"
        );
    }
}
