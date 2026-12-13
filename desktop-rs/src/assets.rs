use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{read_json, RuntimePaths};
use crate::protocol::SkinRouteMap;
use crate::routine::Routine;

pub const APP_ORIGIN: &str = "http://petapp.localhost";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawAction {
    pub id: String,
    pub label: String,
    pub group: String,
    #[serde(default)]
    pub icon: String,
    #[serde(default = "default_frame_ms")]
    pub frame_ms: u64,
    #[serde(default)]
    pub frames: Vec<String>,
    #[serde(default)]
    pub video: Option<String>,
    #[serde(default = "default_bubble_style")]
    pub bubble_style: String,
    #[serde(default)]
    pub one_shot: Option<bool>,
    #[serde(default)]
    pub idle_ambient: Option<bool>,
    #[serde(default)]
    pub playback_rate: Option<f64>,
}

fn default_frame_ms() -> u64 {
    450
}
fn default_bubble_style() -> String {
    "speech".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedAction {
    pub id: String,
    pub label: String,
    pub group: String,
    pub icon: String,
    pub frame_ms: u64,
    pub frames: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video: Option<String>,
    pub bubble_style: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub one_shot: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_ambient: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playback_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voices: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkinSummary {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub names: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone)]
pub struct SkinPack {
    pub id: String,
    pub name: String,
    pub names: Option<HashMap<String, String>>,
    pub priority: i64,
    pub visual_scale: f64,
    pub period: Option<String>,
    pub routine_slots: Option<Vec<String>>,
    pub calendar: Option<(String, String)>,
    pub overrides: HashMap<String, SkinActionOverride>,
    pub files: HashMap<String, PathBuf>,
}

#[derive(Debug, Clone)]
pub struct SkinActionOverride {
    pub video: Option<String>,
    pub frames: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct QuoteBook {
    pub states: HashMap<String, Vec<String>>,
    pub ambient: Vec<String>,
    pub pout: HashMap<String, String>,
}

pub struct CharacterPack {
    pub name: String,
    pub logo_path: PathBuf,
    pub catalog: Vec<RawAction>,
    pub frames_dir: PathBuf,
    pub videos_dir: PathBuf,
    pub packs: HashMap<String, SkinPack>,
    pub voices: HashMap<String, HashMap<String, Vec<String>>>,
    pub quote_books: HashMap<String, QuoteBook>,
    last_quotes: HashMap<String, String>,
    skin_routes: SkinRouteMap,
}

#[derive(Debug, Clone)]
pub struct ResolvedAssets {
    pub actions: Vec<ResolvedAction>,
    pub active_skin_id: String,
    pub fallback_frame: String,
    pub available_skins: Vec<SkinSummary>,
}

fn parse_quote_book(val: &Value) -> QuoteBook {
    let mut book = QuoteBook::default();
    if let Some(states) = val.get("states").and_then(Value::as_object) {
        for (k, arr) in states {
            if let Some(items) = arr.as_array() {
                let list: Vec<String> = items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !list.is_empty() {
                    book.states.insert(k.clone(), list);
                }
            }
        }
    }
    if let Some(arr) = val.get("ambient").and_then(Value::as_array) {
        book.ambient = arr
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Some(pout) = val.get("pout").and_then(Value::as_object) {
        for (k, v) in pout {
            if let Some(s) = v.as_str() {
                book.pout.insert(k.clone(), s.to_string());
            }
        }
    }
    book
}

fn merge_custom_quotes(book: &mut QuoteBook, custom: &Value) {
    if let Some(states) = custom.get("states").and_then(Value::as_object) {
        for (k, arr) in states {
            if let Some(items) = arr.as_array() {
                let entry = book.states.entry(k.clone()).or_default();
                for item in items.iter().filter_map(Value::as_str) {
                    let trimmed = item.trim();
                    if !trimmed.is_empty() && !entry.iter().any(|e| e == trimmed) {
                        entry.push(trimmed.to_string());
                    }
                }
            }
        }
    }
    if let Some(arr) = custom.get("ambient").and_then(Value::as_array) {
        for item in arr.iter().filter_map(Value::as_str) {
            let trimmed = item.trim();
            if !trimmed.is_empty() && !book.ambient.iter().any(|e| e == trimmed) {
                book.ambient.push(trimmed.to_string());
            }
        }
    }
}

fn scan_skin_dir(dir: &Path, packs: &mut HashMap<String, SkinPack>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let path = e.path();
            if !path.is_dir() {
                return None;
            }
            let id = e.file_name().to_str()?.to_string();
            if id == "auto" || id == "default" {
                return None;
            }
            Some((id, path))
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0));

    for (id, pack_dir) in dirs {
        let manifest_path = pack_dir.join("pack.json");
        let Some(manifest) = read_json(&manifest_path) else {
            continue;
        };
        let mut files = HashMap::new();
        if let Ok(items) = fs::read_dir(&pack_dir) {
            for item in items.filter_map(Result::ok) {
                let p = item.path();
                if p.is_file() {
                    if let Some(name) = item.file_name().to_str() {
                        let lower = name.to_ascii_lowercase();
                        if lower.ends_with(".webm")
                            || lower.ends_with(".png")
                            || lower.ends_with(".webp")
                            || lower.ends_with(".gif")
                        {
                            files.insert(name.to_string(), p);
                        }
                    }
                }
            }
        }

        let (name, names) = match manifest.get("name") {
            Some(Value::String(s)) => (s.clone(), None),
            Some(Value::Object(obj)) => {
                let map: HashMap<String, String> = obj
                    .iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                    .collect();
                let fallback = map.get("en").cloned().unwrap_or_else(|| id.clone());
                (fallback, Some(map))
            }
            _ => (id.clone(), None),
        };
        let priority = manifest.get("priority").and_then(Value::as_i64).unwrap_or(0);
        let visual_scale = manifest
            .get("visualScale")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.4 && *v <= 2.0)
            .unwrap_or(1.0);
        let period = manifest
            .get("period")
            .and_then(Value::as_str)
            .map(String::from);
        let routine_slots = manifest
            .get("autoTrigger")
            .and_then(|t| t.get("routineSlots"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            });
        let calendar = manifest.get("calendar").and_then(|c| {
            let start = c.get("start")?.as_str()?.to_string();
            let end = c.get("end")?.as_str()?.to_string();
            Some((start, end))
        });

        let mut overrides = HashMap::new();
        if let Some(actions) = manifest.get("actions").and_then(Value::as_object) {
            for (action_id, ov) in actions {
                let video = ov
                    .get("video")
                    .and_then(Value::as_str)
                    .filter(|f| files.contains_key(*f))
                    .map(String::from);
                let frames = ov
                    .get("frames")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .filter(|f| files.contains_key(*f))
                            .map(String::from)
                            .collect::<Vec<_>>()
                    })
                    .filter(|v| !v.is_empty());
                if video.is_some() || frames.is_some() {
                    overrides.insert(action_id.clone(), SkinActionOverride { video, frames });
                }
            }
        }

        packs.insert(
            id.clone(),
            SkinPack {
                id,
                name,
                names,
                priority,
                visual_scale,
                period,
                routine_slots,
                calendar,
                overrides,
                files,
            },
        );
    }
}

