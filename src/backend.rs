//! Speech-to-text through external Whisper commands, tried in order.
//!
//! Running Whisper in another process keeps quietscribe itself small: the model
//! is only in memory while a batch is being transcribed.

use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Splits a command line into words; double quotes group words.
pub fn split_args(cmd: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in cmd.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            c => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Expands one backend template into the command lines to run.
/// `{wavs}` makes one call for all files; `{wav}` one call per file.
pub fn expand(template: &str, files: &[PathBuf], lang: &str) -> Vec<(Vec<String>, Vec<PathBuf>)> {
    let words = split_args(template);
    let path = |p: &PathBuf| p.to_string_lossy().into_owned();
    if words.iter().any(|w| w == "{wavs}") {
        let mut args = vec![];
        for w in &words {
            if w == "{wavs}" {
                args.extend(files.iter().map(path));
            } else {
                args.push(w.replace("{lang}", lang));
            }
        }
        return vec![(args, files.to_vec())];
    }
    files
        .iter()
        .map(|f| {
            let args = words
                .iter()
                .map(|w| w.replace("{wav}", &path(f)).replace("{lang}", lang))
                .collect();
            (args, vec![f.clone()])
        })
        .collect()
}

/// Reads backend output. JSON lines `{"file": ..., "text": ...}` map text to
/// files; anything else is the text of the only file.
pub fn parse_output(stdout: &str, files: &[PathBuf]) -> HashMap<PathBuf, String> {
    let mut out = HashMap::new();
    let mut saw_json = false;
    for line in stdout.lines() {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) {
            saw_json |= v.get("file").is_some();
            if let (Some(f), Some(t)) = (
                v.get("file").and_then(|x| x.as_str()),
                v.get("text").and_then(|x| x.as_str()),
            ) {
                let fp = PathBuf::from(f);
                let key = files
                    .iter()
                    .find(|p| same_file(p, &fp))
                    .cloned()
                    .unwrap_or(fp);
                out.insert(key, t.trim().to_string());
            }
        }
    }
    // Plain text only from a backend that speaks no JSON at all (whisper-cli);
    // never turn a JSON error line or a "[tool] status" line into transcript.
    if !saw_json && out.is_empty() && files.len() == 1 {
        let text = stdout
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !is_status_line(l))
            .collect::<Vec<_>>()
            .join(" ");
        if !text.is_empty() {
            out.insert(files[0].clone(), text);
        }
    }
    out
}

