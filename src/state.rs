use crate::core::engine::{EngineEvent, EngineHandle};
use crate::core::profile::{
    app_data_dir, load_profile, resolve_wallpaper_path, save_profile, Choice,
};
use crate::win::desktops::{
    desktop_registry_wallpaper, is_autostart_enabled, list_desktops, set_autostart_enabled,
    VirtualDesktopInfo, WatcherEvent,
};
use crate::win::monitors::{layout_signature, show_identify_overlays, DisplayInfo};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};

#[derive(Debug, Clone)]
pub struct AppSnapshot {
    pub desktops: Vec<VirtualDesktopInfo>,
    pub selected_desktop: String,
    pub displays: Vec<DisplayInfo>,
    pub selected_display: String,
    pub draft: Vec<Choice>,
    pub dirty: bool,
    pub can_save: bool,
    pub status: String,
    pub status_is_error: bool,
    pub autostart: bool,
}

struct AppData {
    desktops: Vec<VirtualDesktopInfo>,
    active_desktop: String,
    selected_desktop: String,
    displays: Vec<DisplayInfo>,
    selected_display: String,
    saved: Vec<Choice>,
    draft: Vec<Choice>,
    dirty: bool,
    status: String,
    status_is_error: bool,
    autostart: bool,
    layout_sig: String,
}

impl AppData {
    fn populate_missing_draft(&mut self) {
        for desk in &self.desktops {
            for display in &self.displays {
                let exists = self.draft.iter().any(|c| {
                    c.desktop.eq_ignore_ascii_case(&desk.id) && c.monitor == display.id
                });
                if exists {
                    continue;
                }
                let fallback = if !desk.id.eq_ignore_ascii_case(&self.active_desktop) {
                    desktop_registry_wallpaper(&desk.id)
                        .unwrap_or_else(|| display.original_wallpaper.clone())
                } else {
                    display.original_wallpaper.clone()
                };
                self.draft.push(Choice {
                    desktop: desk.id.clone(),
                    monitor: display.id.clone(),
                    value: fallback,
                });
            }
        }
    }

    fn ensure_valid_selections(&mut self) {
        if !self
            .desktops
            .iter()
            .any(|d| d.id.eq_ignore_ascii_case(&self.selected_desktop))
        {
            self.selected_desktop = self.active_desktop.clone();
        }
        if !self.displays.iter().any(|d| d.id == self.selected_display) {
            self.selected_display = self
                .displays
                .iter()
                .find(|d| d.primary)
                .or_else(|| self.displays.first())
                .map(|d| d.id.clone())
                .unwrap_or_default();
        }
    }

    fn can_save(&self) -> bool {
        self.dirty
            || self.displays.iter().any(|d| {
                !self.saved.iter().any(|c| {
                    c.desktop.eq_ignore_ascii_case(&self.selected_desktop) && c.monitor == d.id
                })
            })
    }

    fn snapshot(&self) -> AppSnapshot {
        AppSnapshot {
            desktops: self.desktops.clone(),
            selected_desktop: self.selected_desktop.clone(),
            displays: self.displays.clone(),
            selected_display: self.selected_display.clone(),
            draft: self.draft.clone(),
            dirty: self.dirty,
            can_save: self.can_save(),
            status: self.status.clone(),
            status_is_error: self.status_is_error,
            autostart: self.autostart,
        }
    }
}

pub struct SharedAppState {
    data: Mutex<AppData>,
    engine: Mutex<EngineHandle>,
    engine_events: Mutex<mpsc::Receiver<EngineEvent>>,
    rev: AtomicU64,
}

impl SharedAppState {
    pub fn init() -> Result<Arc<Self>, String> {
        let (event_tx, event_rx) = mpsc::channel();
        let engine = EngineHandle::spawn(event_tx);

        let (desktops, active_desktop) = list_desktops()?;
        let displays = engine.detect_displays()?;
        let saved = load_profile();
        let draft = saved.clone();
        let layout_sig = layout_signature();
        let autostart = is_autostart_enabled();

        let mut data = AppData {
            desktops,
            active_desktop: active_desktop.clone(),
            selected_desktop: active_desktop.clone(),
            displays: displays.clone(),
            selected_display: String::new(),
            saved: saved.clone(),
            draft,
            dirty: false,
            status: String::new(),
            status_is_error: false,
            autostart,
            layout_sig,
        };
        data.populate_missing_draft();
        data.ensure_valid_selections();

        engine.apply(active_desktop, displays, saved, false);

        Ok(Arc::new(Self {
            data: Mutex::new(data),
            engine: Mutex::new(engine),
            engine_events: Mutex::new(event_rx),
            rev: AtomicU64::new(1),
        }))
    }

    fn bump(&self) {
        self.rev.fetch_add(1, Ordering::Relaxed);
    }

