//! One-click creator presets used by the «مبدع» panel. These are thin wrappers over existing
//! engine commands, grouped into a single undo step — no second command engine.
//!
//! Commands: `effects.voicePolish` (speech enhance → denoise → de-esser → compressor) and
//! `effects.audioFxPreset` (`podcast`, `clean`, `warm`, `radio`).

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use std::collections::BTreeMap;
use std::sync::Arc;

use filmcraft_project::{ClipId, Transcript, Word};
use filmcraft_time::Tick;

use crate::commands::{CommandSpec, NamedKeys, always, f64_p, has_seq, str_p};
use crate::{EngineError, Result, Session};

type Run = fn(&mut Session, &Value) -> Result<Value>;
type Enabled = fn(&Session) -> std::result::Result<(), String>;

fn spec(id: &'static str, label: &'static str, params: &'static str, enabled: Enabled, run: Run) -> CommandSpec {
    CommandSpec { id, label, menu: &[], shortcut: None, params, enabled, run, journal: true, named: NamedKeys::CLIPS }
}

fn query_spec(id: &'static str, label: &'static str, params: &'static str, run: Run) -> CommandSpec {
    CommandSpec { id, label, menu: &[], shortcut: None, params, enabled: always, run, journal: false, named: NamedKeys::NONE }
}

fn selected_or_named(s: &Session, p: &Value) -> Vec<ClipId> {
    crate::commands::clips_p(s, p)
}

fn apply_chain(s: &mut Session, clips: &[ClipId], effects: &[&str]) -> Result<Value> {
    if clips.is_empty() {
        return Err(EngineError::Other("select audio clips on the timeline first".into()));
    }
    let targets: Vec<Value> = clips.iter().map(|c| json!(c.0)).collect();
    let applied = s.edit_group("Creator Audio Preset", |session| {
        for effect in effects {
            session.execute("effects.apply", json!({"clips": targets, "effect": effect}))?;
        }
        Ok(effects.len())
    })?;
    Ok(json!({"clips": clips.len(), "applied": applied}))
}

fn voice_polish(s: &mut Session, p: &Value) -> Result<Value> {
    apply_chain(s, &selected_or_named(s, p), &["speech_enhance", "denoise", "deesser", "single_band_compressor"])
}

fn audio_fx_preset(s: &mut Session, p: &Value) -> Result<Value> {
    let preset = str_p(p, "preset").unwrap_or("clean");
    let effects: &[&str] = match preset {
        "podcast" => &["speech_enhance", "denoise", "single_band_compressor", "parametric_eq"],
        "warm" => &["simple_eq", "tube_compressor", "studio_reverb"],
        "radio" => &["speech_enhance", "single_band_compressor", "hard_limiter"],
        _ => &["denoise", "dehummer", "speech_enhance"],
    };
    apply_chain(s, &selected_or_named(s, p), effects)
}

/// Replace substrings in every caption of the active sequence in one undo step. This is the
/// deterministic fix for names the recogniser keeps getting wrong (e.g. شايمة → شيماء).
fn apply_caption_corrections(s: &mut Session, p: &Value) -> Result<Value> {
    let Some(pairs) = p.get("pairs").and_then(Value::as_array) else {
        return Err(crate::EngineError::Other("need `pairs`: [{\"from\": str, \"to\": str}]".into()));
    };
    let list: Vec<(String, String)> = pairs
        .iter()
        .filter_map(|v| {
            let from = v.get("from")?.as_str()?.to_string();
            let to = v.get("to")?.as_str().unwrap_or("").to_string();
            (!from.is_empty()).then_some((from, to))
        })
        .collect();
    let replaced = s.edit_sequence("Caption Corrections", |q, _, _| {
        let mut count = 0usize;
        for track in &mut q.caption_tracks {
            for caption in &mut track.captions {
                for (from, to) in &list {
                    if caption.text.contains(from) {
                        caption.text = caption.text.replace(from, to);
                        count += 1;
                    }
                }
            }
        }
        Ok(count)
    })?;
    Ok(json!({"replaced": replaced, "pairs": list.len()}))
}

