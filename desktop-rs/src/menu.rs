use muda::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};

use crate::config::{DESKTOP_SCALES, SFX_VOLUMES};
use crate::i18n::{t, LANGUAGES};
use crate::state::PetEngine;

const SIZE_LABELS: [&str; 5] = [
    "Small (60%)",
    "Compact (80%)",
    "Normal (100%)",
    "Large (120%)",
    "Extra Large (140%)",
];

const GROUPS: [(&str, &str); 3] = [
    ("Work States", "work"),
    ("Reactions & Specials", "reaction"),
    ("Chill & Vibes", "vibe"),
];

pub fn build_context_menu(
    engine: &PetEngine,
    kind: Option<&str>,
    overlay_hidden: bool,
    dismiss_session_id: Option<&str>,
) -> Menu {
    let menu = Menu::new();
    let cfg = &engine.config;
    let lang = cfg.language.as_str();
    let selected = engine.playback.selected();

    if let Some(cid) = dismiss_session_id {
        let _ = menu.append(&MenuItem::with_id(
            format!("dismiss:{cid}"),
            "Dismiss This Chat",
            true,
            None,
        ));
        let _ = menu.append(&PredefinedMenuItem::separator());
    }

    if let Some(k) = kind {
        let (label_key, id) = match k {
            "character" => ("Hide Gemini-chan", "hide:character"),
            "quota" => ("Hide Quota Ring", "hide:quota"),
            _ => ("Hide Context Ring", "hide:context"),
        };
        let _ = menu.append(&MenuItem::with_id(id, t(lang, label_key), true, None));
        let _ = menu.append(&PredefinedMenuItem::separator());
    }

    let _ = menu.append(&CheckMenuItem::with_id(
        "action:__auto",
        t(lang, "Auto · Follow Antigravity"),
        true,
        selected.is_none(),
        None,
    ));
    let _ = menu.append(&CheckMenuItem::with_id(
        "toggle:lockAction",
        t(lang, "Lock Selected Action"),
        true,
        engine.playback.lock_action,
        None,
    ));

    for (group_label, group_id) in GROUPS {
        let sub = Submenu::new(t(lang, group_label), true);
        for action in engine.assets.actions.iter().filter(|a| a.group == group_id) {
            let _ = sub.append(&CheckMenuItem::with_id(
                format!("action:{}", action.id),
                format!("{} {}", action.icon, action.label),
                true,
                selected == Some(action.id.as_str()),
                None,
            ));
        }
        let _ = menu.append(&sub);
    }

    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&MenuItem::with_id(
        "feed_tokens",
        t(lang, "Feed Tokens"),
        cfg.show_pet,
        None,
    ));

    // Outfit submenu
    let outfit_sub = Submenu::new(t(lang, "Outfit"), true);
    let selected_skin = if cfg.skin == "auto"
        || engine.assets.available_skins.iter().any(|s| s.id == cfg.skin)
    {
        cfg.skin.as_str()
    } else {
        "default"
    };
    let _ = outfit_sub.append(&CheckMenuItem::with_id(
        "skin:auto",
        t(lang, "Auto · Follow Routine"),
        true,
        selected_skin == "auto",
        None,
    ));
    for skin in &engine.assets.available_skins {
        let display_name = if skin.id == "default" {
            t(lang, "Default").to_string()
        } else {
            skin.names
                .as_ref()
                .and_then(|m| m.get(lang))
                .cloned()
                .unwrap_or_else(|| skin.name.clone())
        };
        let _ = outfit_sub.append(&CheckMenuItem::with_id(
            format!("skin:{}", skin.id),
            display_name,
            true,
            selected_skin == skin.id,
            None,
        ));
    }
    let _ = menu.append(&outfit_sub);

    let _ = menu.append(&CheckMenuItem::with_id(
        "bool:showPet",
        t(lang, "Show Pet"),
        true,
        cfg.show_pet,
        None,
    ));
    let _ = menu.append(&CheckMenuItem::with_id(
        "bool:showQuotaRing",
        t(lang, "Show Quota Ring"),
        true,
        cfg.show_quota_ring,
        None,
    ));
    let _ = menu.append(&CheckMenuItem::with_id(
        "bool:showContextRing",
        t(lang, "Show Context Ring"),
        true,
        cfg.show_context_ring,
        None,
    ));

    let _ = menu.append(&CheckMenuItem::with_id(
        "bool:showDockIcon",
        t(lang, "Show Taskbar Icon"),
        true,
        cfg.show_dock_icon,
        None,
    ));

    let _ = menu.append(&CheckMenuItem::with_id(
        "bool:alwaysOnTop",
        t(lang, "Always on Top"),
        true,
        cfg.always_on_top,
        None,
    ));
    let _ = menu.append(&CheckMenuItem::with_id(
        "bool:quietBubbles",
        t(lang, "Quiet Bubbles"),
        true,
        cfg.quiet_bubbles,
        None,
    ));

    // Play Toy submenu
    let toy_sub = Submenu::new(t(lang, "Play Toy"), cfg.show_pet);
    let _ = toy_sub.append(&CheckMenuItem::with_id(
        "toy:feather",
        t(lang, "Feather Wand"),
        cfg.show_pet,
        engine.toy.kind.as_deref() == Some("feather"),
        None,
    ));
    let _ = toy_sub.append(&CheckMenuItem::with_id(
        "toy:yarn",
        t(lang, "Yarn Ball"),
        cfg.show_pet,
        engine.toy.kind.as_deref() == Some("yarn"),
        None,
    ));
    let _ = toy_sub.append(&PredefinedMenuItem::separator());
    let _ = toy_sub.append(&MenuItem::with_id(
        "toy:none",
        t(lang, "Put Away"),
        engine.toy.kind.is_some(),
        None,
    ));
    let _ = menu.append(&toy_sub);

    let _ = menu.append(&CheckMenuItem::with_id(
        "bool:showBubble",
        t(lang, "Automatic Bubbles"),
        true,
        cfg.show_bubble,
        None,
    ));
    let _ = menu.append(&CheckMenuItem::with_id(
        "bool:sfxEnabled",
        t(lang, "Sound Effects"),
        true,
        cfg.sfx_enabled,
        None,
    ));
    let vol_sub = Submenu::new(t(lang, "Sound Volume"), true);
    for (idx, vol) in SFX_VOLUMES.iter().enumerate() {
        let pct = (*vol * 100.0).round() as i64;
        let _ = vol_sub.append(&CheckMenuItem::with_id(
            format!("volume:{idx}"),
            format!("{pct}%"),
            true,
            (cfg.sfx_volume - *vol).abs() < 1e-3,
            None,
        ));
    }
    let _ = menu.append(&vol_sub);
    let _ = menu.append(&CheckMenuItem::with_id(
        "bool:ignoreReducedMotion",
        t(lang, "Ignore Reduced Motion"),
        true,
        cfg.ignore_reduced_motion,
        None,
    ));

    // Language submenu
    let lang_sub = Submenu::new(t(lang, "Language"), true);
    for (id, name) in LANGUAGES {
        let _ = lang_sub.append(&CheckMenuItem::with_id(
            format!("set:language:{id}"),
            name,
            true,
            cfg.language == id,
            None,
        ));
    }
    let _ = menu.append(&lang_sub);

    // Layout Side submenu
    let side_sub = Submenu::new(t(lang, "Layout Side"), true);
    for (label_key, side) in [("Left", "left"), ("Right", "right")] {
        let _ = side_sub.append(&CheckMenuItem::with_id(
            format!("set:side:{side}"),
            t(lang, label_key),
            true,
            cfg.side == side,
            None,
        ));
    }
    let _ = menu.append(&side_sub);

    // Size submenu
    let size_sub = Submenu::new(t(lang, "Size"), true);
    for (idx, scale) in DESKTOP_SCALES.iter().enumerate() {
        let _ = size_sub.append(&CheckMenuItem::with_id(
            format!("scale:{idx}"),
            t(lang, SIZE_LABELS[idx]),
            true,
            (cfg.scale - *scale).abs() < 1e-6,
            None,
        ));
    }
    let _ = menu.append(&size_sub);

    let _ = menu.append(&MenuItem::with_id(
        "reset_positions",
        t(lang, "Reset Desktop Positions"),
        true,
        None,
    ));
    let frozen = engine.paths.benchmark_freeze_flag().is_file();
    let _ = menu.append(&CheckMenuItem::with_id(
        "toggle_freeze",
        "Benchmark Freeze (0 CPU/I/O)",
        true,
        frozen,
        None,
    ));
    let _ = menu.append(&MenuItem::with_id(
        "toggle_visibility",
        t(
            lang,
            if overlay_hidden {
                "Show Desktop Window"
            } else {
                "Hide Desktop Window"
            },
        ),
        true,
        None,
    ));
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&MenuItem::with_id(
        "quit",
        t(lang, "Close All Desktop Windows"),
        true,
        None,
    ));

    menu
}
