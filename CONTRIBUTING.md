# Contributing

Thanks for taking a look. quietscribe is a small native Windows app in Rust, without a runtime or a
web framework.

## Getting set up

```
git clone https://github.com/ozkanerbatuhan/quietscribe
cd quietscribe
cargo build
cargo test
```

You need Windows and stable Rust. The tests need no meeting app. To try a change end to end, use a
test meeting with yourself, for example a browser guest in a second window.

## Picking something

- Issues labelled `good first issue` are small and say which file to open.
- `help wanted` issues are larger. If one says "write your plan here", please do that first, so
  nobody builds the wrong thing.
- Write a short comment on the issue before you start, so two people do not do the same work.
- One topic per pull request.

The rows marked ⚠️ under "What was tested" in the README are a good place to start. A report from a
real Zoom, Meet, Webex or Slack meeting helps even without code.

## House rules

- **Nothing leaves the computer.** No telemetry and no network calls. The dashboard listens on
  127.0.0.1 only.
- **Consent stays visible.** Recording is off by default, and the chat notice must keep working.
- **Stay small.** The exe is about 600 KB and uses about 3 MB while waiting. Say in the pull
  request if a change adds a dependency or grows either noticeably.
- **No real meeting content** in issues, tests or screenshots: no names, no room codes, no
  transcripts of other people.
- Window and button names differ between languages and app versions. Write down which version and
  language you looked at.
- English in code, comments, UI text and commits.

## AI-assisted contributions

AI tools are welcome. Two conditions:

1. You have read and understood every line you submit, and you can explain it in review.
2. The pull request says which parts an AI tool wrote or changed, in one line.