/// Every distinct word in the active sequence's captions, most frequent first. The Creator panel
/// uses this to review what the recogniser produced before deciding what to correct.
fn list_caption_words(s: &mut Session, _: &Value) -> Result<Value> {
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for track in &seq.caption_tracks {
        for caption in &track.captions {
            for raw in caption.text.split_whitespace() {
                let word = raw.trim_matches(|c: char| !c.is_alphanumeric());
                if !word.is_empty() {
                    *counts.entry(word.to_string()).or_default() += 1;
                }
            }
        }
    }
    let mut out: Vec<Value> = counts.into_iter().map(|(word, count)| json!({"word": word, "count": count})).collect();
    out.sort_by(|a, b| {
        let ca = b["count"].as_u64().unwrap_or(0);
        let cb = a["count"].as_u64().unwrap_or(0);
        ca.cmp(&cb).then_with(|| a["word"].as_str().cmp(&b["word"].as_str()))
    });
    Ok(json!(out))
}

/// Turn ready-made captions into word-level timings: each caption's duration is split between its
/// words in proportion to their length. The result is a normal `Transcript`, so the existing Text
/// panel, `transcript.inspect` and text-based editing work on captions the user brought in.
fn align_caption_words(s: &mut Session, p: &Value) -> Result<Value> {
    let (item, language, words) = {
        let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
        let tid = crate::captions::track_param(s, p).ok_or_else(|| EngineError::Other("no caption track to align".into()))?;
        let track = seq.caption_track(tid).ok_or_else(|| EngineError::Other("no such caption track".into()))?;
        let item = p
            .get("item")
            .and_then(Value::as_u64)
            .map(filmcraft_project::ItemId)
            .or(s.state.source_item)
            .or_else(|| seq.audio_tracks.iter().find_map(|t| t.items.first().map(|c| c.item)))
            .ok_or_else(|| EngineError::Other("no target item — select a clip or pass `item`".into()))?;
        let mut words = Vec::new();
        for caption in &track.captions {
            let parts: Vec<String> =
                caption.text.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_string()).filter(|w| !w.is_empty()).collect();
            let total: usize = parts.iter().map(|w| w.chars().count()).sum();
            if total == 0 {
                continue;
            }
            let span = (caption.end().0 - caption.start.0).max(0) as f64;
            let mut used = 0usize;
            for part in parts {
                let from = caption.start.0 + ((span * used as f64 / total as f64) as i64);
                used += part.chars().count();
                let to = caption.start.0 + ((span * used as f64 / total as f64) as i64).max(1);
                let mut word = Word::new(part, Tick(from), Tick(to));
                word.confidence = 0.7; // proportional estimate, not acoustic recognition
                words.push(word);
            }
        }
        (item, track.language.clone(), words)
    };
    let count = words.len();
    s.edit("Align Captions", move |pr, _| {
        let mut transcript = Transcript { language, source: "caption-align".into(), ..Default::default() };
        transcript.words = words;
        transcript.normalize();
        pr.transcripts.insert(item, Arc::new(transcript));
        Ok(())
    })?;
    Ok(json!({"item": item.0, "words": count}))
}

/// Apply the built-in Motion effect to the selected video clips and animate `scale` across the
/// clip (100 → 115 % by default). Two keyframes via existing commands, folded into one undo step.
fn zoom_motion(s: &mut Session, p: &Value) -> Result<Value> {
    let clips = selected_or_named(s, p);
    if clips.is_empty() {
        return Err(EngineError::Other("select video clips on the timeline first".into()));
    }
    let amount = f64_p(p, "amount").unwrap_or(115.0).clamp(100.0, 300.0);
    let reverse = p.get("reverse").and_then(Value::as_bool).unwrap_or(false);
    let spans: Vec<(u64, i64, i64)> = {
        let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
        clips
            .iter()
            .filter_map(|clip| {
                let item = seq.find_item(*clip).map(|(_, item)| item.clone())?;
                Some((clip.0, item.start.0, item.duration.0))
            })
            .collect()
    };
    if spans.is_empty() {
        return Err(EngineError::Other("none of the selected clips is on the active timeline".into()));
    }
    let count = s.edit_group("Creator Zoom Motion", |session| {
        for (clip, start, duration) in &spans {
            session.execute("effects.apply", json!({"clips": [*clip], "effect": "motion"}))?;
            let (first, last) = if reverse { (amount, 100.0) } else { (100.0, amount) };
            session
                .execute("effects.setParam", json!({"clip": clip, "effect": "motion", "param": "scale", "value": first, "time": start, "keyframe": true}))?;
            session.execute(
                "effects.setParam",
                json!({"clip": clip, "effect": "motion", "param": "scale", "value": last, "time": start + duration, "keyframe": true}),
            )?;
        }
        Ok(spans.len())
    })?;
    Ok(json!({"clips": count, "amount": amount, "reverse": reverse}))
}

