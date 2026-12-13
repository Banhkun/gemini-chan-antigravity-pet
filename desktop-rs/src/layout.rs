use crate::config::{PointI64, UnifiedConfig};
use crate::win32::WorkArea;

pub const SIDEBAR_WIDTH: f64 = 250.0;
pub const BASE_WIDTH: f64 = 640.0;
pub const BASE_HEIGHT: f64 = 320.0;
const STAGE_WIDTH: f64 = 380.0;
pub const RING_RADIUS: f64 = 26.0;
const PET_EDGES: [f64; 2] = [114.0, 270.0];
const RING_WIN_WIDTH: f64 = 340.0;
const RING_WIN_HEIGHT: f64 = 424.0;

#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct DesktopPlacement {
    pub bounds: Bounds,
    pub scale: f64,
    pub side: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct RingPlacement {
    pub bounds: Bounds,
    pub center: PointI64,
    pub scale: f64,
    pub ring_x: f64,
    pub ring_y: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct VisibleElements {
    pub character: bool,
    pub quota: bool,
    pub context: bool,
}

#[derive(Debug, Clone, Copy)]
struct Footprint {
    left: f64,
    right: f64,
    anchor: f64,
    top: f64,
    bottom: f64,
}

pub fn desktop_window_size(preferred_scale: f64, work_area: WorkArea) -> (f64, f64, f64) {
    let scale = preferred_scale
        .min(work_area.width / BASE_WIDTH)
        .min(work_area.height / BASE_HEIGHT);
    (
        scale,
        (BASE_WIDTH * scale).round(),
        (BASE_HEIGHT * scale).round(),
    )
}

fn desktop_footprint(
    side: &str,
    show_pet: bool,
    show_quota: bool,
    show_context: bool,
    edge_inset: i64,
    contour_edges: bool,
) -> Footprint {
    let inset = if edge_inset > 0 { edge_inset as f64 } else { 0.0 };
    let stage_left = (BASE_WIDTH - STAGE_WIDTH + SIDEBAR_WIDTH) / 2.0;
    let pet_left = stage_left + if contour_edges { PET_EDGES[0] } else { 0.0 };
    let pet_right = stage_left + if contour_edges { PET_EDGES[1] } else { STAGE_WIDTH };
    let ring_count = usize::from(show_quota) + usize::from(show_context);
    let ring_right = stage_left - 4.0 + if show_pet { 0.0 } else { 52.0 };
    let ring_left = ring_right - (ring_count as f64) * 52.0 - if ring_count == 2 { 8.0 } else { 0.0 };
    let left = (if ring_count > 0 { ring_left } else { pet_left }) - inset;
    let right = (if show_pet { pet_right } else { ring_right }) + inset;
    let anchor = if show_pet {
        stage_left + STAGE_WIDTH / 2.0
    } else {
        (ring_left + ring_right) / 2.0
    };
    let top = if show_pet { 24.0 } else { BASE_HEIGHT - 80.0 };
    let bottom = BASE_HEIGHT - if show_pet { 10.0 } else { 28.0 };

    if side == "left" {
        return Footprint { left, right, anchor, top, bottom };
    }
    let contour_offset = if contour_edges && show_pet {
        PET_EDGES[0] + PET_EDGES[1] - STAGE_WIDTH
    } else {
        0.0
    };
    Footprint {
        left: BASE_WIDTH - right + contour_offset,
        right: BASE_WIDTH - left + if ring_count > 0 { 0.0 } else { contour_offset },
        anchor: BASE_WIDTH - anchor,
        top,
        bottom,
    }
}

pub fn desktop_anchor_point(
    origin_x: f64,
    origin_y: f64,
    side: &str,
    scale: f64,
    edge_inset: i64,
) -> PointI64 {
    let fp = desktop_footprint(side, true, false, false, edge_inset, true);
    PointI64 {
        x: (origin_x + fp.anchor * scale).round() as i64,
        y: (origin_y + (fp.top + fp.bottom) * scale / 2.0).round() as i64,
    }
}

pub fn pet_near_horizontal_edge(
    origin_x: f64,
    origin_y: f64,
    side: &str,
    scale: f64,
    work_area: WorkArea,
) -> bool {
    let anchor = desktop_anchor_point(origin_x, origin_y, side, scale, 0);
    let fp = desktop_footprint(side, true, false, false, 0, true);
    (anchor.x as f64) + (fp.left - fp.anchor) * scale - work_area.x <= 48.0
}

pub fn place_desktop_window(
    target_anchor: Option<PointI64>,
    work_area: WorkArea,
    preferred_scale: f64,
    edge_inset: i64,
    preferred_side: &str,
) -> DesktopPlacement {
    let (scale, width, height) = desktop_window_size(preferred_scale, work_area);
    let offset = desktop_anchor_point(0.0, 0.0, preferred_side, scale, edge_inset);
    let target_origin = target_anchor.map(|pt| (pt.x as f64 - offset.x as f64, pt.y as f64 - offset.y as f64));

    let right_edge = work_area.x + work_area.width;
    let bottom_edge = work_area.y + work_area.height;
    let distance_to_edge = 48.0;
    let original = desktop_footprint(preferred_side, true, false, false, edge_inset, true);
    let anchor = match target_origin {
        Some((tx, _)) => tx + original.anchor * scale,
        None => right_edge - width - 18.0 + original.anchor * scale,
    };
    let pet_half_width = (original.right - original.left) * scale / 2.0;
    let near_left = anchor - pet_half_width - work_area.x < distance_to_edge;
    let near_right = right_edge - anchor - pet_half_width < distance_to_edge;
    let side: &'static str = if near_left && near_right {
        if anchor < work_area.x + work_area.width / 2.0 {
            "right"
        } else {
            "left"
        }
    } else if near_left {
        "right"
    } else if near_right {
        "left"
    } else if preferred_side == "right" {
        "right"
    } else {
        "left"
    };

    let fp = desktop_footprint(side, true, false, false, edge_inset, true);
    let min_x = (work_area.x - fp.left * scale).ceil();
    let max_x = (right_edge - fp.right * scale).floor();
    let x = (anchor - fp.anchor * scale).round().max(min_x).min(max_x);
    let raw_y = target_origin.map_or(bottom_edge - height - 18.0, |(_, ty)| ty);
    let min_y = (work_area.y - fp.top * scale).ceil();
    let max_y = (bottom_edge - fp.bottom * scale).floor();
    let y = raw_y.max(min_y).min(max_y);

    DesktopPlacement {
        bounds: Bounds { x, y, width, height },
        scale,
        side,
    }
}

