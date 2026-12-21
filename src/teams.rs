//! Microsoft Teams (new desktop app): live captions, spoken language, chat notice.
//!
//! Lookups go by AutomationId, which stays the same across UI languages.

use crate::uia::{self, Elem, Uia};
use crate::win::{self, Window};
use std::collections::HashMap;
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_A, VK_DELETE, VK_V};

const HANGUP: &str = "hangup-button";
const CAPTIONS_BTN: &str = "closed-captions-button";
const MORE_BTN: &str = "callingButtons-showMoreBtn";
const CHAT_BTN: &str = "chat-button";
const PANEL_MARKERS: [&str; 2] = [
    "captions-panel-dismiss-button",
    "captions-settings-menu-trigger-button-non-overflow",
];
const SETTINGS: &str = "captions-settings-menu-trigger-button-non-overflow";
const OVERFLOW: &str = "closed-captions-overflow-menu-button";
const SETTINGS_IN_OVERFLOW: &str = "captions-settings-menu-trigger-button-overflow";
const COMPOSE_PREFIX: &str = "new-message-";
const SEND_NAMES: [&str; 2] = ["Send", "Gönder"];
const CONFIRM_NAMES: [&str; 3] = ["Update", "Güncelleştir", "Güncelle"];
const SPOKEN_MARKERS: [&str; 3] = ["spoken language", "konuşma dili", "konuşulan dil"];

pub struct Lang {
    pub code: &'static str,
    pub label: &'static str,
    pub radios: &'static [&'static str],
}

pub const LANGS: [Lang; 2] = [
    Lang {
        code: "tr",
        label: "Turkish",
        radios: &["Turkish (Turkey)", "Türkçe (Türkiye)"],
    },
    Lang {
        code: "en",
        label: "English (US)",
        radios: &["English (United States)", "English (US)", "İngilizce (ABD)"],
    },
];

pub fn lang(code: &str) -> &'static Lang {
    LANGS.iter().find(|l| l.code == code).unwrap_or(&LANGS[0])
}

pub struct Meeting {
    pub window: Window,
    pub root: Elem,
}

impl Meeting {
    pub fn title(&self) -> String {
        let t = self.window.title.split('|').next().unwrap_or("").trim();
        if t.is_empty() {
            "Meeting".into()
        } else {
            t.into()
        }
    }

    pub fn alive(&self, uia: &Uia) -> bool {
        uia.find_id(&self.root, HANGUP).is_some()
    }
}

/// The Teams window that has a Leave button.
pub fn find_meeting(uia: &Uia) -> Option<Meeting> {
    for w in win::windows() {
        if !w.title.contains("Microsoft Teams")
            || !matches!(w.exe.as_str(), "ms-teams.exe" | "teams.exe")
        {
            continue;
        }
        if let Some(root) = uia.from_hwnd(w.hwnd) {
            if uia.find_id(&root, HANGUP).is_some() {
                return Some(Meeting { window: w, root });
            }
        }
    }
    None
}

/// Remembers Teams windows already searched without a meeting, so that idle
/// polling does not walk the whole UI tree every time: a window is searched
/// again only when its title changes or after `RECHECK`.
#[derive(Default)]
pub struct Scan {
    seen: HashMap<isize, (String, Instant)>,
}

const RECHECK: Duration = Duration::from_secs(8);

pub fn find_meeting_cached(uia: &Uia, scan: &mut Scan, windows: &[Window]) -> Option<Meeting> {
    let now = Instant::now();
    scan.seen
        .retain(|k, _| windows.iter().any(|w| w.hwnd.0 as isize == *k));
    for w in windows {
        if !w.title.contains("Microsoft Teams")
            || !matches!(w.exe.as_str(), "ms-teams.exe" | "teams.exe")
        {
            continue;
        }
        let key = w.hwnd.0 as isize;
        if let Some((title, at)) = scan.seen.get(&key) {
            if *title == w.title && now.duration_since(*at) < RECHECK {
                continue;
            }
        }
        if let Some(root) = uia.from_hwnd(w.hwnd) {
            if uia.find_id(&root, HANGUP).is_some() {
                scan.seen.remove(&key);
                return Some(Meeting {
                    window: w.clone(),
                    root,
                });
            }
        }
        scan.seen.insert(key, (w.title.clone(), now));
    }
    None
}

