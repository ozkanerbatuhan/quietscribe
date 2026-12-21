//! Shared state and the meeting loop.

use crate::audio::{Recorder, Segment};
use crate::config::{self, Settings};
use crate::transcript::{Entry, Transcript};
use crate::uia::Uia;
use crate::{backend, detect, teams, win};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, sleep, JoinHandle};
use std::time::{Duration, Instant};

pub enum Command {
    ApplyLanguage(String),
    ReadLanguage,
    PostNotice,
    OpenFolder,
}

#[derive(Serialize, Default)]
pub struct State {
    pub status: String,
    pub meeting: String,
    pub path: String,
    pub source: String,
    pub language: String,
    pub announce_status: String,
    pub notice_pending: bool,
    pub notice_text: String,
    pub lines: Vec<Entry>,
    pub count: usize,
    pub log: Vec<String>,
    pub settings: Settings,
}

#[derive(Clone)]
pub struct Shared {
    pub state: Arc<Mutex<State>>,
    pub tx: Sender<Command>,
    pub stop: Arc<AtomicBool>,
}

impl Shared {
    pub fn new() -> (Self, Receiver<Command>) {
        let (tx, rx) = mpsc::channel();
        let state = State {
            status: "starting".into(),
            language: "unknown".into(),
            settings: Settings::load(),
            ..Default::default()
        };
        (
            Self {
                state: Arc::new(Mutex::new(state)),
                tx,
                stop: Arc::new(AtomicBool::new(false)),
            },
            rx,
        )
    }

    pub fn log(&self, msg: impl Into<String>) {
        let line = format!(
            "[{}] {}",
            chrono::Local::now().format("%H:%M:%S"),
            msg.into()
        );
        println!("{line}");
        let _ = std::fs::create_dir_all(config::app_dir());
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(config::app_dir().join("log.txt"))
        {
            use std::io::Write;
            let _ = writeln!(f, "{line}");
        }
        let mut s = self.state.lock().unwrap();
        s.log.push(line);
        let keep = s.log.len().saturating_sub(50);
        s.log.drain(..keep);
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut self.state.lock().unwrap())
    }

    pub fn settings(&self) -> Settings {
        self.with(|s| s.settings.clone())
    }

    pub fn state_json(&self) -> String {
        self.with(|s| serde_json::to_string(&*s).unwrap_or_else(|_| "{}".into()))
    }

    pub fn update_settings(&self, v: &serde_json::Value) {
        self.with(|s| {
            let mut cur = serde_json::to_value(&s.settings).unwrap_or_default();
            if let (Some(obj), Some(new)) = (cur.as_object_mut(), v.as_object()) {
                for (k, val) in new {
                    if obj.contains_key(k) && k != "backends" && k != "out_dir" {
                        obj.insert(k.clone(), val.clone());
                    }
                }
            }
            if let Ok(mut next) = serde_json::from_value::<Settings>(cur) {
                next.sanitize();
                next.save();
                s.settings = next;
            }
        });
    }

    pub fn skip_notice(&self) {
        self.with(|s| {
            s.notice_pending = false;
            s.announce_status = format!("{} skipped by you", chrono::Local::now().format("%H:%M"));
        });
    }

    pub fn send(&self, c: Command) {
        let _ = self.tx.send(c);
    }
}

/// One meeting being written to one Markdown file. Captions and Whisper lines
/// are kept apart: the caption merge aligns on its own lines only.
/// Lock order: `captions`, then `audio`.
#[derive(Clone)]
struct Session {
    title: String,
    date: String,
    path: PathBuf,
    captions: Arc<Mutex<Transcript>>,
    audio: Arc<Mutex<Transcript>>,
    source: Arc<Mutex<String>>,
}

