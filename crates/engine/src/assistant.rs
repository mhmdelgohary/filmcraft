//! Local AI assistant (P3): understand a short Arabic/English editing request, describe a plan of
//! *existing* engine commands, preview it, then execute it in one undo transaction.
//!
//! This is a deterministic local interpreter (`filmcraft-local-rules`), not a generative LLM: it
//! needs no download, no internet and no subscription. Unknown requests are reported as unsupported
//! instead of being guessed at. Every step goes through `Session::execute` — the same path as the
//! UI, CLI, control channel and MCP — so there is no second command engine.

use serde_json::{Value, json};

use crate::commands::{CommandSpec, NamedKeys, always, str_p};
use crate::{EngineError, Result, Session};

type Run = fn(&mut Session, &Value) -> Result<Value>;

fn spec(id: &'static str, label: &'static str, params: &'static str, run: Run) -> CommandSpec {
    CommandSpec { id, label, menu: &[], shortcut: None, params, enabled: always, run, journal: false, named: NamedKeys::NONE }
}

/// Normalize Arabic so the same intent matches regardless of diacritics or alef/ya spelling.
fn normalize(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        let c = match ch {
            'أ' | 'إ' | 'آ' => 'ا',
            'ى' => 'ي',
            'ة' => 'ه',
            'ـ' => continue,
            c if ('\u{064B}'..='\u{0652}').contains(&c) => continue,
            c => c,
        };
        for low in c.to_lowercase() {
            out.push(low);
        }
    }
    out
}

fn has(text: &str, patterns: &[&str]) -> bool {
    patterns.iter().any(|p| text.contains(p))
}

#[derive(Clone)]
struct Step {
    id: &'static str,
    params: Value,
    label: String,
}

struct Plan {
    supported: bool,
    summary: String,
    steps: Vec<Step>,
}

fn plan_for(request: &str, s: &Session) -> Plan {
    let text = normalize(request);
    let has_transcript = !s.project.transcripts.is_empty();
    let mut steps = Vec::new();
    let mut summary = Vec::new();

    if has(&text, &["سكت", "صمت", "وقف", "silence", "pause"]) {
        if !has_transcript {
            steps.push(Step {
                id: "transcript.generate", params: json!({"language": "ar", "model": "whisper-small"}), label: "استخراج النص العربي".into()
            });
        }
        steps.push(Step { id: "transcript.removePauses", params: json!({"minSeconds": 0.6, "keepSeconds": 0.15}), label: "حذف السكتات".into() });
        summary.push("حذف السكتات");
    }

    if has(&text, &["كابشن", "كابتشن", "ترجم", "نص الفيديو", "caption", "subtitle"]) {
        if !has_transcript {
            steps.push(Step {
                id: "transcript.generate", params: json!({"language": "ar", "model": "whisper-small"}), label: "استخراج النص العربي".into()
            });
        }
        steps.push(Step { id: "transcript.createCaptions", params: json!({"maxChars": 32, "lines": 2}), label: "إنشاء كابشن عربي".into() });
        summary.push("كابشن عربي");
    }

    if has(&text, &["تحسين الصوت", "تنظيف الصوت", "voice polish", "صوت"]) && !has(&text, &["فصل الصوت"]) {
        steps.push(Step { id: "effects.voicePolish", params: json!({}), label: "تحسين الصوت".into() });
        summary.push("تحسين الصوت");
    }

    if has(&text, &["زووم", "تكبير", "zoom"]) {
        steps.push(Step { id: "creator.zoomMotion", params: json!({"amount": 115.0}), label: "حركة زووم".into() });
        summary.push("زووم");
    }

    if has(&text, &["سرعة", "speed", "تسريع"]) {
        let speed = if has(&text, &["2", "مرتين", "سريع"]) {
            200.0
        } else if has(&text, &["0.5", "نص", "بطيء"]) {
            50.0
        } else {
            150.0
        };
        steps.push(Step { id: "clip.speedDuration", params: json!({"speed": speed}), label: format!("سرعة {speed}%") });
        summary.push("تغيير السرعة");
    }

    if has(&text, &["نظم", "ترتيب", "tidy", "تنظيم"]) {
        steps.push(Step { id: "creator.projectTidy", params: json!({}), label: "تنظيم المشروع".into() });
        summary.push("تنظيم المشروع");
    }

    if has(&text, &["بودكاست", "podcast"]) {
        steps.push(Step { id: "creator.podcastStudio", params: json!({"language": "ar", "model": "whisper-small"}), label: "Podcast Studio".into() });
        summary.push("Podcast Studio");
    }

    if steps.is_empty() {
        Plan {
            supported: false,
            summary: "مش قادر أفهم الطلب ده — جرّب: شيل السكتات / اعمل كابشن عربي / حسّن الصوت / حركة زووم / غيّر السرعة / نظّم المشروع / بودكاست".into(),
            steps: Vec::new(),
        }
    } else {
        Plan { supported: true, summary: format!("هعمل: {}", summary.join(" + ")), steps }
    }
}

