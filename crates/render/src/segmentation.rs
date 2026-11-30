//! Local CPU foreground segmentation for the background-removal effect.
//!
//! Uses ONNX Runtime (via `ort`) with the bundled U2Netp weights (Apache-2.0) or the optional
//! person-specific model downloaded on demand. No network access at inference time.

use std::sync::{Mutex, OnceLock};

use filmcraft_color::linear_to_srgb;
use ort::environment::Environment;
use ort::inputs;
use ort::session::Session;
use ort::value::Tensor;

use crate::image::Image;

const MODEL_BYTES: &[u8] = include_bytes!("../../../assets/models/u2netp.onnx");
const SIZE: usize = 320;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    Saliency,
    Human,
}

static CHOICE: OnceLock<Choice> = OnceLock::new();

/// Choose the person-specific model, downloaded on demand into the user data directory. Must be
/// called before the first frame is rendered. The bundled 4.5 MB model stays the light default.
pub fn use_model(kind: &str) {
    let choice = if kind == "human" { Choice::Human } else { Choice::Saliency };
    let _ = CHOICE.set(choice);
}

/// Which model is currently selected ("human" or "u2netp").
pub fn model_kind() -> &'static str {
    if *CHOICE.get_or_init(|| Choice::Saliency) == Choice::Human { "human" } else { "u2netp" }
}

fn human_model_path() -> Option<std::path::PathBuf> {
    if let Ok(p) = std::env::var("FILMCRAFT_HUMAN_SEG_PATH") {
        return Some(std::path::PathBuf::from(p));
    }
    let root = std::env::var("APPDATA").ok()?;
    Some(std::path::Path::new(&root).join("FilmCraft").join("models").join("u2net-human-seg").join("u2net-human-seg_320.onnx"))
}

fn shared_env() -> Option<&'static Environment> {
    static ENV: OnceLock<Option<Environment>> = OnceLock::new();
    ENV.get_or_init(|| ort::init().build().map_err(|e| eprintln!("SEG env failed: {e}")).ok()).as_ref()
}

fn build_session(bytes: &[u8]) -> Option<Session> {
    let env = shared_env()?;
    let mut builder = Session::builder(env).map_err(|e| eprintln!("SEG builder failed: {e}")).ok()?;
    builder.commit_from_memory(bytes).map_err(|e| eprintln!("SEG session failed: {e}")).ok()
}

fn sessions() -> &'static (Option<Mutex<Session>>, Option<Mutex<Session>>) {
    static SESSIONS: OnceLock<(Option<Mutex<Session>>, Option<Mutex<Session>>)> = OnceLock::new();
    SESSIONS.get_or_init(|| {
        let saliency = build_session(MODEL_BYTES).map(Mutex::new);
        let human = human_model_path().and_then(|p| std::fs::read(p).ok()).and_then(|bytes| build_session(&bytes)).map(Mutex::new);
        (saliency, human)
    })
}

/// Whether the selected model is usable (for UI status and tests).
pub fn available() -> bool {
    let (saliency, human) = sessions();
    if *CHOICE.get_or_init(|| Choice::Saliency) == Choice::Human { human.is_some() } else { saliency.is_some() }
}

/// Replace the alpha of `img` with the model's foreground mask. `threshold` and `feather` are
/// 0..1. Premultiplied linear-light RGBA stays consistent: colour and alpha are scaled together.
pub fn remove_background(img: &mut Image, threshold: f32, feather: f32) -> bool {
    let (saliency, human) = sessions();
    let wanted_human = *CHOICE.get_or_init(|| Choice::Saliency) == Choice::Human;
    let session = if wanted_human && human.is_some() { human.as_ref() } else { saliency.as_ref() };
    let Some(session) = session else { return false };
    if img.w == 0 || img.h == 0 {
        return true;
    }
    let Ok(mut session) = session.lock() else { return false };

    // rembg normalizes to [-1, 1] before inference.
    let mut data = Vec::with_capacity(SIZE * SIZE * 3);
    for _ in 0..3 {
        for y in 0..SIZE {
            for x in 0..SIZE {
                let sx = (x as f32 + 0.5) * img.w as f32 / SIZE as f32;
                let sy = (y as f32 + 0.5) * img.h as f32 / SIZE as f32;
                let px = (sx.floor() as usize).min(img.w - 1) + (sy.floor() as usize).min(img.h - 1) * img.w;
                let i = px * 4;
                let c = data.len() / (SIZE * SIZE) % 3;
                let a = img.px[i + 3];
                let linear = if a > 1e-5 { (img.px[i + c] / a).clamp(0.0, 1.0) } else { 0.0 };
                data.push(linear_to_srgb(linear) * 2.0 - 1.0);
            }
        }
    }
    let Some(tensor) = Tensor::from_array(([1usize, 3, SIZE, SIZE], data.into_boxed_slice())).ok() else { return false };
    let Some(outputs) = session.run(inputs![tensor]).ok() else { return false };
    let Some((shape, mask)) = outputs[0].try_extract_tensor::<f32>().ok() else { return false };
    let min = mask.iter().copied().fold(f32::INFINITY, f32::min);
    let max = mask.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let needs_sigmoid = min < 0.0 || max > 1.0;
    // Some exports emit uncalibrated probabilities (max ~0.15). Normalize so the user threshold
    // stays meaningful across both models.
    let normalise = max > 1e-4 && max < 0.5;
    let (mh, mw) = if shape.len() >= 4 { (shape[shape.len() - 2] as usize, shape[shape.len() - 1] as usize) } else { (SIZE, SIZE) };
    // The person model's probabilities are much smaller than U2Netp's; scale the user threshold so
    // the same UI value keeps working when switching models.
    let threshold = if normalise { threshold * 0.2 } else { threshold };
    let lo = (threshold - feather).max(0.0);
    let hi = (threshold + feather).min(1.0).max(lo + 1e-4);
    for y in 0..img.h {
        for x in 0..img.w {
            let my = ((y as f32 + 0.5) * mh as f32 / img.h as f32).floor() as usize;
            let mx = ((x as f32 + 0.5) * mw as f32 / img.w as f32).floor() as usize;
            let mut raw = mask[my.min(mh - 1) * mw + mx.min(mw - 1)];
            if needs_sigmoid {
                raw = 1.0 / (1.0 + (-raw).exp());
            }
            if normalise {
                raw /= max;
            }
            let t = ((raw - lo) / (hi - lo)).clamp(0.0, 1.0);
            let alpha = t * t * (3.0 - 2.0 * t);
            let i = (y * img.w + x) * 4;
            img.px[i] *= alpha;
            img.px[i + 1] *= alpha;
            img.px[i + 2] *= alpha;
            img.px[i + 3] *= alpha;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_runs_on_a_solid_frame() {
        let mut img = Image::filled(320, 320, [0.8, 0.4, 0.2, 1.0]);
        assert!(remove_background(&mut img, 0.5, 0.05), "the segmentation model must load and run");
    }
}
