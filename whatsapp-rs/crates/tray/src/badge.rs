//! Antialiased unread-count badge rendering using `tiny-skia` and `std::f32::consts::PI`.

use crate::TrayError;
use std::f32::consts::PI;
use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Transform};

/// Icon edge size in pixels for tray badging.
pub const TRAY_ICON_SIZE: u32 = 128;

/// Layout parameters mirroring `BadgeMetrics` in `traymanager.cpp`.
#[derive(Debug, Clone, Copy)]
pub struct BadgeMetrics {
    /// Badge pill height in pixels.
    pub height: f32,
    /// Horizontal padding around digits in pixels.
    pub horizontal_padding: f32,
    /// Pixel glyph target height.
    pub font_size: f32,
    /// Top-right inset margin in pixels.
    pub margin: f32,
    /// White outer border thickness in pixels.
    pub border_width: f32,
}

impl Default for BadgeMetrics {
    fn default() -> Self {
        Self {
            height: 48.0,
            horizontal_padding: 18.0,
            font_size: 36.0,
            margin: 2.0,
            border_width: 3.0,
        }
    }
}

/// Rendered RGBA8888 tray icon ready for `tray_icon::Icon::from_rgba`.
#[derive(Debug, Clone)]
pub struct RenderedIcon {
    /// Raw RGBA8888 pixel buffer.
    pub rgba: Vec<u8>,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Embedded default `WhatsApp` tray PNG bytes.
pub const DEFAULT_WHATSAPP_PNG: &[u8] = include_bytes!("../../../../resources/icons/whatsapp.png");

/// Decodes a PNG byte slice into an RGBA8888 `RenderedIcon`.
///
/// # Errors
///
/// Returns `TrayError::PngDecode` if the PNG header or image stream is invalid, or
/// `TrayError::InvalidIconDimensions` if width/height is zero.
pub fn decode_png_rgba(png_bytes: &[u8]) -> Result<RenderedIcon, TrayError> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder.read_info()?;
    let buf_size = reader
        .output_buffer_size()
        .ok_or(TrayError::InvalidIconDimensions)?;
    let mut buf = vec![0_u8; buf_size];
    let info = reader.next_frame(&mut buf)?;
    buf.truncate(info.buffer_size());

