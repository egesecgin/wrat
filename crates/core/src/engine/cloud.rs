//! Cloud transcription providers. Most speak the OpenAI `audio/transcriptions`
//! multipart dialect, so one generic client covers OpenAI, Groq, Mistral,
//! Fireworks and ElevenLabs; Deepgram takes raw audio bytes and returns JSON.
//! Multipart is hand-rolled over ureq, no reqwest, no async runtime.

use super::{Job, ModelInfo, ModelStatus};

pub struct Provider {
    pub id: &'static str,
    pub label: &'static str,
    pub env_key: &'static str,
    pub key_url: &'static str,
    url: &'static str,
    kind: Kind,
    /// (model id, description, extra multipart fields)
    models: &'static [(&'static str, &'static str)],
}

enum Kind {
    /// OpenAI-style multipart: file + model (+ language, response_format=text)
    OpenAiMultipart,
    /// ElevenLabs multipart: file + model_id, JSON response with "text"
    ElevenLabs,
    /// Deepgram: raw audio body, model in query string, JSON response
    Deepgram,
}

pub const PROVIDERS: [Provider; 6] = [
    Provider {
        id: "openai",
        label: "OpenAI",
        env_key: "OPENAI_API_KEY",
        key_url: "platform.openai.com/api-keys",
        url: "https://api.openai.com/v1/audio/transcriptions",
        kind: Kind::OpenAiMultipart,
        models: &[
            ("gpt-4o-mini-transcribe", "cloud · fast · cheap"),
            ("gpt-4o-transcribe", "cloud · best accuracy"),
            ("whisper-1", "cloud · classic whisper"),
        ],
    },
    Provider {
        id: "groq",
        label: "Groq",
        env_key: "GROQ_API_KEY",
        key_url: "console.groq.com",
        url: "https://api.groq.com/openai/v1/audio/transcriptions",
        kind: Kind::OpenAiMultipart,
        models: &[
            ("whisper-large-v3-turbo", "cloud · very fast · cheap"),
            ("whisper-large-v3", "cloud · highest accuracy"),
        ],
    },
    Provider {
        id: "mistral",
        label: "Mistral",
        env_key: "MISTRAL_API_KEY",
        key_url: "console.mistral.ai",
        url: "https://api.mistral.ai/v1/audio/transcriptions",
        kind: Kind::OpenAiMultipart,
        models: &[("voxtral-mini-latest", "cloud · voxtral · cheap")],
    },
    Provider {
        id: "fireworks",
        label: "Fireworks",
        env_key: "FIREWORKS_API_KEY",
        key_url: "fireworks.ai",
        url: "https://api.fireworks.ai/inference/v1/audio/transcriptions",
        kind: Kind::OpenAiMultipart,
        models: &[
            ("whisper-v3-turbo", "cloud · fast"),
            ("whisper-v3", "cloud · accurate"),
        ],
    },
    Provider {
        id: "elevenlabs",
        label: "ElevenLabs",
        env_key: "ELEVENLABS_API_KEY",
        key_url: "elevenlabs.io",
        url: "https://api.elevenlabs.io/v1/speech-to-text",
        kind: Kind::ElevenLabs,
        models: &[
            ("scribe_v2", "cloud · scribe v2 · most accurate"),
            ("scribe_v1", "cloud · scribe v1"),
        ],
    },
    Provider {
        id: "deepgram",
        label: "Deepgram",
        env_key: "DEEPGRAM_API_KEY",
        key_url: "console.deepgram.com",
        url: "https://api.deepgram.com/v1/listen",
        kind: Kind::Deepgram,
        models: &[
            ("nova-3", "cloud · nova-3 · fast"),
            ("whisper-large", "cloud · hosted whisper"),
        ],
    },
];

pub fn provider(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id)
}

/// The first catalog entry is each provider's recommended default. Returned
/// borrowed so `engine::default_model` can stay a &'static str.
pub fn first_model(id: &str) -> Option<&'static str> {
    provider(id).and_then(|p| p.models.first().map(|(m, _)| *m))
}