impl Session {
    fn new(shared: &Shared, title: &str, source: &str) -> Self {
        let now = chrono::Local::now();
        let out_dir = PathBuf::from(shared.settings().out_dir);
        let _ = std::fs::create_dir_all(&out_dir);
        let safe: String = title
            .chars()
            .map(|c| {
                if r#"<>:"/\|?*"#.contains(c) || c.is_control() {
                    '_'
                } else {
                    c
                }
            })
            .take(60)
            .collect();
        let path = out_dir.join(format!(
            "{}_{}.md",
            now.format("%Y-%m-%d_%H%M"),
            safe.trim()
        ));
        shared.with(|s| {
            s.status = "in meeting".into();
            s.meeting = title.into();
            s.path = path.to_string_lossy().into_owned();
            s.source = source.into();
            s.announce_status.clear();
            s.notice_pending = false;
            s.lines.clear();
            s.count = 0;
        });
        shared.log(format!("Meeting found: {title} ({source})"));
        shared.log(format!("Writing to: {}", path.display()));
        Self {
            title: title.into(),
            date: now.format("%Y-%m-%d %H:%M").to_string(),
            path,
            captions: Arc::new(Mutex::new(Transcript::default())),
            audio: Arc::new(Mutex::new(Transcript::default())),
            source: Arc::new(Mutex::new(source.into())),
        }
    }

    fn announce_key(&self) -> String {
        format!("{}|{}", chrono::Local::now().format("%Y-%m-%d"), self.title)
    }
}

/// Writes the Markdown file and refreshes the dashboard lines. Returns the line count.
fn persist(shared: &Shared, session: &Session) -> usize {
    let captions = session.captions.lock().unwrap();
    let audio = session.audio.lock().unwrap();
    let source = session.source.lock().unwrap().clone();
    let total = captions.entries.len() + audio.entries.len();
    if total == 0 {
        return 0;
    }
    let mut md = if captions.entries.is_empty() {
        audio.markdown(&session.title, &session.date, &source)
    } else {
        captions.markdown(&session.title, &session.date, &source)
    };
    if !captions.entries.is_empty() && !audio.entries.is_empty() {
        let section = audio.markdown("", "", "");
        let body = section
            .split_once("## Transcript\n\n")
            .map(|x| x.1)
            .unwrap_or("");
        md.push_str("\n## Audio transcript (Whisper)\n\n");
        md.push_str(body);
    }
    config::write_atomic(&session.path, &md);
    let main = if captions.entries.is_empty() {
        &audio.entries
    } else {
        &captions.entries
    };
    let lines = main[main.len().saturating_sub(200)..].to_vec();
    shared.with(|s| {
        s.lines = lines;
        s.count = total;
    });
    total
}

/// Audio recorder plus the thread that sends its segments to Whisper.
struct AudioPipeline {
    recorder: Recorder,
    worker: JoinHandle<()>,
}

fn start_audio(shared: &Shared, session: &Session) -> AudioPipeline {
    let settings = shared.settings();
    let dir = config::app_dir()
        .join("audio")
        .join(chrono::Local::now().format("%Y%m%d_%H%M%S").to_string());
    let (tx, rx) = mpsc::channel::<Segment>();
    let log_shared = shared.clone();
    let recorder = Recorder::start(dir.clone(), settings.segment_secs, tx, move |m| {
        log_shared.log(m)
    });
    {
        let mut src = session.source.lock().unwrap();
        if !src.contains("Whisper") {
            *src = if src.is_empty() {
                "Whisper".into()
            } else {
                format!("{src} + Whisper")
            };
        }
        let label = src.clone();
        shared.with(|s| s.source = label);
    }
    shared.log("Recording audio for Whisper (what you hear = Others, microphone = Me).");
    let (shared2, session2) = (shared.clone(), session.clone());
    let worker = thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut batch = vec![first];
            while let Ok(more) = rx.try_recv() {
                batch.push(more);
            }
            let s = shared2.settings();
            let files: Vec<PathBuf> = batch
                .iter()
                .flat_map(|seg| seg.files.iter().map(|(_, p)| p.clone()))
                .collect();
            let started = Instant::now();
            let texts = backend::transcribe(&s.backends, &files, &s.language, &|m| shared2.log(m));
            shared2.log(format!(
                "Whisper: {} of {} files in {:.0} s",
                texts.len(),
                files.len(),
                started.elapsed().as_secs_f64()
            ));
            {
                let mut t = session2.audio.lock().unwrap();
                for seg in &batch {
                    for (speaker, p) in &seg.files {
                        if let Some(text) = texts.get(p).filter(|x| !x.is_empty()) {
                            t.push(Entry {
                                time: seg.start.clone(),
                                speaker: speaker.clone(),
                                text: text.clone(),
                            });
                        }
                    }
                }
            }
            persist(&shared2, &session2);
            if !s.keep_audio {
                for f in &files {
                    // Keep audio that no backend could read, so nothing is lost.
                    if texts.contains_key(f) {
                        let _ = std::fs::remove_file(f);
                    }
                }
            }
        }
        let _ = std::fs::remove_dir(&dir); // only succeeds when empty
    });
    AudioPipeline { recorder, worker }
}

