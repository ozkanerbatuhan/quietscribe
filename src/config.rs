//! Settings in %APPDATA%\quietscribe\settings.json, edited from the dashboard.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Folder for the Markdown notes.
    pub out_dir: String,
    /// Chat notice when a Teams meeting starts: "off", "ask" or "always".
    pub announce_mode: String,
    /// Notice text when only captions are read.
    pub announce_text: String,
    /// Notice text when audio is also recorded for Whisper.
    pub audio_notice_text: String,
    /// Meeting spoken language for Teams captions and Whisper: "tr" or "en".
    pub language: String,
    /// Apply `language` to a Teams meeting when it starts.
    pub auto_language: bool,
    /// Whisper fallback: "off", "no_captions" (when captions cannot be read) or "always".
    pub audio_fallback: String,
    /// Length of one audio segment sent to Whisper, in seconds.
    pub segment_secs: u64,
    /// Keep the audio segments after transcription.
    pub keep_audio: bool,
    /// Whisper commands, tried in order until one gives text.
    /// `{wav}` is one file, `{wavs}` all files of a batch, `{lang}` the language code.
    pub backends: Vec<String>,
    /// Detect meetings in Zoom, Google Meet, Webex and Slack (audio path only).
    pub other_apps: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let docs = std::env::var("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join("Documents");
        Self {
            out_dir: docs.join("MeetingNotes").to_string_lossy().into_owned(),
            announce_mode: "ask".into(),
            announce_text:
                "Automated message: live captions of this meeting are being saved as text notes. \
                            No audio is recorded."
                    .into(),
            audio_notice_text:
                "Automated message: this meeting is being transcribed on this computer \
                                for notes. Audio is deleted after transcription."
                    .into(),
            language: "en".into(),
            auto_language: false,
            audio_fallback: "off".into(),
            segment_secs: 60,
            keep_audio: false,
            backends: vec![
                "whisperkey --transcribe --language {lang} {wavs}".into(),
                "whisper-cli -nt -l {lang} -m ggml-base.bin -f {wav}".into(),
            ],
            other_apps: true,
        }
    }
}

pub fn app_dir() -> PathBuf {
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    base.join("quietscribe")
}

pub fn settings_path() -> PathBuf {
    app_dir().join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        let mut s: Settings = std::fs::read_to_string(settings_path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        s.sanitize();
        s
    }

    pub fn sanitize(&mut self) {
        if !["off", "ask", "always"].contains(&self.announce_mode.as_str()) {
            self.announce_mode = "ask".into();
        }
        if !["tr", "en"].contains(&self.language.as_str()) {
            self.language = "tr".into();
        }
        if !["off", "no_captions", "always"].contains(&self.audio_fallback.as_str()) {
            self.audio_fallback = "off".into();
        }
        self.segment_secs = self.segment_secs.clamp(15, 600);
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(app_dir());
        if let Ok(t) = serde_json::to_string_pretty(self) {
            write_atomic(&settings_path(), &t);
        }
    }
}

pub fn write_atomic(path: &std::path::Path, text: &str) {
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// "date|title" keys of meetings that already got the chat notice.
fn announced_path() -> PathBuf {
    app_dir().join("announced.json")
}

pub fn already_announced(key: &str) -> bool {
    std::fs::read_to_string(announced_path())
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok())
        .map(|v| v.iter().any(|k| k == key))
        .unwrap_or(false)
}

pub fn mark_announced(key: &str) {
    let mut v: Vec<String> = std::fs::read_to_string(announced_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    v.push(key.to_string());
    let keep = v.len().saturating_sub(200);
    let _ = std::fs::create_dir_all(app_dir());
    if let Ok(t) = serde_json::to_string(&v[keep..]) {
        write_atomic(&announced_path(), &t);
    }
}