    pub fn revision(&self) -> u64 {
        self.rev.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> AppSnapshot {
        self.data.lock().unwrap().snapshot()
    }

    pub fn poll_engine_events(&self) {
        let rx = self.engine_events.lock().unwrap();
        let mut changed = false;
        while let Ok(ev) = rx.try_recv() {
            let mut data = self.data.lock().unwrap();
            match ev {
                EngineEvent::Applied => {
                    if !data.dirty && data.status_is_error {
                        data.status.clear();
                        data.status_is_error = false;
                        changed = true;
                    }
                }
                EngineEvent::Error(msg) => {
                    data.status = msg;
                    data.status_is_error = true;
                    changed = true;
                }
            }
        }
        if changed {
            self.bump();
        }
    }

    pub fn handle_watcher_event(&self, event: WatcherEvent) {
        let fallback = matches!(event, WatcherEvent::FallbackTick);
        let Ok((desktops, active_desktop)) = list_desktops() else {
            return;
        };

        let need_hardware_redetect = {
            let data = self.data.lock().unwrap();
            fallback && data.layout_sig != layout_signature()
        };

        let new_displays = if need_hardware_redetect {
            self.engine.lock().unwrap().detect_displays().ok()
        } else {
            None
        };

        let apply_payload = {
            let mut data = self.data.lock().unwrap();
            let desktop_changed = !data.active_desktop.eq_ignore_ascii_case(&active_desktop);
            let topology_changed = data.desktops != desktops;
            let hardware_changed = new_displays.is_some();

            if let Some(d) = new_displays {
                data.displays = d;
                data.layout_sig = layout_signature();
            }
            data.desktops = desktops;
            data.active_desktop = active_desktop.clone();

            if desktop_changed && !data.dirty {
                data.selected_desktop = active_desktop.clone();
            }
            if hardware_changed || topology_changed {
                data.populate_missing_draft();
            }
            data.ensure_valid_selections();

            if desktop_changed || hardware_changed || topology_changed {
                Some((
                    data.active_desktop.clone(),
                    data.displays.clone(),
                    data.saved.clone(),
                ))
            } else {
                None
            }
        };

        if let Some((active, displays, saved)) = apply_payload {
            self.engine
                .lock()
                .unwrap()
                .apply(active, displays, saved, false);
            self.bump();
        }
    }

    pub fn select_desktop(&self, desktop_id: &str) {
        let mut data = self.data.lock().unwrap();
        if data
            .desktops
            .iter()
            .any(|d| d.id.eq_ignore_ascii_case(desktop_id))
            && !data.selected_desktop.eq_ignore_ascii_case(desktop_id)
        {
            data.selected_desktop = desktop_id.to_string();
            self.bump();
        }
    }

    pub fn select_desktop_index(&self, index: usize) {
        let id = {
            let data = self.data.lock().unwrap();
            data.desktops.get(index).map(|d| d.id.clone())
        };
        if let Some(id) = id {
            self.select_desktop(&id);
        }
    }

    pub fn select_display(&self, display_id: &str) {
        let mut data = self.data.lock().unwrap();
        if data.displays.iter().any(|d| d.id == display_id) && data.selected_display != display_id {
            data.selected_display = display_id.to_string();
            self.bump();
        }
    }

    pub fn set_wallpaper_for(&self, display_id: &str, value: String) {
        let mut data = self.data.lock().unwrap();
        let desktop = data.selected_desktop.clone();
        if let Some(existing) = data
            .draft
            .iter_mut()
            .find(|c| c.desktop.eq_ignore_ascii_case(&desktop) && c.monitor == display_id)
        {
            existing.value = value;
        } else {
            data.draft.push(Choice {
                desktop,
                monitor: display_id.to_string(),
                value,
            });
        }
        data.selected_display = display_id.to_string();
        data.dirty = true;
        data.status = "Unsaved changes".to_string();
        data.status_is_error = false;
        self.bump();
    }

    pub fn set_status_error(&self, message: String) {
        let mut data = self.data.lock().unwrap();
        data.status = message;
        data.status_is_error = true;
        self.bump();
    }

    pub fn discard_changes(&self) {
        let mut data = self.data.lock().unwrap();
        data.draft = data.saved.clone();
        data.populate_missing_draft();
        data.dirty = false;
        data.status.clear();
        data.status_is_error = false;
        self.bump();
    }

    pub fn save_and_apply(&self) {
        let (draft_to_save, active, displays) = {
            let mut data = self.data.lock().unwrap();
            let dir = app_data_dir();
            for c in &data.draft {
                let desk_known = data
                    .desktops
                    .iter()
                    .any(|d| d.id.eq_ignore_ascii_case(&c.desktop));
                let mon_known = data.displays.iter().any(|d| d.id == c.monitor);
                if !desk_known || !mon_known {
                    continue;
                }
                match resolve_wallpaper_path(&c.value, &dir) {
                    Ok(path) if Path::new(&path).exists() => {}
                    Ok(path) => {
                        data.status = format!("Missing file: {path}");
                        data.status_is_error = true;
                        self.bump();
                        return;
                    }
                    Err(e) => {
                        data.status = e;
                        data.status_is_error = true;
                        self.bump();
                        return;
                    }
                }
            }

            if let Err(e) = save_profile(&data.draft) {
                data.status = e;
                data.status_is_error = true;
                self.bump();
                return;
            }

            data.saved = data.draft.clone();
            data.dirty = false;
            data.status.clear();
            data.status_is_error = false;
            (
                data.saved.clone(),
                data.active_desktop.clone(),
                data.displays.clone(),
            )
        };

        self.engine
            .lock()
            .unwrap()
            .apply(active, displays, draft_to_save, false);
        self.bump();
    }

    pub fn toggle_autostart(&self) {
        let target = {
            let data = self.data.lock().unwrap();
            !data.autostart
        };
        match set_autostart_enabled(target) {
            Ok(()) => {
                let mut data = self.data.lock().unwrap();
                data.autostart = target;
                self.bump();
            }
            Err(e) => {
                self.set_status_error(e);
            }
        }
    }

    pub fn identify_displays(&self) {
        let displays = self.data.lock().unwrap().displays.clone();
        show_identify_overlays(displays);
    }

    pub fn shutdown(&self) {
        self.engine.lock().unwrap().shutdown();
    }
}
