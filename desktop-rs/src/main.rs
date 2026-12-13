#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assets;
mod config;
mod hit_test;
mod i18n;
mod layout;
mod menu;
mod protocol;
mod routine;
mod state;
mod win32;

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use muda::{ContextMenu, Menu, MenuEvent};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, SystemTime};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Window, WindowBuilder};
use tray_icon::{Icon, TrayIconBuilder};
use wry::{WebContext, WebView, WebViewBuilder};
#[cfg(target_os = "windows")]
use wry::WebViewBuilderExtWindows;

use crate::assets::{CharacterPack, APP_ORIGIN};
use crate::config::{
    now_ms, patch_unified_config, read_unified_config, reset_desktop_positions, write_json,
    PointI64, RuntimePaths, DESKTOP_SCALES, SFX_VOLUMES,
};
use crate::hit_test::{hits_interactive_region, HitRect};
use crate::layout::{
    desktop_anchor_point, docked_ring_point, pet_near_horizontal_edge, place_desktop_window,
    place_ring_pair, place_ring_window, visible_desktop_elements, Bounds, BASE_HEIGHT, BASE_WIDTH,
    SIDEBAR_WIDTH,
};
use crate::menu::build_context_menu;
use crate::protocol::{handle_petapp_request, SkinRouteMap};
use crate::state::{PetEngine, QuotePayload};
use crate::win32::{
    acquire_single_instance, configure_overlay_window, cursor_dip, cursor_physical,
    display_nearest_dip, hide_window, is_alt_pressed, is_fullscreen_foreground, is_workstation_locked,
    jump_to_session,
    primary_display, set_always_on_top, set_click_through, set_window_bounds_dip, show_inactive,
    ScreenPoint,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum OverlayKind {
    Character,
    Quota,
    Context,
}

impl OverlayKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Character => "character",
            Self::Quota => "quota",
            Self::Context => "context",
        }
    }

    fn all() -> [Self; 1] {
        [Self::Character]
    }
}

#[derive(Debug)]
enum UserEvent {
    Ipc { kind: OverlayKind, raw: String },
    PollInput,
    Tick,
    MenuAction(String),
    ToggleVisibility,
}

#[derive(Debug, Deserialize)]
struct IpcEnvelope {
    #[serde(rename = "type")]
    msg_type: String,
    #[serde(default)]
    payload: Value,
    #[serde(default)]
    id: Option<u64>,
}

struct Overlay {
    kind: OverlayKind,
    window: Window,
    webview: WebView,
    hwnd: isize,
    bounds: Bounds,
    scale: f64,
    scale_factor: f64,
    ring_layout: Option<(f64, f64)>,
    ring_center: PointI64,
    hit_regions: Vec<HitRect>,
    ready: bool,
    visible: bool,
    ignored_mouse: Option<bool>,
}

impl Overlay {
    fn dispatch(&self, channel: &str, data: &Value) {
        if !self.ready {
            return;
        }
        if let Ok(json_str) = serde_json::to_string(data) {
            let script = format!("window.__petDispatch && window.__petDispatch({channel:?}, {json_str});");
            let _ = self.webview.evaluate_script(&script);
        }
    }

    fn dispatch_empty(&self, channel: &str) {
        if !self.ready {
            return;
        }
        let script = format!("window.__petDispatch && window.__petDispatch({channel:?});");
        let _ = self.webview.evaluate_script(&script);
    }

    fn resolve_invoke(&self, id: u64, result: &Value) {
        if let Ok(json_str) = serde_json::to_string(result) {
            let script = format!("window.__petResolve && window.__petResolve({id}, {json_str});");
            let _ = self.webview.evaluate_script(&script);
        }
    }

    fn poll_click_through(&mut self, cursor: Option<ScreenPoint>, active_drag: bool) {
        if !self.visible {
            return;
        }
        let ignore = !active_drag
            && cursor.map_or(true, |c| {
                !hits_interactive_region(c, self.bounds.x, self.bounds.y, self.scale, &self.hit_regions)
            });
        if self.ignored_mouse != Some(ignore) {
            set_click_through(self.hwnd, ignore);
            self.ignored_mouse = Some(ignore);
        }
    }

    fn apply_bounds(&mut self, bounds: Bounds, scale: f64, scale_factor: f64) {
        self.bounds = bounds;
        self.scale_factor = scale_factor;
        set_window_bounds_dip(
            self.hwnd,
            bounds.x,
            bounds.y,
            bounds.width,
            bounds.height,
            scale_factor,
        );
        if (self.scale - scale).abs() > 1e-6 {
            self.scale = scale;
            let _ = self.webview.zoom(scale);
            if self.ready {
                self.dispatch_empty("pet:measure");
            }
        }
    }
}

struct DragState {
    kind: OverlayKind,
    cursor_start: ScreenPoint,
    origin_anchor: PointI64,
    moving: bool,
    before_action: String,
}

