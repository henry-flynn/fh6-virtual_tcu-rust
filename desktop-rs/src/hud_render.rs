use std::sync::OnceLock;

use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

use crate::hud_state::{HudViewData, LearnKind, TransKind};
use crate::theme::map_system_font;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

pub struct RenderedHud {
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA bytes ready for Win32 `UpdateLayeredWindow`.
    pub bgra: Vec<u8>,
    pub toggle_rect: RectI,
    pub close_rect: RectI,
}

static HUD_FONT: OnceLock<Option<FontRef<'static>>> = OnceLock::new();

fn load_system_font() -> Option<&'static FontRef<'static>> {
    HUD_FONT
        .get_or_init(|| {
            let bytes = map_system_font(&[
                r"C:\Windows\Fonts\msyhbd.ttc",
                r"C:\Windows\Fonts\msyh.ttc",
                r"C:\Windows\Fonts\simhei.ttf",
                r"C:\Windows\Fonts\segoeui.ttf",
            ])?;
            FontRef::try_from_slice(bytes).ok()
        })
        .as_ref()
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let k = 0.552_284_8 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn fill_rounded_rect(pixmap: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, rgba: [u8; 4]) {
    let Some(path) = rounded_rect_path(x, y, w, h, r) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
    paint.anti_alias = true;
    pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
}

fn stroke_rounded_rect(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    width: f32,
    rgba: [u8; 4],
) {
    let Some(path) = rounded_rect_path(x, y, w, h, r) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
    paint.anti_alias = true;
    let stroke = Stroke {
        width,
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

fn fill_circle(pixmap: &mut Pixmap, cx: f32, cy: f32, radius: f32, rgba: [u8; 4]) {
    let Some(path) = PathBuilder::from_circle(cx, cy, radius) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
    paint.anti_alias = true;
    pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
}

fn stroke_line(pixmap: &mut Pixmap, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, rgba: [u8; 4]) {
    let mut pb = PathBuilder::new();
    pb.move_to(x1, y1);
    pb.line_to(x2, y2);
    let Some(path) = pb.finish() else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
    paint.anti_alias = true;
    let stroke = Stroke {
        width,
        line_cap: tiny_skia::LineCap::Round,
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

fn measure_text_width(font: &FontRef<'static>, text: &str, px_size: f32) -> f32 {
    let scaled = font.as_scaled(PxScale::from(px_size));
    let mut width = 0.0f32;
    let mut prev = None;
    for ch in text.chars() {
        let gid = font.glyph_id(ch);
        if let Some(p) = prev {
            width += scaled.kern(p, gid);
        }
        width += scaled.h_advance(gid);
        prev = Some(gid);
    }
    width
}

fn blend_premul_pixel(pixmap: &mut Pixmap, px: i32, py: i32, src_rgb: [u8; 3], cov: f32) {
    if px < 0 || py < 0 || px >= pixmap.width() as i32 || py >= pixmap.height() as i32 {
        return;
    }
    let a = cov.clamp(0.0, 1.0);
    if a <= 0.001 {
        return;
    }
    let idx = ((py as u32 * pixmap.width() + px as u32) * 4) as usize;
    let data = pixmap.data_mut();
    let dst_r = data[idx] as f32 / 255.0;
    let dst_g = data[idx + 1] as f32 / 255.0;
    let dst_b = data[idx + 2] as f32 / 255.0;
    let dst_a = data[idx + 3] as f32 / 255.0;

    let src_r = (src_rgb[0] as f32 / 255.0) * a;
    let src_g = (src_rgb[1] as f32 / 255.0) * a;
    let src_b = (src_rgb[2] as f32 / 255.0) * a;

    let inv_a = 1.0 - a;
    data[idx] = ((src_r + dst_r * inv_a).clamp(0.0, 1.0) * 255.0).round() as u8;
    data[idx + 1] = ((src_g + dst_g * inv_a).clamp(0.0, 1.0) * 255.0).round() as u8;
    data[idx + 2] = ((src_b + dst_b * inv_a).clamp(0.0, 1.0) * 255.0).round() as u8;
    data[idx + 3] = ((a + dst_a * inv_a).clamp(0.0, 1.0) * 255.0).round() as u8;
}

fn draw_text_pass(
    pixmap: &mut Pixmap,
    font: &FontRef<'static>,
    text: &str,
    x: f32,
    baseline_y: f32,
    px_size: f32,
    rgb: [u8; 3],
    alpha_mul: f32,
) {
    let scale = PxScale::from(px_size);
    let scaled = font.as_scaled(scale);
    let mut caret_x = x;
    let mut prev = None;
    for ch in text.chars() {
        let gid = font.glyph_id(ch);
        if let Some(p) = prev {
            caret_x += scaled.kern(p, gid);
        }
        let glyph = gid.with_scale_and_position(scale, ab_glyph::point(caret_x, baseline_y));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            let ox = bounds.min.x.floor() as i32;
            let oy = bounds.min.y.floor() as i32;
            outlined.draw(|gx, gy, cov| {
                blend_premul_pixel(pixmap, ox + gx as i32, oy + gy as i32, rgb, cov * alpha_mul);
            });
        }
        caret_x += scaled.h_advance(gid);
        prev = Some(gid);
    }
}

fn draw_text(
    pixmap: &mut Pixmap,
    font: Option<&FontRef<'static>>,
    text: &str,
    x: f32,
    baseline_y: f32,
    px_size: f32,
    rgb: [u8; 3],
    outline: bool,
) {
    let Some(font) = font else {
        return;
    };
    if outline {
        for (dx, dy) in [
            (-1.0, -1.0),
            (1.0, -1.0),
            (-1.0, 1.0),
            (1.0, 1.0),
            (0.0, -1.0),
            (0.0, 1.0),
            (-1.0, 0.0),
            (1.0, 0.0),
        ] {
            draw_text_pass(
                pixmap,
                font,
                text,
                x + dx,
                baseline_y + dy,
                px_size,
                [0, 0, 0],
                0.88,
            );
        }
    }
    draw_text_pass(pixmap, font, text, x, baseline_y, px_size, rgb, 1.0);
}

pub fn render_hud_pill(data: &HudViewData, dpi_scale: f32) -> RenderedHud {
    let s = dpi_scale.clamp(1.0, 3.0);
    let font = load_system_font();

    // Compact proportions: noticeably smaller & tighter than Electron HudChrome.
    let pill_h = (28.0 * s).round();
    let outer_pad = (2.0 * s).round();
    let pad_x = (8.0 * s).round();
    let gap = (5.0 * s).round();

    let mode_fs = 11.5 * s;
    let badge_fs = 10.0 * s;
    let badge_pad_x = (6.0 * s).round();
    let badge_h = (18.0 * s).round();
    let btn_size = (20.0 * s).round();
    let dot_r = (3.2 * s).max(2.5);

    let mode_w = font
        .map(|f| measure_text_width(f, &data.mode_label, mode_fs))
        .unwrap_or(28.0 * s);
    let learn_text_w = font
        .map(|f| measure_text_width(f, &data.learn_label, badge_fs))
        .unwrap_or(36.0 * s);
    let learn_w = (learn_text_w + badge_pad_x * 2.0).ceil();

    let trans_text_w = font
        .map(|f| measure_text_width(f, &data.trans_label, badge_fs))
        .unwrap_or(18.0 * s);
    let trans_w = (trans_text_w + badge_pad_x * 2.0).max(20.0 * s).ceil();

    let clutch_label = if data.clutch_on {
        "CLUTCH ON"
    } else {
        "CLUTCH OFF"
    };
    let clutch_text_w = font
        .map(|f| measure_text_width(f, clutch_label, badge_fs))
        .unwrap_or(56.0 * s);
    let clutch_w = (clutch_text_w + badge_pad_x * 2.0).ceil();

    let inner_w = pad_x * 2.0
        + dot_r * 2.0
        + gap
        + mode_w
        + gap * 1.4
        + learn_w
        + gap
        + trans_w
        + gap
        + clutch_w
        + gap * 1.2
        + btn_size * 2.0
        + (3.0 * s).round();

    let total_w = (inner_w + outer_pad * 2.0).ceil() as u32;
    let total_h = (pill_h + outer_pad * 2.0).ceil() as u32;
    let mut pixmap = Pixmap::new(total_w.max(1), total_h.max(1)).expect("valid HUD pixmap size");

    let px = outer_pad;
    let py = outer_pad;
    let pw = total_w as f32 - outer_pad * 2.0;
    let ph = pill_h;
    let radius = (9.0 * s).round();

    if !data.click_through {
        fill_rounded_rect(&mut pixmap, px, py, pw, ph, radius, [24, 26, 32, 224]);
        stroke_rounded_rect(
            &mut pixmap,
            px + 0.5,
            py + 0.5,
            pw - 1.0,
            ph - 1.0,
            radius,
            1.0 * s,
            [255, 255, 255, 36],
        );
    }

    let cy = py + ph * 0.5;
    let mut cursor_x = px + pad_x;

    // Mode dot + glow
    let dot_cx = cursor_x + dot_r;
    if data.click_through {
        fill_circle(&mut pixmap, dot_cx, cy, dot_r + 1.4 * s, [0, 0, 0, 210]);
    } else {
        fill_circle(
            &mut pixmap,
            dot_cx,
            cy,
            dot_r + 2.5 * s,
            [data.mode_color[0], data.mode_color[1], data.mode_color[2], 65],
        );
    }
    fill_circle(
        &mut pixmap,
        dot_cx,
        cy,
        dot_r,
        [data.mode_color[0], data.mode_color[1], data.mode_color[2], 255],
    );
    cursor_x += dot_r * 2.0 + gap;

    // Mode label
    let mode_baseline = cy + mode_fs * 0.34;
    draw_text(
        &mut pixmap,
        font,
        &data.mode_label,
        cursor_x,
        mode_baseline,
        mode_fs,
        data.mode_color,
        data.click_through,
    );
    cursor_x += mode_w + gap * 1.4;

    // Badge helper
    let badge_y = cy - badge_h * 0.5;
    let badge_r = (5.0 * s).round();
    let badge_baseline = cy + badge_fs * 0.34;

    let draw_pill = |pm: &mut Pixmap,
                     x: f32,
                     w: f32,
                     label: &str,
                     fg: [u8; 3],
                     bg: [u8; 4],
                     border: [u8; 4]| {
        if !data.click_through {
            fill_rounded_rect(pm, x, badge_y, w, badge_h, badge_r, bg);
            stroke_rounded_rect(pm, x + 0.5, badge_y + 0.5, w - 1.0, badge_h - 1.0, badge_r, 1.0, border);
        }
        draw_text(
            pm,
            font,
            label,
            x + badge_pad_x,
            badge_baseline,
            badge_fs,
            fg,
            data.click_through,
        );
    };

    // Learn pill
    let (l_fg, l_bg, l_bd) = match data.learn_kind {
        LearnKind::Learning => ([0xFB, 0xBF, 0x24], [0xF5, 0x9E, 0x0B, 36], [0xF5, 0x9E, 0x0B, 110]),
        LearnKind::Learned => ([0x4A, 0xDE, 0x80], [0x22, 0xC5, 0x5E, 36], [0x22, 0xC5, 0x5E, 110]),
        LearnKind::Relearning => ([0x60, 0xA5, 0xFA], [0x3B, 0x82, 0xF6, 46], [0x3B, 0x82, 0xF6, 130]),
    };
    draw_pill(&mut pixmap, cursor_x, learn_w, &data.learn_label, l_fg, l_bg, l_bd);
    cursor_x += learn_w + gap;

    // Transmission pill
    let (t_fg, t_bg, t_bd) = match data.trans_kind {
        TransKind::Sequential => ([0x4A, 0xDE, 0x80], [0x22, 0xC5, 0x5E, 36], [0x22, 0xC5, 0x5E, 110]),
        TransKind::Clutch => ([0xFB, 0xBF, 0x24], [0xF5, 0x9E, 0x0B, 36], [0xF5, 0x9E, 0x0B, 110]),
        TransKind::Unknown => ([0x94, 0xA3, 0xB8], [0x64, 0x74, 0x8B, 32], [0x64, 0x74, 0x8B, 90]),
    };
    draw_pill(&mut pixmap, cursor_x, trans_w, &data.trans_label, t_fg, t_bg, t_bd);
    cursor_x += trans_w + gap;

    // Clutch pill
    let (c_fg, c_bg, c_bd) = if data.clutch_on {
        ([0xFB, 0x71, 0x85], [0xF4, 0x3F, 0x5E, 42], [0xF4, 0x3F, 0x5E, 128])
    } else {
        ([0x94, 0xA3, 0xB8], [0x94, 0xA3, 0xB8, 30], [0x94, 0xA3, 0xB8, 88])
    };
    draw_pill(&mut pixmap, cursor_x, clutch_w, clutch_label, c_fg, c_bg, c_bd);
    cursor_x += clutch_w + gap * 1.2;

    // Action buttons: Toggle transparent/click-through & Close
    let btn_y = cy - btn_size * 0.5;
    let btn_r = (5.5 * s).round();

    let toggle_x = cursor_x.round();
    let close_x = (cursor_x + btn_size + (3.0 * s).round()).round();

    let draw_btn_bg = |pm: &mut Pixmap, bx: f32, hovered: bool, active: bool| {
        if data.click_through {
            if hovered {
                fill_rounded_rect(pm, bx, btn_y, btn_size, btn_size, btn_r, [0, 0, 0, 115]);
                stroke_rounded_rect(
                    pm,
                    bx + 0.5,
                    btn_y + 0.5,
                    btn_size - 1.0,
                    btn_size - 1.0,
                    btn_r,
                    1.0,
                    [255, 255, 255, 90],
                );
            }
        } else {
            let bg = if hovered {
                [255, 255, 255, 38]
            } else if active {
                [255, 255, 255, 44]
            } else {
                [255, 255, 255, 18]
            };
            fill_rounded_rect(pm, bx, btn_y, btn_size, btn_size, btn_r, bg);
            stroke_rounded_rect(
                pm,
                bx + 0.5,
                btn_y + 0.5,
                btn_size - 1.0,
                btn_size - 1.0,
                btn_r,
                1.0,
                [255, 255, 255, 36],
            );
        }
    };

    // Button 1: Toggle transparent/click-through (3-line grip icon matching Image 2)
    draw_btn_bg(&mut pixmap, toggle_x, data.hover_toggle, data.click_through);
    let icon_fg = if data.click_through {
        [255, 255, 255, 255]
    } else if data.hover_toggle {
        [241, 245, 249, 255]
    } else {
        [180, 192, 208, 255]
    };
    let lx1 = toggle_x + btn_size * 0.30;
    let lx2 = toggle_x + btn_size * 0.70;
    for offset in [-3.2 * s, 0.0, 3.2 * s] {
        let ly = cy + offset;
        if data.click_through {
            stroke_line(&mut pixmap, lx1, ly, lx2, ly, 2.8 * s, [0, 0, 0, 220]);
        }
        stroke_line(&mut pixmap, lx1, ly, lx2, ly, 1.4 * s, icon_fg);
    }

    // Button 2: Close (X icon)
    draw_btn_bg(&mut pixmap, close_x, data.hover_close, false);
    let close_fg = if data.hover_close {
        [252, 165, 165, 255]
    } else if data.click_through {
        [255, 255, 255, 255]
    } else {
        [180, 192, 208, 255]
    };
    let pad_i = btn_size * 0.32;
    let cx1 = close_x + pad_i;
    let cx2 = close_x + btn_size - pad_i;
    let cy1 = btn_y + pad_i;
    let cy2 = btn_y + btn_size - pad_i;
    if data.click_through {
        stroke_line(&mut pixmap, cx1, cy1, cx2, cy2, 2.8 * s, [0, 0, 0, 220]);
        stroke_line(&mut pixmap, cx2, cy1, cx1, cy2, 2.8 * s, [0, 0, 0, 220]);
    }
    stroke_line(&mut pixmap, cx1, cy1, cx2, cy2, 1.5 * s, close_fg);
    stroke_line(&mut pixmap, cx2, cy1, cx1, cy2, 1.5 * s, close_fg);

    // Convert RGBA (premultiplied) -> BGRA (premultiplied) for Win32 UpdateLayeredWindow
    let mut bgra = pixmap.take();
    for chunk in bgra.chunks_exact_mut(4) {
        chunk.swap(0, 2);
    }

    RenderedHud {
        width: total_w,
        height: total_h,
        bgra,
        toggle_rect: RectI {
            x: toggle_x as i32,
            y: btn_y as i32,
            w: btn_size as i32,
            h: btn_size as i32,
        },
        close_rect: RectI {
            x: close_x as i32,
            y: btn_y as i32,
            w: btn_size as i32,
            h: btn_size as i32,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud_state::HudViewData;
    use serde_json::{json, Map};

    fn sample_data(click_through: bool) -> HudViewData {
        let mut snap = Map::new();
        snap.insert("mode".into(), json!("RACE"));
        snap.insert("crossover_learned".into(), json!(false));
        snap.insert("transmission_type".into(), json!("unknown"));
        snap.insert("clutch_assist_enabled".into(), json!(true));
        HudViewData::from_snapshot(&snap, click_through, false, false)
    }

    #[test]
    fn renders_opaque_and_transparent_hud_with_valid_hit_rects() {
        let opaque = render_hud_pill(&sample_data(false), 1.0);
        assert!(opaque.width > 120 && opaque.height >= 28);
        assert_eq!(opaque.bgra.len(), (opaque.width * opaque.height * 4) as usize);
        // Center-ish pixel in opaque mode must be non-transparent
        let mid_idx = (((opaque.height / 2) * opaque.width + 16) * 4) as usize;
        assert!(opaque.bgra[mid_idx + 3] > 180);

        let transparent = render_hud_pill(&sample_data(true), 1.0);
        // Top-left corner pixel in transparent mode must have alpha == 0
        assert_eq!(transparent.bgra[3], 0);
        // Hit rects stay strictly inside canvas and do not overlap
        assert!(transparent.toggle_rect.x >= 0);
        assert!(transparent.close_rect.x + transparent.close_rect.w <= transparent.width as i32);
        assert!(transparent.toggle_rect.x + transparent.toggle_rect.w <= transparent.close_rect.x);
    }
}