pub fn models(id: &str) -> Vec<ModelInfo> {
    provider(id)
        .map(|p| {
            p.models
                .iter()
                .map(|(m, detail)| ModelInfo {
                    id: m.to_string(),
                    label: m.to_string(),
                    detail: detail.to_string(),
                    status: ModelStatus::Cloud,
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn transcribe(id: &str, job: &Job) -> Result<String, String> {
    // An error quoting the server's answer never carries the key along.
    send(id, job).map_err(|e| crate::private::redact(e, job.api_key.as_deref()))
}

fn send(id: &str, job: &Job) -> Result<String, String> {
    let p = provider(id).ok_or_else(|| format!("unknown provider '{id}'"))?;
    let key = job
        .api_key
        .as_deref()
        .ok_or_else(|| format!("no API key, set {} or add it in settings", p.env_key))?;
    let audio = std::fs::read(&job.wav).map_err(|e| format!("could not read recording: {e}"))?;
    let filename = job
        .wav
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("recording.wav")
        .to_string();
    let mime = crate::media::mime_for(&job.wav);

    match p.kind {
        Kind::OpenAiMultipart => {
            let mut fields = vec![
                ("model", job.model.clone()),
                ("response_format", "text".into()),
            ];
            if let Some(lang) = &job.language {
                fields.push(("language", lang.clone()));
            }
            // Mistral rejects fields it doesn't know.
            if let (Some(hint), true) = (&job.hint, p.id != "mistral") {
                fields.push(("prompt", hint.clone()));
            }
            let (body, content_type) = multipart(&fields, "file", &filename, mime, &audio);
            let resp = ureq::post(p.url)
                .set("Authorization", &format!("Bearer {key}"))
                .set("Content-Type", &content_type)
                .timeout(std::time::Duration::from_secs(120))
                .send_bytes(&body);
            // Not every OpenAI-dialect provider honours response_format=text;
            // one that answers in JSON would otherwise land a JSON blob in the
            // clipboard instead of the transcript.
            let raw = read_text(resp, p.label)?;
            Ok(if raw.starts_with('{') {
                json_field(&raw, "text").unwrap_or(raw)
            } else {
                raw
            })
        }
        Kind::ElevenLabs => {
            let mut fields = vec![("model_id", job.model.clone())];
            if let Some(lang) = &job.language {
                fields.push(("language_code", lang.clone()));
            }
            let (body, content_type) = multipart(&fields, "file", &filename, mime, &audio);
            // The key is in a header of its own, which ureq (unlike
            // Authorization) would carry along to wherever a redirect points.
            let resp = ureq::AgentBuilder::new()
                .redirects(0)
                .build()
                .post(p.url)
                .set("xi-api-key", key)
                .set("Content-Type", &content_type)
                .timeout(std::time::Duration::from_secs(120))
                .send_bytes(&body);
            let raw = read_text(resp, p.label)?;
            json_field(&raw, "text").ok_or_else(|| format!("unexpected ElevenLabs response: {raw}"))
        }
        Kind::Deepgram => {
            let mut url = format!("{}?model={}&smart_format=true", p.url, job.model);
            if let Some(lang) = &job.language {
                url.push_str(&format!("&language={lang}"));
            }
            let resp = ureq::post(&url)
                .set("Authorization", &format!("Token {key}"))
                .set("Content-Type", mime)
                .timeout(std::time::Duration::from_secs(120))
                .send_bytes(&audio);
            let raw = read_text(resp, p.label)?;
            json_field(&raw, "transcript")
                .ok_or_else(|| format!("unexpected Deepgram response: {raw}"))
        }
    }
}

fn read_text(resp: Result<ureq::Response, ureq::Error>, label: &str) -> Result<String, String> {
    match resp {
        Ok(r) => r
            .into_string()
            .map(|s| s.trim().to_string())
            .map_err(|e| format!("could not read {label} response: {e}")),
        Err(ureq::Error::Status(code, r)) => {
            let detail: String = r
                .into_string()
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect();
            Err(format!("{label} returned HTTP {code}: {detail}"))
        }
        Err(e) => Err(format!("{label} request failed: {e}")),
    }
}

fn multipart(
    fields: &[(&str, String)],
    file_field: &str,
    filename: &str,
    mime: &str,
    audio: &[u8],
) -> (Vec<u8>, String) {
    let boundary = format!(
        "----wrat{:016x}",
        std::process::id() as u64 ^ 0x9e37_79b9_7f4a_7c15
    );
    // A dropped file's name goes into a quoted header: a quote or a newline
    // in it would break the request. Providers only use it as a hint.
    let filename: String = filename
        .chars()
        .filter(|c| !matches!(c, '"' | '\\' | '\r' | '\n'))
        .collect();
    let mut body: Vec<u8> = Vec::with_capacity(audio.len() + 1024);
    for (name, value) in fields {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
                .as_bytes(),
        );
    }
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"{file_field}\"; filename=\"{filename}\"\r\nContent-Type: {mime}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(audio);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let content_type = format!("multipart/form-data; boundary={boundary}");
    (body, content_type)
}

/// Pull the first occurrence of a string field out of a JSON response.
fn json_field(raw: &str, field: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    find_field(&value, field).map(|s| s.trim().to_string())
}

fn find_field(value: &serde_json::Value, field: &str) -> Option<String> {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::String(s)) = map.get(field) {
                return Some(s.clone());
            }
            map.values().find_map(|v| find_field(v, field))
        }
        serde_json::Value::Array(items) => items.iter().find_map(|v| find_field(v, field)),
        _ => None,
    }
}
