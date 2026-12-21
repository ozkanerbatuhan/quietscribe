#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! quietscribe: background meeting transcripts for Windows.
//!
//! Sits in the tray. When a meeting starts it reads the live captions (Teams),
//! or records what you hear plus your microphone and runs a local Whisper
//! (any app). Notes are Markdown files in Documents\MeetingNotes.

mod app;
mod audio;
mod backend;
mod config;
mod dashboard;
mod detect;
mod teams;
mod transcript;
mod uia;
mod win;

use std::sync::atomic::Ordering;
use std::time::Duration;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::GetLastError;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::*;

const PORT: u16 = 8771;
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

fn usage() -> &'static str {
    "quietscribe [--no-tray] [--once] [--open] [--install | --uninstall]\n\
     \n  --no-tray    run in the console without a tray icon\
     \n  --once       exit after the first meeting\
     \n  --open       open the dashboard at start\
     \n  --install    start with Windows (current user, no admin)\
     \n  --uninstall  remove the autostart entry"
}

fn set_autostart(on: bool) -> windows::core::Result<()> {
    unsafe {
        let mut key = HKEY::default();
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY),
            0,
            KEY_SET_VALUE,
            &mut key,
        )
        .ok()?;
        let res = if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let value: Vec<u16> = format!("\"{}\"", exe.display())
                .encode_utf16()
                .chain([0])
                .collect();
            let bytes = std::slice::from_raw_parts(value.as_ptr() as *const u8, value.len() * 2);
            RegSetValueExW(key, w!("quietscribe"), 0, REG_SZ, Some(bytes)).ok()
        } else {
            RegDeleteValueW(key, w!("quietscribe")).ok()
        };
        let _ = RegCloseKey(key);
        res
    }
}

/// Small standalone window (Edge/Chrome app mode), else the default browser.
fn open_dashboard() {
    let url = format!("http://127.0.0.1:{PORT}/");
    let mut candidates = vec![];
    for var in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
        if let Ok(base) = std::env::var(var) {
            let base = std::path::PathBuf::from(base);
            candidates.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
            candidates.push(base.join(r"Google\Chrome\Application\chrome.exe"));
        }
    }
    for exe in candidates {
        if exe.is_file()
            && std::process::Command::new(&exe)
                .arg(format!("--app={url}"))
                .spawn()
                .is_ok()
        {
            // A running browser ignores --window-size, so size the window ourselves.
            std::thread::spawn(|| {
                for _ in 0..30 {
                    std::thread::sleep(Duration::from_millis(500));
                    unsafe {
                        if let Ok(h) = FindWindowW(w!("Chrome_WidgetWin_1"), w!("quietscribe")) {
                            let _ = MoveWindow(h, 20, 20, 420, 680, true);
                            return;
                        }
                    }
                }
            });
            return;
        }
    }
    let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
}

/// A plain round tray icon, drawn in code so the repo needs no image files.
fn icon(active: bool) -> Icon {
    let n = 32u32;
    let mut rgba = Vec::with_capacity((n * n * 4) as usize);
    let (r, g, b) = if active { (220, 38, 38) } else { (79, 70, 229) };
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = (x as f32 - 15.5, y as f32 - 15.5);
            let d = (dx * dx + dy * dy).sqrt();
            let a = ((14.5 - d).clamp(0.0, 1.0) * 255.0) as u8;
            // a white "page" bar in the middle
            let bar = (9..23).contains(&x) && [11u32, 15, 19].contains(&y);
            let (cr, cg, cb) = if bar { (255, 255, 255) } else { (r, g, b) };
            rgba.extend_from_slice(&[cr, cg, cb, a]);
        }
    }
    Icon::from_rgba(rgba, n, n).expect("icon")
}

fn main() {
    // The release build has no console of its own; borrow the caller's so
    // --help, --install and --no-tray can print.
    unsafe {
        let _ = windows::Win32::System::Console::AttachConsole(
            windows::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    if flag("--help") || flag("-h") {
        println!("{}", usage());
        return;
    }
    if flag("--install") || flag("--uninstall") {
        let on = flag("--install");
        match set_autostart(on) {
            Ok(()) => println!(
                "{}",
                if on {
                    "quietscribe will start with Windows."
                } else {
                    "Autostart removed."
                }
            ),
            Err(e) => eprintln!("Autostart change failed: {e}"),
        }
        return;
    }

    // One copy per user session.
    unsafe {
        let _ = CreateMutexW(None, true, w!("Local\\quietscribe"));
        if GetLastError() == windows::Win32::Foundation::ERROR_ALREADY_EXISTS {
            open_dashboard();
            return;
        }
    }

    let (shared, rx) = app::Shared::new();
    if let Err(e) = dashboard::start(PORT, shared.clone()) {
        shared.log(format!("Dashboard not started on port {PORT}: {e}"));
    } else {
        shared.log(format!("Dashboard: http://127.0.0.1:{PORT}/"));
    }
    if flag("--open") {
        open_dashboard();
    }

    let once = flag("--once");
    let worker_shared = shared.clone();
    let worker = std::thread::spawn(move || app::run(worker_shared, rx, once));

    if flag("--no-tray") {
        let _ = worker.join();
        return;
    }

    let menu = Menu::new();
    let open = MenuItem::new("Open dashboard", true, None);
    let folder = MenuItem::new("Open notes folder", true, None);
    let quit = MenuItem::new("Quit", true, None);
    let _ = menu.append_items(&[&open, &folder, &PredefinedMenuItem::separator(), &quit]);
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("quietscribe: waiting for a meeting")
        .with_icon(icon(false))
        .build()
        .expect("tray icon");

    let (open_id, folder_id, quit_id) = (open.id().clone(), folder.id().clone(), quit.id().clone());
    let menu_shared = shared.clone();
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        if e.id == open_id {
            open_dashboard();
        } else if e.id == folder_id {
            menu_shared.send(app::Command::OpenFolder);
        } else if e.id == quit_id {
            menu_shared.stop.store(true, Ordering::Relaxed);
            unsafe { PostQuitMessage(0) };
        }
    }));

    // Message loop; a timer keeps the tray tooltip and colour in step with the state.
    unsafe {
        let _ = SetTimer(None, 1, 2000, None);
        let mut msg = MSG::default();
        let mut last = String::new();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_TIMER {
                let (status, meeting) = shared.with(|s| (s.status.clone(), s.meeting.clone()));
                let now = format!("{status}|{meeting}");
                if now != last {
                    let active = status == "in meeting";
                    let tip = if active {
                        format!("quietscribe: recording {meeting}")
                    } else {
                        "quietscribe: waiting for a meeting".into()
                    };
                    let _ = tray.set_tooltip(Some(tip.chars().take(120).collect::<String>()));
                    let _ = tray.set_icon(Some(icon(active)));
                    last = now;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    shared.stop.store(true, Ordering::Relaxed);
    let _ = worker.join();
}