fn stop_audio(shared: &Shared, a: Option<AudioPipeline>) {
    if let Some(a) = a {
        shared.log("Transcribing the last audio...");
        a.recorder.stop();
        let _ = a.worker.join();
    }
}

fn open_folder(shared: &Shared) {
    let dir = shared.settings().out_dir;
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
}

fn notice_text(s: &Settings, audio: bool) -> String {
    if audio {
        s.audio_notice_text.clone()
    } else {
        s.announce_text.clone()
    }
}

/// Watches for meetings until `stop` is set.
pub fn run(shared: Shared, rx: Receiver<Command>, once: bool) {
    let mut uia: Option<Uia> = None;
    let mut scan = teams::Scan::default();
    let mut waiting_logged = false;
    while !shared.stop.load(Ordering::Relaxed) {
        if !waiting_logged {
            shared.with(|s| {
                s.status = "waiting".into();
                s.meeting.clear();
                s.path.clear();
                s.source.clear();
                s.notice_pending = false;
            });
            shared.log("Waiting for a meeting...");
            waiting_logged = true;
        }
        while let Ok(c) = rx.try_recv() {
            match c {
                Command::OpenFolder => open_folder(&shared),
                _ => shared.log("No meeting right now."),
            }
        }
        let windows = win::windows();
        let teams_running = windows
            .iter()
            .any(|w| matches!(w.exe.as_str(), "ms-teams.exe" | "teams.exe"));
        if teams_running {
            if uia.is_none() {
                uia = Uia::new().ok();
            }
            if let Some(u) = &uia {
                if let Some(m) = teams::find_meeting_cached(u, &mut scan, &windows) {
                    teams_session(&shared, &rx, u, m);
                    waiting_logged = false;
                    if once {
                        return;
                    }
                    continue;
                }
            }
        } else {
            uia = None; // release UI Automation while Teams is closed
            scan = teams::Scan::default();
        }
        let s = shared.settings();
        if s.other_apps && s.audio_fallback != "off" {
            if let Some((w, other)) = detect::find(&windows) {
                audio_session(&shared, &rx, w, other);
                waiting_logged = false;
                if once {
                    return;
                }
                continue;
            }
        }
        sleep(Duration::from_secs(2));
    }
}

/// A meeting in Zoom, Meet, Webex or Slack: audio + Whisper only.
fn audio_session(shared: &Shared, rx: &Receiver<Command>, w: win::Window, other: detect::Other) {
    let session = Session::new(shared, &other.title, other.app);
    let audio = Some(start_audio(shared, &session));
    while !shared.stop.load(Ordering::Relaxed) {
        let still = win::windows()
            .iter()
            .any(|x| x.hwnd == w.hwnd && detect::classify(&x.exe, &x.title).is_some());
        if !still {
            shared.log("Meeting ended.");
            break;
        }
        while let Ok(c) = rx.try_recv() {
            match c {
                Command::OpenFolder => open_folder(shared),
                _ => shared.log("Language and chat notice work in Teams only."),
            }
        }
        sleep(Duration::from_secs(2));
    }
    stop_audio(shared, audio);
    finish(shared, &session);
}

fn finish(shared: &Shared, session: &Session) {
    match persist(shared, session) {
        0 => shared.log("Nothing was captured."),
        n => shared.log(format!("Saved {n} lines: {}", session.path.display())),
    }
}