    if info.width == 0 || info.height == 0 {
        return Err(TrayError::InvalidIconDimensions);
    }

    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for chunk in buf.chunks_exact(3) {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for chunk in buf.chunks_exact(2) {
                out.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for &g in &buf {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        png::ColorType::Indexed => return Err(TrayError::InvalidIconDimensions),
    };

    Ok(RenderedIcon {
        rgba,
        width: info.width,
        height: info.height,
    })
}

/// Renders the `WhatsApp` tray icon at 128x128 with an optional antialiased unread
/// badge (`1–9` circular, `10–99+` rounded pill) in `#E53935` with white border.
///
/// # Errors
///
/// Returns `TrayError::InvalidIconDimensions` if `base` dimensions are zero or buffer
/// length does not match `4 * width * height`.
pub fn render_badged_icon(
    base: &RenderedIcon,
    unread_count: u32,
) -> Result<RenderedIcon, TrayError> {
    let expected_len = (base.width as usize)
        .checked_mul(base.height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or(TrayError::InvalidIconDimensions)?;
    if base.width == 0 || base.height == 0 || base.rgba.len() != expected_len {
        return Err(TrayError::InvalidIconDimensions);
    }

    let mut src_pixmap = Pixmap::new(base.width, base.height).ok_or(TrayError::Render)?;
    premultiply_into_pixmap(&base.rgba, src_pixmap.data_mut());

    let mut canvas = Pixmap::new(TRAY_ICON_SIZE, TRAY_ICON_SIZE).ok_or(TrayError::Render)?;
    #[allow(clippy::cast_precision_loss)]
    let sx = TRAY_ICON_SIZE as f32 / base.width as f32;
    #[allow(clippy::cast_precision_loss)]
    let sy = TRAY_ICON_SIZE as f32 / base.height as f32;

    canvas.draw_pixmap(
        0,
        0,
        src_pixmap.as_ref(),
        &PixmapPaint {
            quality: tiny_skia::FilterQuality::Bilinear,
            ..PixmapPaint::default()
        },
        Transform::from_scale(sx, sy),
        None,
    );

    if unread_count > 0 {
        draw_badge(&mut canvas, unread_count, BadgeMetrics::default());
    }

    Ok(RenderedIcon {
        rgba: unpremultiply_pixmap(canvas.data()),
        width: TRAY_ICON_SIZE,
        height: TRAY_ICON_SIZE,
    })
}

fn draw_badge(canvas: &mut Pixmap, unread_count: u32, metrics: BadgeMetrics) {
    let label = if unread_count > 99 {
        "99+".to_owned()
    } else {
        unread_count.to_string()
    };

    let glyph_scale = (metrics.font_size / 7.0).max(2.0);
    let char_advance = 5.0 * glyph_scale + glyph_scale * 0.9;
    #[allow(clippy::cast_precision_loss)]
    let text_width = if label.is_empty() {
        0.0
    } else {
        (label.len() as f32) * char_advance - glyph_scale * 0.9
    };

    let badge_h = metrics.height;
    let badge_w = badge_h.max(text_width + metrics.horizontal_padding);
    #[allow(clippy::cast_precision_loss)]
    let canvas_w = canvas.width() as f32;
    let x = canvas_w - badge_w - metrics.margin;
    let y = metrics.margin;

    // Outer white border pill/circle
    let bw = metrics.border_width;
    let outer_radius = badge_h * 0.5 + (bw - 1.0);
    if let Some(outer_path) = rounded_rect_path(
        x - bw,
        y - bw,
        badge_w + 2.0 * bw,
        badge_h + 2.0 * bw,
        outer_radius,
    ) {
        let mut paint = Paint::default();
        paint.set_color_rgba8(255, 255, 255, 255);
        paint.anti_alias = true;
        canvas.fill_path(
            &outer_path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    // Inner #E53935 red badge
    if let Some(inner_path) = rounded_rect_path(x, y, badge_w, badge_h, badge_h * 0.5) {
        let mut paint = Paint::default();
        paint.set_color(Color::from_rgba8(0xE5, 0x39, 0x35, 255));
        paint.anti_alias = true;
        canvas.fill_path(
            &inner_path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    // Centered crisp white digits (`0-9`, `+`)
    let start_x = x + (badge_w - text_width) * 0.5;
    let glyph_h = 7.0 * glyph_scale;
    let start_y = y + (badge_h - glyph_h) * 0.5;

    let mut text_paint = Paint::default();
    text_paint.set_color_rgba8(255, 255, 255, 255);
    text_paint.anti_alias = true;

    for (idx, ch) in label.chars().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let gx = start_x + (idx as f32) * char_advance;
        draw_glyph(canvas, ch, gx, start_y, glyph_scale, &text_paint);
    }
}

/// Builds a rounded rectangle path using circular arc approximation (`4/3 * tan(PI / 8)`).
fn rounded_rect_path(left: f32, top: f32, width: f32, height: f32, radius: f32) -> Option<Path> {
    let clamped_r = radius.min(width * 0.5).min(height * 0.5);
    // Cubic Bezier kappa derived from std::f32::consts::PI (PI / 8)
    let kappa = clamped_r * (4.0 / 3.0) * (PI / 8.0).tan();

    let mut pb = PathBuilder::new();
    pb.move_to(left + clamped_r, top);
    pb.line_to(left + width - clamped_r, top);
    pb.cubic_to(
        left + width - clamped_r + kappa,
        top,
        left + width,
        top + clamped_r - kappa,
        left + width,
        top + clamped_r,
    );
    pb.line_to(left + width, top + height - clamped_r);
    pb.cubic_to(
        left + width,
        top + height - clamped_r + kappa,
        left + width - clamped_r + kappa,
        top + height,
        left + width - clamped_r,
        top + height,
    );
    pb.line_to(left + clamped_r, top + height);
    pb.cubic_to(
        left + clamped_r - kappa,
        top + height,
        left,
        top + height - clamped_r + kappa,
        left,
        top + height - clamped_r,
    );
    pb.line_to(left, top + clamped_r);
    pb.cubic_to(
        left,
        top + clamped_r - kappa,
        left + clamped_r - kappa,
        top,
        left + clamped_r,
        top,
    );
    pb.close();
    pb.finish()
}

fn draw_glyph(canvas: &mut Pixmap, ch: char, x: f32, y: f32, scale: f32, paint: &Paint<'_>) {
    let bitmap = glyph_5x7(ch);
    let mut pb = PathBuilder::new();
    for (row, &bits) in bitmap.iter().enumerate() {
        for col in 0_u8..5 {
            if (bits >> (4 - col)) & 1 == 1 {
                let px = x + f32::from(col) * scale;
                #[allow(clippy::cast_precision_loss)]
                let py = y + (row as f32) * scale;
                if let Some(rect) = tiny_skia::Rect::from_xywh(px, py, scale * 0.96, scale * 0.96) {
                    pb.push_rect(rect);
                }
            }
        }
    }
    if let Some(path) = pb.finish() {
        canvas.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
    }
}

const fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        '+' => [
            0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000,
        ],
        _ => [0; 7],
    }
}

fn premultiply_into_pixmap(rgba: &[u8], dst: &mut [u8]) {
    for (src, out) in rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let a = u16::from(src[3]);
        #[allow(clippy::cast_possible_truncation)]
        {
            out[0] = ((u16::from(src[0]) * a + 127) / 255) as u8;
            out[1] = ((u16::from(src[1]) * a + 127) / 255) as u8;
            out[2] = ((u16::from(src[2]) * a + 127) / 255) as u8;
            out[3] = src[3];
        }
    }
}

fn unpremultiply_pixmap(premul: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(premul.len());
    for px in premul.chunks_exact(4) {
        let a = px[3];
        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            out.extend_from_slice(px);
        } else {
            let a16 = u16::from(a);
            #[allow(clippy::cast_possible_truncation)]
            let r = ((u16::from(px[0]) * 255 + a16 / 2) / a16).min(255) as u8;
            #[allow(clippy::cast_possible_truncation)]
            let g = ((u16::from(px[1]) * 255 + a16 / 2) / a16).min(255) as u8;
            #[allow(clippy::cast_possible_truncation)]
            let b = ((u16::from(px[2]) * 255 + a16 / 2) / a16).min(255) as u8;
            out.extend_from_slice(&[r, g, b, a]);
        }
    }
    out
}
