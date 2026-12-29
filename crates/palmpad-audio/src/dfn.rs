//! Optional DeepFilterNet3 high-quality denoise engine (`feature = "dfn"`).
//!
//! Pure-Rust inference via `deep-filter-rt` (tract) at 48 kHz in 480-sample
//! hops with a 30 ms algorithmic delay. A local model directory under
//! `<data_dir>/models/DeepFilterNet3/` (or directly under `<data_dir>/models/`)
//! wins over the model embedded in the crate; any load failure leaves the
//! denoise stage on `nnnoiseless`.

use std::path::{Path, PathBuf};

use deep_filter_rt::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::Array2;

use crate::frame::{HOP_SAMPLES, SAMPLE_RATE};

/// Sub-directory under `<data_dir>/models/` holding `config.ini`, `enc.onnx`,
/// `erb_dec.onnx` and `df_dec.onnx`.
pub const MODEL_SUBDIR: &str = "DeepFilterNet3";

const MODEL_FILES: [&str; 4] = ["config.ini", "enc.onnx", "erb_dec.onnx", "df_dec.onnx"];
const ATTEN_LIM_DB: f32 = 100.0;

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

fn runtime_params(atten_lim_db: f32) -> RuntimeParams {
    RuntimeParams::default_with_ch(1).with_atten_lim(atten_lim_db)
}

pub struct DfnEngine {
    tract: DfTract,
    noisy: Array2<f32>,
    enhanced: Array2<f32>,
    df_params: DfParams,
}

impl DfnEngine {
    /// Load the DeepFilterNet3 model, preferring a local copy under
    /// `models_dir` and falling back to the embedded model.
    pub fn load(models_dir: Option<&Path>) -> Result<Self, String> {
        if let Some(dir) = models_dir.and_then(resolve_model_dir) {
            // A malformed or incompatible local model must not disable
            // high-quality denoise: fall back to the embedded model below.
            if let Ok(params) = DfParams::new(&dir) {
                if let Ok(engine) = Self::from_params(params) {
                    return Ok(engine);
                }
            }
        }
        Self::from_params(DfParams::default())
    }

    fn from_params(df_params: DfParams) -> Result<Self, String> {
        let tract = DfTract::new(df_params.clone(), &runtime_params(ATTEN_LIM_DB))
            .map_err(|error| format!("cannot initialise DeepFilterNet3: {error}"))?;
        if tract.sr != SAMPLE_RATE as usize || tract.hop_size != HOP_SAMPLES || tract.ch != 1 {
            return Err(format!(
                "unsupported DeepFilterNet3 model format (sr={}, hop={}, ch={})",
                tract.sr, tract.hop_size, tract.ch
            ));
        }
        Ok(Self {
            noisy: Array2::<f32>::zeros((1, HOP_SAMPLES)),
            enhanced: Array2::<f32>::zeros((1, HOP_SAMPLES)),
            tract,
            df_params,
        })
    }

    /// Algorithmic latency in samples (30 ms for DeepFilterNet3).
    pub fn delay_samples(&self) -> usize {
        self.tract.delay()
    }

    /// Process one 480-sample hop into `out`. The dry `input` is never
    /// modified and `out` is only written on success.
    pub fn process_hop(
        &mut self,
        input: &[f32; HOP_SAMPLES],
        out: &mut [f32; HOP_SAMPLES],
    ) -> Result<(), &'static str> {
        for (i, &sample) in input.iter().enumerate() {
            self.noisy[[0, i]] = if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            };
        }
        self.tract
            .process(self.noisy.view(), self.enhanced.view_mut())
            .map_err(|_| "DeepFilterNet3 inference failed")?;
        for (i, slot) in out.iter_mut().enumerate() {
            let value = self.enhanced[[0, i]];
            if !value.is_finite() {
                return Err("DeepFilterNet3 produced a non-finite sample");
            }
            *slot = value.clamp(-1.0, 1.0);
        }
        Ok(())
    }

    pub fn reset(&mut self) -> Result<(), String> {
        self.noisy.fill(0.0);
        self.enhanced.fill(0.0);
        let tract = DfTract::new(self.df_params.clone(), &runtime_params(ATTEN_LIM_DB))
            .map_err(|error| format!("cannot reset DeepFilterNet3: {error}"))?;
        self.tract = tract;
        Ok(())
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
}
