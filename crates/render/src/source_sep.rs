//! Local source separation with the Apache-2.0 Demucs ONNX model (download on demand).
//!
//! Input: stereo 48 kHz f32. Output: vocals and accompaniment as interleaved stereo f32.
//! The model runs through ONNX Runtime on CPU — no cloud service, no mandatory bundled weights.

use std::sync::{Mutex, OnceLock};

use ort::inputs;
use ort::session::Session;
use ort::value::Tensor;

const CHUNK: usize = 343_980;
const SR: u32 = 48_000;

fn model_path() -> Option<std::path::PathBuf> {
    if let Ok(p) = std::env::var("FILMCRAFT_DEMUCS_PATH") {
        return Some(std::path::PathBuf::from(p));
    }
    let root = std::env::var("APPDATA").ok()?;
    Some(std::path::Path::new(&root).join("FilmCraft").join("models").join("demucs-onnx").join("model.onnx"))
}

fn session() -> Option<&'static Mutex<Session>> {
    static SESSION: OnceLock<Option<Mutex<Session>>> = OnceLock::new();
    SESSION
        .get_or_init(|| {
            let bytes = std::fs::read(model_path()?).ok()?;
            let env = ort::init().build().ok()?;
            let mut builder = Session::builder(&env).ok()?;
            builder.commit_from_memory(&bytes).ok().map(Mutex::new)
        })
        .as_ref()
}

/// Whether the separation model is installed and loadable.
pub fn available() -> bool {
    session().is_some()
}

/// Split interleaved stereo 48 kHz audio into vocals and accompaniment.
pub fn split_vocals(audio: &[f32]) -> Option<(Vec<f32>, Vec<f32>)> {
    let session = session()?;
    let mut session = session.lock().ok()?;
    let frames = audio.len() / 2;
    if frames == 0 {
        return Some((Vec::new(), Vec::new()));
    }
    let mut vocals = vec![0.0f32; audio.len()];
    let mut accompaniment = vec![0.0f32; audio.len()];
    let mut offset = 0usize;
    while offset < frames {
        let take = CHUNK.min(frames - offset);
        let mut input = vec![0.0f32; 2 * CHUNK];
        for i in 0..take {
            input[i] = audio[(offset + i) * 2];
            input[CHUNK + i] = audio[(offset + i) * 2 + 1];
        }
        let tensor = Tensor::from_array(([1usize, 2, CHUNK], input.into_boxed_slice())).ok()?;
        let outputs = session.run(inputs![tensor]).ok()?;
        let (_, stems) = outputs[0].try_extract_tensor::<f32>().ok()?;
        let stem_len = stems.len() / 4;
        if stem_len < CHUNK {
            return None;
        }
        for i in 0..take {
            // Demucs outputs: drums, bass, other, vocals.
            let voice_l = stems[3 * stem_len + i];
            let voice_r = stems[3 * stem_len + CHUNK + i];
            let acc_l = stems[i] + stems[stem_len + i] + stems[2 * stem_len + i];
            let acc_r = stems[CHUNK + i] + stems[stem_len + CHUNK + i] + stems[2 * stem_len + CHUNK + i];
            vocals[(offset + i) * 2] = voice_l;
            vocals[(offset + i) * 2 + 1] = voice_r;
            accompaniment[(offset + i) * 2] = acc_l;
            accompaniment[(offset + i) * 2 + 1] = acc_r;
        }
        offset += take;
    }
    Some((vocals, accompaniment))
}

/// Write a 16-bit PCM WAV file from interleaved stereo f32.
pub fn write_wav(path: &std::path::Path, audio: &[f32]) -> std::io::Result<()> {
    let frames = audio.len() / 2;
    let data_len = (frames * 4) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&SR.to_le_bytes());
    out.extend_from_slice(&(SR * 4).to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in audio {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    std::fs::write(path, out)
}

/// Export the model's input size (useful for tests and UI hints).
pub const MODEL_CHUNK_FRAMES: usize = CHUNK;