fn teams_session(shared: &Shared, rx: &Receiver<Command>, uia: &Uia, mut m: teams::Meeting) {
    let session = Session::new(shared, &m.title(), "Teams captions");
    let started = Instant::now();
    let mut panel = None;
    // The Captions button is a plain toggle with no readable state: press it once
    // per meeting, never again, or a second press would turn captions off.
    let mut captions_pressed = false;
    let mut joined = false;
    let mut audio: Option<AudioPipeline> = None;
    let mut last_warn: Option<Instant> = None;

    if shared.settings().audio_fallback == "always" {
        audio = Some(start_audio(shared, &session));
    }

    while !shared.stop.load(Ordering::Relaxed) {
        if !m.alive(uia) {
            match teams::find_meeting(uia) {
                Some(again) => {
                    m = again;
                    panel = None;
                }
                None => {
                    shared.log("Meeting ended.");
                    break;
                }
            }
        }

        while let Ok(c) = rx.try_recv() {
            match c {
                Command::ApplyLanguage(code) => {
                    let r = teams::set_language(uia, &m, &code);
                    shared.log(format!("Language: {r}"));
                    if let Some(l) = teams::read_language(uia, &m) {
                        shared.with(|s| s.language = l);
                    }
                }
                Command::ReadLanguage => {
                    let l = teams::read_language(uia, &m).unwrap_or_else(|| "unknown".into());
                    shared.log(format!("Spoken language: {l}"));
                    shared.with(|s| s.language = l);
                }
                Command::PostNotice => {
                    let text = notice_text(&shared.settings(), audio.is_some());
                    let r = if text.trim().is_empty() {
                        "skipped: empty message".into()
                    } else {
                        teams::post_notice(uia, &m, &text)
                    };
                    shared.log(format!("Chat notice: {r}"));
                    shared.with(|s| {
                        s.notice_pending = false;
                        s.announce_status = format!("{} {r}", chrono::Local::now().format("%H:%M"));
                    });
                    if r == "sent" {
                        config::mark_announced(&session.announce_key());
                    }
                }
                Command::OpenFolder => open_folder(shared),
            }
            panel = None; // menus may have moved things
        }

        if panel.is_none() {
            panel = teams::caption_panel(uia, &m);
            if panel.is_none() {
                if !captions_pressed && {
                    captions_pressed = true;
                    teams::turn_captions_on(uia, &m)
                } {
                    shared.log("Captions turned on.");
                    panel = teams::caption_panel(uia, &m);
                } else if last_warn.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
                    shared.log("Caption panel not found. Turn on live captions in the meeting (More > Captions).");
                    last_warn = Some(Instant::now());
                }
            }
        }

        if audio.is_none()
            && panel.is_none()
            && started.elapsed() > Duration::from_secs(20)
            && shared.settings().audio_fallback == "no_captions"
        {
            shared.log("No captions after 20 s, switching on the Whisper fallback.");
            audio = Some(start_audio(shared, &session));
        }

        if (panel.is_some() || audio.is_some()) && !joined {
            joined = true;
            let s = shared.settings();
            if panel.is_some() {
                if s.auto_language {
                    let r = teams::set_language(uia, &m, &s.language);
                    shared.log(format!("Language: {r}"));
                }
                let mut shown = None;
                for _ in 0..3 {
                    shown = teams::read_language(uia, &m);
                    if shown.is_some() {
                        break;
                    }
                    sleep(Duration::from_secs(2));
                }
                shared.with(|st| st.language = shown.unwrap_or_else(|| "unknown".into()));
            }
            let text = notice_text(&s, audio.is_some());
            if s.announce_mode != "off" && !text.trim().is_empty() {
                if config::already_announced(&session.announce_key()) {
                    shared.with(|st| st.announce_status = "already posted today".into());
                } else if s.announce_mode == "ask" {
                    shared.with(|st| {
                        st.notice_pending = true;
                        st.notice_text = text.clone();
                        st.announce_status = "waiting for your answer on the dashboard".into();
                    });
                    shared.log("Chat notice: asking on the dashboard");
                } else {
                    let r = teams::post_notice(uia, &m, &text);
                    shared.log(format!("Chat notice: {r}"));
                    shared.with(|st| {
                        st.announce_status = format!("{} {r}", chrono::Local::now().format("%H:%M"))
                    });
                    if r == "sent" {
                        config::mark_announced(&session.announce_key());
                    }
                }
            }
            panel = teams::caption_panel(uia, &m);
        }

        if let Some(p) = &panel {
            match teams::read_captions(uia, p) {
                None => panel = None,
                Some(visible) => {
                    let now = chrono::Local::now().format("%H:%M:%S").to_string();
                    let changed = session.captions.lock().unwrap().merge(&visible, &now);
                    if changed {
                        persist(shared, &session);
                    }
                }
            }
        }
        sleep(Duration::from_secs(1));
    }
    stop_audio(shared, audio);
    finish(shared, &session);
}
