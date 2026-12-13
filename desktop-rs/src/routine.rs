use chrono::{Datelike, Duration, Local, Timelike};
use rand::Rng;
use std::collections::HashSet;

use crate::assets::ResolvedAction;

#[derive(Debug, Clone)]
pub struct Routine {
    pub slot: &'static str,
    pub is_noon_window: bool,
    pub local_date_key: String,
    pub greeting_scene: Option<&'static str>,
    pub greeting_date_key: Option<String>,
}

pub fn evaluate_routine() -> Routine {
    let now = Local::now();
    let hour = now.hour();
    let minute = hour * 60 + now.minute();
    let slot = if hour < 6 || hour >= 22 {
        "late_night"
    } else if hour < 11 {
        "morning"
    } else if hour < 17 {
        "daytime"
    } else {
        "evening"
    };
    let local_date_key = format!("{:04}-{:02}-{:02}", now.year(), now.month(), now.day());
    let greeting_scene = if slot == "morning" {
        Some("morning")
    } else if hour >= 22 || hour < 4 {
        Some("late_night")
    } else {
        None
    };
    let greeting_date_key = greeting_scene.map(|scene| {
        if scene == "late_night" && hour < 4 {
            let prev = now - Duration::days(1);
            format!("{:04}-{:02}-{:02}", prev.year(), prev.month(), prev.day())
        } else {
            local_date_key.clone()
        }
    });
    Routine {
        slot,
        is_noon_window: (690..=840).contains(&minute),
        local_date_key,
        greeting_scene,
        greeting_date_key,
    }
}

fn routine_weight(slot: &str, id: &str) -> f64 {
    match (slot, id) {
        ("morning", "morning_stretch") => 3.5,
        ("morning", "coffee") => 2.0,
        ("evening", "evening_lamp") => 3.0,
        ("evening", "music") => 1.8,
        ("evening", "reading") => 1.5,
        ("late_night", "bedtime_blanket") => 2.2,
        ("late_night", "evening_lamp") => 1.8,
        ("late_night", "spin") => 0.2,
        ("late_night", "wave") => 0.2,
        _ => 1.0,
    }
}

pub fn pick_routine_ambient<'a>(
    ambient_actions: &'a [ResolvedAction],
    routine: &Routine,
    near_edge: bool,
    quota_tier: &str,
    last_action_id: Option<&str>,
) -> Option<&'a ResolvedAction> {
    let quota_is_low = matches!(quota_tier, "low" | "critical" | "empty");
    let available: Vec<&ResolvedAction> = ambient_actions
        .iter()
        .filter(|a| {
            let id = a.id.as_str();
            (id != "edge_peek" || near_edge)
                && (id != "quota_half" || quota_tier == "half")
                && (id != "low_quota" || (quota_is_low && last_action_id != Some(id)))
                && id != "pet_nuzzle"
        })
        .collect();
    let alternatives: Vec<&ResolvedAction> = available
        .iter()
        .copied()
        .filter(|a| Some(a.id.as_str()) != last_action_id)
        .collect();
    let pool = if alternatives.is_empty() {
        available
    } else {
        alternatives
    };
    if pool.is_empty() {
        return None;
    }

    let weighted: Vec<(&ResolvedAction, f64)> = pool
        .iter()
        .map(|&a| {
            let id = a.id.as_str();
            let w = if id == "edge_peek" {
                4.0
            } else if id == "quota_half" {
                3.0
            } else if id == "low_quota" {
                1.5
            } else if id == "noon_wrist_stretch" && routine.is_noon_window {
                3.2
            } else {
                routine_weight(routine.slot, id)
            };
            (a, w)
        })
        .collect();
    let total: f64 = weighted.iter().map(|(_, w)| *w).sum();
    let mut draw = rand::thread_rng().gen::<f64>() * total;
    for (action, weight) in &weighted {
        draw -= *weight;
        if draw < 0.0 {
            return Some(*action);
        }
    }
    pool.last().copied()
}

pub fn resolve_sleep_edge_clip(
    prev_state: &str,
    next_state: &str,
    routine: &Routine,
    has_active_work: bool,
    available_ids: &HashSet<String>,
) -> Option<&'static str> {
    if has_active_work || prev_state == next_state {
        return None;
    }
    if next_state == "sleeping" {
        return available_ids
            .contains("bedtime_blanket")
            .then_some("bedtime_blanket");
    }
    if prev_state != "sleeping" {
        return None;
    }
    if routine.slot == "morning" && available_ids.contains("morning_stretch") {
        return Some("morning_stretch");
    }
    available_ids.contains("wake_peek").then_some("wake_peek")
}
