//! Build script for `lightcraft`:
//! - Resolves the compile-time edition (`edition.toml` / `LIGHTCRAFT_EDITION`) via `tools/edition_build.rs`.
//! - Generates per-edition window icon (`$OUT_DIR/edition-window-icon.png`) and multi-size Windows `.ico`
//!   (`$OUT_DIR/edition-app.ico`) in pure Rust from `assets/app-icon/lightcraft-ir-256.png`.
//! - On Windows, embeds edition-specific icon and `VERSIONINFO` (`ProductName`, `OriginalFilename`, etc.).

#[path = "src/build_channel.rs"]
mod build_channel;
#[path = "../../tools/edition_build.rs"]
mod edition_build;

use std::path::{Path, PathBuf};

struct IconTheme {
    badge: &'static str,
    rgb_gain: [f32; 3],
    contrast: f32,
    monochrome: bool,
    border: [u8; 3],
    pill_fill: [u8; 3],
}

fn icon_theme(slug: &str) -> Option<IconTheme> {
    match slug {
        "mono" => Some(IconTheme {
            badge: "MONO",
            rgb_gain: [1.0, 1.0, 1.0],
            contrast: 1.24,
            monochrome: true,
            border: [228, 228, 231],
            pill_fill: [24, 24, 27],
        }),
        "bwir-color" => Some(IconTheme {
            badge: "FC",
            rgb_gain: [0.55, 1.15, 1.25],
            contrast: 1.10,
            monochrome: false,
            border: [34, 211, 238],
            pill_fill: [22, 78, 99],
        }),
        "irchrome" => Some(IconTheme {
            badge: "CHR",
            rgb_gain: [1.32, 0.52, 0.64],
            contrast: 1.10,
            monochrome: false,
            border: [251, 113, 133],
            pill_fill: [159, 18, 57],
        }),
        "super-blue" => Some(IconTheme {
            badge: "SB",
            rgb_gain: [0.38, 0.85, 1.32],
            contrast: 1.10,
            monochrome: false,
            border: [56, 189, 248],
            pill_fill: [30, 58, 138],
        }),
        "uv" => Some(IconTheme {
            badge: "UV",
            rgb_gain: [0.78, 0.44, 1.38],
            contrast: 1.12,
            monochrome: false,
            border: [168, 85, 247],
            pill_fill: [76, 29, 149],
        }),
        "alpha" => Some(IconTheme {
            badge: "ALPHA",
            rgb_gain: [1.22, 0.96, 0.56],
            contrast: 1.08,
            monochrome: false,
            border: [245, 158, 11],
            pill_fill: [120, 53, 15],
        }),
        _ => None,
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        _ => [0; 7],
    }
}

fn decode_rgba_png(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut decoder = png::Decoder::new(file);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| format!("decode {}: {e}", path.display()))?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| format!("frame {}: {e}", path.display()))?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for &[r, g, b] in buf.as_chunks::<3>().0 {
                out.extend_from_slice(&[r, g, b, 255]);
            }
            out
        }
        other => return Err(format!("unsupported icon PNG color type {other:?}")),
    };
    Ok((info.width, info.height, rgba))
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| format!("png header: {e}"))?;
        writer.write_image_data(rgba).map_err(|e| format!("png data: {e}"))?;
    }
    Ok(out)
}

fn downsample_rgba(src_w: u32, src_h: u32, src: &[u8], dst: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dst * dst * 4) as usize];
    for dy in 0..dst {
        let y0 = (dy as f32 * src_h as f32 / dst as f32).floor() as u32;
        let y1 = (((dy + 1) as f32 * src_h as f32 / dst as f32).ceil() as u32).min(src_h).max(y0 + 1);
        for dx in 0..dst {
            let x0 = (dx as f32 * src_w as f32 / dst as f32).floor() as u32;
            let x1 = (((dx + 1) as f32 * src_w as f32 / dst as f32).ceil() as u32).min(src_w).max(x0 + 1);
            let (mut r, mut g, mut b, mut a, mut n) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = ((sy * src_w + sx) * 4) as usize;
                    let alpha = f32::from(src[i + 3]) / 255.0;
                    r += f32::from(src[i]) * alpha;
                    g += f32::from(src[i + 1]) * alpha;
                    b += f32::from(src[i + 2]) * alpha;
                    a += alpha;
                    n += 1.0;
                }
            }
            let oi = ((dy * dst + dx) * 4) as usize;
            if a > 1e-6 {
                out[oi] = (r / a).clamp(0.0, 255.0).round() as u8;
                out[oi + 1] = (g / a).clamp(0.0, 255.0).round() as u8;
                out[oi + 2] = (b / a).clamp(0.0, 255.0).round() as u8;
                out[oi + 3] = ((a / n) * 255.0).clamp(0.0, 255.0).round() as u8;
            }
        }
    }
    out
}

