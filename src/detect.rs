//! Finds meetings in apps other than Teams by window title and process.
//! These go through the audio path (loopback + mic + Whisper).

use crate::win::Window;

#[derive(Clone, Debug, PartialEq)]
pub struct Other {
    pub app: &'static str,
    pub title: String,
}

const BROWSERS: [&str; 6] = [
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "vivaldi.exe",
];

/// Which app, if any, this window is a live meeting of.
pub fn classify(exe: &str, title: &str) -> Option<&'static str> {
    let t = title.to_lowercase();
    match exe {
        "zoom.exe"
            if t == "zoom meeting"
                || t.starts_with("zoom meeting")
                || t.contains("zoom webinar") =>
        {
            Some("Zoom")
        }
        "webexmeetings.exe" | "ciscocollabhost.exe" | "atmgr.exe"
            if t.contains("meeting") || t.contains("webex") =>
        {
            Some("Webex")
        }
        "slack.exe" if t.contains("huddle") => Some("Slack huddle"),
        e if BROWSERS.contains(&e) => {
            // Google Meet tab title: "Meet - abc-defg-hij" (also localised "Meet – ...")
            // (the landing page is just "Google Meet", with no room code)
            let meet = t.starts_with("meet - ") || t.starts_with("meet – ");
            if meet && t.split_whitespace().any(is_meet_code) {
                Some("Google Meet")
            } else if t.contains("zoom meeting") {
                Some("Zoom (browser)")
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Google Meet room codes look like abc-defg-hij.
fn is_meet_code(w: &str) -> bool {
    let parts: Vec<&str> = w.split('-').collect();
    parts.len() == 3
        && [3, 4, 3]
            .iter()
            .zip(&parts)
            .all(|(n, p)| p.len() == *n && p.chars().all(|c| c.is_ascii_lowercase()))
}

pub fn find(windows: &[Window]) -> Option<(Window, Other)> {
    windows.iter().find_map(|w| {
        classify(&w.exe, &w.title).map(|app| {
            (
                w.clone(),
                Other {
                    app,
                    title: w.title.clone(),
                },
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_meeting_windows() {
        assert_eq!(classify("zoom.exe", "Zoom Meeting"), Some("Zoom"));
        assert_eq!(classify("zoom.exe", "Zoom Workplace"), None);
        assert_eq!(
            classify("chrome.exe", "Meet - abc-defg-hij - Google Chrome"),
            Some("Google Meet")
        );
        assert_eq!(
            classify(
                "msedge.exe",
                "Meet - abc-defg-hij and 3 more pages - Work - Microsoft Edge"
            ),
            Some("Google Meet")
        );
        assert_eq!(
            classify("chrome.exe", "Inbox - Gmail - Google Chrome"),
            None
        );
        assert_eq!(
            classify("slack.exe", "Huddle with Ali - Slack"),
            Some("Slack huddle")
        );
        assert_eq!(classify("notepad.exe", "Meet - abc-defg-hij"), None);
    }

    #[test]
    fn meet_code_shape() {
        assert!(is_meet_code("abc-defg-hij"));
        assert!(!is_meet_code("abc-def-hij"));
        assert!(!is_meet_code("ABC-DEFG-HIJ"));
    }
}