pub fn caption_panel(uia: &Uia, m: &Meeting) -> Option<Elem> {
    PANEL_MARKERS
        .iter()
        .find_map(|id| uia.find_id(&m.root, id))
        .and_then(|b| uia.parent(&b))
}

pub fn turn_captions_on(uia: &Uia, m: &Meeting) -> bool {
    let mut btn = uia.find_id(&m.root, CAPTIONS_BTN);
    if btn.is_none() {
        if let Some(more) = uia.find_id(&m.root, MORE_BTN) {
            if more.press() {
                sleep(Duration::from_millis(1500));
                btn = uia.find_id(&m.root, CAPTIONS_BTN).or_else(|| {
                    uia.find_all(&m.root, uia::MENU_ITEM).into_iter().find(|e| {
                        let n = e.name().to_lowercase();
                        n.contains("caption") || n.contains("altyaz")
                    })
                });
            }
        }
    }
    let Some(btn) = btn else { return false };
    // Pressing again when captions are already on would turn them off.
    if btn.is_on() == Some(true) || btn.name().to_lowercase().contains("hide") {
        return caption_panel(uia, m).is_some();
    }
    btn.press();
    sleep(Duration::from_secs(2));
    caption_panel(uia, m).is_some()
}

/// Visible caption lines as (speaker, text), oldest first. None if the panel is gone.
pub fn read_captions(uia: &Uia, panel: &Elem) -> Option<Vec<(String, String)>> {
    if !panel.alive() {
        return None;
    }
    let mut out = vec![];
    let mut last_speaker = String::new();
    for g in uia.find_all(panel, uia::GROUP) {
        let texts: Vec<String> = uia
            .children(&g, uia::TEXT)
            .iter()
            .map(|t| t.name().trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let text = match texts.len() {
            0 => continue,
            1 => texts[0].clone(),
            _ => {
                last_speaker = texts[0].clone();
                texts[1..].join(" ")
            }
        };
        out.push((last_speaker.clone(), text));
    }
    Some(out)
}

fn close_menus(m: &Meeting) {
    win::foreground(m.window.hwnd);
    uia::escape(3);
}

fn spoken_item(uia: &Uia, m: &Meeting) -> Option<Elem> {
    let item = |uia: &Uia| {
        uia.find_all(&m.root, uia::MENU_ITEM).into_iter().find(|e| {
            let n = e.name().to_lowercase();
            SPOKEN_MARKERS.iter().any(|k| n.contains(k))
        })
    };
    if let Some(s) = uia.find_id(&m.root, SETTINGS) {
        if !s.press() {
            return None;
        }
    } else {
        // Narrow panel (chat open): caption settings sit in an overflow menu.
        let overflow = uia.find_id(&m.root, OVERFLOW)?;
        if !overflow.press() {
            return None;
        }
        sleep(Duration::from_millis(1200));
        let Some(s) = uia.find_id(&m.root, SETTINGS_IN_OVERFLOW) else {
            close_menus(m);
            return None;
        };
        if !s.click() {
            s.press();
        }
    }
    sleep(Duration::from_millis(1500));
    let found = item(uia);
    if found.is_none() {
        close_menus(m);
    }
    found
}

/// Current meeting spoken language as Teams shows it.
pub fn read_language(uia: &Uia, m: &Meeting) -> Option<String> {
    let item = spoken_item(uia, m)?;
    let name = item.name();
    close_menus(m);
    let lower = name.to_lowercase();
    for k in SPOKEN_MARKERS {
        if let Some(i) = lower.find(k) {
            // Byte index from the lowercased copy; same length for these ASCII-led markers.
            return Some(name.get(i + k.len()..).unwrap_or(&name).trim().to_string());
        }
    }
    Some(name)
}

pub fn language_matches(shown: &str, code: &str) -> bool {
    let s = shown.to_lowercase();
    if code == "tr" {
        return s.contains("turk") || s.contains("türk");
    }
    let l = lang(code);
    s.contains(&l.label.to_lowercase()) || l.radios.iter().any(|r| s.contains(&r.to_lowercase()))
}

/// Changes the spoken language for the whole meeting, then reads it back.
pub fn set_language(uia: &Uia, m: &Meeting, code: &str) -> String {
    let Some(current) = read_language(uia, m) else {
        return "failed: caption settings not found".into();
    };
    if language_matches(&current, code) {
        return format!("already {current}");
    }
    let Some(item) = spoken_item(uia, m) else {
        return "failed: language menu not found".into();
    };
    if !item.click() {
        item.press();
    }
    sleep(Duration::from_millis(1500));
    let Some(radio) = uia.find_named(&m.root, uia::RADIO, lang(code).radios) else {
        close_menus(m);
        return "failed: language not in list".into();
    };
    radio.scroll_into_view();
    if !radio.select() {
        radio.click();
    }
    sleep(Duration::from_millis(1500));
    let Some(confirm) = uia.find_named(&m.root, uia::BUTTON, &CONFIRM_NAMES) else {
        close_menus(m);
        return "failed: confirm button not found".into();
    };
    confirm.press();
    let mut after = None;
    for _ in 0..3 {
        sleep(Duration::from_secs(2));
        after = read_language(uia, m);
        if let Some(a) = &after {
            if language_matches(a, code) {
                return format!("set to {a}");
            }
        }
    }
    format!("not changed (shows {})", after.unwrap_or_default())
}

fn compose_box(uia: &Uia, m: &Meeting) -> Option<Elem> {
    uia.find_all(&m.root, uia::EDIT)
        .into_iter()
        .find(|e| e.automation_id().starts_with(COMPOSE_PREFIX))
}

/// Posts `text` into this meeting's own chat. Never sends anywhere else.
pub fn post_notice(uia: &Uia, m: &Meeting, text: &str) -> String {
    let mut bx = compose_box(uia, m);
    if bx.is_none() {
        match uia.find_id(&m.root, CHAT_BTN) {
            Some(b) if b.press() => {
                sleep(Duration::from_secs(3));
                bx = compose_box(uia, m);
            }
            _ => return "skipped: chat button not found".into(),
        }
    }
    let Some(bx) = bx else {
        return "skipped: message box not found in meeting window".into();
    };
    let saved = win::get_clipboard();
    let result = (|| {
        win::foreground(m.window.hwnd);
        bx.set_focus();
        sleep(Duration::from_millis(300));
        if !bx.has_focus() {
            return "skipped: could not focus message box".to_string();
        }
        uia::tap(VK_A, true);
        uia::tap(VK_DELETE, false);
        sleep(Duration::from_millis(400));
        win::set_clipboard(text);
        uia::tap(VK_V, true);
        sleep(Duration::from_millis(1000));
        let typed = bx.value();
        // Teams spell-check may change a word, so compare loosely.
        if crate::transcript::ratio(typed.trim(), text.trim()) < 0.85 {
            uia::tap(VK_A, true);
            uia::tap(VK_DELETE, false);
            return format!(
                "skipped: text did not land in message box ({:?})",
                typed.chars().take(40).collect::<String>()
            );
        }
        let Some(send) = uia.find_named(&m.root, uia::BUTTON, &SEND_NAMES) else {
            uia::tap(VK_A, true);
            uia::tap(VK_DELETE, false);
            return "skipped: send button not found".to_string();
        };
        send.press();
        "sent".to_string()
    })();
    if let Some(s) = saved {
        win::set_clipboard(&s);
    }
    result
}