/// The podcast one-click flow: transcribe → remove pauses → create captions → polish the audio.
/// Existing commands inside one undo group, so the whole result reverts in a single Ctrl+Z.
fn podcast_studio(s: &mut Session, p: &Value) -> Result<Value> {
    let (items, audio_clips) = {
        let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
        let items: Vec<u64> = seq
            .audio_tracks
            .iter()
            .flat_map(|t| t.items.iter().filter(|c| c.enabled))
            .map(|c| c.item.0)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let clips: Vec<u64> = seq.audio_tracks.iter().flat_map(|t| t.items.iter().filter(|c| c.enabled)).map(|c| c.id.0).collect();
        (items, clips)
    };
    if items.is_empty() {
        return Err(EngineError::Other("the sequence has no enabled audio clips".into()));
    }
    let language = str_p(p, "language").unwrap_or("ar").to_string();
    let model = str_p(p, "model").unwrap_or("whisper-small").to_string();
    let summary = s.edit_group("Podcast Studio", |session| {
        let generated = session.execute("transcript.generate", json!({"items": items, "language": language, "model": model}))?;
        let pauses = session.execute("transcript.removePauses", json!({"minSeconds": 0.6, "keepSeconds": 0.15}))?;
        let captions = session.execute("transcript.createCaptions", json!({"maxChars": 32, "lines": 2}))?;
        let polish = session.execute("effects.voicePolish", json!({"clips": audio_clips}))?;
        Ok(json!({
            "transcribed": generated["items"].as_array().map(|a| a.len()).unwrap_or(0),
            "pauses_removed": pauses["removed"],
            "captions": captions["captions"],
            "audio_effects": polish["applied"],
        }))
    })?;
    Ok(summary)
}

/// Remove empty tracks and empty caption tracks from every sequence. Deliberately conservative:
/// it never deletes media, clips or markers — only containers with nothing in them. One undo step.
fn project_tidy(s: &mut Session, _: &Value) -> Result<Value> {
    let removed = s.edit("Project Tidy", |pr, _| {
        let sequences: Vec<_> = pr.sequences().map(|item| item.id).collect();
        let mut tracks = 0usize;
        let mut caption_tracks = 0usize;
        for id in sequences {
            let Some(seq) = pr.sequence_mut(id) else { continue };
            for tracks_mut in [&mut seq.video_tracks, &mut seq.audio_tracks] {
                if tracks_mut.len() > 1 {
                    let before = tracks_mut.len();
                    tracks_mut.retain(|t| !t.items.is_empty());
                    tracks += before - tracks_mut.len();
                }
            }
            let before = seq.caption_tracks.len();
            seq.caption_tracks.retain(|t| !t.captions.is_empty());
            caption_tracks += before - seq.caption_tracks.len();
        }
        Ok(json!({"tracks": tracks, "caption_tracks": caption_tracks}))
    })?;
    Ok(removed)
}

/// Insert an emoji/sticker as a graphic text clip at the playhead. Uses the existing graphics
/// command, so it inherits its undo step, timing and render path.
fn add_sticker(s: &mut Session, p: &Value) -> Result<Value> {
    let text = str_p(p, "text").ok_or_else(|| EngineError::Other("need `text`".into()))?;
    let seconds = f64_p(p, "seconds").unwrap_or(3.0);
    s.execute("graphics.newText", json!({"text": text, "size": 120, "seconds": seconds}))
}