pub fn visible_desktop_elements(
    config: &UnifiedConfig,
    rings_revealed: bool,
    overlay_hidden: bool,
) -> VisibleElements {
    let show_ring = |enabled: bool, mode: &str| {
        !overlay_hidden
            && enabled
            && mode != "hidden"
            && (mode != "click" || !config.show_pet || rings_revealed)
    };
    VisibleElements {
        character: !overlay_hidden && config.show_pet,
        quota: show_ring(config.show_quota_ring, &config.quota_ring_display),
        context: show_ring(config.show_context_ring, &config.context_ring_display),
    }
}

pub fn docked_ring_point(
    is_quota: bool,
    char_bounds: Bounds,
    side: &str,
    scale: f64,
    config: &UnifiedConfig,
) -> PointI64 {
    let other_enabled = if is_quota {
        config.show_context_ring
    } else {
        config.show_quota_ring
    };
    let center = 291.0
        - if !is_quota && other_enabled { 60.0 } else { 0.0 }
        - if config.show_pet { 0.0 } else { 14.0 };
    let cx = if side == "left" {
        center
    } else {
        BASE_WIDTH - center
    };
    PointI64 {
        x: (char_bounds.x + cx * scale).round() as i64,
        y: (char_bounds.y + 266.0 * scale).round() as i64,
    }
}

fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.max(min).min(max)
}

pub fn place_ring_window(
    target: PointI64,
    work_area: WorkArea,
    preferred_scale: f64,
    edge_inset: i64,
) -> RingPlacement {
    let scale = preferred_scale
        .min(work_area.width / RING_WIN_WIDTH)
        .min(work_area.height / RING_WIN_HEIGHT);
    let width = (RING_WIN_WIDTH * scale).round();
    let height = (RING_WIN_HEIGHT * scale).round();
    let pad = ((RING_RADIUS + 10.0) * scale).ceil();
    let inset = ((edge_inset as f64) * scale)
        .round()
        .min((work_area.width / 2.0).floor() - pad)
        .max(0.0);
    let cx = clamp(
        target.x as f64,
        work_area.x + pad + inset,
        work_area.x + work_area.width - pad - inset,
    );
    let cy = clamp(
        target.y as f64,
        work_area.y + pad,
        work_area.y + work_area.height - pad,
    );
    let x = clamp(
        (cx - width / 2.0).round(),
        work_area.x,
        work_area.x + work_area.width - width,
    );
    let y = clamp(
        (cy - height / 2.0).round(),
        work_area.y,
        work_area.y + work_area.height - height,
    );
    RingPlacement {
        bounds: Bounds { x, y, width, height },
        center: PointI64 {
            x: cx.round() as i64,
            y: cy.round() as i64,
        },
        scale,
        ring_x: (cx - x) / scale,
        ring_y: (cy - y) / scale,
    }
}

fn dist(a: PointI64, b: PointI64) -> f64 {
    (((a.x - b.x) as f64).powi(2) + ((a.y - b.y) as f64).powi(2)).sqrt()
}

pub fn place_ring_pair(
    q_target: PointI64,
    q_area: WorkArea,
    q_display_id: isize,
    c_target: PointI64,
    c_area: WorkArea,
    c_display_id: isize,
    preferred_scale: f64,
    edge_inset: i64,
) -> (RingPlacement, RingPlacement) {
    let mut first = place_ring_window(q_target, q_area, preferred_scale, edge_inset);
    let mut second = place_ring_window(c_target, c_area, preferred_scale, edge_inset);
    if q_display_id != c_display_id {
        return (first, second);
    }
    let spacing = (RING_RADIUS * (first.scale + second.scale) + 6.0 * first.scale.min(second.scale)).ceil();
    if dist(first.center, second.center) >= spacing {
        return (first, second);
    }
    let q_clamped = dist(first.center, q_target) > 0.0;
    let c_clamped = dist(second.center, c_target) > 0.0;
    let move_second = if c_clamped {
        true
    } else if q_clamped {
        false
    } else {
        return (first, second);
    };
    let anchor = if move_second { first.center } else { second.center };
    let original = if move_second { second.center } else { first.center };
    let area = if move_second { c_area } else { q_area };
    let sp = spacing as i64;
    let candidates = [
        PointI64 { x: anchor.x, y: anchor.y - sp },
        PointI64 { x: anchor.x, y: anchor.y + sp },
        PointI64 { x: anchor.x - sp, y: anchor.y },
        PointI64 { x: anchor.x + sp, y: anchor.y },
    ];
    let best = candidates
        .into_iter()
        .map(|pt| place_ring_window(pt, area, preferred_scale, edge_inset))
        .filter(|cand| dist(cand.center, anchor) >= spacing)
        .min_by(|a, b| {
            dist(a.center, original)
                .partial_cmp(&dist(b.center, original))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    if let Some(best) = best {
        if move_second {
            second = best;
        } else {
            first = best;
        }
    }
    (first, second)
}