fn load_voices(voices_dir: &Path) -> HashMap<String, HashMap<String, Vec<String>>> {
    let mut result: HashMap<String, HashMap<String, Vec<String>>> = HashMap::new();
    let Some(root) = read_json(&voices_dir.join("voices.json")) else {
        return result;
    };
    let Some(pets) = root.get("pets").and_then(Value::as_object) else {
        return result;
    };
    let mut inherits: Vec<(String, String)> = Vec::new();
    for (pet_id, spec) in pets {
        let Some(obj) = spec.as_object() else {
            continue;
        };
        if let Some(target) = obj.get("$inherit").and_then(Value::as_str) {
            inherits.push((pet_id.clone(), target.to_string()));
            continue;
        }
        let mut action_map: HashMap<String, Vec<String>> = HashMap::new();
        for (action_id, arr) in obj {
            let Some(items) = arr.as_array() else {
                continue;
            };
            let urls: Vec<String> = items
                .iter()
                .filter_map(Value::as_str)
                .filter_map(|rel| {
                    let clean = rel.trim_start_matches('/');
                    let file_path = voices_dir.join(clean);
                    if file_path.is_file() {
                        Some(format!("{APP_ORIGIN}/assets/voices/{clean}"))
                    } else {
                        None
                    }
                })
                .collect();
            if !urls.is_empty() {
                action_map.insert(action_id.clone(), urls);
            }
        }
        result.insert(pet_id.clone(), action_map);
    }
    for (pet_id, target) in inherits {
        if let Some(base) = result.get(&target).cloned() {
            result.insert(pet_id, base);
        }
    }
    result
}

