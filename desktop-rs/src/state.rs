use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

use crate::assets::{CharacterPack, ResolvedAction, ResolvedAssets};
use crate::config::{claim_routine_greeting, now_ms, read_json, write_json, RuntimePaths, UnifiedConfig};
use crate::i18n::{format_percent, quota_name, toy_reply, work_poke_line, QUOTA_ENTRIES};
use crate::routine::{evaluate_routine, pick_routine_ambient, resolve_sleep_edge_clip, Routine};

pub const ONE_SHOT_MS: i64 = 5_500;
pub const CLIP_TIMEOUT_MS: i64 = 12_000;
pub const PREVIEW_MS: i64 = 12_000;
pub const MIN_DISPLAY_MS: i64 = 5_000;
pub const BUBBLE_DURATION_MS: i64 = 6_200;
const WORK_POKE_WINDOW_MS: i64 = 2_400;
const IDLE_POKE_WINDOW_MS: i64 = 6_000;
const TOY_COOLDOWN_MS: i64 = 3_200;
const WAKE_TAP_MS: i64 = 400;
const NAP_AFTER_MS: i64 = 5 * 60_000;
const WORK_POSE_MS: i64 = 5_000;
const WORK_TO_IDLE_HOLD_MS: i64 = 2_200;
const WORK_LEASE_MS: i64 = 90_000;
const TERMINAL_WORK_LEASE_MS: i64 = 180_000;
const LOW_QUOTA_THRESHOLD: f64 = 0.2;
const QUOTA_SNAPSHOT_MAX_AGE_MS: i64 = 20 * 60_000;

fn quiet_period_ms() -> i64 {
    6_000 + (rand::thread_rng().gen::<f64>() * 5_000.0) as i64
}

pub fn is_work_phase(id: &str) -> bool {
    matches!(
        id,
        "thinking" | "coding" | "wrench" | "reading" | "searching" | "holo_desk" | "holo_panels"
    )
}

pub fn is_working(id: &str) -> bool {
    id == "sweat" || is_work_phase(id)
}

pub fn is_petting(id: &str) -> bool {
    id == "petting" || id == "pet_nuzzle"
}

pub fn sound_for_action(id: Option<&str>) -> Option<&'static str> {
    match id {
        Some("petting") => Some("pet"),
        Some("done" | "proud" | "reset_hype") => Some("done"),
        _ => None,
    }
}

