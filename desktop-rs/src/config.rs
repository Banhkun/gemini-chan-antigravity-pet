use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DESKTOP_SCALES: [f64; 5] = [0.6, 0.8, 1.0, 1.2, 1.4];
pub const SFX_VOLUMES: [f64; 6] = [0.1, 0.25, 0.5, 0.7, 0.85, 1.0];

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PointI64 {
    pub x: i64,
    pub y: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedConfig {
    pub show_pet: bool,
    pub show_quota_ring: bool,
    pub show_context_ring: bool,
    pub sfx_enabled: bool,
    pub sfx_volume: f64,
    pub show_bubble: bool,
    pub quiet_bubbles: bool,
    pub always_on_top: bool,
    pub show_dock_icon: bool,
    pub auto_mode: bool,
    pub ignore_reduced_motion: bool,
    pub language: String,
    pub side: String,
    pub scale: f64,
    pub quota_selection: String,
    pub skin: String,
    pub pinned: Option<String>,
    pub context_ring_mode: String,
    pub quota_ring_display: String,
    pub context_ring_display: String,
    pub edge_inset: i64,
    pub weekly_quota_segment_mode: String,
    pub weekly_quota_days: Vec<i64>,
    pub weekly_quota_segments: i64,
    pub character_position: Option<PointI64>,
    pub quota_ring_position: Option<PointI64>,
    pub context_ring_position: Option<PointI64>,
}

impl Default for UnifiedConfig {
    fn default() -> Self {
        Self {
            show_pet: true,
            show_quota_ring: true,
            show_context_ring: true,
            sfx_enabled: false,
            sfx_volume: 0.7,
            show_bubble: true,
            quiet_bubbles: true,
            always_on_top: true,
            show_dock_icon: false,
            auto_mode: true,
            ignore_reduced_motion: false,
            language: "en".to_string(),
            side: "left".to_string(),
            scale: 1.0,
            quota_selection: "gemini:5h".to_string(),
            skin: "auto".to_string(),
            pinned: None,
            context_ring_mode: "percent".to_string(),
            quota_ring_display: "always".to_string(),
            context_ring_display: "always".to_string(),
            edge_inset: 0,
            weekly_quota_segment_mode: "schedule".to_string(),
            weekly_quota_days: vec![1, 2, 3, 4, 5, 6, 0],
            weekly_quota_segments: 7,
            character_position: None,
            quota_ring_position: None,
            context_ring_position: None,
        }
    }
}

impl UnifiedConfig {
    pub fn desktop_mask(&self) -> u8 {
        (u8::from(self.show_pet))
            | (u8::from(self.show_quota_ring) << 1)
            | (u8::from(self.show_context_ring) << 2)
    }

    pub fn has_click_rings(&self) -> bool {
        self.show_pet
            && ((self.show_quota_ring && self.quota_ring_display == "click")
                || (self.show_context_ring && self.context_ring_display == "click"))
    }
}

#[derive(Debug, Clone)]
pub struct RuntimePaths {
    pub data_dir: PathBuf,
    pub repo_root: PathBuf,
}

impl RuntimePaths {
    pub fn resolve(repo_root: PathBuf) -> Self {
        let data_dir = std::env::var("GEMINI_CHAN_DATA_DIR")
            .ok()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| {
                dirs::home_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".antigravity-gemini-chan")
            });
        let _ = fs::create_dir_all(&data_dir);
        Self { data_dir, repo_root }
    }

    pub fn unified_config(&self) -> PathBuf {
        self.data_dir.join("unified-config.json")
    }
    pub fn hook_state(&self) -> PathBuf {
        self.data_dir.join("state.json")
    }
    pub fn active_conversation(&self) -> PathBuf {
        self.data_dir.join("active-conversation.json")
    }
    pub fn quota_snapshot(&self) -> PathBuf {
        self.data_dir.join("quota-snapshot.json")
    }
    pub fn quota_refresh(&self) -> PathBuf {
        self.data_dir.join("quota-refresh.json")
    }
    pub fn context_snapshot(&self) -> PathBuf {
        self.data_dir.join("context-snapshot.json")
    }
    pub fn analytics_snapshot(&self) -> PathBuf {
        self.data_dir.join("analytics-snapshot.json")
    }
    pub fn benchmark_freeze_flag(&self) -> PathBuf {
        self.data_dir.join("benchmark-freeze.flag")
    }
    pub fn desktop_toy(&self) -> PathBuf {
        self.data_dir.join("desktop-toy.json")
    }
    pub fn desktop_pid(&self) -> PathBuf {
        self.data_dir.join("desktop-pet.pid")
    }
    pub fn desktop_quit(&self) -> PathBuf {
        self.data_dir.join("desktop-pet-quit.json")
    }
    pub fn custom_quotes(&self) -> PathBuf {
        self.data_dir.join("custom-quotes.json")
    }
    pub fn user_skin_packs(&self) -> PathBuf {
        self.data_dir.join("packs").join("skins")
    }
    pub fn bundled_skin_packs(&self) -> PathBuf {
        self.repo_root.join("assets").join("skins")
    }
    pub fn routine_greetings(&self) -> PathBuf {
        self.data_dir.join("routine-greetings.json")
    }
}