fn rounded_rect_sdf(px: f32, py: f32, rect: [f32; 4], radius: f32) -> f32 {
    let cx = 0.5 * (rect[0] + rect[2]);
    let cy = 0.5 * (rect[1] + rect[3]);
    let hx = 0.5 * (rect[2] - rect[0]) - radius;
    let hy = 0.5 * (rect[3] - rect[1]) - radius;
    let qx = (px - cx).abs() - hx;
    let qy = (py - cy).abs() - hy;
    let out = (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0);
    out - radius
}

fn blend_pixel(buf: &mut [u8], idx: usize, rgb: [u8; 3], alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    buf[idx] = (f32::from(rgb[0]) * a + f32::from(buf[idx]) * inv).round().clamp(0.0, 255.0) as u8;
    buf[idx + 1] = (f32::from(rgb[1]) * a + f32::from(buf[idx + 1]) * inv).round().clamp(0.0, 255.0) as u8;
    buf[idx + 2] = (f32::from(rgb[2]) * a + f32::from(buf[idx + 2]) * inv).round().clamp(0.0, 255.0) as u8;
    let dst_a = f32::from(buf[idx + 3]) / 255.0;
    buf[idx + 3] = ((a + dst_a * inv) * 255.0).round().clamp(0.0, 255.0) as u8;
}

fn draw_badge_text(w: u32, rgba: &mut [u8], badge: &str, pill: [f32; 4]) {
    let chars: Vec<char> = badge.chars().collect();
    let scale: u32 = if chars.len() >= 4 { 4 } else { 5 };
    let gap: u32 = scale;
    let text_w = chars.len() as u32 * (5 * scale) + chars.len().saturating_sub(1) as u32 * gap;
    let text_h = 7 * scale;
    let start_x = ((pill[0] + pill[2]) * 0.5 - text_w as f32 * 0.5).round() as i32;
    let start_y = ((pill[1] + pill[3]) * 0.5 - text_h as f32 * 0.5).round() as i32;
    for (ci, &ch) in chars.iter().enumerate() {
        let rows = glyph_5x7(ch);
        let gx = start_x + (ci as u32 * (5 * scale + gap)) as i32;
        for (ry, &bits) in rows.iter().enumerate() {
            for rx in 0..5u32 {
                if (bits >> (4 - rx)) & 1 == 0 {
                    continue;
                }
                for sy in 0..scale {
                    for sx in 0..scale {
                        let px = gx + (rx * scale + sx) as i32;
                        let py = start_y + (ry as u32 * scale + sy) as i32;
                        if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < w {
                            let idx = ((py as u32 * w + px as u32) * 4) as usize;
                            blend_pixel(rgba, idx, [255, 255, 255], 1.0);
                        }
                    }
                }
            }
        }
    }
}

