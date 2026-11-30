//! Opt-in web media search and download via Openverse (Creative Commons media, no API key).
//!
//! Nothing here runs without an explicit `consent: true` from the caller. Results are filtered to
//! commercial-use, modifiable licences; every download appends its attribution to the project notes
//! so credit is never lost. The app itself stays small — this is a few HTTP requests, no model.

use std::io::Write;

use serde_json::{Value, json};

use crate::commands::{CommandSpec, NamedKeys, always, str_p};
use crate::{EngineError, Result, Session};

type Run = fn(&mut Session, &Value) -> Result<Value>;

fn spec(id: &'static str, label: &'static str, params: &'static str, run: Run) -> CommandSpec {
    CommandSpec { id, label, menu: &[], shortcut: None, params, enabled: always, run, journal: false, named: NamedKeys::NONE }
}

fn consented(p: &Value) -> Result<()> {
    if p.get("consent").and_then(Value::as_bool) != Some(true) {
        return Err(EngineError::Other("web access requires explicit consent (pass `consent: true`)".into()));
    }
    Ok(())
}

/// Search Creative Commons media. `kind` is `image` or `audio`.
fn web_search(_: &mut Session, p: &Value) -> Result<Value> {
    consented(p)?;
    let query = str_p(p, "query").filter(|q| !q.trim().is_empty()).ok_or_else(|| EngineError::Other("need `query`".into()))?;
    let kind = str_p(p, "kind").unwrap_or("image");
    if kind != "image" && kind != "audio" {
        return Err(EngineError::Other("kind must be `image` or `audio`".into()));
    }
    let page_size = p.get("pageSize").and_then(Value::as_u64).unwrap_or(8).clamp(1, 20);
    let url = format!("https://api.openverse.org/v1/{kind}s/?q={}&page_size={}&license_type=commercial,modification", urlencode(query), page_size);
    let response = ureq::get(&url).call().map_err(|e| EngineError::Other(format!("web search failed: {e}")))?;
    let body: Value = serde_json::from_str(&response.into_body().read_to_string().map_err(|e| EngineError::Other(format!("web response: {e}")))?)
        .map_err(|e| EngineError::Other(format!("web JSON: {e}")))?;
    let results: Vec<Value> = body["results"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|r| {
            json!({
                "id": r["id"],
                "title": r["title"],
                "creator": r["creator"],
                "license": r["license"],
                "licenseUrl": r["license_url"],
                "attribution": r["attribution"],
                "url": r["url"],
                "thumbnail": r["thumbnail"],
                "width": r["width"],
                "height": r["height"],
            })
        })
        .collect();
    Ok(json!({"kind": kind, "query": query, "results": results, "count": results.len(), "source": "Openverse"}))
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Download one result into a local file and record its attribution in the project notes.
fn web_download(s: &mut Session, p: &Value) -> Result<Value> {
    consented(p)?;
    let url = str_p(p, "url").ok_or_else(|| EngineError::Other("need `url`".into()))?;
    if !url.starts_with("https://") {
        return Err(EngineError::Other("only HTTPS download URLs are allowed".into()));
    }
    let path = str_p(p, "path").ok_or_else(|| EngineError::Other("need `path`".into()))?;
    let attribution = str_p(p, "attribution").unwrap_or(" credited source (Openverse)");
    let response = ureq::get(url).call().map_err(|e| EngineError::Other(format!("download failed: {e}")))?;
    let bytes = response.into_body().read_to_vec().map_err(|e| EngineError::Other(format!("download read failed: {e}")))?;
    let mut file = std::fs::File::create(path).map_err(|e| EngineError::Other(format!("cannot create file: {e}")))?;
    file.write_all(&bytes).map_err(|e| EngineError::Other(format!("cannot write file: {e}")))?;
    // Record attribution in the project so it survives export and sharing.
    let existing = s.project.notes.clone();
    let line = format!("Media attribution: {attribution}\nSource: {url}");
    let notes = if existing.is_empty() { line } else { format!("{existing}\n\n{line}") };
    s.execute("project.setNotes", json!({"text": notes}))?;
    Ok(json!({"path": path, "bytes": bytes.len(), "attribution_recorded": true}))
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        spec("media.webSearch", "Search Creative Commons Media", r#"{"query":str,"kind":"image|audio"?,"pageSize":n?,"consent":bool}"#, web_search),
        spec("media.webDownload", "Download Web Media", r#"{"url":str,"path":str,"attribution":str?,"consent":bool}"#, web_download),
    ]
}