fn work_pool(phase: &str) -> &'static [&'static str] {
    match phase {
        "thinking" => &["thinking", "brainstorm", "notes", "holo_panels"],
        "coding" => &["coding", "holo_desk", "holo_panels", "thinking"],
        "wrench" => &["wrench", "holo_panels", "coding", "notes"],
        "reading" => &["reading", "notes", "thinking", "holo_panels"],
        "searching" => &["searching", "reading", "notes", "holo_panels"],
        "holo_desk" => &["holo_desk"],
        "holo_panels" => &["holo_panels"],
        _ => &["thinking"],
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPetSlot {
    pub conversation_id: String,
    pub label: String,
    pub pet_name: String,
    pub visual_scale: f64,
    pub state: String,
    pub action: ResolvedAction,
    pub is_busy: bool,
    pub is_waiting: bool,
    pub is_error: bool,
    pub is_focused: bool,
    pub task_done: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaPool {
    pub id: String,
    pub name: String,
    pub fraction: f64,
    pub reset_time: Option<String>,
    pub percentage: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotePayload {
    pub id: u64,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interactive: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dream: Option<bool>,
    pub expires_at: i64,
}

#[derive(Debug, Clone)]
pub struct SleepTaps {
    first_tap: Option<i64>,
}

impl SleepTaps {
    pub fn new() -> Self {
        Self { first_tap: None }
    }
    pub fn reset(&mut self) {
        self.first_tap = None;
    }
    pub fn tap(&mut self, now: i64) -> bool {
        if let Some(first) = self.first_tap {
            if now >= first && now - first <= WAKE_TAP_MS {
                self.reset();
                return true;
            }
        }
        self.first_tap = Some(now);
        false
    }
}

#[derive(Debug, Clone)]
pub struct PokeReaction {
    pub id: String,
    pub token: String,
    pub until: i64,
}

pub struct PokeOutcome {
    pub id: String,
    pub reason: Option<&'static str>,
    pub text: Option<String>,
}

pub struct PetPokes {
    taps: Vec<i64>,
    working: Option<bool>,
    reaction: Option<PokeReaction>,
    sequence: u64,
}

impl PetPokes {
    pub fn new() -> Self {
        Self {
            taps: Vec::new(),
            working: None,
            reaction: None,
            sequence: 0,
        }
    }

    pub fn reset(&mut self) {
        self.taps.clear();
        self.reaction = None;
    }

    pub fn resolve(&mut self, work: Option<&str>, now: i64) -> Option<PokeReaction> {
        let busy = work.map_or(false, is_working);
        if self.working != Some(busy) {
            self.taps.clear();
            self.working = Some(busy);
        }
        if let Some(ref r) = self.reaction {
            if r.until <= now {
                self.reaction = None;
            }
        }
        self.reaction.clone()
    }

    pub fn react(
        &mut self,
        work_state: Option<&str>,
        now: i64,
        language: &str,
        available_ids: &HashSet<String>,
    ) -> Option<PokeOutcome> {
        self.resolve(work_state, now);
        if self
            .reaction
            .as_ref()
            .map_or(false, |r| r.id == "pout_turn")
        {
            return None;
        }
        let busy = self.working.unwrap_or(false);
        let window_ms = if busy {
            WORK_POKE_WINDOW_MS
        } else {
            IDLE_POKE_WINDOW_MS
        };
        self.taps.retain(|at| now - *at <= window_ms);
        self.taps.push(now);
        let threshold = if busy { 3 } else { 5 };
        if self.taps.len() >= threshold {
            self.taps.clear();
            self.sequence += 1;
            self.reaction = Some(PokeReaction {
                id: "pout_turn".to_string(),
                token: format!("poke:{}", self.sequence),
                until: now + ONE_SHOT_MS,
            });
            return Some(PokeOutcome {
                id: "pout_turn".to_string(),
                reason: Some(if busy { "work" } else { "idle" }),
                text: None,
            });
        }
        let id = if busy {
            "sweat".to_string()
        } else if let Some(ref r) = self.reaction {
            if is_petting(&r.id) {
                r.id.clone()
            } else if available_ids.contains("pet_nuzzle") && rand::thread_rng().gen::<f64>() < 0.35
            {
                "pet_nuzzle".to_string()
            } else {
                "petting".to_string()
            }
        } else if available_ids.contains("pet_nuzzle") && rand::thread_rng().gen::<f64>() < 0.35 {
            "pet_nuzzle".to_string()
        } else {
            "petting".to_string()
        };

        if self.reaction.as_ref().map(|r| r.id.as_str()) != Some(id.as_str()) {
            self.sequence += 1;
            self.reaction = Some(PokeReaction {
                id: id.clone(),
                token: format!("poke:{}", self.sequence),
                until: now + ONE_SHOT_MS,
            });
        }
        let text = if busy {
            Some(work_poke_line(language, work_state.unwrap_or("coding")).to_string())
        } else {
            None
        };
        Some(PokeOutcome {
            id,
            reason: None,
            text,
        })
    }

    pub fn finish(&mut self, token: &str) -> bool {
        if self.reaction.as_ref().map(|r| r.token.as_str()) == Some(token) {
            self.reaction = None;
            true
        } else {
            false
        }
    }
}

pub struct ToyPlay {
    pub kind: Option<String>,
    action: Option<String>,
    until: i64,
    next_play: i64,
    next_quote: i64,
    pub burst: u64,
    last_action: Option<String>,
}

impl ToyPlay {
    pub fn new() -> Self {
        Self {
            kind: None,
            action: None,
            until: 0,
            next_play: 0,
            next_quote: 0,
            burst: 0,
            last_action: None,
        }
    }

    pub fn playback_token(&self) -> Option<String> {
        self.action.as_ref().map(|_| format!("toy:{}", self.burst))
    }

    pub fn select(&mut self, value: Option<&str>) {
        let next = match value {
            Some("feather") => Some("feather".to_string()),
            Some("yarn") => Some("yarn".to_string()),
            None => None,
            _ => return,
        };
        if next == self.kind {
            return;
        }
        self.kind = next;
        self.action = None;
        self.until = 0;
        self.next_play = 0;
    }

    pub fn approach(&mut self, state: &str, now: i64, manual: bool, language: &str) -> Option<(String, String)> {
        let kind = self.kind.as_deref()?;
        if state != "idle" {
            return None;
        }
        if now < self.next_play || (self.action.is_some() && now < self.until) {
            return None;
        }
        let pool: &[&str] = if kind == "feather" {
            &["spin", "magic", "running", "proud"]
        } else {
            &["running", "spin"]
        };
        let choices: Vec<&str> = pool
            .iter()
            .copied()
            .filter(|id| Some(*id) != self.last_action.as_deref())
            .collect();
        let effective = if choices.is_empty() { pool } else { &choices };
        let chosen = effective[rand::thread_rng().gen_range(0..effective.len())].to_string();
        self.last_action = Some(chosen.clone());
        self.action = Some(chosen.clone());
        self.until = now + ONE_SHOT_MS;
        self.next_play = now + if kind == "feather" { TOY_COOLDOWN_MS } else { 6_800 };
        self.burst += 1;
        let text = if manual || now >= self.next_quote {
            self.next_quote = now + 24_000;
            toy_reply(language, kind).to_string()
        } else {
            String::new()
        };
        Some((chosen, text))
    }

    pub fn finish(&mut self, token: &str, now: i64) -> bool {
        if self.playback_token().as_deref() == Some(token) {
            self.next_play = self.next_play.max(now + TOY_COOLDOWN_MS);
            self.action = None;
            true
        } else {
            false
        }
    }

    pub fn resolve(&mut self, state: &str, now: i64) -> Option<String> {
        if state != "idle" || now >= self.until {
            self.action = None;
        }
        self.action.clone()
    }
}

#[derive(Debug, Clone)]
pub struct ActiveClip {
    pub id: String,
    pub key: String,
    pub token: u64,
    pub deadline: i64,
    pub interactive: bool,
    pub routine_ambient: bool,
    pub ambient_video: bool,
    pub sleep_edge: bool,
    pub kind: ClipCompleteKind,
}

#[derive(Debug, Clone)]
pub enum ClipCompleteKind {
    None,
    Poke(String),
    Toy(String),
    PlaybackOneShot(u64),
    HookOneShot(String),
    Error(i64),
    Reset(i64),
}

pub struct ClipPlayback {
    pub active: Option<ActiveClip>,
    sequence: u64,
}

impl ClipPlayback {
    pub fn new() -> Self {
        Self {
            active: None,
            sequence: 0,
        }
    }

    pub fn expire(&mut self, now: i64) -> Option<ActiveClip> {
        if self.active.as_ref().map_or(false, |c| now >= c.deadline) {
            return self.active.take();
        }
        None
    }

    pub fn finish(&mut self, token: u64) -> Option<ActiveClip> {
        if self.active.as_ref().map_or(false, |c| c.token == token) {
            return self.active.take();
        }
        None
    }

    pub fn cancel(&mut self) -> Option<ActiveClip> {
        self.active.take()
    }

    pub fn resolve(
        &mut self,
        candidate: Option<ActiveClip>,
        now: i64,
        interrupt: bool,
    ) -> (Option<ActiveClip>, Option<ActiveClip>) {
        let mut completed = None;
        if let Some(ref active) = self.active {
            if interrupt || now >= active.deadline {
                let same_clip = candidate
                    .as_ref()
                    .map_or(false, |c| c.key == active.key);
                completed = self.active.take();
                if same_clip {
                    return (None, completed);
                }
            }
        }
        if self.active.is_none() {
            if let Some(mut cand) = candidate {
                self.sequence += 1;
                cand.token = self.sequence;
                cand.deadline = now + CLIP_TIMEOUT_MS;
                self.active = Some(cand);
            }
        }
        (self.active.clone(), completed)
    }
}

struct PreviewAction {
    id: String,
    until: i64,
    started_at: i64,
    token: Option<u64>,
}

struct AmbientAction {
    id: String,
    video: bool,
    until: i64,
    started_at: i64,
    token: Option<u64>,
}

pub struct ActionPlayback {
    choices: Vec<ResolvedAction>,
    available_ids: HashSet<String>,
    pub lock_action: bool,
    pub pinned: Option<String>,
    preview: Option<PreviewAction>,
    ambient: Option<AmbientAction>,
    next_ambient_at: Option<i64>,
    last_ambient: Option<String>,
    token_seq: u64,
    pub hook_token: Option<String>,
    pub sleep_edge_token: Option<u64>,
    prev_sleep_state: Option<String>,
}

impl ActionPlayback {
    pub fn new(lock_action: bool, pinned: Option<String>, actions: &[ResolvedAction]) -> Self {
        let mut s = Self {
            choices: Vec::new(),
            available_ids: HashSet::new(),
            lock_action,
            pinned,
            preview: None,
            ambient: None,
            next_ambient_at: None,
            last_ambient: None,
            token_seq: 0,
            hook_token: None,
            sleep_edge_token: None,
            prev_sleep_state: None,
        };
        s.set_actions(actions);
        s
    }

    pub fn set_actions(&mut self, actions: &[ResolvedAction]) {
        let ambient: Vec<ResolvedAction> = actions
            .iter()
            .filter(|a| a.idle_ambient == Some(true))
            .cloned()
            .collect();
        let has_video = ambient.iter().any(|a| a.video.is_some());
        let mut filtered: Vec<ResolvedAction> = if has_video {
            ambient
                .into_iter()
                .filter(|a| a.video.is_some() || a.id == "low_quota")
                .collect()
        } else {
            ambient
        };
        filtered.sort_by_key(|a| if a.id == "edge_peek" { 0 } else { 1 });
        self.choices = filtered;
        self.available_ids = actions.iter().map(|a| a.id.clone()).collect();
    }

    pub fn selected(&self) -> Option<&str> {
        self.preview
            .as_ref()
            .map(|p| p.id.as_str())
            .or(self.pinned.as_deref())
    }

    pub fn one_shot_num_token(&self) -> Option<u64> {
        self.preview
            .as_ref()
            .and_then(|p| p.token)
            .or_else(|| self.ambient.as_ref().and_then(|a| a.token))
            .or(self.sleep_edge_token)
    }

    pub fn ambient_token(&self) -> Option<u64> {
        self.ambient.as_ref().and_then(|a| a.token)
    }

    pub fn ambient_video_token(&self) -> Option<u64> {
        self.ambient
            .as_ref()
            .filter(|a| a.video)
            .and_then(|a| a.token)
    }

    fn clear_ambient(&mut self) {
        self.ambient = None;
        self.next_ambient_at = None;
    }

    pub fn select(&mut self, id: Option<&str>, one_shot: bool, now: i64) {
        self.clear_ambient();
        if one_shot {
            if let Some(id) = id {
                self.token_seq += 1;
                self.preview = Some(PreviewAction {
                    id: id.to_string(),
                    until: now + ONE_SHOT_MS,
                    started_at: now,
                    token: Some(self.token_seq),
                });
            }
        } else {
            self.pinned = if self.lock_action {
                id.map(String::from)
            } else {
                None
            };
            self.preview = if let (Some(id), false) = (id, self.lock_action) {
                Some(PreviewAction {
                    id: id.to_string(),
                    until: now + PREVIEW_MS,
                    started_at: now,
                    token: None,
                })
            } else {
                None
            };
        }
    }

    pub fn set_locked(&mut self, locked: bool) {
        self.clear_ambient();
        self.lock_action = locked;
        if !locked {
            self.pinned = None;
            self.preview = None;
        }
    }

    pub fn interrupt(&mut self) {
        self.clear_ambient();
        if self.preview.as_ref().and_then(|p| p.token).is_some() {
            self.preview = None;
        }
    }

    pub fn finish_one_shot(&mut self, token: u64) -> bool {
        if self.preview.as_ref().and_then(|p| p.token) == Some(token) {
            self.preview = None;
            true
        } else if self.ambient.as_ref().and_then(|a| a.token) == Some(token) {
            self.clear_ambient();
            true
        } else {
            false
        }
    }

    pub fn headpat(&mut self) {
        self.clear_ambient();
        self.preview = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve(
        &mut self,
        state: &str,
        pose: &str,
        activity_hook_at: Option<i64>,
        hook_one_shot_token: Option<&str>,
        has_active_work: bool,
        recovering: bool,
        quota_tier: &str,
        can_idle: bool,
        near_edge: bool,
        allow_sleep_edge: bool,
        routine: &Routine,
        now: i64,
    ) -> String {
        self.hook_token = None;
        self.sleep_edge_token = None;

        if let Some(ref p) = self.preview {
            if now >= p.until || activity_hook_at.map_or(false, |t| t > p.started_at) {
                self.preview = None;
            }
        }
        if state == "error" && self.preview.as_ref().and_then(|p| p.token).is_some() {
            self.preview = None;
        }

        let can_rest = can_idle
            && !self.lock_action
            && self.selected().is_none()
            && !has_active_work
            && !recovering
            && hook_one_shot_token.is_none()
            && matches!(state, "idle" | "sleeping");

        let sleep_edge = if can_rest && allow_sleep_edge {
            let clip = self.prev_sleep_state.as_deref().and_then(|prev| {
                resolve_sleep_edge_clip(prev, state, routine, has_active_work, &self.available_ids)
            });
            self.prev_sleep_state = Some(state.to_string());
            clip
        } else {
            self.prev_sleep_state = None;
            None
        };

        if let Some(clip_id) = sleep_edge {
            self.clear_ambient();
            self.token_seq += 1;
            self.sleep_edge_token = Some(self.token_seq);
            return clip_id.to_string();
        }

        if !can_rest || state == "sleeping" || pose != state || self.choices.is_empty() {
            self.clear_ambient();
            if self.selected().is_none() {
                self.hook_token = hook_one_shot_token.map(String::from);
            }
            return self
                .selected()
                .map(String::from)
                .unwrap_or_else(|| pose.to_string());
        }

        if let Some(ref a) = self.ambient {
            if now >= a.until || activity_hook_at.map_or(false, |t| t > a.started_at) {
                self.clear_ambient();
            }
        }

        let next_at = *self.next_ambient_at.get_or_insert_with(|| now + quiet_period_ms());
        if self.ambient.is_none() && now >= next_at {
            if let Some(action) = pick_routine_ambient(
                &self.choices,
                routine,
                near_edge,
                quota_tier,
                self.last_ambient.as_deref(),
            ) {
                let id = action.id.clone();
                let is_video = action.video.is_some();
                let is_one_shot = action.one_shot == Some(true);
                self.last_ambient = Some(id.clone());
                let token = if is_video || is_one_shot {
                    self.token_seq += 1;
                    Some(self.token_seq)
                } else {
                    None
                };
                let dur = if is_video {
                    CLIP_TIMEOUT_MS
                } else if is_one_shot {
                    ONE_SHOT_MS
                } else {
                    8_000
                };
                self.ambient = Some(AmbientAction {
                    id,
                    video: is_video,
                    until: now + dur,
                    started_at: now,
                    token,
                });
            } else {
                self.next_ambient_at = Some(now + quiet_period_ms());
            }
        }

        self.ambient
            .as_ref()
            .map(|a| a.id.clone())
            .unwrap_or_else(|| pose.to_string())
    }
}

pub struct PoseScheduler {
    pose: String,
    phase: Option<String>,
    shown_at: i64,
    rotate_at: i64,
    idle_at: Option<i64>,
}

impl PoseScheduler {
    pub fn new() -> Self {
        Self {
            pose: "idle".to_string(),
            phase: None,
            shown_at: i64::MIN / 2,
            rotate_at: 0,
            idle_at: None,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    fn show(&mut self, next: &str, now: i64) -> String {
        if self.pose != next {
            self.shown_at = now;
            self.pose = next.to_string();
        }
        self.pose.clone()
    }

    fn enter(&mut self, next: &str, now: i64) -> String {
        self.phase = Some(next.to_string());
        self.rotate_at = now + WORK_POSE_MS;
        self.shown_at = now;
        self.show(next, now)
    }

    pub fn schedule(&mut self, next: &str, now: i64, work: Option<&str>, recovering: bool, covered: bool) -> String {
        if covered {
            self.phase = None;
            self.idle_at = None;
            return next.to_string();
        }
        if work.is_none()
            && matches!(next, "error" | "done" | "proud" | "spin" | "wave" | "reset_hype")
        {
            self.phase = None;
            self.idle_at = None;
            return self.show(next, now);
        }
        let Some(work) = work else {
            if self.phase.is_some() {
                let idle_since = *self.idle_at.get_or_insert(now);
                if now - idle_since < WORK_TO_IDLE_HOLD_MS || now - self.shown_at < WORK_POSE_MS {
                    return self.pose.clone();
                }
                self.phase = None;
                self.idle_at = None;
            }
            return self.show(next, now);
        };
        self.idle_at = None;
        if recovering {
            self.phase = None;
            return self.show("sweat", now);
        }
        let Some(ref cur_phase) = self.phase else {
            return self.enter(work, now);
        };
        if work != cur_phase {
            return if now - self.shown_at >= WORK_POSE_MS {
                self.enter(work, now)
            } else {
                self.pose.clone()
            };
        }
        if now >= self.rotate_at && now - self.shown_at >= WORK_POSE_MS {
            let pool = work_pool(cur_phase);
            let idx = pool.iter().position(|p| *p == self.pose).unwrap_or(0);
            let next_pose = pool[(idx + 1) % pool.len()];
            self.rotate_at = now + WORK_POSE_MS;
            return self.show(next_pose, now);
        }
        self.pose.clone()
    }
}

pub struct Snapshot {
    pub state: String,
    pub pose: String,
    pub work: Option<String>,
    pub has_active_work: bool,
    pub conversation_id: Option<String>,
    pub hook_one_shot_token: Option<String>,
    pub error_until: Option<i64>,
    pub reset_until: Option<i64>,
    pub event_id: Option<String>,
    pub activity_at: i64,
    pub activity_hook_at: Option<i64>,
    pub primary_pool: Option<QuotaPool>,
    pub quota_rows: Vec<QuotaPool>,
    pub quota_tier: String,
    pub quota_low: bool,
    pub recovering: bool,
    pub context: Option<Value>,
    pub busy_session_count: usize,
    pub is_waiting: bool,
    pub session_entries: Vec<(String, String, bool, bool, bool, bool, bool)>, // (id, state, is_busy, is_waiting, is_error, is_focused, task_done)
}

pub struct AntigravityAdapter {
    paths: RuntimePaths,
    pose_scheduler: PoseScheduler,
    previous_conversation: Option<String>,
    activity_at: i64,
    last_work_at: i64,
    finished_hook_oneshots: HashMap<String, i64>,
    offered_hook_oneshots: HashMap<String, i64>,
    acked_done: HashMap<String, i64>,
    dismissed: HashMap<String, i64>,
    seat_order: Vec<String>,
}

impl AntigravityAdapter {
    pub fn new(paths: RuntimePaths) -> Self {
        Self {
            paths,
            pose_scheduler: PoseScheduler::new(),
            previous_conversation: None,
            activity_at: now_ms(),
            last_work_at: 0,
            finished_hook_oneshots: HashMap::new(),
            offered_hook_oneshots: HashMap::new(),
            acked_done: HashMap::new(),
            dismissed: HashMap::new(),
            seat_order: Vec::new(),
        }
    }

    pub fn ack_session_done(&mut self, conversation_id: &str) {
        self.acked_done.insert(conversation_id.to_string(), now_ms());
    }

    pub fn dismiss_session(&mut self, conversation_id: &str) {
        let now = now_ms();
        self.dismissed.insert(conversation_id.to_string(), now);
        self.acked_done.insert(conversation_id.to_string(), now);
    }

    pub fn interact(&mut self) {
        self.activity_at = now_ms();
    }

    pub fn cover_pose(&mut self) {
        self.pose_scheduler.reset();
    }

    pub fn finish_one_shot(&mut self, token: &str) {
        if let Some(until) = self.offered_hook_oneshots.remove(token) {
            self.finished_hook_oneshots.insert(token.to_string(), until);
        }
    }

    pub fn refresh_quotas(&self) {
        let payload = json!({
            "id": Uuid::new_v4().to_string(),
            "requestedAt": now_ms(),
        });
        write_json(&self.paths.quota_refresh(), &payload);
    }

    fn read_active_conversation(&self, now: i64) -> Option<String> {
        let active = read_json(&self.paths.active_conversation())?;
        let updated = active.get("updatedAt").and_then(Value::as_i64)?;
        let activated = active.get("activatedAt").and_then(Value::as_i64)?;
        let age = now - updated;
        if activated <= 0 || age < 0 || age >= 5_000 {
            return None;
        }
        active
            .get("conversationId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from)
    }

    fn hook_leased_work(h: &Value, now: i64) -> Option<&'static str> {
        let updated = h.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
        let event = h.get("event").and_then(Value::as_str);
        if event == Some("Stop") {
            return None;
        }
        let state_str = h
            .get("resumeState")
            .or_else(|| h.get("state"))
            .and_then(Value::as_str)?;
        let phase = match state_str {
            "running" => "wrench",
            "thinking" => "thinking",
            "coding" => "coding",
            "wrench" => "wrench",
            "reading" => "reading",
            "searching" => "searching",
            "holo_desk" => "holo_desk",
            "holo_panels" => "holo_panels",
            _ => return None,
        };
        let lease = if phase == "wrench" {
            TERMINAL_WORK_LEASE_MS
        } else {
            WORK_LEASE_MS
        };
        (now - updated < lease).then_some(phase)
    }

    fn hook_has_unconsumed_oneshot(&self, h: &Value, now: i64) -> bool {
        let until = h.get("until").and_then(Value::as_i64).unwrap_or(0);
        if until <= now {
            return false;
        }
        let Some(st) = h.get("state").and_then(Value::as_str) else {
            return false;
        };
        if !matches!(st, "wave" | "spin" | "done" | "proud") {
            return false;
        }
        let updated = h.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
        let tok = h
            .get("eventId")
            .and_then(Value::as_str)
            .map(String::from)
            .unwrap_or_else(|| format!("{st}:{updated}"));
        !self.finished_hook_oneshots.contains_key(&tok)
    }

    fn read_sessions(
        &mut self,
        now: i64,
    ) -> (Option<Value>, usize, Vec<(String, String, bool, bool, bool, bool, bool)>) {
        let Some(stored) = read_json(&self.paths.hook_state()) else {
            return (None, 0, Vec::new());
        };
        const SESSION_KEEP_MS: i64 = 2 * 60 * 60_000; // Keep idle/finished conversations for 2h
        let mut sessions: Vec<(String, Value)> = Vec::new();
        if let Some(map) = stored.get("sessions").and_then(Value::as_object) {
            for (id, s) in map {
                let updated = s.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
                if now - updated < SESSION_KEEP_MS {
                    if self.dismissed.get(id).map_or(false, |d| *d >= updated) {
                        continue;
                    }
                    if !crate::win32::conversation_exists(id) {
                        continue;
                    }
                    sessions.push((id.clone(), s.clone()));
                }
            }
        } else {
            let updated = stored.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
            if now - updated < SESSION_KEEP_MS {
                let id = stored
                    .get("conversationId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if !self.dismissed.get(&id).map_or(false, |d| *d >= updated)
                    && crate::win32::conversation_exists(&id)
                {
                    sessions.push((id, stored.clone()));
                }
            }
        }
        if sessions.is_empty() {
            self.seat_order.clear();
            return (None, 0, Vec::new());
        }
        // Sort newest-first to select the top 3 recent sessions, then pin them into sticky seats
        // so pets never jump or swap positions when multiple chats update concurrently.
        sessions.sort_by(|a, b| {
            let ta = a.1.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
            let tb = b.1.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
            tb.cmp(&ta).then_with(|| a.0.cmp(&b.0))
        });
        sessions.truncate(3);

        let active_set: HashSet<String> = sessions.iter().map(|(id, _)| id.clone()).collect();
        self.seat_order.retain(|id| active_set.contains(id));
        for (id, _) in &sessions {
            if !self.seat_order.contains(id) && self.seat_order.len() < 3 {
                self.seat_order.push(id.clone());
            }
        }
        let mut by_id: HashMap<String, Value> = sessions.into_iter().collect();
        let ordered: Vec<(String, Value)> = self
            .seat_order
            .iter()
            .filter_map(|id| by_id.remove(id).map(|v| (id.clone(), v)))
            .collect();

        let busy_count = ordered
            .iter()
            .filter(|(_, s)| Self::hook_leased_work(s, now).is_some())
            .count();

        let focused_id = self.read_active_conversation(now);

        // Build per-session roster entries in stable sticky seat order (up to 3 recent sessions)
        let mut entries: Vec<(String, String, bool, bool, bool, bool, bool)> = Vec::new();
        for (id, s) in &ordered {
            if id.is_empty() {
                continue;
            }
            let updated = s.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
            let event = s.get("event").and_then(Value::as_str);
            let raw_state = s.get("state").and_then(Value::as_str).unwrap_or("idle");
            let acked = self.acked_done.get(id).map_or(false, |a| *a >= updated);
            let is_waiting = event == Some("WaitingForInput")
                || raw_state == "waiting"
                || s.get("isWaiting").and_then(Value::as_bool) == Some(true);
            let work = if is_waiting { None } else { Self::hook_leased_work(s, now) };
            let is_busy = !is_waiting && work.is_some();
            let is_err = !is_waiting
                && (s
                    .get("errorUntil")
                    .and_then(Value::as_i64)
                    .map_or(false, |e| e > now)
                    || (event == Some("Stop") && raw_state == "error" && !acked));
            let task_done = event == Some("Stop") && !is_waiting && !is_busy && !is_err && !acked;
            let oneshot = if !is_waiting && self.hook_has_unconsumed_oneshot(s, now) {
                Some(raw_state.to_string())
            } else {
                None
            };
            let st = if is_err {
                "error".to_string()
            } else if is_waiting {
                "waiting".to_string()
            } else if let Some(w) = work {
                w.to_string()
            } else if task_done {
                // Keep pet in a clear "done/proud" state until user double-clicks to jump to it!
                if matches!(raw_state, "proud" | "spin" | "done") {
                    raw_state.to_string()
                } else {
                    "done".to_string()
                }
            } else if let Some(os) = oneshot {
                os
            } else if now - updated >= NAP_AFTER_MS {
                "sleeping".to_string()
            } else {
                "idle".to_string()
            };
            let is_focused = focused_id.as_deref() == Some(id.as_str());
            entries.push((id.clone(), st, is_busy, is_waiting, is_err, is_focused, task_done));
        }

        // Keep Seat 0 pinned as the main pet so main & companion pets never swap seats.
        (
            ordered.into_iter().next().map(|(_, s)| s),
            busy_count,
            entries,
        )
    }

    fn read_quota_pools(&self, now: i64) -> (Vec<QuotaPool>, Option<i64>, Option<Value>) {
        let status = read_json(&self.paths.quota_snapshot());
        let Some(ref st) = status else {
            return (Vec::new(), None, None);
        };
        let reset_until = st
            .get("updatedAt")
            .and_then(Value::as_i64)
            .filter(|t| now - *t < 15_000)
            .and_then(|_| st.get("resetUntil").and_then(Value::as_i64));
        let quota_updated_at = st.get("quotaUpdatedAt").and_then(Value::as_i64).unwrap_or(0);
        let age = now - quota_updated_at;
        let quota = st.get("quota");
        let fresh = quota
            .and_then(|q| q.get("available"))
            .and_then(Value::as_bool)
            == Some(true)
            && age >= 0
            && age < QUOTA_SNAPSHOT_MAX_AGE_MS;
        if !fresh {
            return (Vec::new(), reset_until, status);
        }
        let windows = quota.and_then(|q| q.get("windows")).and_then(Value::as_object);
        let mut rows = Vec::new();
        if let Some(win) = windows {
            for (id, key, name) in QUOTA_ENTRIES {
                if let Some(pool) = win.get(key) {
                    if let Some(frac) = pool.get("fraction").and_then(Value::as_f64) {
                        if frac.is_finite() && (0.0..=1.0).contains(&frac) {
                            rows.push(QuotaPool {
                                id: id.to_string(),
                                name: name.to_string(),
                                fraction: frac,
                                reset_time: pool
                                    .get("resetTime")
                                    .and_then(Value::as_str)
                                    .map(String::from),
                                percentage: format_percent(frac),
                            });
                        }
                    }
                }
            }
        }
        (rows, reset_until, status)
    }

    fn read_context(&self, now: i64, primary_cid: Option<&str>) -> Option<Value> {
        if let Some(cid) = primary_cid {
            if let Some(analytics) = read_json(&self.paths.analytics_snapshot()) {
                let updated = analytics.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
                if now - updated <= 10 * 60_000 {
                    if let Some(list) = analytics.get("sessions").and_then(Value::as_array) {
                        if let Some(found) = list.iter().find(|item| {
                            item.get("conversationId").and_then(Value::as_str) == Some(cid)
                        }) {
                            if let Some(ctx) = found.get("context") {
                                return Some(ctx.clone());
                            }
                        }
                    }
                }
            }
        }
        let shared = read_json(&self.paths.context_snapshot())?;
        let updated = shared.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
        if now - updated > 10 * 60_000 {
            return None;
        }
        shared.get("context").cloned()
    }

    pub fn snapshot(&mut self, quota_selection: &str, show_context: bool, covered: bool) -> Snapshot {
        let now = now_ms();
        self.finished_hook_oneshots.retain(|_, until| *until > now);
        self.offered_hook_oneshots.retain(|_, until| *until > now);

        let (hook, busy_session_count, session_entries) = self.read_sessions(now);
        let conversation_id = hook
            .as_ref()
            .and_then(|h| h.get("conversationId"))
            .and_then(Value::as_str)
            .map(String::from);

        let hook_work = hook.as_ref().and_then(|h| Self::hook_leased_work(h, now));

        if conversation_id != self.previous_conversation {
            self.previous_conversation = conversation_id.clone();
            // Only reset pose rotation if we aren't actively transitioning between concurrent busy sessions.
            if busy_session_count <= 1 && hook_work.is_none() {
                self.last_work_at = 0;
                self.pose_scheduler.reset();
            }
        }

        let hook_updated = hook
            .as_ref()
            .and_then(|h| h.get("updatedAt"))
            .and_then(Value::as_i64)
            .unwrap_or(0);

        let hook_until = hook
            .as_ref()
            .and_then(|h| h.get("until"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let raw_state = hook
            .as_ref()
            .and_then(|h| h.get("state"))
            .and_then(Value::as_str);
        let hook_event_id = hook
            .as_ref()
            .and_then(|h| h.get("eventId"))
            .and_then(Value::as_str)
            .map(String::from);

        let mut hook_one_shot: Option<(String, Option<String>)> = None;
        if let Some(st) = raw_state {
            if matches!(st, "wave" | "spin" | "done" | "proud") && hook_until > now {
                let tok = hook_event_id
                    .clone()
                    .unwrap_or_else(|| format!("{st}:{hook_updated}"));
                if self.finished_hook_oneshots.contains_key(&tok) {
                    hook_one_shot = Some(("idle".to_string(), None));
                } else {
                    self.offered_hook_oneshots.insert(tok.clone(), hook_until);
                    hook_one_shot = Some((st.to_string(), Some(tok)));
                }
            }
        }

        let (quota_rows, reset_until, status_val) = self.read_quota_pools(now);
        let primary_pool = quota_rows
            .iter()
            .find(|p| p.id == quota_selection)
            .cloned();
        let (quota_tier, quota_low) = match primary_pool.as_ref() {
            Some(p) => {
                let f = p.fraction;
                let tier = if f == 0.0 {
                    "empty"
                } else if f < 0.1 {
                    "critical"
                } else if f < LOW_QUOTA_THRESHOLD {
                    "low"
                } else if f <= 0.5 {
                    "half"
                } else {
                    "normal"
                };
                (tier.to_string(), f < LOW_QUOTA_THRESHOLD)
            }
            None => ("normal".to_string(), false),
        };

        let error_until = hook
            .as_ref()
            .and_then(|h| h.get("errorUntil"))
            .and_then(Value::as_i64);
        let recovery_until = hook
            .as_ref()
            .and_then(|h| h.get("recoveryUntil"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let recovering = recovery_until > now && !error_until.map_or(false, |e| e > now);

        let last_busy = status_val
            .as_ref()
            .and_then(|s| s.get("lastBusy"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let last_activity = self
            .activity_at
            .max(self.last_work_at)
            .max(hook_updated)
            .max(last_busy);

        let primary_waiting = hook.as_ref().map_or(false, |h| {
            h.get("event").and_then(Value::as_str) == Some("WaitingForInput")
                || h.get("state").and_then(Value::as_str) == Some("waiting")
                || h.get("isWaiting").and_then(Value::as_bool) == Some(true)
        });

        let state = if error_until.map_or(false, |e| e > now) {
            "error".to_string()
        } else if primary_waiting {
            "waiting".to_string()
        } else if let Some((ref s, _)) = hook_one_shot {
            s.clone()
        } else if reset_until.map_or(false, |r| r > now) {
            "reset_hype".to_string()
        } else if let Some(w) = hook_work {
            w.to_string()
        } else if now - last_activity >= NAP_AFTER_MS {
            "sleeping".to_string()
        } else {
            "idle".to_string()
        };

        let work = is_work_phase(&state).then(|| state.clone());
        if work.is_some() {
            self.last_work_at = now;
        }
        let pose = self
            .pose_scheduler
            .schedule(&state, now, work.as_deref(), recovering, covered);
        let hook_one_shot_token = hook_one_shot
            .and_then(|(s, tok)| if s == state { tok } else { None });
        let activity_hook_at = if hook_work.is_some()
            || matches!(raw_state, Some("done" | "proud" | "spin" | "error"))
        {
            Some(hook_updated)
        } else {
            None
        };

        let context = if show_context {
            self.read_context(now, conversation_id.as_deref())
        } else {
            None
        };

        Snapshot {
            has_active_work: hook_work.is_some() || work.is_some(),
            state,
            pose,
            work,
            conversation_id,
            hook_one_shot_token,
            error_until,
            reset_until,
            event_id: hook_event_id,
            activity_at: last_activity,
            activity_hook_at,
            primary_pool,
            quota_rows,
            quota_tier,
            quota_low,
            recovering,
            context,
            busy_session_count,
            is_waiting: primary_waiting,
            session_entries,
        }
    }
}

pub struct PetEngine {
    pub paths: RuntimePaths,
    pub character: CharacterPack,
    pub assets: ResolvedAssets,
    pub config: UnifiedConfig,
    pub playback: ActionPlayback,
    pub clips: ClipPlayback,
    pub pokes: PetPokes,
    pub sleep_taps: SleepTaps,
    pub toy: ToyPlay,
    pub adapter: AntigravityAdapter,
    pub action_selection_revision: u64,
    pub pat_count: u64,
    pub sleepy_tap_count: u64,
    pub rings_revealed: bool,
    pub near_edge: bool,
    pub layout_side: String,
    pub current_quote: Option<QuotePayload>,
    quote_id: u64,
    quote_ready_at: i64,
    next_idle_bubble_at: Option<i64>,
    idle_bubble_activity_at: i64,
    finished_error: Option<i64>,
    finished_reset: Option<i64>,
    last_toy_request_id: Option<String>,
    pub last_action_id: String,
    pub current_state_json: Option<Value>,
}

pub struct TickEffects {
    pub state_changed: bool,
    pub quote: Option<QuotePayload>,
    pub sound: Option<&'static str>,
    pub busy_session_count: usize,
}

impl PetEngine {
    pub fn new(paths: RuntimePaths, character: CharacterPack, config: UnifiedConfig) -> Self {
        let routine = evaluate_routine();
        let assets = character.resolve_assets(&config.skin, &routine);
        let lock_action = !config.auto_mode;
        let pinned = if config.auto_mode {
            None
        } else {
            Some(config.pinned.clone().unwrap_or_else(|| "idle".to_string()))
        };
        let playback = ActionPlayback::new(lock_action, pinned, &assets.actions);
        let layout_side = config.side.clone();
        let adapter = AntigravityAdapter::new(paths.clone());

        Self {
            paths,
            character,
            assets,
            config,
            playback,
            clips: ClipPlayback::new(),
            pokes: PetPokes::new(),
            sleep_taps: SleepTaps::new(),
            toy: ToyPlay::new(),
            adapter,
            action_selection_revision: 0,
            pat_count: 0,
            sleepy_tap_count: 0,
            rings_revealed: false,
            near_edge: false,
            layout_side,
            current_quote: None,
            quote_id: 0,
            quote_ready_at: 0,
            next_idle_bubble_at: None,
            idle_bubble_activity_at: 0,
            finished_error: None,
            finished_reset: None,
            last_toy_request_id: None,
            last_action_id: "idle".to_string(),
            current_state_json: None,
        }
    }

    fn apply_clip_completion(&mut self, clip: ActiveClip, now: i64) {
        match clip.kind {
            ClipCompleteKind::None => {}
            ClipCompleteKind::Poke(tok) => {
                self.pokes.finish(&tok);
            }
            ClipCompleteKind::Toy(tok) => {
                self.toy.finish(&tok, now);
            }
            ClipCompleteKind::PlaybackOneShot(tok) => {
                self.playback.finish_one_shot(tok);
            }
            ClipCompleteKind::HookOneShot(tok) => {
                self.adapter.finish_one_shot(&tok);
            }
            ClipCompleteKind::Error(until) => {
                self.finished_error = Some(until);
            }
            ClipCompleteKind::Reset(until) => {
                self.finished_reset = Some(until);
            }
        }
    }

    pub fn sync_toy_file(&mut self) {
        let Some(req) = read_json(&self.paths.desktop_toy()) else {
            return;
        };
        let Some(id) = req.get("id").and_then(Value::as_str) else {
            return;
        };
        if self.last_toy_request_id.as_deref() == Some(id) {
            return;
        }
        self.last_toy_request_id = Some(id.to_string());
        let requested_at = req.get("requestedAt").and_then(Value::as_i64).unwrap_or(0);
        if now_ms() - requested_at >= 10_000 {
            return;
        }
        let kind = req.get("kind").and_then(Value::as_str);
        if kind.is_some() && !self.config.show_pet {
            return;
        }
        self.select_toy(kind);
    }

    pub fn select_toy(&mut self, kind: Option<&str>) {
        if kind.is_some() && !self.config.show_pet {
            return;
        }
        self.toy.select(kind);
        if kind.is_some()
            && self
                .clips
                .active
                .as_ref()
                .map_or(false, |c| c.routine_ambient)
        {
            if let Some(c) = self.clips.cancel() {
                self.apply_clip_completion(c, now_ms());
            }
        }
        self.playback.interrupt();
        self.adapter.interact();
    }

    pub fn select_action(&mut self, id: Option<&str>) -> Option<&'static str> {
        let now = now_ms();
        let one_shot = id
            .and_then(|aid| self.assets.actions.iter().find(|a| a.id == aid))
            .and_then(|a| a.one_shot)
            .unwrap_or(false);
        if !one_shot && (id.is_none() || self.playback.lock_action) {
            let mut patch = serde_json::Map::new();
            patch.insert("autoMode".into(), Value::Bool(id.is_none()));
            patch.insert(
                "pinned".into(),
                id.map_or(Value::Null, |s| Value::String(s.to_string())),
            );
            crate::config::patch_unified_config(&self.paths, patch);
            self.config = crate::config::read_unified_config(&self.paths);
        }
        if let Some(c) = self.clips.cancel() {
            self.apply_clip_completion(c, now);
        }
        self.action_selection_revision += 1;
        self.pokes.reset();
        self.playback.select(id, one_shot, now);
        self.adapter.interact();
        sound_for_action(id)
    }

    pub fn one_shot_ended(&mut self, token: u64) -> bool {
        let now = now_ms();
        if let Some(c) = self.clips.finish(token) {
            self.apply_clip_completion(c, now);
            true
        } else {
            false
        }
    }

    pub fn make_quote(
        &mut self,
        text: String,
        style: Option<&str>,
        interactive: bool,
        dream: bool,
    ) -> Option<QuotePayload> {
        if !self.config.show_pet || text.is_empty() {
            return None;
        }
        let now = now_ms();
        if !interactive && (!self.config.show_bubble || now < self.quote_ready_at) {
            return None;
        }
        self.quote_ready_at = now + MIN_DISPLAY_MS;
        self.quote_id += 1;
        let q = QuotePayload {
            id: self.quote_id,
            text,
            style: style.map(String::from),
            interactive: interactive.then_some(true),
            dream: dream.then_some(true),
            expires_at: now + BUBBLE_DURATION_MS,
        };
        self.current_quote = Some(q.clone());
        Some(q)
    }

    pub fn handle_headpat(
        &mut self,
        pet_visible: bool,
        dragging_character: bool,
    ) -> (bool, Option<QuotePayload>, Option<&'static str>) {
        if !self.config.show_pet {
            return (false, None, None);
        }
        let mut rings_toggled = false;
        if self.config.has_click_rings() {
            self.rings_revealed = !self.rings_revealed;
            rings_toggled = true;
        }
        let now = now_ms();
        if self.last_action_id == "sleeping" && !self.sleep_taps.tap(now) {
            self.sleepy_tap_count += 1;
            let lang = self.config.language.clone();
            let text = self
                .character
                .pick_quote("sleeping", false, &lang)
                .unwrap_or_default();
            let q = self.make_quote(text, Some("thought"), true, true);
            return (rings_toggled, q, None);
        }
        self.adapter.interact();
        let snap = self.adapter.snapshot(
            &self.config.quota_selection,
            self.config.show_context_ring,
            self.clips.active.is_some(),
        );
        let work = snap.work.as_deref().or_else(|| {
            if self.playback.selected().is_some() && is_working(&self.last_action_id) {
                Some(self.last_action_id.as_str())
            } else {
                None
            }
        });
        let ids = self.character.action_ids();
        let lang = self.config.language.clone();
        let Some(outcome) = self.pokes.react(work, now, &lang, &ids) else {
            return (rings_toggled, None, None);
        };
        if !is_petting(&outcome.id) {
            let text = if let Some(reason) = outcome.reason {
                self.character.pout_quote(reason, &lang)
            } else {
                outcome.text
            };
            let q = text.and_then(|t| self.make_quote(t, Some("burst"), true, false));
            let _ = (pet_visible, dragging_character);
            return (rings_toggled, q, Some("poke"));
        }
        self.playback.headpat();
        self.pat_count += 1;
        let text = self
            .character
            .pick_quote(&outcome.id, false, &lang)
            .unwrap_or_default();
        let q = self.make_quote(text, Some("love"), true, false);
        (rings_toggled, q, Some("pet"))
    }

    pub fn handle_toy_near(
        &mut self,
        manual: bool,
        pet_visible: bool,
        dragging_character: bool,
    ) -> (Option<QuotePayload>, Option<&'static str>) {
        if !pet_visible || dragging_character || !self.config.show_pet {
            return (None, None);
        }
        let now = now_ms();
        let lang = self.config.language.clone();
        let state = if self.clips.active.is_some() {
            "busy"
        } else {
            "idle"
        };
        let Some((_, text)) = self.toy.approach(state, now, manual, &lang) else {
            return (None, None);
        };
        let mut sound = if self.toy.kind.as_deref() == Some("feather") {
            Some("bell")
        } else {
            None
        };
        let quote = if !text.is_empty() {
            if self.toy.kind.as_deref() == Some("yarn") {
                sound = Some("pet");
            }
            self.make_quote(text, Some("love"), manual, false)
        } else {
            None
        };
        (quote, sound)
    }

    pub fn tick(&mut self, pet_visible: bool, dragging_character: bool, interactive: bool) -> TickEffects {
        self.sync_toy_file();
        let now = now_ms();
        let routine = evaluate_routine();

        if let Some(expired) = self.clips.expire(now) {
            self.apply_clip_completion(expired, now);
        }

        let snap = self.adapter.snapshot(
            &self.config.quota_selection,
            self.config.show_context_ring,
            self.clips.active.is_some(),
        );

        if self.clips.active.is_none() {
            let next_skin_id = self
                .character
                .resolve_active_skin_id(&self.config.skin, &routine);
            if next_skin_id != self.assets.active_skin_id {
                self.assets = self.character.resolve_assets(&self.config.skin, &routine);
                self.playback.set_actions(&self.assets.actions);
            }
        }

        let is_error = snap.state == "error";
        let can_play = self.config.show_pet && pet_visible && !dragging_character;
        if is_error {
            self.pokes.reset();
        }
        let consumed = (snap.state == "reset_hype" && snap.reset_until == self.finished_reset)
            || (is_error && snap.error_until == self.finished_error);
        let eff_state = if consumed { "idle" } else { snap.state.as_str() };
        let eff_pose = if consumed { "idle" } else { snap.pose.as_str() };

        let allow_sleep_edge =
            self.clips.active.is_none() && self.pokes.resolve(snap.work.as_deref(), now).is_none();

        let mut normal = self.playback.resolve(
            eff_state,
            eff_pose,
            snap.activity_hook_at,
            snap.hook_one_shot_token.as_deref(),
            snap.has_active_work,
            snap.recovering,
            &snap.quota_tier,
            can_play && self.toy.kind.is_none(),
            self.near_edge,
            allow_sleep_edge,
            &routine,
            now,
        );
        if normal == "sleeping" && snap.work.is_some() {
            normal = eff_pose.to_string();
        }

        let work = snap.work.as_deref().or_else(|| {
            if self.playback.selected().is_some() && is_working(&normal) {
                Some(normal.as_str())
            } else {
                None
            }
        });
        let poke = self.pokes.resolve(work, now);
        let toy_eligible = work.is_none()
            && poke.is_none()
            && self.playback.selected().is_none()
            && normal == "idle"
            && eff_state == "idle";
        let playing_toy = self
            .toy
            .playback_token()
            .as_deref()
            .map_or(false, |t| self.clips.active.as_ref().map(|c| c.key.as_str()) == Some(t));
        let toy_action = if playing_toy {
            self.clips.active.as_ref().map(|c| c.id.clone())
        } else {
            self.toy
                .resolve(if toy_eligible { "idle" } else { "busy" }, now)
        };

        let mut candidate: Option<ActiveClip> = None;
        if can_play && is_error && !consumed && (!self.playback.lock_action || self.clips.active.is_some()) {
            let until = snap.error_until.unwrap_or(now + ONE_SHOT_MS);
            candidate = Some(ActiveClip {
                id: "error".to_string(),
                key: format!("error:{until}"),
                token: 0,
                deadline: 0,
                interactive: false,
                routine_ambient: false,
                ambient_video: false,
                sleep_edge: false,
                kind: ClipCompleteKind::Error(until),
            });
        } else if can_play && !is_error {
            if let Some(ref p) = poke {
                candidate = Some(ActiveClip {
                    id: p.id.clone(),
                    key: p.token.clone(),
                    token: 0,
                    deadline: 0,
                    interactive: true,
                    routine_ambient: false,
                    ambient_video: false,
                    sleep_edge: false,
                    kind: ClipCompleteKind::Poke(p.token.clone()),
                });
            } else if let Some(ref ta) = toy_action {
                let tok = self.toy.playback_token().unwrap_or_default();
                candidate = Some(ActiveClip {
                    id: ta.clone(),
                    key: tok.clone(),
                    token: 0,
                    deadline: 0,
                    interactive: true,
                    routine_ambient: false,
                    ambient_video: false,
                    sleep_edge: false,
                    kind: ClipCompleteKind::Toy(tok),
                });
            } else if let Some(num_tok) = self.playback.one_shot_num_token() {
                let sleep_edge = Some(num_tok) == self.playback.sleep_edge_token;
                candidate = Some(ActiveClip {
                    id: normal.clone(),
                    key: format!("pb:{num_tok}"),
                    token: 0,
                    deadline: 0,
                    interactive: false,
                    routine_ambient: Some(num_tok) == self.playback.ambient_token(),
                    ambient_video: Some(num_tok) == self.playback.ambient_video_token(),
                    sleep_edge,
                    kind: if sleep_edge {
                        ClipCompleteKind::None
                    } else {
                        ClipCompleteKind::PlaybackOneShot(num_tok)
                    },
                });
            } else if let Some(ref htok) = self.playback.hook_token {
                candidate = Some(ActiveClip {
                    id: normal.clone(),
                    key: format!("hook:{htok}"),
                    token: 0,
                    deadline: 0,
                    interactive: false,
                    routine_ambient: false,
                    ambient_video: false,
                    sleep_edge: false,
                    kind: ClipCompleteKind::HookOneShot(htok.clone()),
                });
            } else if normal == "reset_hype"
                && snap.reset_until.map_or(false, |r| r > now)
                && self.playback.selected().is_none()
            {
                let reset = snap.reset_until.unwrap();
                candidate = Some(ActiveClip {
                    id: normal.clone(),
                    key: format!("reset:{reset}"),
                    token: 0,
                    deadline: 0,
                    interactive: false,
                    routine_ambient: false,
                    ambient_video: false,
                    sleep_edge: false,
                    kind: ClipCompleteKind::Reset(reset),
                });
            }
        }

        let prev_clip = self.clips.active.clone();
        let interrupt = dragging_character
            || candidate.as_ref().map_or(false, |c| {
                (c.id == "error" || c.interactive)
                    && prev_clip.as_ref().map(|p| p.key.as_str()) != Some(c.key.as_str())
            })
            || prev_clip.as_ref().map_or(false, |p| {
                (p.routine_ambient && (self.playback.lock_action || normal == "reset_hype"))
                    || (p.sleep_edge
                        && (snap.has_active_work
                            || snap.recovering
                            || self.playback.selected().is_some()
                            || self.playback.lock_action
                            || snap.hook_one_shot_token.is_some()
                            || normal == "reset_hype"))
            });

        let (clip, completed) = self.clips.resolve(candidate.clone(), now, interrupt);
        if let Some(done_clip) = completed {
            self.apply_clip_completion(done_clip, now);
        }
        if clip.is_some() && clip.as_ref().map(|c| c.token) != prev_clip.as_ref().map(|c| c.token) {
            self.adapter.cover_pose();
        }

        let resolved_id = if dragging_character {
            "dangling".to_string()
        } else if let Some(ref c) = clip {
            c.id.clone()
        } else if candidate.as_ref().map(|c| c.id.as_str()) == Some(normal.as_str()) {
            "idle".to_string()
        } else {
            normal.clone()
        };
        self.last_action_id = resolved_id.clone();

        let mut action = self
            .assets
            .actions
            .iter()
            .find(|a| a.id == resolved_id)
            .or_else(|| self.assets.actions.iter().find(|a| a.id == "idle"))
            .unwrap_or(&self.assets.actions[0])
            .clone();
        if clip.as_ref().map_or(false, |c| c.ambient_video) && action.playback_rate.is_some() {
            action.playback_rate = Some(1.0);
        }

        let quota_label = snap
            .primary_pool
            .as_ref()
            .map(|p| p.name.clone())
            .or_else(|| {
                QUOTA_ENTRIES
                    .iter()
                    .find(|(id, _, _)| *id == self.config.quota_selection)
                    .map(|(_, _, n)| (*n).to_string())
            });

        let toy_for_view = if self.config.show_pet
            && !dragging_character
            && (toy_eligible || (playing_toy && !is_error))
        {
            self.toy.kind.clone()
        } else {
            None
        };

        // Exclude Gemini-chan's own outfits ("default", "pajamas") from companion pool so we never show 2 Gemini-chans.
        let pool_skins: Vec<String> = self
            .character
            .pool_skin_ids()
            .into_iter()
            .filter(|id| id != &self.assets.active_skin_id && id != "default" && id != "pajamas")
            .collect();
        let all_skins = if pool_skins.is_empty() {
            vec![self.assets.active_skin_id.clone()]
        } else {
            pool_skins
        };

        let primary_conv_id = snap
            .conversation_id
            .clone()
            .filter(|cid| snap.session_entries.iter().any(|e| &e.0 == cid))
            .or_else(|| snap.session_entries.first().map(|e| e.0.clone()));
        let primary_title = primary_conv_id
            .as_deref()
            .and_then(crate::win32::lookup_conversation_title);

        let mut seen_cids: HashSet<String> = HashSet::new();
        if let Some(ref pid) = primary_conv_id {
            seen_cids.insert(pid.clone());
        }
        let mut used_skins: HashSet<usize> = HashSet::new();

        let session_slots: Vec<SessionPetSlot> = snap
            .session_entries
            .iter()
            .filter(|(cid, _, _, _, _, _, _)| seen_cids.insert(cid.clone()))
            .take(2)
            .map(|(cid, st, is_busy, is_waiting, is_error, is_focused, task_done)| {
                let hash = cid
                    .bytes()
                    .fold(2166136261u64, |acc, b| (acc ^ u64::from(b)).wrapping_mul(16777619));
                let mut idx = (hash as usize) % all_skins.len();
                // Avoid giving two companion pets the exact same character if unused ones remain.
                for _ in 0..all_skins.len() {
                    if used_skins.insert(idx) {
                        break;
                    }
                    idx = (idx + 1) % all_skins.len();
                }
                let skin_id = &all_skins[idx];
                let act = self.character.resolve_action_for_skin(skin_id, st);
                let pet_name = self.character.skin_display_name(skin_id);
                let visual_scale = self.character.skin_visual_scale(skin_id);
                let short_label = crate::win32::lookup_conversation_title(cid)
                    .unwrap_or_else(|| cid.chars().take(8).collect::<String>());
                SessionPetSlot {
                    conversation_id: cid.clone(),
                    label: short_label,
                    pet_name,
                    visual_scale,
                    state: st.clone(),
                    action: act,
                    is_busy: *is_busy,
                    is_waiting: *is_waiting,
                    is_error: *is_error,
                    is_focused: *is_focused,
                    task_done: *task_done,
                }
            })
            .collect();

        let next_json = json!({
            "action": action,
            "sessions": session_slots,
            "activeSkinId": self.assets.active_skin_id,
            "availableSkins": self.assets.available_skins,
            "fallbackFrame": self.assets.fallback_frame,
            "side": self.layout_side,
            "conversationId": primary_conv_id,
            "conversationTitle": primary_title,
            "isWaiting": snap.is_waiting,
            "showBubble": self.config.show_bubble,
            "showPet": self.config.show_pet,
            "showQuotaRing": self.config.show_quota_ring,
            "language": self.config.language,
            "sfxEnabled": self.config.sfx_enabled,
            "sfxVolume": self.config.sfx_volume,
            "ignoreReducedMotion": self.config.ignore_reduced_motion,
            "patCount": self.pat_count,
            "sleepyTapCount": self.sleepy_tap_count,
            "compaction": Value::Null,
            "quotaRingDisplay": self.config.quota_ring_display,
            "contextRingDisplay": self.config.context_ring_display,
            "playbackToken": clip.as_ref().map(|c| c.token),
            "immediateAction": clip.as_ref().map_or(false, |c| c.interactive),
            "actionSelectionRevision": self.action_selection_revision,
            "quotaFraction": snap.primary_pool.as_ref().map(|p| p.fraction),
            "quotaResetTime": snap.primary_pool.as_ref().and_then(|p| p.reset_time.clone()),
            "quotaSelection": self.config.quota_selection,
            "quotaLabel": quota_label,
            "quotaRows": snap.quota_rows,
            "weeklyQuotaSegmentMode": self.config.weekly_quota_segment_mode,
            "weeklyQuotaDays": self.config.weekly_quota_days,
            "weeklyQuotaSegments": self.config.weekly_quota_segments,
            "showContext": self.config.show_context_ring,
            "contextRingMode": self.config.context_ring_mode,
            "context": if self.config.show_context_ring { snap.context } else { None },
            "analytics": read_json(&self.paths.analytics_snapshot()),
            "toy": toy_for_view,
            "toyBurst": self.toy.burst,
        });

        let state_changed = self.current_state_json.as_ref() != Some(&next_json);
        if state_changed {
            self.current_state_json = Some(next_json);
        }

        // Daily greeting + ambient idle bubbles
        let mut emitted_quote = None;
        if pet_visible && self.config.show_pet && self.config.show_bubble && !interactive && now >= self.quote_ready_at && poke.is_none() {
            let idle_eligible = !dragging_character
                && self.toy.kind.is_none()
                && self.playback.selected().is_none()
                && clip.is_none()
                && !is_petting(&normal)
                && matches!(eff_state, "idle" | "low_quota");

            if idle_eligible && !self.playback.lock_action && !snap.has_active_work && !snap.recovering {
                if let (Some(scene), Some(date_key)) = (routine.greeting_scene, routine.greeting_date_key.as_deref()) {
                    if claim_routine_greeting(&self.paths, date_key, scene) {
                        let lang = self.config.language.clone();
                        let key = format!("greeting_{scene}");
                        if let Some(text) = self.character.pick_quote(&key, false, &lang) {
                            emitted_quote = self.make_quote(text, Some("speech"), false, false);
                        }
                    }
                }
            }

            if emitted_quote.is_none() {
                if !idle_eligible {
                    self.next_idle_bubble_at = None;
                } else if self.next_idle_bubble_at.is_none() || self.idle_bubble_activity_at != snap.activity_at {
                    self.idle_bubble_activity_at = snap.activity_at;
                    let base = if self.config.quiet_bubbles { 90_000.0 } else { 45_000.0 };
                    let delay = (base * (1.0 + rand::thread_rng().gen::<f64>() * 2.0 / 3.0)) as i64;
                    self.next_idle_bubble_at = Some(now + delay);
                } else if now >= self.next_idle_bubble_at.unwrap_or(i64::MAX) {
                    self.next_idle_bubble_at = None;
                    let lang = self.config.language.clone();
                    if let Some(text) = self.character.pick_quote("idle", true, &lang) {
                        emitted_quote = self.make_quote(text, Some("speech"), false, false);
                    }
                }
            }
        }

        let _ = quota_name;
        TickEffects {
            state_changed,
            quote: emitted_quote,
            sound: None,
            busy_session_count: snap.busy_session_count,
        }
    }

    pub fn state_for(&self, kind: &str, _context_visible: bool) -> Value {
        let mut val = self
            .current_state_json
            .clone()
            .unwrap_or_else(|| json!({}));
        if let Some(obj) = val.as_object_mut() {
            obj.insert(
                "showPet".into(),
                Value::Bool(kind == "character" && self.config.show_pet),
            );
            // Compact mini rings live inside the character overlay!
            obj.insert(
                "showQuotaRing".into(),
                Value::Bool(kind == "character" && self.config.show_quota_ring),
            );
            obj.insert(
                "showContext".into(),
                Value::Bool(kind == "character" && self.config.show_context_ring),
            );
            obj.insert("showCompactionOnPet".into(), Value::Bool(kind == "character"));
            obj.insert("hasClickRings".into(), Value::Bool(false));
        }
        val
    }
}
