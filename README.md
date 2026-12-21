# quietscribe

Meeting notes that write themselves, on Windows. quietscribe sits in the tray.
When a meeting starts, it saves what is said to a Markdown file, with a time
and speaker on each line. Nothing leaves your computer.

- **Microsoft Teams:** it reads Teams' own live captions, so speaker names are
  exact and no audio is recorded. It turns captions on by itself and can
  switch the spoken language (Turkish / English).
- **Any app, as a fallback (opt-in):** it records what you hear plus your
  microphone and transcribes it with a local Whisper. You can use this when
  Teams captions are unavailable, or for Zoom, Google Meet, Webex and Slack
  huddles. The audio is deleted once the text is written.
- **Small:** a 600 KB exe with no runtime or installer, and no admin rights.
  Measured on Windows 11:

  | State | Private memory | Working set | CPU |
  |---|---|---|---|
  | Waiting, tray icon | 2.8 MB | 19 MB | ~0.1% of one core |
  | In a Teams meeting, reading captions | 3.3 MB | 20 MB | ~2% of one core |

  Whisper runs as a separate process, and only while a batch of audio is
  being transcribed. Its model is not kept in memory between batches.

```
# Weekly sync

Date: 2026-12-21 14:22
Source: Teams captions

- **[14:22:09] Alex Kim:** Morning all, first item is the release date.
- **[14:22:11] Sam Lee:** I can have the build ready by Friday.
```

## Install

1. Download `quietscribe.exe` from Releases, or build it: `cargo build --release`.
2. Run it once. A tray icon appears; double-click it or choose *Open dashboard*.
3. Optional: `quietscribe --install` starts it with Windows (current user only;
   `--uninstall` removes it).

Notes go to `Documents\MeetingNotes`. Settings and the log are in
`%APPDATA%\quietscribe`.

```
quietscribe [--no-tray] [--once] [--open] [--install | --uninstall]
```

## Dashboard

`http://127.0.0.1:8771/` opens a small window, with a toggle for a full view.
It shows:

- the status and the live transcript;
- the meeting language, with a button that applies it to the current Teams meeting;
- a chat notice (Teams): when you join, quietscribe can post a short message
  to the meeting chat saying notes are being taken. It can ask you first
  (the default), always post, or never post. The text can be edited;
- the Whisper fallback: off (the default), only when captions cannot be read,
  or always.

The dashboard listens on 127.0.0.1 only. It refuses requests whose Host or
Origin header is not local.

## Whisper backends

The fallback runs each command below in turn until one gives text. Edit
`backends` in `settings.json` to change them:

```json
"backends": [
  "whisperkey --transcribe --language {lang} {wavs}",
  "whisper-cli -nt -l {lang} -m ggml-base.bin -f {wav}"
]
```

- `{wavs}` passes every file of a batch in one call, `{wav}` makes one call
  per file, and `{lang}` is replaced with `tr` or `en`.
- A backend may print JSON lines (`{"file": ..., "text": ...}`) or plain text
  for a single file.
- [**whisperkey**](https://github.com/ozkanerbatuhan/whisperkey) is the
  default. It is our push-to-talk dictation app (faster-whisper,
  `large-v3-turbo` on a GPU, CPU fallback). `whisperkey --transcribe` loads
  the model once per batch and prints one JSON line per file. From a checkout,
  point the backend at `transcribe.bat`:
  `"C:\\path\\to\\whisperkey\\transcribe.bat --language {lang} {wavs}"`.
- [whisper.cpp](https://github.com/ggml-org/whisper.cpp)'s `whisper-cli` is
  the second choice. It needs no Python; put a model next to it.

Audio is cut into 60-second segments (`segment_secs`). The segments are
16 kHz mono WAV files, one for what you hear (*Others*) and one for the
microphone (*Me*). Silent segments are skipped, and the files are deleted
after transcription unless `keep_audio` is true.

## What was tested

Each item below was run on Windows 11 with the new Teams client (English UI),
in a test meeting with a browser guest:

| | Status |
|---|---|
| Finds a Teams meeting, turns captions on, saves lines with speaker names | ✅ tested |
| Reads and changes the meeting spoken language (EN ↔ TR) | ✅ tested |
| Chat notice: ask on the dashboard, post, never twice a day | ✅ tested |
| Whisper fallback in a Teams meeting (system audio + mic, whisperkey) | ✅ tested |
| Meeting end: last audio transcribed, file saved, audio deleted | ✅ tested |
| Tray, single instance, `--install` / `--uninstall` | ✅ tested |
| Zoom, Google Meet, Webex, Slack detection | ⚠️ window-title rules with unit tests; not yet run against the real apps |
| Teams with a Turkish UI | ⚠️ the button names have Turkish variants, but this was not tried |
| whisper.cpp backend | ⚠️ the command format has a test; not run |

Reports and pull requests are welcome, especially for the ⚠️ rows.

## Consent

Tell people when you take notes. The Teams chat notice exists for that reason.
Recording audio may need everyone's consent where you live. The Whisper
fallback is off by default, and when it is on, the chat notice uses its own
text, which says the meeting audio is being transcribed.

## Build

```
cargo build --release
cargo test
```

Stable Rust, Windows only. The code is split into these modules:

- `src/teams.rs`: Teams UI Automation.
- `src/audio.rs`: WASAPI loopback and microphone capture.
- `src/backend.rs`: the Whisper commands.
- `src/transcript.rs`: merges the sliding caption window into a transcript.

## License

MIT
