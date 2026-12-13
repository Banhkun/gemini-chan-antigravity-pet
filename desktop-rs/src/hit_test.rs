use serde::Deserialize;

use crate::win32::ScreenPoint;

#[derive(Debug, Clone, Deserialize)]
pub struct HitRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub circle: Option<bool>,
    #[serde(rename = "cornerRadius", default)]
    pub corner_radius: Option<f64>,
}

impl HitRect {
    pub fn is_valid(&self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite() && v.abs() <= 2048.0)
            && self.width > 0.0
            && self.height > 0.0
            && self.corner_radius.map_or(true, |r| r.is_finite() && r >= 0.0)
    }
}

#[derive(Debug, Clone, Copy)]
struct ScaledRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

fn scale_hit_rect(rect: &HitRect, scale: f64) -> ScaledRect {
    let left = (rect.x * scale).floor();
    let top = (rect.y * scale).floor();
    ScaledRect {
        x: left,
        y: top,
        width: ((rect.x + rect.width) * scale).ceil() - left,
        height: ((rect.y + rect.height) * scale).ceil() - top,
    }
}

fn row_half_width(rect: &HitRect, y: f64) -> f64 {
    let rx = rect.width / 2.0;
    let ry = rect.height / 2.0;
    let dy = (y - rect.y - ry).abs();
    if dy > ry {
        return 0.0;
    }
    if rect.circle == Some(true) {
        return rx * (1.0 - (dy / ry).powi(2)).max(0.0).sqrt();
    }
    let radius = rect.corner_radius.unwrap_or(0.0).min(rx).min(ry);
    let corner_y = (dy - (ry - radius)).max(0.0);
    rx - radius + (radius.powi(2) - corner_y.powi(2)).max(0.0).sqrt()
}

pub fn hits_interactive_region(
    cursor: ScreenPoint,
    origin_x: f64,
    origin_y: f64,
    scale: f64,
    rects: &[HitRect],
) -> bool {
    let x = cursor.x - origin_x;
    let y = cursor.y - origin_y;
    rects.iter().any(|rect| {
        let hit = scale_hit_rect(rect, scale);
        if x < hit.x || x >= hit.x + hit.width || y < hit.y || y >= hit.y + hit.height {
            return false;
        }
        if rect.circle != Some(true) && rect.corner_radius.unwrap_or(0.0) <= 0.0 {
            return true;
        }
        let half_width = row_half_width(rect, y / scale);
        half_width > 0.0 && (x / scale - rect.x - rect.width / 2.0).abs() <= half_width
    })
}
