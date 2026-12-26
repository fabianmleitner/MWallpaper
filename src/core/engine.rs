//! Dedicated STA worker thread coordinating display detection (`IDesktopWallpaper`) and
//! hardware-accelerated zero-fade Direct3D 11 + MFPlay rendering (`DesktopLayerManager`).

use crate::core::profile::{is_supported_video_path, parse_hex_color, Choice};
use crate::win::desktops::{active_desktop_id, virtual_desktop_ids};
use crate::win::monitors::{detect_displays, DisplayInfo};
use crate::win::video_wallpaper::{DesktopLayerManager, LayerAssignment, LayerContent};
use crate::win::wallpaper::{ComStaGuard, DesktopWallpaperSession};
use std::path::Path;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub enum EngineCommand {
    DetectDisplays {
        reply: mpsc::Sender<Result<Vec<DisplayInfo>, String>>,
    },
    Apply {
        active_desktop: String,
        displays: Vec<DisplayInfo>,
        saved: Vec<Choice>,
    },
    SetVideoMuted(bool),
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
        _force: bool,
    ) {
        let _ = self.tx.send(EngineCommand::Apply {
            active_desktop,
            displays,
            saved,
        });
    }

    pub fn set_video_muted(&self, muted: bool) {
        let _ = self.tx.send(EngineCommand::SetVideoMuted(muted));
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

fn is_still_active(expected_desktop: &str) -> bool {
    if let Some(now) = active_desktop_id() {
        return now.eq_ignore_ascii_case(expected_desktop);
    }
    let ids = virtual_desktop_ids();
    ids.is_empty() || (ids.len() == 1 && ids[0].eq_ignore_ascii_case(expected_desktop))
}

fn find_choice<'a>(saved: &'a [Choice], desktop: &str, monitor: &str) -> Option<&'a Choice> {
    saved
        .iter()
        .find(|c| c.desktop.eq_ignore_ascii_case(desktop) && c.monitor == monitor)
}

fn apply_choices(
    layer_mgr: &DesktopLayerManager,
    active_desktop: &str,
    displays: &[DisplayInfo],
    saved: &[Choice],
) -> Result<(), String> {
    if !is_still_active(active_desktop) {
        return Ok(());
    }

    let mut assignments = Vec::with_capacity(displays.len());
    let mut errors = Vec::new();

    for display in displays {
        let Some(choice) = find_choice(saved, active_desktop, &display.id) else {
            continue;
        };

        if let Some((r, g, b)) = parse_hex_color(&choice.value) {
            assignments.push(LayerAssignment {
                monitor_id: display.id.clone(),
                rect: display.rect,
                content: LayerContent::Color(r, g, b),
            });
        } else if is_supported_video_path(Path::new(&choice.value)) {
            if Path::new(&choice.value).exists() {
                assignments.push(LayerAssignment {
                    monitor_id: display.id.clone(),
                    rect: display.rect,
                    content: LayerContent::Video(choice.value.clone()),
                });
            } else {
                errors.push(format!("{} — Missing video: {}", display.name, choice.value));
            }
        } else if Path::new(&choice.value).exists() {
            assignments.push(LayerAssignment {
                monitor_id: display.id.clone(),
                rect: display.rect,
                content: LayerContent::Image(choice.value.clone()),
            });
        } else {
            errors.push(format!("{} — Missing file: {}", display.name, choice.value));
        }
    }

    layer_mgr.sync(assignments);

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

fn engine_loop(rx: mpsc::Receiver<EngineCommand>, event_tx: mpsc::Sender<EngineEvent>) {
    let _com = ComStaGuard::init();
    let mut layer_mgr = DesktopLayerManager::spawn();

    while let Ok(cmd) = rx.recv() {
        match cmd {
            EngineCommand::SetVideoMuted(muted) => {
                layer_mgr.set_muted(muted);
            }
            EngineCommand::Shutdown => {
                layer_mgr.shutdown();
                break;
            }
            EngineCommand::DetectDisplays { reply } => {
                let res = DesktopWallpaperSession::connect().and_then(|s| detect_displays(&s));
                let _ = reply.send(res);
            }
            EngineCommand::Apply {
                active_desktop,
                displays,
                saved,
            } => match apply_choices(&layer_mgr, &active_desktop, &displays, &saved) {
                Ok(()) => {
                    let _ = event_tx.send(EngineEvent::Applied);
                }
                Err(err) => {
                    let _ = event_tx.send(EngineEvent::Error(err));
                }
            },
        }
    }
}