fn stylize_edition_icon(w: u32, h: u32, rgba: &mut [u8], theme: &IconTheme) {
    for px in rgba.as_chunks_mut::<4>().0 {
        if px[3] == 0 {
            continue;
        }
        let luma = (0.2126 * f32::from(px[0]) + 0.7152 * f32::from(px[1]) + 0.0722 * f32::from(px[2])) / 255.0;
        let c = ((luma - 0.5) * theme.contrast + 0.5).clamp(0.0, 1.0);
        let gains = if theme.monochrome { [1.0, 1.0, 1.0] } else { theme.rgb_gain };
        px[0] = (c * gains[0] * 255.0).clamp(0.0, 255.0).round() as u8;
        px[1] = (c * gains[1] * 255.0).clamp(0.0, 255.0).round() as u8;
        px[2] = (c * gains[2] * 255.0).clamp(0.0, 255.0).round() as u8;
    }

    let frame = [8.0, 8.0, w as f32 - 8.0, h as f32 - 8.0];
    let frame_r = 46.0;
    let pill_w = if theme.badge.len() >= 4 { 142.0 } else { 116.0 };
    let pill_h = 62.0;
    let pill = [w as f32 - 10.0 - pill_w, h as f32 - 10.0 - pill_h, w as f32 - 10.0, h as f32 - 10.0];
    let pill_r = pill_h * 0.44;

    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let fd = rounded_rect_sdf(x as f32 + 0.5, y as f32 + 0.5, frame, frame_r);
            if fd.abs() <= 4.5 {
                let cov = (4.5 - fd.abs()).clamp(0.0, 1.0) * 0.96;
                blend_pixel(rgba, idx, theme.border, cov);
            }
            let pd = rounded_rect_sdf(x as f32 + 0.5, y as f32 + 0.5, pill, pill_r);
            if pd <= 1.0 {
                let fill_cov = (1.0 - pd).clamp(0.0, 1.0);
                if pd >= -5.0 {
                    blend_pixel(rgba, idx, theme.border, fill_cov);
                } else {
                    blend_pixel(rgba, idx, theme.pill_fill, fill_cov);
                }
            }
        }
    }
    draw_badge_text(w, rgba, theme.badge, pill);
}

fn pack_ico(pngs: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(pngs.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * pngs.len();
    for (size, data) in pngs {
        let dim = if *size == 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += data.len();
    }
    for (_, data) in pngs {
        out.extend_from_slice(data);
    }
    out
}

fn generate_edition_icons(slug: &str, out_dir: &Path) -> Result<(PathBuf, PathBuf), String> {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into()));
    let src_png = manifest_dir.join("../../assets/app-icon/lightcraft-ir-256.png");
    println!("cargo:rerun-if-changed={}", src_png.display());
    println!("cargo:rerun-if-env-changed=LIGHTCRAFT_EDITION_ASSET_DIR");

    let (w, h, mut rgba) = decode_rgba_png(&src_png)?;
    if let Some(theme) = icon_theme(slug) {
        stylize_edition_icon(w, h, &mut rgba, &theme);
    }

    let png_256 = encode_rgba_png(w, h, &rgba)?;
    let window_png = out_dir.join("edition-window-icon.png");
    std::fs::write(&window_png, &png_256).map_err(|e| format!("write {}: {e}", window_png.display()))?;

    let mut ico_entries = Vec::new();
    for size in [16u32, 32, 48] {
        let scaled = downsample_rgba(w, h, &rgba, size);
        ico_entries.push((size, encode_rgba_png(size, size, &scaled)?));
    }
    ico_entries.push((256, png_256.clone()));
    let ico_bytes = pack_ico(&ico_entries);
    let ico_path = out_dir.join("edition-app.ico");
    std::fs::write(&ico_path, &ico_bytes).map_err(|e| format!("write {}: {e}", ico_path.display()))?;

    if let Ok(asset_dir) = std::env::var("LIGHTCRAFT_EDITION_ASSET_DIR")
        && !asset_dir.trim().is_empty()
    {
        let dir = PathBuf::from(asset_dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        std::fs::write(dir.join("icon-256.png"), &png_256).map_err(|e| format!("write icon-256.png: {e}"))?;
        std::fs::write(dir.join("icon.ico"), &ico_bytes).map_err(|e| format!("write icon.ico: {e}"))?;
        for size in [16u32, 32, 48, 64, 128] {
            let scaled = downsample_rgba(w, h, &rgba, size);
            let encoded = encode_rgba_png(size, size, &scaled)?;
            std::fs::write(dir.join(format!("icon-{size}.png")), encoded).map_err(|e| format!("write icon-{size}.png: {e}"))?;
        }
    }
    Ok((window_png, ico_path))
}

