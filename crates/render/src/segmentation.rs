//! Local CPU foreground segmentation for the background-removal effect.
//!
//! The bundled U2Netp ONNX weights (Apache-2.0, see the attribution sidecar) are loaded once from
//! memory and run through tract-onnx. No network access and no external runtime: the effect works
//! in headless exports as well as in the UI.

use std::io::Cursor;
use std::sync::OnceLock;

use filmcraft_color::linear_to_srgb;
use tract_onnx::prelude::*;

use crate::image::Image;

type Model = TypedRunnableModel<TypedModel>;

const MODEL_BYTES: &[u8] = include_bytes!("../../../assets/models/u2netp.onnx");
const SIZE: usize = 320;

fn model() -> Option<&'static Model> {
    static MODEL: OnceLock<Option<Model>> = OnceLock::new();
    MODEL
        .get_or_init(|| {
            let mut cursor = Cursor::new(MODEL_BYTES);
            let inferred = tract_onnx::onnx().model_for_read(&mut cursor).ok()?;
            let shaped = inferred.with_input_fact(0, InferenceFact::dt_shape(f32::datum_type(), tvec!(1, 3, SIZE, SIZE))).ok()?;
            shaped.into_optimized().ok()?.into_runnable().ok()
        })
        .as_ref()
}

/// Whether the bundled model loaded successfully (for UI status and tests).
pub fn available() -> bool {
    model().is_some()
}

/// Replace the alpha of `img` with the model's foreground mask. `threshold` and `feather` are
/// 0..1. Premultiplied linear-light RGBA is kept consistent: colour and alpha are both scaled by
/// the same mask value.
pub fn remove_background(img: &mut Image, threshold: f32, feather: f32) -> bool {
    let Some(model) = model() else { return false };
    if img.w == 0 || img.h == 0 {
        return true;
    }
    let input = tract_ndarray::Array4::<f32>::from_shape_fn([1, 3, SIZE, SIZE], |(_, c, y, x)| {
        let sx = (x as f32 + 0.5) * img.w as f32 / SIZE as f32;
        let sy = (y as f32 + 0.5) * img.h as f32 / SIZE as f32;
        let px = (sx.floor() as usize).min(img.w - 1) + (sy.floor() as usize).min(img.h - 1) * img.w;
        let i = px * 4;
        let a = img.px[i + 3];
        let linear = if a > 1e-5 { (img.px[i + c] / a).clamp(0.0, 1.0) } else { 0.0 };
        linear_to_srgb(linear)
    });
    let tensor: Tensor = input.into();
    let outputs = match model.run(tvec!(tensor.into())) {
        Ok(outputs) => outputs,
        Err(_) => return false,
    };
    let Ok(mask) = outputs[0].to_array_view::<f32>() else { return false };
    let lo = (threshold - feather).max(0.0);
    let hi = (threshold + feather).min(1.0).max(lo + 1e-4);
    for y in 0..img.h {
        for x in 0..img.w {
            let my = ((y as f32 + 0.5) * SIZE as f32 / img.h as f32).floor() as usize;
            let mx = ((x as f32 + 0.5) * SIZE as f32 / img.w as f32).floor() as usize;
            let raw = mask[[0, 0, my.min(SIZE - 1), mx.min(SIZE - 1)]];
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