/// Add a simple rectangle/ellipse overlay at the playhead — a lightweight "frame sketch".
fn add_shape(s: &mut Session, p: &Value) -> Result<Value> {
    let shape = str_p(p, "shape").unwrap_or("rectangle");
    let seconds = f64_p(p, "seconds").unwrap_or(3.0);
    s.execute("graphics.newShape", json!({"shape": shape, "size": [400, 200], "seconds": seconds}))
}

/// Lay the characters of a short string along an arc using existing graphic text layers. Each
/// character is one layer with a position and rotation; the whole result is one undo step.
fn curved_text(s: &mut Session, p: &Value) -> Result<Value> {
    let text = str_p(p, "text").filter(|t| !t.is_empty()).ok_or_else(|| EngineError::Other("need `text`".into()))?;
    let seconds = f64_p(p, "seconds").unwrap_or(4.0);
    let radius = f64_p(p, "radius").unwrap_or(260.0).max(40.0);
    let arc = f64_p(p, "arc").unwrap_or(120.0).clamp(10.0, 300.0);
    let size = f64_p(p, "size").unwrap_or(72.0).clamp(16.0, 300.0);
    let (frame_w, frame_h) = s.active_sequence().map(|q| (q.settings.width as f64, q.settings.height as f64)).ok_or(EngineError::NoSequence)?;
    let characters: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if characters.is_empty() {
        return Err(EngineError::Other("the text has no characters".into()));
    }
    let centre_x = frame_w / 2.0;
    let centre_y = frame_h / 2.0 + radius * 0.45;
    let count = characters.len();
    let made = s.edit_group("Curved Text", |session| {
        let mut made = 0usize;
        for (index, ch) in characters.iter().enumerate() {
            let theta = if count == 1 { 0.0 } else { -arc / 2.0 + arc * index as f64 / (count - 1) as f64 };
            let radians = theta.to_radians();
            let x = centre_x + radius * radians.sin();
            let y = centre_y - radius * radians.cos();
            let created = session.execute("graphics.newText", json!({"text": ch.to_string(), "size": size, "seconds": seconds, "position": [x, y]}))?;
            session.execute("graphics.set", json!({"clip": created["clip"], "layer": created["layer"], "props": {"rotation": theta, "align": "center"}}))?;
            made += 1;
        }
        Ok(made)
    })?;
    Ok(json!({"characters": made, "arc": arc, "radius": radius}))
}

/// A lightweight 3D-looking title: several offset darker text layers behind a bright front layer.
/// It is not a real 3D renderer — it is an extruded-stack effect built from existing text layers.
fn title_3d(s: &mut Session, p: &Value) -> Result<Value> {
    let text = str_p(p, "text").filter(|t| !t.is_empty()).ok_or_else(|| EngineError::Other("need `text`".into()))?;
    let seconds = f64_p(p, "seconds").unwrap_or(4.0);
    let size = f64_p(p, "size").unwrap_or(96.0);
    let depth = p.get("depth").and_then(Value::as_u64).unwrap_or(6).clamp(1, 20) as usize;
    let (w, h) = s.active_sequence().map(|q| (q.settings.width as f64, q.settings.height as f64)).ok_or(EngineError::NoSequence)?;
    let made = s.edit_group("3D Title", |session| {
        let mut made = 0usize;
        for i in 0..depth {
            let offset = i as f64 * 2.0;
            let created = session
                .execute("graphics.newText", json!({"text": text, "size": size, "seconds": seconds, "position": [w / 2.0 + offset, h / 2.0 + offset]}))?;
            let colour = if i + 1 == depth { "#ffffffff" } else { "#202028ff" };
            session.execute("graphics.set", json!({"clip": created["clip"], "layer": created["layer"], "props": {"fill_color": colour, "align": "center"}}))?;
            made += 1;
        }
        Ok(made)
    })?;
    Ok(json!({"layers": made, "depth": depth}))
}