pub fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_json(path: &Path, value: &Value) -> bool {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let Ok(bytes) = serde_json::to_vec_pretty(value) else {
        return false;
    };
    let tmp = path.with_extension("tmp");
    if fs::write(&tmp, &bytes).is_ok() && fs::rename(&tmp, path).is_ok() {
        return true;
    }
    let _ = fs::remove_file(&tmp);
    fs::write(path, &bytes).is_ok()
}

fn normalize_ring_display(mode: Option<&str>, visible: bool) -> String {
    match mode {
        Some("always") => {
            if visible {
                "always".to_string()
            } else {
                "hidden".to_string()
            }
        }
        Some("click") => "click".to_string(),
        Some("hidden") => {
            if visible {
                "always".to_string()
            } else {
                "hidden".to_string()
            }
        }
        _ => {
            if visible {
                "always".to_string()
            } else {
                "hidden".to_string()
            }
        }
    }
}

fn parse_point(v: Option<&Value>) -> Option<PointI64> {
    let obj = v?.as_object()?;
    let x = obj.get("x")?.as_i64()?;
    let y = obj.get("y")?.as_i64()?;
    Some(PointI64 { x, y })
}

pub fn read_unified_config(paths: &RuntimePaths) -> UnifiedConfig {
    let raw = read_json(&paths.unified_config());
    let obj = raw.as_ref().and_then(Value::as_object);
    let mut cfg = UnifiedConfig::default();

    let Some(map) = obj else {
        return cfg;
    };

    let get_bool = |k: &str, d: bool| map.get(k).and_then(Value::as_bool).unwrap_or(d);
    cfg.show_pet = get_bool("showPet", cfg.show_pet);
    cfg.show_quota_ring = get_bool("showQuotaRing", cfg.show_quota_ring);
    cfg.show_context_ring = get_bool("showContextRing", cfg.show_context_ring);
    cfg.sfx_enabled = get_bool("sfxEnabled", cfg.sfx_enabled);
    if let Some(vol) = map.get("sfxVolume").and_then(Value::as_f64) {
        if vol.is_finite() {
            cfg.sfx_volume = vol.clamp(0.0, 1.0);
        }
    }
    cfg.show_bubble = get_bool("showBubble", cfg.show_bubble);
    cfg.quiet_bubbles = get_bool("quietBubbles", cfg.quiet_bubbles);
    cfg.always_on_top = get_bool("alwaysOnTop", cfg.always_on_top);
    cfg.show_dock_icon = get_bool("showDockIcon", cfg.show_dock_icon);
    cfg.auto_mode = get_bool("autoMode", cfg.auto_mode);
    cfg.ignore_reduced_motion = get_bool("ignoreReducedMotion", cfg.ignore_reduced_motion);

    if let Some(lang) = map.get("language").and_then(Value::as_str) {
        if matches!(lang, "en" | "zh" | "zh-TW" | "ja") {
            cfg.language = lang.to_string();
        }
    }
    if let Some(side) = map.get("side").and_then(Value::as_str) {
        if matches!(side, "left" | "right") {
            cfg.side = side.to_string();
        }
    }
    if let Some(scale) = map.get("scale").and_then(Value::as_f64) {
        if DESKTOP_SCALES.iter().any(|s| (*s - scale).abs() < 1e-6) {
            cfg.scale = scale;
        }
    }
    if let Some(qs) = map.get("quotaSelection").and_then(Value::as_str) {
        if matches!(qs, "gemini:weekly" | "gemini:5h" | "claude:weekly" | "claude:5h") {
            cfg.quota_selection = qs.to_string();
        }
    }
    if let Some(skin) = map.get("skin").and_then(Value::as_str) {
        if !skin.is_empty() && skin.len() <= 40 {
            cfg.skin = skin.to_string();
        }
    }
    cfg.pinned = map.get("pinned").and_then(Value::as_str).map(String::from);
    if let Some(mode) = map.get("contextRingMode").and_then(Value::as_str) {
        if matches!(mode, "percent" | "tokens") {
            cfg.context_ring_mode = mode.to_string();
        }
    }
    cfg.quota_ring_display = normalize_ring_display(
        map.get("quotaRingDisplay").and_then(Value::as_str),
        cfg.show_quota_ring,
    );
    cfg.context_ring_display = normalize_ring_display(
        map.get("contextRingDisplay").and_then(Value::as_str),
        cfg.show_context_ring,
    );
    if let Some(inset) = map.get("edgeInset").and_then(Value::as_i64) {
        if (0..=96).contains(&inset) {
            cfg.edge_inset = inset;
        }
    }
    if let Some(mode) = map.get("weeklyQuotaSegmentMode").and_then(Value::as_str) {
        if matches!(mode, "schedule" | "custom" | "off") {
            cfg.weekly_quota_segment_mode = mode.to_string();
        }
    }
    if let Some(days) = map.get("weeklyQuotaDays").and_then(Value::as_array) {
        let parsed: Vec<i64> = days
            .iter()
            .filter_map(Value::as_i64)
            .filter(|d| (0..=6).contains(d))
            .collect();
        if !parsed.is_empty() {
            cfg.weekly_quota_days = parsed;
        }
    }
    if let Some(segs) = map.get("weeklyQuotaSegments").and_then(Value::as_i64) {
        if (2..=20).contains(&segs) {
            cfg.weekly_quota_segments = segs;
        }
    }
    cfg.character_position = parse_point(map.get("characterPosition"));
    cfg.quota_ring_position = parse_point(map.get("quotaRingPosition"));
    cfg.context_ring_position = parse_point(map.get("contextRingPosition"));
    cfg
}