fn main() {
    let edition = edition_build::emit();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=LIGHTCRAFT_BUILD_CHANNEL");
    println!("cargo:rustc-check-cfg=cfg(lightcraft_nightly_v1)");
    // Only the Nightly producer sets this; anything else is a build error, never a silent fallback.
    let nightly = match std::env::var("LIGHTCRAFT_BUILD_CHANNEL").as_deref() {
        Ok("nightly-v1") => {
            println!("cargo:rustc-cfg=lightcraft_nightly_v1");
            true
        }
        // An empty value (an unset CI input) means the default stable build.
        Ok("stable" | "") | Err(std::env::VarError::NotPresent) => false,
        _ => {
            eprintln!("unsupported LIGHTCRAFT_BUILD_CHANNEL (expected stable or nightly-v1)");
            std::process::exit(1);
        }
    };
    println!("cargo:rerun-if-changed=../../assets/app-icon/lightcraft.ico");
    println!("cargo:rerun-if-changed=../../assets/app-icon/lightcraft-nightly.ico");
    println!("cargo:rerun-if-env-changed=LIGHTCRAFT_REQUIRE_WINRES");
    println!("cargo:rerun-if-env-changed=LIGHTCRAFT_VERSION");
    println!("cargo:rerun-if-env-changed=LIGHTCRAFT_OVERRIDE_VERSION");
    let built_version = if nightly {
        // The feed identity: LIGHTCRAFT_VERSION, or the packaging scripts' LIGHTCRAFT_OVERRIDE_VERSION.
        match std::env::var("LIGHTCRAFT_VERSION").or_else(|_| std::env::var("LIGHTCRAFT_OVERRIDE_VERSION")) {
            Ok(version) if build_channel::is_nightly_version(&version) => version,
            _ => {
                eprintln!("nightly-v1 requires an explicit LIGHTCRAFT_VERSION feed identity");
                std::process::exit(1);
            }
        }
    } else {
        std::env::var("CARGO_PKG_VERSION").unwrap_or_default()
    };
    println!("cargo:rustc-env=LIGHTCRAFT_BUILT_VERSION={built_version}");
    println!("cargo:rerun-if-env-changed=LIGHTCRAFT_BUILD_SHA");
    let built_commit = std::env::var("LIGHTCRAFT_BUILD_SHA").unwrap_or_default();
    if nightly && !(built_commit.len() == 40 && built_commit.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))) {
        eprintln!("nightly-v1 requires the exact LIGHTCRAFT_BUILD_SHA source commit");
        std::process::exit(1);
    }
    println!("cargo:rustc-env=LIGHTCRAFT_BUILD_COMMIT={built_commit}");

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_else(|_| ".".into()));
    let generated_ico = match generate_edition_icons(edition.slug, &out_dir) {
        Ok((_, ico)) => Some(ico),
        Err(e) => {
            eprintln!("failed to generate edition icons: {e}");
            std::process::exit(1);
        }
    };

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    if nightly {
        res.set_icon(build_channel::windows_icon_path(true))
            .set("ProductName", "LightCraft Nightly")
            .set("FileDescription", "LightCraft Nightly photo library and raw developer")
            .set("LegalCopyright", "Copyright (c) the LightCraft authors. MIT OR Apache-2.0.")
            .set("OriginalFilename", "lightcraft.exe")
            .set("InternalName", "lightcraft")
            // The Launcher verifies the PE ProductVersion against the exact feed identity, not FileVersion.
            .set("ProductVersion", &built_version);
    } else {
        let icon_str = generated_ico.as_deref().and_then(|p| p.to_str()).unwrap_or(build_channel::windows_icon_path(false));
        let desc = format!("{} spectral photo library and raw developer", edition.product_name);
        res.set_icon(icon_str)
            .set("ProductName", edition.product_name)
            .set("FileDescription", &desc)
            .set("LegalCopyright", "Copyright (c) the LightCraft authors. MIT OR Apache-2.0.")
            .set("OriginalFilename", edition.exe_name)
            .set("InternalName", edition.update_id);
    }
    if let Err(e) = res.compile() {
        if std::env::var_os("LIGHTCRAFT_REQUIRE_WINRES").is_some() {
            panic!("embedding Windows resources failed: {e}");
        }
        println!("cargo:warning=lightcraft.exe built without icon/version resources: {e}");
    }
}