/// A simple carousel: place media items back-to-back on a new video track and give each one a
/// gentle zoom. Built entirely from existing timeline/graphics commands in one undo step.
fn carousel(s: &mut Session, p: &Value) -> Result<Value> {
    let seconds = f64_p(p, "seconds").unwrap_or(3.0);
    let items: Vec<u64> = p.get("items").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_else(|| {
        s.project
            .items
            .iter()
            .filter(|(id, item)| matches!(item.kind, filmcraft_project::ItemKind::Media(_)) && s.project.source_size(**id).is_some())
            .take(8)
            .map(|(id, _)| id.0)
            .collect()
    });
    if items.is_empty() {
        return Err(EngineError::Other("no media items to build a carousel".into()));
    }
    let result = s.edit_group("Carousel", |session| {
        let placed = session.execute("timeline.place", json!({"items": items, "track": "new", "time": 0, "audio": false}))?;
        let clips: Vec<u64> = placed["clips"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
        let wanted = Tick::from_seconds_f64(seconds).0;
        for clip in &clips {
            let duration = session.active_sequence().and_then(|q| q.find_item(ClipId(*clip))).map(|(_, item)| item.duration.0).unwrap_or(wanted);
            let delta = wanted - duration;
            if delta != 0 {
                session.execute("timeline.trim", json!({"clip": clip, "edge": "out", "mode": "regular", "delta": delta}))?;
            }
            session.execute("creator.zoomMotion", json!({"clips": [*clip], "amount": 112.0}))?;
        }
        Ok(clips.len())
    })?;
    Ok(json!({"items": items.len(), "clips": result}))
}

const DEMUCS_SHA256: &str = "0cf9f378b3a736efacafe09b8c07aafbb3109568c274ffb7b963b540aa1978d2";

/// Download the Apache-2.0 Demucs ONNX weights on demand (304 MB), verified before writing.
fn download_separation_model(_: &mut Session, _: &Value) -> Result<Value> {
    let root = crate::autosave::default_data_dir().ok_or_else(|| EngineError::Other("no user data directory".into()))?;
    let dir = root.join("models").join("demucs-onnx");
    std::fs::create_dir_all(&dir).map_err(|e| EngineError::Other(format!("cannot create model dir: {e}")))?;
    let path = dir.join("model.onnx");
    let response = ureq::get("https://huggingface.co/jackjiangxinfa/demucs-onnx/resolve/main/model.onnx")
        .call()
        .map_err(|e| EngineError::Other(format!("download failed: {e}")))?;
    let bytes = response.into_body().read_to_vec().map_err(|e| EngineError::Other(format!("download read failed: {e}")))?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    if !digest.eq_ignore_ascii_case(DEMUCS_SHA256) {
        return Err(EngineError::Other(format!("checksum mismatch: got {digest}, expected {DEMUCS_SHA256}")));
    }
    std::fs::write(&path, &bytes).map_err(|e| EngineError::Other(format!("cannot write model: {e}")))?;
    Ok(json!({"id": "demucs-onnx", "path": path.to_string_lossy().to_string(), "bytes": bytes.len(), "sha256": digest}))
}

/// Split a media item into vocals and accompaniment WAV files, locally.
fn voice_split(s: &mut Session, p: &Value) -> Result<Value> {
    if !filmcraft_render::source_sep::available() {
        return Err(EngineError::Other("separation model not installed — run `creator.downloadSeparationModel` first".into()));
    }
    let item = p
        .get("item")
        .and_then(Value::as_u64)
        .map(filmcraft_project::ItemId)
        .or(s.state.project_selection.first().copied())
        .ok_or_else(|| EngineError::Other("select a media item or pass `item`".into()))?;
    let source = s.source(item).ok_or_else(|| EngineError::Other("no media source".into()))?;
    if !source.info().has_audio() {
        return Err(EngineError::Other("the item has no audio".into()));
    }
    let duration = source.info().duration.to_units_floor(48_000).max(0) as usize;
    let buffer = source.audio(0, duration, 48_000).map_err(|e| EngineError::Other(format!("audio decode failed: {e}")))?;
    let mut stereo = vec![0.0f32; duration * 2];
    let left = buffer.channels.first().map(Vec::as_slice).unwrap_or(&[]);
    let right = buffer.channels.get(1).map(Vec::as_slice).unwrap_or(left);
    for i in 0..duration {
        stereo[i * 2] = *left.get(i).unwrap_or(&0.0);
        stereo[i * 2 + 1] = *right.get(i).unwrap_or(&0.0);
    }
    let (vocals, accompaniment) = filmcraft_render::source_sep::split_vocals(&stereo).ok_or_else(|| EngineError::Other("source separation failed".into()))?;
    let dir = p.get("dir").and_then(Value::as_str).unwrap_or(".");
    let vocals_path = std::path::Path::new(dir).join("vocals.wav");
    let accompaniment_path = std::path::Path::new(dir).join("accompaniment.wav");
    filmcraft_render::source_sep::write_wav(&vocals_path, &vocals).map_err(|e| EngineError::Other(format!("cannot write vocals: {e}")))?;
    filmcraft_render::source_sep::write_wav(&accompaniment_path, &accompaniment).map_err(|e| EngineError::Other(format!("cannot write accompaniment: {e}")))?;
    Ok(
        json!({"item": item.0, "vocals": vocals_path.to_string_lossy().to_string(), "accompaniment": accompaniment_path.to_string_lossy().to_string(), "frames": duration}),
    )
}

/// Add a small ellipse mask on the selected clip and track it forward. FilmCraft already has a
/// real feature-point tracker (`masks.track`); this is a one-click entry point for it.
fn smart_tracker(s: &mut Session, p: &Value) -> Result<Value> {
    let clips = selected_or_named(s, p);
    let clip = *clips.first().ok_or_else(|| EngineError::Other("select a video clip on the timeline first".into()))?;
    let (w, h, time) = {
        let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
        let (_, item) = seq.find_item(clip).ok_or_else(|| EngineError::Other("clip not on the timeline".into()))?;
        (seq.settings.width as f64, seq.settings.height as f64, item.start.0)
    };
    let added = s.execute("effects.apply", json!({"clips": [clip.0], "effect": "opacity"}))?;
    let index = added["applied"][0]["index"].as_u64().unwrap_or(0);
    let mask = s.execute(
        "masks.add",
        json!({"clip": clip.0, "effect": index, "shape": "ellipse", "center": [w / 2.0, h / 2.0], "size": [w * 0.16, h * 0.16], "time": time}),
    )?;
    let mask_index = mask["mask"].as_u64().unwrap_or(0);
    let tracked =
        s.execute("masks.track", json!({"clip": clip.0, "effect": index, "mask": mask_index, "direction": "forward", "method": "positionScaleRotation"}))?;
    Ok(json!({"clip": clip.0, "mask": mask_index, "tracking": tracked}))
}

/// Apply the local segmentation effect to the selected video clips.
fn remove_background(s: &mut Session, p: &Value) -> Result<Value> {
    let threshold = f64_p(p, "threshold").unwrap_or(50.0);
    let feather = f64_p(p, "feather").unwrap_or(5.0);
    s.execute("effects.apply", json!({"effect": "background_remove", "threshold": threshold, "feather": feather}))
}

const HUMAN_MODEL_URL: &str = "https://huggingface.co/jellybox/u2net-human-seg/resolve/main/u2net-human-seg_320.onnx";
const HUMAN_MODEL_SHA256: &str = "01eb6a29a5c4d8edb30b56adad9bb3a2a0535338e480724a213e0acfd2d1c73c";

/// Download the person-specific segmentation model on demand. The app binary stays small: the
/// 168 MB weights live in the user data directory and are verified before they are written.
fn download_human_model(_: &mut Session, _: &Value) -> Result<Value> {
    let root = crate::autosave::default_data_dir().ok_or_else(|| EngineError::Other("no user data directory".into()))?;
    let dir = root.join("models").join("u2net-human-seg");
    std::fs::create_dir_all(&dir).map_err(|e| EngineError::Other(format!("cannot create model dir: {e}")))?;
    let path = dir.join("u2net-human-seg_320.onnx");
    let response = ureq::get(HUMAN_MODEL_URL).call().map_err(|e| EngineError::Other(format!("download failed: {e}")))?;
    let bytes = response.into_body().read_to_vec().map_err(|e| EngineError::Other(format!("download read failed: {e}")))?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    if !digest.eq_ignore_ascii_case(HUMAN_MODEL_SHA256) {
        return Err(EngineError::Other(format!("checksum mismatch: got {digest}, expected {HUMAN_MODEL_SHA256}")));
    }
    std::fs::write(&path, &bytes).map_err(|e| EngineError::Other(format!("cannot write model: {e}")))?;
    Ok(json!({"id": "u2net-human-seg", "path": path.to_string_lossy().to_string(), "bytes": bytes.len(), "sha256": digest}))
}

/// Select the model used by future renders. Must run before the first frame.
fn use_segmentation_model(_: &mut Session, p: &Value) -> Result<Value> {
    let kind = str_p(p, "model").unwrap_or("u2netp");
    if kind != "u2netp" && kind != "human" {
        return Err(EngineError::Other("model must be `u2netp` or `human`".into()));
    }
    filmcraft_render::segmentation::use_model(kind);
    Ok(json!({"model": filmcraft_render::segmentation::model_kind()}))
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        spec("effects.voicePolish", "Voice Polish", r#"{"clips":[id]?}"#, has_seq, voice_polish),
        spec("effects.audioFxPreset", "Audio FX Preset", r#"{"preset":"podcast|clean|warm|radio"?,"clips":[id]?}"#, has_seq, audio_fx_preset),
        spec("effects.audioFxPresets", "List Audio FX Presets", "{}", always, |_, _| Ok(json!(["podcast", "clean", "warm", "radio"]))),
        spec("captions.applyCorrections", "Apply Caption Corrections", r#"{"pairs":[{"from":str,"to":str}]}"#, has_seq, apply_caption_corrections),
        query_spec("captions.listWords", "List Caption Words", "{}", list_caption_words),
        spec("captions.alignWords", "Align Ready Captions to Words", r#"{"item":id?,"track":id|"C1"?}"#, has_seq, align_caption_words),
        spec("creator.zoomMotion", "Creator Zoom Motion", r#"{"clips":[id]?,"amount":100..300=115,"reverse":bool?}"#, has_seq, zoom_motion),
        spec("creator.podcastStudio", "Podcast Studio", r#"{"language":"ar"?,"model":"whisper-small"?}"#, has_seq, podcast_studio),
        spec("creator.projectTidy", "Project Tidy", "{}", always, project_tidy),
        spec("creator.addSticker", "Add Sticker", r#"{"text":str,"seconds":f64=3}"#, has_seq, add_sticker),
        spec("creator.addShape", "Add Frame Sketch", r#"{"shape":"rectangle|ellipse"?,"seconds":f64=3}"#, has_seq, add_shape),
        spec("creator.curvedText", "Curved Text", r#"{"text":str,"radius":f64=260,"arc":f64=120,"size":f64=72,"seconds":f64=4}"#, has_seq, curved_text),
        spec("creator.title3D", "3D Title", r#"{"text":str,"depth":n=6,"size":f64=96,"seconds":f64=4}"#, has_seq, title_3d),
        spec("creator.carousel", "Carousel", r#"{"items":[id]?,"seconds":f64=3}"#, has_seq, carousel),
        spec("creator.removeBackground", "Remove Background", r#"{"clips":[id]?,"threshold":f64=50,"feather":f64=5}"#, has_seq, remove_background),
        spec("creator.downloadSegmentationModel", "Download Person Model", "{}", always, download_human_model),
        spec("creator.useSegmentationModel", "Select Segmentation Model", r#"{"model":"u2netp|human"}"#, always, use_segmentation_model),
        spec("creator.smartTracker", "Smart Tracker", r#"{"clips":[id]?}"#, has_seq, smart_tracker),
        spec("creator.downloadSeparationModel", "Download Separation Model", "{}", always, download_separation_model),
        spec("creator.voiceSplit", "Voice Split", r#"{"item":id?,"dir":str?}"#, always, voice_split),
    ]
}