fn plan_json(plan: &Plan) -> Value {
    json!({
        "model": "filmcraft-local-rules",
        "supported": plan.supported,
        "summary": plan.summary,
        "steps": plan.steps.iter().map(|s| json!({"id": s.id, "params": s.params, "label": s.label})).collect::<Vec<_>>(),
    })
}

/// What the assistant can actually see: the open project, the active sequence, the current
/// selection, the playhead and the clips/layers at those times. Read-only — no command runs here.
fn context(s: &mut Session, _: &Value) -> Result<Value> {
    let state = &s.state;
    let active = state.active_sequence;
    let sequence = active.and_then(|id| s.project.sequence(id));
    let selection: Vec<u64> = state.selection.iter().map(|c| c.0).collect();
    let (sequence_id, sequence_name, clips, captions) = if let Some((id, seq)) = active.zip(sequence) {
        let item_name = s.project.item(id).map(|i| i.name.clone()).unwrap_or_default();
        let mut all: Vec<Value> = Vec::new();
        for (kind, tracks) in [("video", &seq.video_tracks), ("audio", &seq.audio_tracks)] {
            for (index, track) in tracks.iter().enumerate() {
                for clip in &track.items {
                    all.push(json!({
                        "id": clip.id.0,
                        "item": clip.item.0,
                        "name": clip.name,
                        "kind": kind,
                        "track": index,
                        "start": clip.start.0,
                        "duration": clip.duration.0,
                        "selected": state.selection.contains(&clip.id),
                    }));
                }
            }
        }
        let captions: Vec<Value> =
            seq.caption_tracks.iter().map(|t| json!({"id": t.id.0, "name": t.name, "language": t.language, "captions": t.captions.len()})).collect();
        (Some(id.0), item_name, all, captions)
    } else {
        (None, String::new(), Vec::new(), Vec::new())
    };
    Ok(json!({
        "project": s.path.clone().unwrap_or_default(),
        "sequence": sequence_id,
        "sequenceName": sequence_name,
        "playhead": state.playheads.get(&active.unwrap_or_default()).map(|t| t.0).unwrap_or(0),
        "selection": selection,
        "clips": clips,
        "captionTracks": captions,
        "transcripts": s.project.transcripts.len(),
        "model": "filmcraft-local-rules",
    }))
}

/// Local model/runtime inventory. Whisper weights are reported from the verified model directory;
/// the rule engine is always present and needs no download.
fn models(_: &mut Session, _: &Value) -> Result<Value> {
    let dir = crate::transcript::models_dir();
    let installed =
        |id: &str| dir.as_ref().and_then(|d| filmcraft_speech::models::find(id).map(|m| filmcraft_speech::models::installed(d, m))).unwrap_or(false);
    Ok(json!({
        "default": "filmcraft-local-rules",
        "models": [
            {"id": "filmcraft-local-rules", "kind": "rules", "installed": true, "download": false},
            {"id": "whisper-base", "kind": "speech", "installed": installed("whisper-base")},
            {"id": "whisper-small", "kind": "speech", "installed": installed("whisper-small")},
        ]
    }))
}

fn preview(s: &mut Session, p: &Value) -> Result<Value> {
    let request = str_p(p, "request").ok_or_else(|| EngineError::Other("need `request`".into()))?;
    Ok(plan_json(&plan_for(request, s)))
}

fn execute(s: &mut Session, p: &Value) -> Result<Value> {
    let request = str_p(p, "request").ok_or_else(|| EngineError::Other("need `request`".into()))?;
    let plan = plan_for(request, s);
    if !plan.supported {
        return Ok(plan_json(&plan));
    }
    let results = s.edit_group("AI Assistant", |session| {
        let mut out = Vec::new();
        for step in &plan.steps {
            let result = session.execute(step.id, step.params.clone())?;
            out.push(json!({"id": step.id, "label": step.label, "result": result}));
        }
        Ok(out)
    })?;
    Ok(json!({"model": "filmcraft-local-rules", "supported": true, "summary": plan.summary, "executed": results}))
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        spec("assistant.context", "Inspect Project Context", "{}", context),
        spec("assistant.models", "List Local Models", "{}", models),
        spec("assistant.preview", "Preview AI Plan", r#"{"request":str}"#, preview),
        spec("assistant.execute", "Execute AI Request", r#"{"request":str}"#, execute),
    ]
}