impl CharacterPack {
    pub fn load(paths: &RuntimePaths, skin_routes: SkinRouteMap) -> Result<Self, String> {
        let sidecar_dir = paths.repo_root.join("sidecars").join("gemini_chan");
        let actions_raw = fs::read_to_string(sidecar_dir.join("actions.json"))
            .map_err(|e| format!("Failed to read actions.json: {e}"))?;
        let catalog: Vec<RawAction> = serde_json::from_str(&actions_raw)
            .map_err(|e| format!("Failed to parse actions.json: {e}"))?;

        let mut packs = HashMap::new();
        scan_skin_dir(&paths.bundled_skin_packs(), &mut packs);
        scan_skin_dir(&paths.user_skin_packs(), &mut packs);

        // Register all discovered skin files into the protocol route map.
        if let Ok(mut map) = skin_routes.write() {
            for pack in packs.values() {
                for (file, path) in &pack.files {
                    map.insert(format!("{}/{}", pack.id, file), path.clone());
                }
            }
        }

        let mut quote_books = HashMap::new();
        let en_val = read_json(&sidecar_dir.join("quotes.json")).unwrap_or(Value::Null);
        let mut en_book = parse_quote_book(&en_val);
        let custom = read_json(&paths.custom_quotes());
        if let Some(ref c) = custom {
            merge_custom_quotes(&mut en_book, c);
        }
        quote_books.insert("en".to_string(), en_book);

        for lang in ["zh", "zh-TW", "ja"] {
            let p = sidecar_dir.join(format!("quotes-{lang}.json"));
            let mut book = read_json(&p)
                .map(|v| parse_quote_book(&v))
                .unwrap_or_default();
            if let Some(lang_custom) = custom
                .as_ref()
                .and_then(|c| c.get("languages"))
                .and_then(|l| l.get(lang))
            {
                merge_custom_quotes(&mut book, lang_custom);
            }
            quote_books.insert(lang.to_string(), book);
        }

        let voices = load_voices(&paths.repo_root.join("assets").join("voices"));

        Ok(Self {
            name: "Gemini-chan".to_string(),
            logo_path: paths.repo_root.join("assets").join("logo.png"),
            catalog,
            frames_dir: paths.repo_root.join("assets").join("states"),
            videos_dir: paths.repo_root.join("assets").join("videos"),
            packs,
            voices,
            quote_books,
            last_quotes: HashMap::new(),
            skin_routes,
        })
    }

