//! Dedicated STA worker thread for zero-latency `IDesktopWallpaper` COM operations.
//!
//! Keeping a warm COM proxy on its own STA thread ensures:
//! 1. The GPUI UI thread is never blocked during wallpaper switches.
//! 2. Switching virtual desktops applies in milliseconds without COM cold-start overhead.
//! 3. Deferred verification passes (220ms and 850ms) catch Windows Shell overwrites.

use crate::core::profile::{
    app_data_dir, is_supported_video_path, resolve_wallpaper_path, Choice,
};
use crate::win::desktops::{active_desktop_id, virtual_desktop_ids};
use crate::win::monitors::{detect_displays, enumerate_screens, DisplayInfo};
use crate::win::video_wallpaper::{VideoAssignment, VideoWallpaperManager};
use crate::win::wallpaper::{ComStaGuard, DesktopWallpaperSession, DWPOS_FILL};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub enum EngineCommand {
    DetectDisplays {
        reply: mpsc::Sender<Result<Vec<DisplayInfo>, String>>,
    },
    Apply {
        active_desktop: String,
        displays: Vec<DisplayInfo>,
        saved: Vec<Choice>,
        force: bool,
    },
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    Applied,
    Error(String),
}

pub struct EngineHandle {
    tx: mpsc::Sender<EngineCommand>,
    thread: Option<JoinHandle<()>>,
}

impl EngineHandle {
    pub fn spawn(event_tx: mpsc::Sender<EngineEvent>) -> Self {
        let (tx, rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("wallpaper-engine".to_string())
            .spawn(move || engine_loop(rx, event_tx))
            .expect("failed to spawn wallpaper engine thread");

        Self {
            tx,
            thread: Some(thread),
        }
    }

    pub fn detect_displays(&self) -> Result<Vec<DisplayInfo>, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(EngineCommand::DetectDisplays { reply: reply_tx })
            .map_err(|_| "Wallpaper engine is not running.".to_string())?;
        reply_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "Timed out detecting displays.".to_string())?
    }

    pub fn apply(
        &self,
        active_desktop: String,
        displays: Vec<DisplayInfo>,
        saved: Vec<Choice>,
        force: bool,
    ) {
        let _ = self.tx.send(EngineCommand::Apply {
            active_desktop,
            displays,
            saved,
            force,
        });
    }

    pub fn shutdown(&mut self) {
        let _ = self.tx.send(EngineCommand::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct PendingVerify {
    active_desktop: String,
    displays: Vec<DisplayInfo>,
    saved: Vec<Choice>,
    remaining_passes: u8,
    next_at: Instant,
}

fn is_still_active(expected_desktop: &str) -> bool {
    if let Some(now) = active_desktop_id() {
        return now.eq_ignore_ascii_case(expected_desktop);
    }
    let ids = virtual_desktop_ids();
    ids.len() == 1 && ids[0].eq_ignore_ascii_case(expected_desktop)
}

fn find_choice<'a>(saved: &'a [Choice], desktop: &str, monitor: &str) -> Option<&'a Choice> {
    saved
        .iter()
        .find(|c| c.desktop.eq_ignore_ascii_case(desktop) && c.monitor == monitor)
}

