//! Merges a sliding window of caption lines into one growing transcript.
//!
//! Caption panels show only the last few lines, and the newest line keeps
//! changing while the speaker talks. Each read gives the visible window; we
//! find where it overlaps what we already have, update changed lines and
//! append new ones.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entry {
    pub time: String,
    pub speaker: String,
    pub text: String,
}

#[derive(Default)]
pub struct Transcript {
    pub entries: Vec<Entry>,
}

/// Same line, possibly still growing or re-recognised.
pub fn similar(a: &str, b: &str) -> bool {
    if a == b || a.starts_with(b) || b.starts_with(a) {
        return true;
    }
    ratio(a, b) > 0.6
}

/// Similarity in [0, 1] from the longest common subsequence of characters.
pub fn ratio(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut prev = vec![0usize; b.len() + 1];
    let mut cur = vec![0usize; b.len() + 1];
    for ca in &a {
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = if ca == cb {
                prev[j] + 1
            } else {
                cur[j].max(prev[j + 1])
            };
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    2.0 * prev[b.len()] as f64 / (a.len() + b.len()) as f64
}

impl Transcript {
    /// Merges the visible lines. Returns true when anything changed.
    pub fn merge(&mut self, visible: &[(String, String)], now: &str) -> bool {
        if visible.is_empty() {
            return false;
        }
        let offset = self.align(visible);
        let mut changed = false;
        for (j, (speaker, text)) in visible.iter().enumerate() {
            let i = offset + j;
            if i < self.entries.len() {
                let e = &mut self.entries[i];
                if &e.text != text || &e.speaker != speaker {
                    e.text = text.clone();
                    e.speaker = speaker.clone();
                    changed = true;
                }
            } else {
                self.entries.push(Entry {
                    time: now.to_string(),
                    speaker: speaker.clone(),
                    text: text.clone(),
                });
                changed = true;
            }
        }
        changed
    }

    /// Index in `entries` where `visible[0]` sits; the longest run of matches wins.
    fn align(&self, visible: &[(String, String)]) -> usize {
        let n = self.entries.len();
        let (mut best, mut best_score) = (n, 0usize);
        let start = n.saturating_sub(visible.len() + 20);
        for o in start..n {
            let mut score = 0;
            for (j, (sp, tx)) in visible.iter().enumerate() {
                if o + j >= n {
                    break;
                }
                let e = &self.entries[o + j];
                if &e.speaker == sp && similar(&e.text, tx) {
                    score += 1;
                } else {
                    break;
                }
            }
            if score > 0 && score >= best_score {
                best = o;
                best_score = score;
            }
        }
        best
    }

    /// Adds a finished line (audio path), keeping time order.
    pub fn push(&mut self, entry: Entry) {
        let pos = self
            .entries
            .iter()
            .rposition(|e| e.time <= entry.time)
            .map(|p| p + 1)
            .unwrap_or(0);
        self.entries.insert(pos, entry);
    }

    pub fn markdown(&self, title: &str, date: &str, source: &str) -> String {
        let mut out = format!("# {title}\n\nDate: {date}\nSource: {source}\n\n## Transcript\n\n");
        for e in &self.entries {
            let sp = if e.speaker.is_empty() {
                "?"
            } else {
                &e.speaker
            };
            out.push_str(&format!("- **[{}] {}:** {}\n", e.time, sp, e.text));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(lines: &[(&str, &str)]) -> Vec<(String, String)> {
        lines
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn texts(t: &Transcript) -> Vec<&str> {
        t.entries.iter().map(|e| e.text.as_str()).collect()
    }

    #[test]
    fn growing_last_line_is_updated_not_duplicated() {
        let mut t = Transcript::default();
        t.merge(&v(&[("A", "Hello")]), "10:00:00");
        t.merge(&v(&[("A", "Hello every")]), "10:00:01");
        t.merge(&v(&[("A", "Hello everyone.")]), "10:00:02");
        assert_eq!(texts(&t), vec!["Hello everyone."]);
        assert_eq!(t.entries[0].time, "10:00:00");
    }

    #[test]
    fn sliding_window_appends_only_new_lines() {
        let lines = [
            ("A", "The cable list goes out on Friday."),
            ("B", "Fine, I will check the panel schedule."),
            ("A", "The generator room moves to the north side."),
            ("C", "Then the trench route changes too."),
            ("B", "I will update the drawing tomorrow."),
            ("A", "Good, next item is the lighting."),
        ];
        let mut t = Transcript::default();
        // A panel that holds three lines scrolls one line at a time.
        for end in 1..=lines.len() {
            let start = end.saturating_sub(3);
            t.merge(&v(&lines[start..end]), "10:00:00");
        }
        assert_eq!(t.entries.len(), lines.len());
        for (e, (sp, tx)) in t.entries.iter().zip(lines.iter()) {
            assert_eq!(&e.speaker, sp);
            assert_eq!(&e.text, tx);
        }
    }

    #[test]
    fn window_jump_with_growing_line() {
        let mut t = Transcript::default();
        t.merge(&v(&[("A", "one two"), ("B", "three")]), "1");
        t.merge(&v(&[("B", "three four"), ("A", "five")]), "2");
        t.merge(&v(&[("A", "five six"), ("B", "seven")]), "3");
        assert_eq!(
            texts(&t),
            vec!["one two", "three four", "five six", "seven"]
        );
    }

    #[test]
    fn same_sentence_repeated_later_is_kept_twice() {
        let mut t = Transcript::default();
        t.merge(&v(&[("A", "Okay."), ("B", "Next.")]), "1");
        t.merge(&v(&[("B", "Next."), ("A", "Okay.")]), "2");
        assert_eq!(texts(&t), vec!["Okay.", "Next.", "Okay."]);
    }

    #[test]
    fn push_keeps_time_order() {
        let mut t = Transcript::default();
        let e = |time: &str, text: &str| Entry {
            time: time.into(),
            speaker: "Me".into(),
            text: text.into(),
        };
        t.push(e("10:00:05", "b"));
        t.push(e("10:00:01", "a"));
        t.push(e("10:00:09", "c"));
        assert_eq!(texts(&t), vec!["a", "b", "c"]);
    }

    #[test]
    fn ratio_bounds() {
        assert_eq!(ratio("abc", "abc"), 1.0);
        assert_eq!(ratio("abc", "xyz"), 0.0);
        assert!(similar("generator room north", "generator room nort side"));
    }
}