    pub fn pool_skin_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.packs.keys().cloned().collect();
        ids.sort();
        ids.insert(0, "default".to_string());
        ids
    }

    pub fn skin_display_name(&self, skin_id: &str) -> String {
        if skin_id == "default" {
            return self.name.clone();
        }
        self.packs
            .get(skin_id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| self.name.clone())
    }

    pub fn skin_visual_scale(&self, skin_id: &str) -> f64 {
        self.packs
            .get(skin_id)
            .map_or(1.0, |p| p.visual_scale)
    }

    pub fn voices_for_action(&self, skin_id: &str, action_id: &str) -> Vec<String> {
        let pet_map = self
            .voices
            .get(skin_id)
            .or_else(|| self.voices.get("default"));
        let Some(map) = pet_map else {
            return Vec::new();
        };
        map.get(action_id)
            .or_else(|| map.get("idle"))
            .cloned()
            .unwrap_or_default()
    }

    pub fn resolve_action_for_skin(&self, skin_id: &str, action_id: &str) -> ResolvedAction {
        let raw = self
            .catalog
            .iter()
            .find(|a| a.id == action_id)
            .or_else(|| self.catalog.iter().find(|a| a.id == "idle"))
            .unwrap_or(&self.catalog[0]);
        let skin = self.packs.get(skin_id);
        let ov = skin.and_then(|s| s.overrides.get(&raw.id));
        let fallback_frame = format!("{APP_ORIGIN}/assets/states/idle_01.png");

        let mut frames: Vec<String> = if let (Some(s), Some(ov_frames)) =
            (skin, ov.and_then(|o| o.frames.as_ref()))
        {
            ov_frames
                .iter()
                .map(|f| format!("{APP_ORIGIN}/gemini-skin/{}/{f}", s.id))
                .collect()
        } else {
            raw.frames
                .iter()
                .filter(|f| self.frames_dir.join(f).is_file())
                .map(|f| format!("{APP_ORIGIN}/assets/states/{f}"))
                .collect()
        };
        if frames.is_empty() {
            frames.push(fallback_frame);
        }

        let default_vid = raw
            .video
            .clone()
            .unwrap_or_else(|| format!("{}.webm", raw.id));
        let video = if let (Some(s), Some(ov_vid)) = (skin, ov.and_then(|o| o.video.as_ref())) {
            Some(format!("{APP_ORIGIN}/gemini-skin/{}/{ov_vid}", s.id))
        } else if ov.and_then(|o| o.frames.as_ref()).is_some() {
            None
        } else if self.videos_dir.join(&default_vid).is_file() {
            Some(format!("{APP_ORIGIN}/assets/videos/{default_vid}"))
        } else {
            None
        };

        ResolvedAction {
            id: raw.id.clone(),
            label: raw.label.clone(),
            group: raw.group.clone(),
            icon: raw.icon.clone(),
            frame_ms: raw.frame_ms,
            frames,
            video,
            bubble_style: raw.bubble_style.clone(),
            one_shot: raw.one_shot,
            idle_ambient: raw.idle_ambient,
            playback_rate: raw.playback_rate,
            voices: self.voices_for_action(skin_id, &raw.id),
        }
    }

    pub fn action_ids(&self) -> HashSet<String> {
        self.catalog.iter().map(|a| a.id.clone()).collect()
    }

    pub fn resolve_active_skin_id(&self, selection: &str, routine: &Routine) -> String {
        if selection != "auto" {
            return if self.packs.contains_key(selection) {
                selection.to_string()
            } else {
                "default".to_string()
            };
        }
        let day = routine.local_date_key.get(5..).unwrap_or("");
        let mut ordered: Vec<&SkinPack> = self.packs.values().collect();
        ordered.sort_by(|a, b| b.priority.cmp(&a.priority));

        for pack in &ordered {
            if let Some((start, end)) = &pack.calendar {
                let in_range = if start <= end {
                    start.as_str() <= day && day <= end.as_str()
                } else {
                    day >= start.as_str() || day <= end.as_str()
                };
                if in_range {
                    return pack.id.clone();
                }
            }
        }
        for pack in &ordered {
            if let Some(slots) = &pack.routine_slots {
                if slots.iter().any(|s| s == routine.slot) {
                    return pack.id.clone();
                }
            } else if pack.period.as_deref() == Some(routine.slot) {
                return pack.id.clone();
            }
        }
        "default".to_string()
    }

    pub fn resolve_assets(&self, selection: &str, routine: &Routine) -> ResolvedAssets {
        let active_skin_id = self.resolve_active_skin_id(selection, routine);
        let skin = self.packs.get(&active_skin_id);
        let _ = &self.skin_routes;

        let fallback_frame = format!("{APP_ORIGIN}/assets/states/idle_01.png");
        let default_frame = self
            .frames_dir
            .join("idle_01.png")
            .is_file()
            .then(|| fallback_frame.clone());

        let actions = self
            .catalog
            .iter()
            .map(|raw| {
                let ov = skin.and_then(|s| s.overrides.get(&raw.id));
                let mut frames: Vec<String> = if let (Some(s), Some(ov_frames)) =
                    (skin, ov.and_then(|o| o.frames.as_ref()))
                {
                    ov_frames
                        .iter()
                        .map(|f| format!("{APP_ORIGIN}/gemini-skin/{}/{f}", s.id))
                        .collect()
                } else {
                    raw.frames
                        .iter()
                        .filter(|f| self.frames_dir.join(f).is_file())
                        .map(|f| format!("{APP_ORIGIN}/assets/states/{f}"))
                        .collect()
                };
                if frames.is_empty() {
                    if let Some(ref df) = default_frame {
                        frames.push(df.clone());
                    }
                }

                let default_vid = raw
                    .video
                    .clone()
                    .unwrap_or_else(|| format!("{}.webm", raw.id));
                let video = if let (Some(s), Some(ov_vid)) =
                    (skin, ov.and_then(|o| o.video.as_ref()))
                {
                    Some(format!("{APP_ORIGIN}/gemini-skin/{}/{ov_vid}", s.id))
                } else if ov.and_then(|o| o.frames.as_ref()).is_some() {
                    None
                } else if self.videos_dir.join(&default_vid).is_file() {
                    Some(format!("{APP_ORIGIN}/assets/videos/{default_vid}"))
                } else {
                    None
                };

                ResolvedAction {
                    id: raw.id.clone(),
                    label: raw.label.clone(),
                    group: raw.group.clone(),
                    icon: raw.icon.clone(),
                    frame_ms: raw.frame_ms,
                    frames,
                    video,
                    bubble_style: raw.bubble_style.clone(),
                    one_shot: raw.one_shot,
                    idle_ambient: raw.idle_ambient,
                    playback_rate: raw.playback_rate,
                    voices: self.voices_for_action(&active_skin_id, &raw.id),
                }
            })
            .collect();

        let mut available_skins = vec![SkinSummary {
            id: "default".to_string(),
            name: "Default".to_string(),
            names: None,
        }];
        let mut pack_list: Vec<&SkinPack> = self.packs.values().collect();
        pack_list.sort_by(|a, b| a.id.cmp(&b.id));
        for p in pack_list {
            available_skins.push(SkinSummary {
                id: p.id.clone(),
                name: p.name.clone(),
                names: p.names.clone(),
            });
        }

        ResolvedAssets {
            actions,
            active_skin_id,
            fallback_frame,
            available_skins,
        }
    }

    pub fn pick_quote(&mut self, id: &str, ambient: bool, language: &str) -> Option<String> {
        let book = self
            .quote_books
            .get(language)
            .or_else(|| self.quote_books.get("en"))?;
        let pool: &[String] = if ambient && !book.ambient.is_empty() {
            &book.ambient
        } else if let Some(list) = book.states.get(id) {
            list
        } else {
            self.quote_books
                .get("en")
                .and_then(|b| {
                    if ambient && !b.ambient.is_empty() {
                        Some(b.ambient.as_slice())
                    } else {
                        b.states.get(id).map(Vec::as_slice)
                    }
                })?
        };
        if pool.is_empty() {
            return None;
        }
        let key = format!("{language}:{id}:{ambient}");
        let last = self.last_quotes.get(&key).map(String::as_str);
        let choices: Vec<&String> = pool
            .iter()
            .filter(|q| Some(q.as_str()) != last)
            .collect();
        let effective = if choices.is_empty() {
            pool.iter().collect()
        } else {
            choices
        };
        let idx = rand::thread_rng().gen_range(0..effective.len());
        let chosen = effective[idx].clone();
        self.last_quotes.insert(key, chosen.clone());
        Some(chosen)
    }

    pub fn pout_quote(&self, reason: &str, language: &str) -> Option<String> {
        self.quote_books
            .get(language)
            .and_then(|b| b.pout.get(reason))
            .or_else(|| self.quote_books.get("en").and_then(|b| b.pout.get(reason)))
            .cloned()
    }
}