/// "[whisperkey] model ready ..." style log lines.
fn is_status_line(l: &str) -> bool {
    l.strip_prefix('[')
        .and_then(|r| r.split_once("] "))
        .is_some_and(|(tag, _)| {
            !tag.is_empty()
                && tag
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || a.file_name() == b.file_name()
}

/// Transcribes `files` with the first backend that returns text for them.
pub fn transcribe(
    backends: &[String],
    files: &[PathBuf],
    lang: &str,
    log: &dyn Fn(String),
) -> HashMap<PathBuf, String> {
    let mut done: HashMap<PathBuf, String> = HashMap::new();
    for template in backends {
        let pending: Vec<PathBuf> = files
            .iter()
            .filter(|f| !done.contains_key(*f))
            .cloned()
            .collect();
        if pending.is_empty() {
            break;
        }
        for (args, batch) in expand(template, &pending, lang) {
            let Some((exe, rest)) = args.split_first() else {
                continue;
            };
            let res = Command::new(exe)
                .args(rest)
                .creation_flags(CREATE_NO_WINDOW)
                .output();
            match res {
                Ok(o) if o.status.success() => {
                    let text = String::from_utf8_lossy(&o.stdout);
                    done.extend(parse_output(&text, &batch));
                }
                Ok(o) => log(format!("Whisper: {exe} exited with {}", o.status)),
                Err(e) => {
                    log(format!("Whisper: {exe} not available ({e})"));
                    break; // same template for the other files would fail too
                }
            }
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a real backend: set QUIETSCRIBE_TEST_BACKEND (a template) and
    /// QUIETSCRIBE_TEST_WAV, then `cargo test -- --ignored real_backend`.
    #[test]
    #[ignore]
    fn real_backend() {
        let template = std::env::var("QUIETSCRIBE_TEST_BACKEND").expect("QUIETSCRIBE_TEST_BACKEND");
        let wav =
            PathBuf::from(std::env::var("QUIETSCRIBE_TEST_WAV").expect("QUIETSCRIBE_TEST_WAV"));
        let got = transcribe(&[template], std::slice::from_ref(&wav), "en", &|m| {
            eprintln!("{m}")
        });
        let text = got.get(&wav).expect("no text for the file");
        eprintln!("text: {text}");
        assert!(!text.is_empty() && !text.starts_with('['));
    }

    #[test]
    fn whisperkey_output_with_status_lines() {
        let out = "[whisperkey] model ready: large-v3-turbo cuda/float16 (3.0 s)\n\
            {\"file\": \"C:\\\\tmp\\\\seg0001_me.wav\", \"text\": \" Hello there. \", \"language\": \"en\"}\n\
            {\"file\": \"C:\\\\tmp\\\\seg0001_others.wav\", \"error\": \"System error.\"}\n\
            [whisperkey] model released (VRAM returned)\n";
        let files = vec![
            PathBuf::from(r"C:\tmp\seg0001_me.wav"),
            PathBuf::from(r"C:\tmp\seg0001_others.wav"),
        ];
        let got = parse_output(out, &files);
        assert_eq!(got.len(), 1);
        assert_eq!(got[&files[0]], "Hello there.");
    }

    #[test]
    fn json_error_is_never_text() {
        let out = "[whisperkey] model ready\n{\"file\": \"a.wav\", \"error\": \"bad\"}\n[whisperkey] model released\n";
        assert!(parse_output(out, &[PathBuf::from("a.wav")]).is_empty());
    }

    #[test]
    fn plain_text_backend_skips_status_lines() {
        let out = "[whisper] loading\n Hello there.\n";
        let got = parse_output(out, &[PathBuf::from("a.wav")]);
        assert_eq!(got[&PathBuf::from("a.wav")], "Hello there.");
    }

    #[test]
    fn split_keeps_quoted_paths() {
        assert_eq!(
            split_args(r#""C:\Program Files\x.exe" -m "a b.bin" -f {wav}"#),
            vec![r"C:\Program Files\x.exe", "-m", "a b.bin", "-f", "{wav}"]
        );
    }

    #[test]
    fn expand_batch_and_single() {
        let files = vec![PathBuf::from("a.wav"), PathBuf::from("b.wav")];
        let b = expand("wk --transcribe --language {lang} {wavs}", &files, "tr");
        assert_eq!(b.len(), 1);
        assert_eq!(
            b[0].0,
            vec!["wk", "--transcribe", "--language", "tr", "a.wav", "b.wav"]
        );
        let s = expand("cli -l {lang} -f {wav}", &files, "en");
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].0, vec!["cli", "-l", "en", "-f", "b.wav"]);
    }

    #[test]
    fn parse_json_lines_and_plain() {
        let files = vec![
            PathBuf::from(r"C:\x\seg0001_me.wav"),
            PathBuf::from(r"C:\x\seg0001_others.wav"),
        ];
        let out = "{\"file\": \"C:\\\\x\\\\seg0001_me.wav\", \"text\": \" Merhaba \"}\nnoise\n{\"file\": \"seg0001_others.wav\", \"text\": \"Hi\"}";
        let m = parse_output(out, &files);
        assert_eq!(m[&files[0]], "Merhaba");
        assert_eq!(m[&files[1]], "Hi");
        let one = vec![PathBuf::from("a.wav")];
        assert_eq!(
            parse_output("\n hello world \n", &one)[&one[0]],
            "hello world"
        );
    }
}