fn apply_choices(
    session: &DesktopWallpaperSession,
    video_mgr: &VideoWallpaperManager,
    active_desktop: &str,
    displays: &[DisplayInfo],
    saved: &[Choice],
    force: bool,
) -> Result<(), String> {
    if !is_still_active(active_desktop) {
        return Ok(());
    }

    let data_dir = app_data_dir();
    let targets: Vec<Option<&Choice>> = displays
        .iter()
        .map(|d| find_choice(saved, active_desktop, &d.id))
        .collect();

    // Sync live video wallpapers for any monitor assigned a video file
    let mut video_assignments = Vec::new();
    let mut video_errors = Vec::new();
    for (display, choice) in displays.iter().zip(targets.iter()) {
        let Some(c) = choice else {
            continue;
        };
        if is_supported_video_path(Path::new(&c.value)) {
            if Path::new(&c.value).exists() {
                video_assignments.push(VideoAssignment {
                    monitor_id: display.id.clone(),
                    rect: display.rect,
                    path: c.value.clone(),
                });
            } else {
                video_errors.push(format!("{} — Missing video: {}", display.name, c.value));
            }
        }
    }
    video_mgr.sync(video_assignments);

    if targets.iter().all(|t| t.is_none()) {
        return if video_errors.is_empty() {
            Ok(())
        } else {
            Err(video_errors.join("\n"))
        };
    }

    // Fast path: if all attached screens share the exact same static wallpaper, apply in one shell call.
    let screen_count = enumerate_screens().len();
    let all_same_static = displays.len() > 1
        && displays.len() == screen_count
        && targets
            .iter()
            .all(|t| t.map(|c| !is_supported_video_path(Path::new(&c.value))).unwrap_or(false))
        && {
            let first = targets[0].unwrap().value.as_str();
            targets
                .iter()
                .all(|t| t.unwrap().value.eq_ignore_ascii_case(first))
        };

    if all_same_static {
        let common = resolve_wallpaper_path(&targets[0].unwrap().value, &data_dir)?;
        let mut differs = force;
        if !differs {
            for d in displays {
                let current = session.get_wallpaper(&d.id).unwrap_or_default();
                if !current.eq_ignore_ascii_case(&common) {
                    differs = true;
                    break;
                }
            }
        }
        if differs {
            if !Path::new(&common).exists() {
                return Err(format!("Missing file: {common}"));
            }
            if is_still_active(active_desktop) {
                session.set_wallpaper(None, &common)?;
            }
        }
        return Ok(());
    }

    let mut errors = video_errors;
    for (display, choice) in displays.iter().zip(targets.into_iter()) {
        let Some(choice) = choice else {
            continue;
        };
        if is_supported_video_path(Path::new(&choice.value)) {
            continue;
        }
        if !is_still_active(active_desktop) {
            return Ok(());
        }
        match resolve_wallpaper_path(&choice.value, &data_dir) {
            Ok(path) => {
                if !force {
                    if let Ok(current) = session.get_wallpaper(&display.id) {
                        if current.eq_ignore_ascii_case(&path) {
                            continue;
                        }
                    }
                }
                if !Path::new(&path).exists() {
                    errors.push(format!("{} — Missing file: {path}", display.name));
                    continue;
                }
                if is_still_active(active_desktop) {
                    if let Err(e) = session.set_wallpaper(Some(&display.id), &path) {
                        errors.push(format!("{} — {e}", display.name));
                    }
                }
            }
            Err(e) => errors.push(format!("{} — {e}", display.name)),
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

fn ensure_session<'a>(
    session: &'a mut Option<DesktopWallpaperSession>,
    position_set: &mut bool,
) -> Result<&'a DesktopWallpaperSession, String> {
    if session.is_none() {
        *position_set = false;
        *session = Some(DesktopWallpaperSession::connect()?);
    }
    let s = session.as_ref().unwrap();
    if !*position_set {
        if let Ok(pos) = s.get_position() {
            if pos != DWPOS_FILL {
                let _ = s.set_position(DWPOS_FILL);
            }
        }
        *position_set = true;
    }
    Ok(s)
}

fn engine_loop(rx: mpsc::Receiver<EngineCommand>, event_tx: mpsc::Sender<EngineEvent>) {
    let _com = ComStaGuard::init();
    let mut video_mgr = VideoWallpaperManager::spawn();
    let mut session: Option<DesktopWallpaperSession> = None;
    let mut position_set = false;
    let mut pending_verify: Option<PendingVerify> = None;

    loop {
        let cmd = match &pending_verify {
            Some(v) => {
                let wait = v.next_at.saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait) {
                    Ok(c) => Some(c),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => break,
            },
        };

        match cmd {
            Some(EngineCommand::Shutdown) => {
                video_mgr.shutdown();
                break;
            }
            Some(EngineCommand::DetectDisplays { reply }) => {
                session = None;
                position_set = false;
                let res = DesktopWallpaperSession::connect().and_then(|s| {
                    let displays = detect_displays(&s)?;
                    session = Some(s);
                    Ok(displays)
                });
                let _ = reply.send(res);
            }
            Some(EngineCommand::Apply {
                active_desktop,
                displays,
                saved,
                force,
            }) => {
                let result = ensure_session(&mut session, &mut position_set).and_then(|s| {
                    apply_choices(s, &video_mgr, &active_desktop, &displays, &saved, force)
                });
                match result {
                    Ok(()) => {
                        let _ = event_tx.send(EngineEvent::Applied);
                    }
                    Err(err) => {
                        session = None;
                        position_set = false;
                        let _ = event_tx.send(EngineEvent::Error(err));
                    }
                }
                pending_verify = Some(PendingVerify {
                    active_desktop,
                    displays,
                    saved,
                    remaining_passes: 2,
                    next_at: Instant::now() + Duration::from_millis(220),
                });
            }
            None => {
                // Verification pass triggered by timeout
                if let Some(mut v) = pending_verify.take() {
                    if is_still_active(&v.active_desktop) {
                        let result =
                            ensure_session(&mut session, &mut position_set).and_then(|s| {
                                apply_choices(
                                    s,
                                    &video_mgr,
                                    &v.active_desktop,
                                    &v.displays,
                                    &v.saved,
                                    false,
                                )
                            });
                        if let Err(err) = result {
                            session = None;
                            position_set = false;
                            let _ = event_tx.send(EngineEvent::Error(err));
                        }
                    }
                    v.remaining_passes = v.remaining_passes.saturating_sub(1);
                    if v.remaining_passes > 0 {
                        v.next_at = Instant::now() + Duration::from_millis(850);
                        pending_verify = Some(v);
                    }
                }
            }
        }
    }
}