fn find_repo_root() -> PathBuf {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent().map(Path::to_path_buf);
        while let Some(dir) = cur {
            candidates.push(dir.clone());
            cur = dir.parent().map(Path::to_path_buf);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.clone());
        if let Some(p) = cwd.parent() {
            candidates.push(p.to_path_buf());
        }
    }
    for dir in candidates {
        if dir.join("desktop").join("index.html").is_file()
            && dir.join("sidecars").join("gemini_chan").join("actions.json").is_file()
        {
            return dir;
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn load_tray_icon(logo_path: &Path) -> Option<Icon> {
    let img = image::open(logo_path).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).ok()
}

fn config_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

fn main() {
    let _guard = match acquire_single_instance() {
        Some(g) => g,
        None => return,
    };

    let repo_root = find_repo_root();
    let paths = RuntimePaths::resolve(repo_root.clone());
    let skin_routes: SkinRouteMap = Arc::new(RwLock::new(HashMap::new()));
    let character = match CharacterPack::load(&paths, skin_routes.clone()) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("Failed to load Gemini-chan assets: {err}");
            return;
        }
    };
    let initial_config = read_unified_config(&paths);
    if initial_config.desktop_mask() == 0 {
        // Ensure at least the pet is visible if launched directly as standalone desktop pet
        let mut patch = Map::new();
        patch.insert("showPet".into(), Value::Bool(true));
        patch_unified_config(&paths, patch);
    }
    let initial_config = read_unified_config(&paths);
    let logo_path = character.logo_path.clone();

    let mut engine = PetEngine::new(paths.clone(), character, initial_config);
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy: EventLoopProxy<UserEvent> = event_loop.create_proxy();

    // Shared WebContext under data_dir/webview2-data
    let web_data_dir = paths.data_dir.join("webview2-data");
    let mut web_context = WebContext::new(Some(web_data_dir));

    let mut overlays: HashMap<OverlayKind, Overlay> = HashMap::new();
    for kind in OverlayKind::all() {
        let window = WindowBuilder::new()
            .with_title("Gemini-chan")
            .with_inner_size(LogicalSize::new(BASE_WIDTH, BASE_HEIGHT))
            .with_decorations(false)
            .with_undecorated_shadow(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_always_on_top(engine.config.always_on_top)
            .with_skip_taskbar(!engine.config.show_dock_icon)
            .with_visible(false)
            .build(&event_loop)
            .expect("create overlay window");

        let hwnd = window.hwnd();
        configure_overlay_window(hwnd, !engine.config.show_dock_icon, engine.config.always_on_top);
        set_click_through(hwnd, true);

        let repo_for_proto = repo_root.clone();
        let skins_for_proto = skin_routes.clone();
        let proxy_for_ipc = proxy.clone();

        let builder = WebViewBuilder::with_web_context(&mut web_context)
            .with_transparent(true)
            .with_background_color((0, 0, 0, 0))
            .with_additional_browser_args("--autoplay-policy=no-user-gesture-required")
            .with_custom_protocol("petapp".to_string(), move |_id, req| {
                handle_petapp_request(&repo_for_proto, &skins_for_proto, req)
                    .map(std::borrow::Cow::Owned)
            })
            .with_initialization_script(include_str!("bridge.js"))
            .with_ipc_handler(move |req| {
                let _ = proxy_for_ipc.send_event(UserEvent::Ipc {
                    kind,
                    raw: req.into_body(),
                });
            })
            .with_url(&format!("{APP_ORIGIN}/desktop/index.html"));

        let webview = builder.build(&window).expect("create WebView2 overlay");

        overlays.insert(
            kind,
            Overlay {
                kind,
                window,
                webview,
                hwnd,
                bounds: Bounds {
                    x: 0.0,
                    y: 0.0,
                    width: BASE_WIDTH,
                    height: BASE_HEIGHT,
                },
                scale: 1.0,
                scale_factor: 1.0,
                ring_layout: None,
                ring_center: PointI64 { x: 0, y: 0 },
                hit_regions: Vec::new(),
                ready: false,
                visible: false,
                ignored_mouse: Some(true),
            },
        );
    }

    // System tray
    let mut tray_menu: Menu = build_context_menu(&engine, None, false, None);
    let tray_icon = load_tray_icon(&logo_path);
    let tray = {
        let mut b = TrayIconBuilder::new()
            .with_tooltip("Gemini-chan")
            .with_menu(Box::new(tray_menu.clone()));
        if let Some(ic) = tray_icon {
            b = b.with_icon(ic);
        }
        b.build().ok()
    };

    // Global shortcut Ctrl+Shift+G
    let hotkey_manager = GlobalHotKeyManager::new().ok();
    let toggle_hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyG);
    if let Some(ref mgr) = hotkey_manager {
        let _ = mgr.register(toggle_hotkey);
    }
    let toggle_hotkey_id = toggle_hotkey.id();

    // Forward menu & hotkey events
    let menu_proxy = proxy.clone();
    MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
        let _ = menu_proxy.send_event(UserEvent::MenuAction(ev.id.0));
    }));

    let hk_proxy = proxy.clone();
    GlobalHotKeyEvent::set_event_handler(Some(move |ev: GlobalHotKeyEvent| {
        if ev.id == toggle_hotkey_id && ev.state == HotKeyState::Pressed {
            let _ = hk_proxy.send_event(UserEvent::ToggleVisibility);
        }
    }));

    // Background 40ms input poller + 400ms state ticker (low CPU when idle)
    let timer_proxy = proxy.clone();
    thread::spawn(move || {
        let mut ticks: u64 = 0;
        loop {
            thread::sleep(Duration::from_millis(40));
            if timer_proxy.send_event(UserEvent::PollInput).is_err() {
                break;
            }
            ticks += 1;
            if ticks % 10 == 0 && timer_proxy.send_event(UserEvent::Tick).is_err() {
                break;
            }
        }
    });

    // Spawn standalone read-only SQLite telemetry collector (stat-gated >= 2000ms, zero Antigravity hooks).
    let collector_script = repo_root.join("standalone-telemetry").join("collector.mjs");
    let mut collector_child = if collector_script.is_file() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let node_exe = if Path::new("C:\\Program Files\\nodejs\\node.exe").is_file() {
            "C:\\Program Files\\nodejs\\node.exe"
        } else {
            "node"
        };
        std::process::Command::new(node_exe)
            .arg(&collector_script)
            .env("GEMINI_CHAN_HOST_PID", std::process::id().to_string())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .ok()
    } else {
        None
    };

    // Write PID file
    let pid = std::process::id();
    let started_at = now_ms();
    let _ = write_json(
        &paths.desktop_pid(),
        &json!({ "pid": pid, "startedAt": started_at, "heartbeatAt": started_at }),
    );

    let mut pet_anchor = PointI64 { x: 0, y: 0 };
    let mut overlay_hidden = false;
    let mut fullscreen_hidden = is_fullscreen_foreground() || is_workstation_locked();
    let mut ghost_mode = false;
    let mut last_cursor_phys: Option<(i32, i32)> = None;
    let mut drag: Option<DragState> = None;
    let mut last_report_kind: Option<OverlayKind> = None;
    let mut last_cfg_mtime = config_mtime(&paths.unified_config());
    let mut last_busy_count: usize = 0;
    let mut active_popup_menu: Option<Menu> = None;

    let place_all = |engine: &mut PetEngine,
                     overlays: &mut HashMap<OverlayKind, Overlay>,
                     pet_anchor: &mut PointI64,
                     target_override: Option<PointI64>,
                     dragging: bool| {
        let target = target_override.or(engine.config.character_position);
        let pet_display = target
            .map(|pt| display_nearest_dip(ScreenPoint { x: pt.x as f64, y: pt.y as f64 }))
            .unwrap_or_else(primary_display);
        let placement = place_desktop_window(
            target,
            pet_display.work_area,
            engine.config.scale,
            engine.config.edge_inset,
            &engine.config.side,
        );
        let changed_side = engine.layout_side != placement.side;
        engine.layout_side = placement.side.to_string();

        if let Some(ov) = overlays.get_mut(&OverlayKind::Character) {
            ov.apply_bounds(placement.bounds, placement.scale, pet_display.scale_factor);
        }
        *pet_anchor = desktop_anchor_point(
            placement.bounds.x,
            placement.bounds.y,
            placement.side,
            placement.scale,
            engine.config.edge_inset,
        );
        engine.near_edge = pet_near_horizontal_edge(
            placement.bounds.x,
            placement.bounds.y,
            placement.side,
            placement.scale,
            pet_display.work_area,
        );

        // Place rings
        let q_saved = engine.config.quota_ring_position;
        let c_saved = engine.config.context_ring_position;
        let q_target = q_saved.unwrap_or_else(|| {
            docked_ring_point(true, placement.bounds, placement.side, placement.scale, &engine.config)
        });
        let c_target = c_saved.unwrap_or_else(|| {
            docked_ring_point(false, placement.bounds, placement.side, placement.scale, &engine.config)
        });
        let q_disp = q_saved
            .map(|pt| display_nearest_dip(ScreenPoint { x: pt.x as f64, y: pt.y as f64 }))
            .unwrap_or(pet_display);
        let c_disp = c_saved
            .map(|pt| display_nearest_dip(ScreenPoint { x: pt.x as f64, y: pt.y as f64 }))
            .unwrap_or(pet_display);

        let (q_pl, c_pl) = if engine.config.show_quota_ring && engine.config.show_context_ring {
            place_ring_pair(
                q_target,
                q_disp.work_area,
                q_disp.id,
                c_target,
                c_disp.work_area,
                c_disp.id,
                engine.config.scale,
                engine.config.edge_inset,
            )
        } else {
            (
                place_ring_window(q_target, q_disp.work_area, engine.config.scale, engine.config.edge_inset),
                place_ring_window(c_target, c_disp.work_area, engine.config.scale, engine.config.edge_inset),
            )
        };

        if !(dragging && q_saved.is_some()) {
            if let Some(ov) = overlays.get_mut(&OverlayKind::Quota) {
                ov.apply_bounds(q_pl.bounds, q_pl.scale, q_disp.scale_factor);
                ov.ring_center = q_pl.center;
                ov.ring_layout = Some((q_pl.ring_x, q_pl.ring_y));
                ov.dispatch("pet:ring-layout", &json!({ "x": q_pl.ring_x, "y": q_pl.ring_y }));
            }
        }
        if !(dragging && c_saved.is_some()) {
            if let Some(ov) = overlays.get_mut(&OverlayKind::Context) {
                ov.apply_bounds(c_pl.bounds, c_pl.scale, c_disp.scale_factor);
                ov.ring_center = c_pl.center;
                ov.ring_layout = Some((c_pl.ring_x, c_pl.ring_y));
                ov.dispatch("pet:ring-layout", &json!({ "x": c_pl.ring_x, "y": c_pl.ring_y }));
            }
        }

        changed_side
    };

    let sync_visibility = |engine: &PetEngine,
                           overlays: &mut HashMap<OverlayKind, Overlay>,
                           overlay_hidden: bool,
                           fullscreen_hidden: bool| {
        let vis = visible_desktop_elements(
            &engine.config,
            engine.rings_revealed,
            overlay_hidden || fullscreen_hidden,
        );
        let cur = cursor_dip();
        for kind in OverlayKind::all() {
            let want = match kind {
                OverlayKind::Character => vis.character,
                OverlayKind::Quota | OverlayKind::Context => false,
            };
            if let Some(ov) = overlays.get_mut(&kind) {
                if !ov.ready {
                    continue;
                }
                if want && !ov.visible {
                    ov.visible = true;
                    ov.ignored_mouse = None;
                    ov.poll_click_through(cur, false);
                    show_inactive(ov.hwnd);
                    let mut st = engine.state_for(kind.as_str(), false);
                    if let Some(obj) = st.as_object_mut() {
                        obj.insert("overlayRestored".into(), Value::Bool(true));
                    }
                    ov.dispatch("pet:update", &st);
                } else if !want && ov.visible {
                    ov.dispatch_empty("pet:dismiss-report");
                    ov.dispatch_empty("pet:stop-voice");
                    hide_window(ov.hwnd);
                    ov.visible = false;
                }
            }
        }
    };

    let broadcast_state = |engine: &PetEngine, overlays: &HashMap<OverlayKind, Overlay>| {
        let ctx_vis = overlays
            .get(&OverlayKind::Context)
            .map_or(false, |o| o.visible);
        for kind in OverlayKind::all() {
            if let Some(ov) = overlays.get(&kind) {
                if ov.ready && ov.visible {
                    ov.dispatch("pet:update", &engine.state_for(kind.as_str(), ctx_vis));
                }
            }
        }
    };

    let send_quote = |overlays: &HashMap<OverlayKind, Overlay>, q: &QuotePayload| {
        if let Some(ov) = overlays.get(&OverlayKind::Character) {
            if ov.ready {
                if let Ok(val) = serde_json::to_value(q) {
                    ov.dispatch("pet:quote", &val);
                }
            }
        }
    };

    let play_sound = |engine: &PetEngine, overlays: &HashMap<OverlayKind, Overlay>, scene: &str| {
        if !engine.config.sfx_enabled {
            return;
        }
        for kind in OverlayKind::all() {
            if let Some(ov) = overlays.get(&kind) {
                if ov.ready && ov.visible {
                    ov.dispatch("pet:chime", &Value::String(scene.to_string()));
                    break;
                }
            }
        }
    };

    let refresh_tray_menu = |tray: &Option<tray_icon::TrayIcon>,
                             tray_menu: &mut Menu,
                             engine: &PetEngine,
                             overlay_hidden: bool| {
        if let Some(ref t) = tray {
            *tray_menu = build_context_menu(engine, None, overlay_hidden, None);
            t.set_menu(Some(Box::new(tray_menu.clone())));
        }
    };

    place_all(&mut engine, &mut overlays, &mut pet_anchor, None, false);
    engine.tick(false, false, false);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(StartCause::Init) => {}
            Event::UserEvent(UserEvent::PollInput) => {
                // Hold Alt for instant ghost click-through so you can click any element behind the pets.
                let alt_now = is_alt_pressed();
                let ghost_changed = alt_now != ghost_mode;
                if ghost_changed {
                    ghost_mode = alt_now;
                    if let Some(ov) = overlays.get_mut(&OverlayKind::Character) {
                        ov.dispatch("pet:ghost", &Value::Bool(ghost_mode));
                        if ghost_mode {
                            set_click_through(ov.hwnd, true);
                            ov.ignored_mouse = Some(true);
                        }
                    }
                }

                // Skip DPI/hit-test work completely when the mouse hasn't moved and ghost mode didn't toggle.
                let cur_phys = cursor_physical();
                let cursor_moved = cur_phys != last_cursor_phys;
                if !cursor_moved && !ghost_changed && drag.is_none() {
                    return;
                }
                last_cursor_phys = cur_phys;

                let cur = cursor_dip();
                let dragging_kind = drag.as_ref().map(|d| d.kind);
                if !ghost_mode {
                    for kind in OverlayKind::all() {
                        if let Some(ov) = overlays.get_mut(&kind) {
                            ov.poll_click_through(cur, dragging_kind == Some(kind));
                        }
                    }
                }
                // Feather wand live cursor tracking
                if engine.toy.kind.as_deref() == Some("feather")
                    && dragging_kind != Some(OverlayKind::Character)
                {
                    if let (Some(c), Some(ov)) = (cur, overlays.get(&OverlayKind::Character)) {
                        if ov.visible && ov.ready {
                            let lx = (c.x - ov.bounds.x) / ov.scale;
                            let ly = (c.y - ov.bounds.y) / ov.scale;
                            ov.dispatch("pet:cursor", &json!({ "x": lx, "y": ly }));
                        }
                    }
                }
            }
            Event::UserEvent(UserEvent::Tick) => {
                // Auto-hide for fullscreen apps/games or Windows lock screen (checked at 400ms instead of 66Hz).
                let fs_now = is_fullscreen_foreground() || is_workstation_locked();
                if fs_now != fullscreen_hidden {
                    fullscreen_hidden = fs_now;
                    sync_visibility(&engine, &mut overlays, overlay_hidden, fullscreen_hidden);
                }

                // Reload config if modified externally
                let cur_mtime = config_mtime(&paths.unified_config());
                if cur_mtime != last_cfg_mtime {
                    last_cfg_mtime = cur_mtime;
                    let prev = engine.config.clone();
                    let next = read_unified_config(&paths);
                    if next != prev {
                        let needs_place = prev.side != next.side
                            || (prev.scale - next.scale).abs() > 1e-6
                            || prev.edge_inset != next.edge_inset
                            || prev.show_pet != next.show_pet
                            || prev.show_quota_ring != next.show_quota_ring
                            || prev.show_context_ring != next.show_context_ring
                            || prev.character_position != next.character_position
                            || prev.quota_ring_position != next.quota_ring_position
                            || prev.context_ring_position != next.context_ring_position;
                        if prev.always_on_top != next.always_on_top {
                            for ov in overlays.values() {
                                set_always_on_top(ov.hwnd, next.always_on_top);
                            }
                        }
                        if prev.show_dock_icon != next.show_dock_icon {
                            for ov in overlays.values() {
                                configure_overlay_window(ov.hwnd, !next.show_dock_icon, next.always_on_top);
                            }
                        }
                        if prev.auto_mode != next.auto_mode || prev.pinned != next.pinned {
                            engine.action_selection_revision += 1;
                            engine.clips.cancel();
                            engine.playback.set_locked(!next.auto_mode);
                            let pinned = if next.auto_mode {
                                None
                            } else {
                                Some(next.pinned.as_deref().unwrap_or("idle"))
                            };
                            engine.playback.select(pinned, false, now_ms());
                        }
                        engine.config = next;
                        if needs_place && drag.is_none() {
                            place_all(&mut engine, &mut overlays, &mut pet_anchor, None, false);
                        }
                        sync_visibility(&engine, &mut overlays, overlay_hidden, fullscreen_hidden);
                        refresh_tray_menu(&tray, &mut tray_menu, &engine, overlay_hidden);
                    }
                }

                let pet_vis = overlays
                    .get(&OverlayKind::Character)
                    .map_or(false, |o| o.visible);
                let drag_char = drag
                    .as_ref()
                    .map_or(false, |d| d.kind == OverlayKind::Character && d.moving);
                let fx = engine.tick(pet_vis, drag_char, false);
                if fx.busy_session_count != last_busy_count {
                    last_busy_count = fx.busy_session_count;
                    if let Some(ref t) = tray {
                        let tip = if last_busy_count > 1 {
                            format!("Gemini-chan · {last_busy_count} active sessions")
                        } else {
                            "Gemini-chan".to_string()
                        };
                        let _ = t.set_tooltip(Some(tip));
                    }
                }
                if fx.state_changed {
                    broadcast_state(&engine, &overlays);
                }
                if let Some(q) = fx.quote {
                    send_quote(&overlays, &q);
                }
                if let Some(s) = fx.sound {
                    play_sound(&engine, &overlays, s);
                }
            }
            Event::UserEvent(UserEvent::ToggleVisibility) => {
                overlay_hidden = !overlay_hidden;
                if !overlay_hidden && drag.is_none() {
                    place_all(&mut engine, &mut overlays, &mut pet_anchor, None, false);
                }
                sync_visibility(&engine, &mut overlays, overlay_hidden, fullscreen_hidden);
                refresh_tray_menu(&tray, &mut tray_menu, &engine, overlay_hidden);
            }
            Event::UserEvent(UserEvent::MenuAction(id)) => {
                let mut need_refresh = true;
                if id == "quit" {
                    *control_flow = ControlFlow::Exit;
                    return;
                } else if id == "toggle_freeze" {
                    let flag = paths.benchmark_freeze_flag();
                    if flag.is_file() {
                        let _ = std::fs::remove_file(&flag);
                        overlay_hidden = false;
                        if drag.is_none() {
                            place_all(&mut engine, &mut overlays, &mut pet_anchor, None, false);
                        }
                    } else {
                        let _ = std::fs::write(&flag, "frozen\n");
                        overlay_hidden = true;
                    }
                    sync_visibility(&engine, &mut overlays, overlay_hidden, fullscreen_hidden);
                } else if id == "toggle_visibility" {
                    overlay_hidden = !overlay_hidden;
                    if !overlay_hidden && drag.is_none() {
                        place_all(&mut engine, &mut overlays, &mut pet_anchor, None, false);
                    }
                    sync_visibility(&engine, &mut overlays, overlay_hidden, fullscreen_hidden);
                } else if id == "reset_positions" {
                    if drag.is_none() && reset_desktop_positions(&paths) {
                        engine.config = read_unified_config(&paths);
                        last_cfg_mtime = config_mtime(&paths.unified_config());
                        place_all(&mut engine, &mut overlays, &mut pet_anchor, None, false);
                    }
                } else if id == "feed_tokens" {
                    let s = engine.select_action(Some("eat_tokens"));
                    let lang = engine.config.language.clone();
                    if engine.config.show_bubble {
                        if let Some(txt) = engine.character.pick_quote("eat_tokens", false, &lang) {
                            if let Some(q) = engine.make_quote(txt, Some("love"), true, false) {
                                send_quote(&overlays, &q);
                            }
                        }
                    }
                    let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                    engine.tick(pet_vis, false, true);
                    broadcast_state(&engine, &overlays);
                    if let Some(snd) = s {
                        play_sound(&engine, &overlays, snd);
                    }
                } else if let Some(cid) = id.strip_prefix("dismiss:") {
                    engine.adapter.dismiss_session(cid);
                    let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                    engine.tick(pet_vis, false, true);
                    broadcast_state(&engine, &overlays);
                } else if let Some(kind_str) = id.strip_prefix("hide:") {
                    let key = match kind_str {
                        "character" => "showPet",
                        "quota" => "showQuotaRing",
                        _ => "showContextRing",
                    };
                    let mut patch = Map::new();
                    patch.insert(key.into(), Value::Bool(false));
                    patch_unified_config(&paths, patch);
                    engine.config = read_unified_config(&paths);
                    last_cfg_mtime = config_mtime(&paths.unified_config());
                    if engine.config.desktop_mask() == 0 {
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                    sync_visibility(&engine, &mut overlays, overlay_hidden, fullscreen_hidden);
                    broadcast_state(&engine, &overlays);
                } else if id == "action:__auto" {
                    engine.select_action(None);
                    let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                    engine.tick(pet_vis, false, true);
                    broadcast_state(&engine, &overlays);
                } else if let Some(aid) = id.strip_prefix("action:") {
                    let s = engine.select_action(Some(aid));
                    let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                    engine.tick(pet_vis, false, true);
                    broadcast_state(&engine, &overlays);
                    if let Some(snd) = s {
                        play_sound(&engine, &overlays, snd);
                    }
                } else if id == "toggle:lockAction" {
                    let next_locked = !engine.playback.lock_action;
                    let pinned = if next_locked {
                        Some(engine.playback.selected().unwrap_or("idle").to_string())
                    } else {
                        None
                    };
                    let mut patch = Map::new();
                    patch.insert("autoMode".into(), Value::Bool(!next_locked));
                    patch.insert("pinned".into(), pinned.map_or(Value::Null, Value::String));
                    patch_unified_config(&paths, patch);
                    engine.config = read_unified_config(&paths);
                    last_cfg_mtime = config_mtime(&paths.unified_config());
                    engine.playback.set_locked(next_locked);
                    let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                    engine.tick(pet_vis, false, true);
                    broadcast_state(&engine, &overlays);
                } else if let Some(skin_id) = id.strip_prefix("skin:") {
                    let mut patch = Map::new();
                    patch.insert("skin".into(), Value::String(skin_id.to_string()));
                    patch_unified_config(&paths, patch);
                    engine.config = read_unified_config(&paths);
                    last_cfg_mtime = config_mtime(&paths.unified_config());
                    let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                    engine.tick(pet_vis, false, true);
                    broadcast_state(&engine, &overlays);
                } else if let Some(toy_str) = id.strip_prefix("toy:") {
                    let kind_opt = if toy_str == "none" { None } else { Some(toy_str) };
                    engine.select_toy(kind_opt);
                    let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                    engine.tick(pet_vis, false, true);
                    broadcast_state(&engine, &overlays);
                } else if let Some(bool_key) = id.strip_prefix("bool:") {
                    let cur_val = match bool_key {
                        "showPet" => engine.config.show_pet,
                        "showQuotaRing" => engine.config.show_quota_ring,
                        "showContextRing" => engine.config.show_context_ring,
                        "showDockIcon" => engine.config.show_dock_icon,
                        "alwaysOnTop" => engine.config.always_on_top,
                        "quietBubbles" => engine.config.quiet_bubbles,
                        "showBubble" => engine.config.show_bubble,
                        "sfxEnabled" => engine.config.sfx_enabled,
                        "ignoreReducedMotion" => engine.config.ignore_reduced_motion,
                        _ => false,
                    };
                    let next_val = !cur_val;
                    let mut patch = Map::new();
                    patch.insert(bool_key.into(), Value::Bool(next_val));
                    patch_unified_config(&paths, patch);
                    engine.config = read_unified_config(&paths);
                    last_cfg_mtime = config_mtime(&paths.unified_config());
                    if engine.config.desktop_mask() == 0 {
                        *control_flow = ControlFlow::Exit;
                        return;
                    }
                    if bool_key == "alwaysOnTop" {
                        for ov in overlays.values() {
                            set_always_on_top(ov.hwnd, next_val);
                        }
                    } else if bool_key == "showDockIcon" {
                        for ov in overlays.values() {
                            configure_overlay_window(ov.hwnd, !next_val, engine.config.always_on_top);
                        }
                    }
                    if bool_key == "showPet" {
                        place_all(&mut engine, &mut overlays, &mut pet_anchor, None, false);
                    }
                    sync_visibility(&engine, &mut overlays, overlay_hidden, fullscreen_hidden);
                    let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                    engine.tick(pet_vis, false, true);
                    broadcast_state(&engine, &overlays);
                    if bool_key == "sfxEnabled" && next_val {
                        play_sound(&engine, &overlays, "pet");
                    }
                } else if let Some(rest) = id.strip_prefix("set:") {
                    if let Some((key, val)) = rest.split_once(':') {
                        let mut patch = Map::new();
                        patch.insert(key.into(), Value::String(val.to_string()));
                        patch_unified_config(&paths, patch);
                        engine.config = read_unified_config(&paths);
                        last_cfg_mtime = config_mtime(&paths.unified_config());
                        if engine.config.desktop_mask() == 0 {
                            *control_flow = ControlFlow::Exit;
                            return;
                        }
                        if matches!(key, "side" | "quotaRingDisplay" | "contextRingDisplay") {
                            place_all(&mut engine, &mut overlays, &mut pet_anchor, None, false);
                        }
                        sync_visibility(&engine, &mut overlays, overlay_hidden, fullscreen_hidden);
                        let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                        engine.tick(pet_vis, false, true);
                        broadcast_state(&engine, &overlays);
                    }
                } else if let Some(idx_s) = id.strip_prefix("volume:") {
                    if let Ok(idx) = idx_s.parse::<usize>() {
                        if let Some(&vol) = SFX_VOLUMES.get(idx) {
                            let mut patch = Map::new();
                            patch.insert("sfxVolume".into(), json!(vol));
                            if !engine.config.sfx_enabled {
                                patch.insert("sfxEnabled".into(), Value::Bool(true));
                            }
                            patch_unified_config(&paths, patch);
                            engine.config = read_unified_config(&paths);
                            last_cfg_mtime = config_mtime(&paths.unified_config());
                            broadcast_state(&engine, &overlays);
                            play_sound(&engine, &overlays, "pet");
                        }
                    }
                } else if let Some(idx_s) = id.strip_prefix("scale:") {
                    if let Ok(idx) = idx_s.parse::<usize>() {
                        if let Some(&sc) = DESKTOP_SCALES.get(idx) {
                            let mut patch = Map::new();
                            patch.insert("scale".into(), json!(sc));
                            patch_unified_config(&paths, patch);
                            engine.config = read_unified_config(&paths);
                            last_cfg_mtime = config_mtime(&paths.unified_config());
                            place_all(&mut engine, &mut overlays, &mut pet_anchor, None, false);
                            broadcast_state(&engine, &overlays);
                        }
                    }
                } else {
                    need_refresh = false;
                }
                if need_refresh {
                    refresh_tray_menu(&tray, &mut tray_menu, &engine, overlay_hidden);
                }
            }
            Event::UserEvent(UserEvent::Ipc { kind, raw }) => {
                let Ok(msg) = serde_json::from_str::<IpcEnvelope>(&raw) else {
                    return;
                };
                match msg.msg_type.as_str() {
                    "pet:init" => {
                        let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                        engine.tick(pet_vis, false, false);
                        let ctx_vis = overlays.get(&OverlayKind::Context).map_or(false, |o| o.visible);
                        let mut res = engine.state_for(kind.as_str(), ctx_vis);
                        let ring = overlays
                            .get(&kind)
                            .and_then(|o| o.ring_layout)
                            .map(|(x, y)| json!({ "x": x, "y": y }));
                        if let Some(obj) = res.as_object_mut() {
                            obj.insert("kind".into(), Value::String(kind.as_str().to_string()));
                            if let Some(r) = ring {
                                obj.insert("ring".into(), r);
                            }
                            obj.insert("hostDragCursor".into(), Value::Bool(false));
                            obj.insert("name".into(), Value::String(engine.character.name.clone()));
                            obj.insert("sidebarWidth".into(), json!(SIDEBAR_WIDTH));
                            if kind == OverlayKind::Character {
                                obj.insert(
                                    "actions".into(),
                                    serde_json::to_value(&engine.assets.actions).unwrap_or(Value::Array(vec![])),
                                );
                                if let Some(ref q) = engine.current_quote {
                                    if q.expires_at > now_ms() {
                                        if let Ok(qv) = serde_json::to_value(q) {
                                            obj.insert("quote".into(), qv);
                                        }
                                    }
                                }
                            } else {
                                obj.insert("actions".into(), Value::Array(vec![]));
                            }
                        }
                        if let (Some(id), Some(ov)) = (msg.id, overlays.get(&kind)) {
                            ov.resolve_invoke(id, &res);
                        }
                    }
                    "pet:ready" => {
                        if let Some(ov) = overlays.get_mut(&kind) {
                            ov.ready = true;
                            let _ = ov.webview.zoom(ov.scale);
                            if let Some((rx, ry)) = ov.ring_layout {
                                ov.dispatch("pet:ring-layout", &json!({ "x": rx, "y": ry }));
                            }
                            ov.dispatch_empty("pet:measure");
                        }
                        sync_visibility(&engine, &mut overlays, overlay_hidden, fullscreen_hidden);
                    }
                    "pet:hit-regions" => {
                        if let Ok(rects) = serde_json::from_value::<Vec<HitRect>>(msg.payload) {
                            if rects.len() <= 24 && rects.iter().all(HitRect::is_valid) {
                                let dragging = drag.as_ref().map_or(false, |d| d.kind == kind);
                                if let Some(ov) = overlays.get_mut(&kind) {
                                    ov.hit_regions = rects;
                                    ov.poll_click_through(cursor_dip(), dragging);
                                }
                            }
                        }
                    }
                    "pet:headpat" => {
                        let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                        let drag_char = drag.as_ref().map_or(false, |d| d.kind == OverlayKind::Character && d.moving);
                        let (rings_toggled, quote, sound) = engine.handle_headpat(pet_vis, drag_char);
                        if rings_toggled {
                            sync_visibility(&engine, &mut overlays, overlay_hidden, fullscreen_hidden);
                        }
                        engine.tick(pet_vis, drag_char, true);
                        broadcast_state(&engine, &overlays);
                        if let Some(q) = quote {
                            send_quote(&overlays, &q);
                        }
                        if let Some(s) = sound {
                            play_sound(&engine, &overlays, s);
                        }
                    }
                    "pet:jump-session" => {
                        if let Some(cid) = msg.payload.as_str() {
                            engine.adapter.ack_session_done(cid);
                            // Count how many newer active sessions share the exact same title so Ctrl+K picks the right one.
                            let dup_index = engine
                                .current_state_json
                                .as_ref()
                                .and_then(|st| st.get("sessions"))
                                .and_then(Value::as_array)
                                .map(|arr| {
                                    let target_label = arr
                                        .iter()
                                        .find(|s| s.get("conversationId").and_then(Value::as_str) == Some(cid))
                                        .and_then(|s| s.get("label").and_then(Value::as_str));
                                    let Some(tl) = target_label else { return 0; };
                                    arr.iter()
                                        .take_while(|s| s.get("conversationId").and_then(Value::as_str) != Some(cid))
                                        .filter(|s| s.get("label").and_then(Value::as_str) == Some(tl))
                                        .count()
                                })
                                .unwrap_or(0);
                            jump_to_session(cid, dup_index);
                            let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                            engine.tick(pet_vis, false, true);
                            broadcast_state(&engine, &overlays);
                        }
                    }
                    "pet:dismiss-session" => {
                        if let Some(cid) = msg.payload.as_str() {
                            engine.adapter.dismiss_session(cid);
                            let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                            engine.tick(pet_vis, false, true);
                            broadcast_state(&engine, &overlays);
                        }
                    }
                    "pet:one-shot-ended" => {
                        if let Some(tok) = msg.payload.as_u64() {
                            if engine.one_shot_ended(tok) {
                                let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                                engine.tick(pet_vis, false, false);
                                broadcast_state(&engine, &overlays);
                            }
                        }
                    }
                    "pet:toy-near" => {
                        let manual = msg.payload.as_bool().unwrap_or(false);
                        let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                        let drag_char = drag.as_ref().map_or(false, |d| d.kind == OverlayKind::Character && d.moving);
                        let (quote, sound) = engine.handle_toy_near(manual, pet_vis, drag_char);
                        engine.tick(pet_vis, drag_char, true);
                        broadcast_state(&engine, &overlays);
                        if let Some(q) = quote {
                            send_quote(&overlays, &q);
                        }
                        if let Some(s) = sound {
                            play_sound(&engine, &overlays, s);
                        }
                    }
                    "pet:toy-away" => {
                        engine.select_toy(None);
                        let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                        engine.tick(pet_vis, false, true);
                        broadcast_state(&engine, &overlays);
                        refresh_tray_menu(&tray, &mut tray_menu, &engine, overlay_hidden);
                    }
                    "pet:report-quota" => {
                        if engine.config.show_quota_ring {
                            engine.adapter.refresh_quotas();
                        }
                    }
                    "pet:report-open" => {
                        if kind != OverlayKind::Character {
                            if let Some(prev) = last_report_kind {
                                if prev != kind {
                                    if let Some(ov) = overlays.get(&prev) {
                                        ov.dispatch_empty("pet:dismiss-report");
                                    }
                                }
                            }
                            last_report_kind = Some(kind);
                        }
                    }
                    "pet:menu" => {
                        if let Some(ov) = overlays.get(&kind) {
                            let dismiss_cid = msg.payload.as_str().or_else(|| {
                                engine
                                    .current_state_json
                                    .as_ref()
                                    .and_then(|v| v.get("conversationId"))
                                    .and_then(Value::as_str)
                            });
                            let popup = build_context_menu(
                                &engine,
                                Some(kind.as_str()),
                                overlay_hidden,
                                dismiss_cid,
                            );
                            let pos = cursor_physical().map(|(x, y)| {
                                muda::dpi::Position::Physical(muda::dpi::PhysicalPosition::new(x, y))
                            });
                            unsafe {
                                popup.show_context_menu_for_hwnd(ov.hwnd, pos);
                            }
                            active_popup_menu = Some(popup);
                        }
                    }
                    "pet:drag-start" => {
                        if drag.is_none() {
                            if let (Some(x), Some(y)) = (
                                msg.payload.get("x").and_then(Value::as_f64),
                                msg.payload.get("y").and_then(Value::as_f64),
                            ) {
                                if x.is_finite() && y.is_finite() {
                                    let anchor = if kind == OverlayKind::Character {
                                        pet_anchor
                                    } else {
                                        overlays
                                            .get(&kind)
                                            .map_or(PointI64 { x: 0, y: 0 }, |o| o.ring_center)
                                    };
                                    drag = Some(DragState {
                                        kind,
                                        cursor_start: ScreenPoint { x, y },
                                        origin_anchor: anchor,
                                        moving: false,
                                        before_action: engine.last_action_id.clone(),
                                    });
                                    if let Some(ov) = overlays.get_mut(&kind) {
                                        ov.poll_click_through(Some(ScreenPoint { x, y }), true);
                                    }
                                }
                            }
                        }
                    }
                    "pet:drag-move" => {
                        if let Some(ref mut d) = drag {
                            if d.kind == kind {
                                if let (Some(x), Some(y)) = (
                                    msg.payload.get("x").and_then(Value::as_f64),
                                    msg.payload.get("y").and_then(Value::as_f64),
                                ) {
                                    let dx = x - d.cursor_start.x;
                                    let dy = y - d.cursor_start.y;
                                    let started = !d.moving && dx.hypot(dy) >= 5.0;
                                    if started {
                                        d.moving = true;
                                    }
                                    if d.moving {
                                        let target = PointI64 {
                                            x: (d.origin_anchor.x as f64 + dx).round() as i64,
                                            y: (d.origin_anchor.y as f64 + dy).round() as i64,
                                        };
                                        if kind == OverlayKind::Character {
                                            let changed_side = place_all(
                                                &mut engine,
                                                &mut overlays,
                                                &mut pet_anchor,
                                                Some(target),
                                                true,
                                            );
                                            if started || changed_side {
                                                engine.tick(true, true, true);
                                                broadcast_state(&engine, &overlays);
                                            }
                                        } else {
                                            let disp = display_nearest_dip(ScreenPoint { x, y });
                                            let pl = place_ring_window(
                                                target,
                                                disp.work_area,
                                                engine.config.scale,
                                                engine.config.edge_inset,
                                            );
                                            if let Some(ov) = overlays.get_mut(&kind) {
                                                ov.apply_bounds(pl.bounds, pl.scale, disp.scale_factor);
                                                ov.ring_center = pl.center;
                                                ov.ring_layout = Some((pl.ring_x, pl.ring_y));
                                                ov.dispatch(
                                                    "pet:ring-layout",
                                                    &json!({ "x": pl.ring_x, "y": pl.ring_y }),
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    "pet:drag-cancel" => {
                        if drag.as_ref().map_or(false, |d| d.kind == kind) {
                            drag = None;
                            if let Some(ov) = overlays.get_mut(&kind) {
                                ov.poll_click_through(cursor_dip(), false);
                            }
                            let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                            engine.tick(pet_vis, false, false);
                            broadcast_state(&engine, &overlays);
                        }
                    }
                    "pet:drag-end" => {
                        let moved = if let Some(finished) = drag.take() {
                            if finished.kind == kind {
                                if let Some(ov) = overlays.get_mut(&kind) {
                                    ov.poll_click_through(cursor_dip(), false);
                                }
                                if finished.moving {
                                    let pos_key = match kind {
                                        OverlayKind::Character => "characterPosition",
                                        OverlayKind::Quota => "quotaRingPosition",
                                        OverlayKind::Context => "contextRingPosition",
                                    };
                                    let saved_pt = if kind == OverlayKind::Character {
                                        pet_anchor
                                    } else {
                                        overlays
                                            .get(&kind)
                                            .map_or(PointI64 { x: 0, y: 0 }, |o| o.ring_center)
                                    };
                                    let mut patch = Map::new();
                                    patch.insert(
                                        pos_key.into(),
                                        json!({ "x": saved_pt.x, "y": saved_pt.y }),
                                    );
                                    patch_unified_config(&paths, patch);
                                    engine.config = read_unified_config(&paths);
                                    last_cfg_mtime = config_mtime(&paths.unified_config());
                                    if finished.before_action != "sleeping" || kind == OverlayKind::Character {
                                        engine.adapter.interact();
                                    }
                                }
                                let pet_vis = overlays.get(&OverlayKind::Character).map_or(false, |o| o.visible);
                                engine.tick(pet_vis, false, kind == OverlayKind::Character);
                                broadcast_state(&engine, &overlays);
                                finished.moving
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        if let (Some(id), Some(ov)) = (msg.id, overlays.get(&kind)) {
                            ov.resolve_invoke(id, &Value::Bool(moved));
                        }
                    }
                    _ => {}
                }
            }
            Event::LoopDestroyed => {
                if let Some(ref mut child) = collector_child {
                    let _ = child.kill();
                }
                let _ = (&tray, &hotkey_manager, &active_popup_menu);
                let _ = std::fs::remove_file(paths.desktop_pid());
            }
            _ => {}
        }
    });
}