pub fn patch_unified_config(paths: &RuntimePaths, patch: Map<String, Value>) -> bool {
    let mut existing = read_json(&paths.unified_config())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

    for (k, v) in patch {
        if k == "quotaRingDisplay" {
            if let Some(s) = v.as_str() {
                existing.insert("showQuotaRing".to_string(), Value::Bool(s != "hidden"));
            }
        } else if k == "contextRingDisplay" {
            if let Some(s) = v.as_str() {
                existing.insert("showContextRing".to_string(), Value::Bool(s != "hidden"));
            }
        } else if k == "showQuotaRing" {
            if let Some(b) = v.as_bool() {
                let cur = existing
                    .get("quotaRingDisplay")
                    .and_then(Value::as_str)
                    .unwrap_or("always");
                if b && cur == "hidden" {
                    existing.insert("quotaRingDisplay".to_string(), Value::String("always".into()));
                } else if !b && cur != "click" {
                    existing.insert("quotaRingDisplay".to_string(), Value::String("hidden".into()));
                }
            }
        } else if k == "showContextRing" {
            if let Some(b) = v.as_bool() {
                let cur = existing
                    .get("contextRingDisplay")
                    .and_then(Value::as_str)
                    .unwrap_or("always");
                if b && cur == "hidden" {
                    existing.insert("contextRingDisplay".to_string(), Value::String("always".into()));
                } else if !b && cur != "click" {
                    existing.insert("contextRingDisplay".to_string(), Value::String("hidden".into()));
                }
            }
        }
        existing.insert(k, v);
    }
    write_json(&paths.unified_config(), &Value::Object(existing))
}

pub fn reset_desktop_positions(paths: &RuntimePaths) -> bool {
    let mut patch = Map::new();
    patch.insert("characterPosition".into(), Value::Null);
    patch.insert("quotaRingPosition".into(), Value::Null);
    patch.insert("contextRingPosition".into(), Value::Null);
    patch_unified_config(paths, patch)
}

pub fn claim_routine_greeting(paths: &RuntimePaths, date_key: &str, scene: &str) -> bool {
    let path = paths.routine_greetings();
    let mut stored: HashMap<String, Vec<String>> = read_json(&path)
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let key = format!("desktop:{date_key}");
    let entry = stored.entry(key).or_default();
    if entry.iter().any(|s| s == scene) {
        return false;
    }
    entry.push(scene.to_string());
    if let Ok(val) = serde_json::to_value(&stored) {
        write_json(&path, &val);
    }
    true
}
