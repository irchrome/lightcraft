use super::colour::bin_factor;
use super::preview::{fit_box, load_embedded_preview};
use super::probe::preview_reason;
use super::{Arc, CameraColourModel, DcpProfile, DenoiseSpec, Filter, HIGHLIGHT_CLIP, Orientation, Rgb32f, SourceInfo, fit, xy_to_temp_tint};
use crate::media::RawDecode;

/// Decode a file into a linear Rec.2020 image no larger than `max_edge`, oriented.
///
/// Runs on a rayon worker: its many short parallel loops then start on the worker's own queue
/// instead of each one waking the pool from outside and waiting for it (which costs more than the
/// loops themselves when the machine is busy).
pub fn load_bytes(bytes: &[u8], max_edge: usize) -> Result<(Rgb32f, SourceInfo), String> {
    load_bytes_decoded(bytes, max_edge, RawDecode::default())
}

/// [`load_bytes`] developing a raw file with an imported camera profile (`dcp`) in place of its own colour model.
pub fn load_bytes_with(bytes: &[u8], max_edge: usize, dcp: Option<&DcpProfile>) -> Result<(Rgb32f, SourceInfo), String> {
    load_bytes_decoded(bytes, max_edge, RawDecode { dcp, outliers: false, debayer: Default::default(), ..Default::default() })
}

/// [`load_bytes`] decoding a raw file as `with` says.
pub fn load_bytes_decoded(bytes: &[u8], max_edge: usize, with: RawDecode<'_>) -> Result<(Rgb32f, SourceInfo), String> {
    rayon::scope(|_| load_bytes_now(std::borrow::Cow::Borrowed(bytes), max_edge, None, false, with).map(|(img, _, info, _)| (img, info)))
}

/// [`load_bytes`] taking the file's bytes: a raw file's bytes are freed as soon as it is decoded
/// (less memory held while it is developed).
pub fn load_vec(bytes: Vec<u8>, max_edge: usize, with: RawDecode<'_>) -> Result<(Rgb32f, SourceInfo), String> {
    rayon::scope(move |_| load_bytes_now(std::borrow::Cow::Owned(bytes), max_edge, None, false, with).map(|(img, _, info, _)| (img, info)))
}

/// [`load_vec`] for a thumbnail: a DNG that keeps reduced-resolution copies of its raw image (Lightroom's HDR and
/// panorama merges) develops the smallest that covers `max_edge` instead of the whole image. The flag says whether
/// it did: such a picture is not the full image, and an export never renders from it.
pub fn load_vec_reduced(bytes: Vec<u8>, max_edge: usize, with: RawDecode<'_>) -> Result<(Rgb32f, SourceInfo, bool), String> {
    rayon::scope(move |_| {
        load_bytes_now(std::borrow::Cow::Owned(bytes), max_edge, None, true, with).map(|(img, _, info, reduced)| (img, info, reduced))
    })
}

/// [`load_vec`] that also develops the photo's cached denoised picture (`spec`) from the same decode: the plain
/// picture, the denoised one (`None` when it cannot be read or does not fit this raw: the plain one is then all
/// there is) and the source facts. Both pictures are the same size.
pub fn load_vec_pair(
    bytes: Vec<u8>,
    max_edge: usize,
    spec: &DenoiseSpec,
    with: RawDecode<'_>,
) -> Result<(Rgb32f, Option<Rgb32f>, SourceInfo), String> {
    rayon::scope(move |_| {
        load_bytes_now(std::borrow::Cow::Owned(bytes), max_edge, Some(spec), false, with).map(|(img, twin, info, _)| (img, twin, info))
    })
}

/// The denoised camera RGB of `raw` from its cached product, as the plain development would have it: the default
/// crop, and `factor` × `factor` blocks averaged into one pixel when the plain one was binned. Unbinned twins are
/// already RGB (cell-protected by the product), so highlight reconstruction on them is value-based; binned twins
/// still share the block clip mask with the plain development. `None` when the product is missing, damaged, made
/// from something else or not the size of this raw's active area.
fn denoised_camera_rgb(raw: &lightcraft_raw::RawImage, spec: &DenoiseSpec, factor: usize) -> Option<Rgb32f> {
    use lightcraft_denoise::product::{self, Window};
    let a = raw.active_area;
    let header = product::read_header_at(&spec.product).ok()?;
    if header.key != spec.key || (header.width, header.height) != (a.width, a.height) {
        return None;
    }
    if raw.opcodes.list3.is_empty() {
        let c = raw.develop_crop(a.width, a.height);
        let window = Window { x: c.x, y: c.y, width: c.width, height: c.height };
        product::read_window(&spec.product, &spec.key, Some(window), factor, None).ok()
    } else {
        // (the plain development is not binned either when the file has opcodes of this kind: `factor` is 1)
        let whole = product::read(&spec.product, &spec.key, 1).ok()?;
        Some(raw.finish_demosaiced(whole))
    }
}

fn apply_uv_pre_demosaic(raw: &mut lightcraft_raw::RawImage, uv_pre: Option<&lightcraft_develop::UvPreDemosaic>) -> Result<(), String> {
    let Some(uv_pre) = uv_pre.filter(|u| u.is_active()) else {
        return Ok(());
    };
    let subtract_model = match uv_pre.subtract_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(path) if uv_pre.subtract_weight > 0.0 => Some(super::uv_cache::load_reference_frame(path)?),
        _ => None,
    };
    let flat_field_model = match uv_pre.flat_field_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(path) if uv_pre.flat_field_strength > 0.0 => Some(super::uv_cache::load_flat_model(path)?),
        _ => None,
    };
    let opts = lightcraft_raw::uv_predemosaic::UvPreDemosaicOptions {
        subtract_frame: None,
        subtract_model: subtract_model.as_deref(),
        subtract_weight: uv_pre.subtract_weight as f32,
        pdaf_strength: (uv_pre.pdaf_strength as f32 / 100.0).clamp(0.0, 1.0),
        flat_field_frame: None,
        flat_field_model: flat_field_model.as_deref(),
        flat_field_strength: (uv_pre.flat_field_strength as f32 / 100.0).clamp(0.0, 1.0),
        flat_color_only: uv_pre.flat_color_only,
    };
    lightcraft_raw::uv_predemosaic::apply_uv_predemosaic(raw, &opts).map(|_| ()).map_err(|e| format!("UV pre-demosaic: {e}"))
}

fn load_bytes_now(
    bytes: std::borrow::Cow<'_, [u8]>,
    max_edge: usize,
    denoise: Option<&DenoiseSpec>,
    allow_reduced: bool,
    with: RawDecode<'_>,
) -> Result<(Rgb32f, Option<Rgb32f>, SourceInfo, bool), String> {
    let dcp = with.dcp;
    if lightcraft_raw::probe(&bytes).is_some() {
        // a thumbnail (`allow_reduced`, never an export) of a DNG that keeps smaller copies of its raw image
        // (Lightroom's merges) develops the smallest that covers it; a denoised photo's twin needs the full mosaic
        let reduced = (allow_reduced && denoise.is_none() && max_edge < usize::MAX)
            .then(|| lightcraft_raw::decode_reduced(&bytes, max_edge).ok().flatten())
            .flatten();
        let used_reduced = reduced.is_some();
        let decoded = match reduced {
            Some(r) => Ok(r),
            None => lightcraft_raw::decode(&bytes),
        };
        let mut raw = match decoded.map_err(|e| preview_reason(&bytes, e)) {
            Ok(r) => r,
            Err(Ok(why)) => {
                // show the camera's embedded JPEG (rendered, not raw) until the variant is supported
                return load_embedded_preview(&bytes, max_edge)
                    .map(|(img, info)| (img, None, info, false))
                    .ok_or(format!("unsupported raw ({why}) without an embedded preview"));
            }
            Err(Err(e)) => return Err(e),
        };
        // Embedded lens corrections are applied by the pipeline ("Enable Profile Corrections"), not baked in
        // (removed before the camera look's binned sensor proxy too, which needs an empty `OpcodeList3`).
        let info = raw.info();
        let lens = crate::lens_profiles::for_raw(&info, || lightcraft_meta::extract(&bytes));

        let mono_mode = match with.debayer.mode {
            lightcraft_develop::DebayerMode::Auto if raw.cpp == 1 && raw.cfa.is_none() => {
                Some(lightcraft_raw::mono_debayer::MonoDebayerMode::MonoRaw)
            }
            lightcraft_develop::DebayerMode::MonoRaw => Some(lightcraft_raw::mono_debayer::MonoDebayerMode::MonoRaw),
            lightcraft_develop::DebayerMode::MonoEqualized => Some(lightcraft_raw::mono_debayer::MonoDebayerMode::MonoEqualized),
            lightcraft_develop::DebayerMode::MonoSuperpixel => Some(lightcraft_raw::mono_debayer::MonoDebayerMode::MonoSuperpixel),
            lightcraft_develop::DebayerMode::MonoChannelR => Some(lightcraft_raw::mono_debayer::MonoDebayerMode::MonoChannelR),
            lightcraft_develop::DebayerMode::MonoChannelG => Some(lightcraft_raw::mono_debayer::MonoDebayerMode::MonoChannelG),
            lightcraft_develop::DebayerMode::MonoChannelB => Some(lightcraft_raw::mono_debayer::MonoDebayerMode::MonoChannelB),
            _ => None,
        };
        if let Some(mode) = mono_mode {
            let raw_clip = raw.measure_channel_clip(HIGHLIGHT_CLIP);
            let channel_clip = {
                let total_all: u64 = if raw_clip.is_mono { raw_clip.samples[0] } else { raw_clip.samples.iter().sum() };
                let clipped_all: u64 = if raw_clip.is_mono { raw_clip.clipped_samples[0] } else { raw_clip.clipped_samples.iter().sum() };
                let frac = if total_all == 0 { 0.0 } else { (clipped_all as f64 / total_all as f64).clamp(0.0, 1.0) as f32 };
                lightcraft_pipeline::ChannelClipDiagnosis {
                    measured_on: lightcraft_pipeline::ChannelClipMeasuredOn::MonoSensor,
                    is_mono: true,
                    channels: [frac, frac, frac],
                    white_levels: Some(raw_clip.white_levels),
                    threshold: raw_clip.threshold_fraction,
                }
            };
            raw.opcodes.list3.retain(|op| !op.is_lens_correction());
            let equalize = match with.debayer.equalize {
                lightcraft_develop::EqualizeMethod::Off => lightcraft_raw::mono_debayer::MonoEqualizeMethod::Off,
                lightcraft_develop::EqualizeMethod::Global => lightcraft_raw::mono_debayer::MonoEqualizeMethod::Global,
                lightcraft_develop::EqualizeMethod::Adaptive => lightcraft_raw::mono_debayer::MonoEqualizeMethod::Adaptive,
            };
            let opts = lightcraft_raw::mono_debayer::MonoDecodeOptions {
                mode,
                equalize,
                equalize_strength: (with.debayer.equalize_strength as f32 / 100.0).clamp(0.0, 1.0),
                phase_gains: with.debayer.phase_gains.as_array_f32(),
                hot_pixels: with.debayer.mono_hot_pixels,
                dead_pixels: with.debayer.mono_dead_pixels,
                auto_meter: with.debayer.auto_meter,
                preview_max_edge: (max_edge < usize::MAX).then_some(max_edge),
            };
            let (img, diag) = lightcraft_raw::mono_debayer::develop_mono(&raw, &opts).map_err(|e| e.to_string())?;
            drop(bytes);
            let img = if img.width.max(img.height) > max_edge { fit(&img, max_edge, max_edge, Filter::Box) } else { img };
            let img = img.into_oriented(raw.orientation);
            return Ok((
                img,
                None,
                SourceInfo {
                    raw: true,
                    as_shot_temp: 6500.0,
                    as_shot_tint: 0.0,
                    lens,
                    relative_wb: true,
                    legacy_relative_wb: false,
                    is_mono_source: true,
                    mono_diagnostics: Some(Arc::new(diag)),
                    channel_clip: Some(channel_clip),
                    ..Default::default()
                },
                used_reduced,
            ));
        }

        // Measure pre-WB, pre-outlier, pre-demosaic saturation per sensor channel (IR-15).
        let raw_clip = raw.measure_channel_clip(HIGHLIGHT_CLIP);
        let channel_clip = lightcraft_pipeline::ChannelClipDiagnosis {
            measured_on: if raw_clip.is_mono {
                lightcraft_pipeline::ChannelClipMeasuredOn::MonoSensor
            } else {
                lightcraft_pipeline::ChannelClipMeasuredOn::RawSensor
            },
            is_mono: raw_clip.is_mono,
            channels: raw_clip.rgb,
            white_levels: Some(raw_clip.white_levels),
            threshold: raw_clip.threshold_fraction,
        };

        // single outlier photosites, replaced in the mosaic before anything is developed from it (#1345)
        if with.outliers {
            let t = web_time::Instant::now();
            let n = raw.suppress_hot_pixels_with(super::hot_pixel_limit());
            if lightcraft_pipeline::profiling() {
                eprintln!("[profile] raw outliers: {n} photosites replaced in {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
            }
        }
        // Pre-demosaic Ultraviolet (UV) linear sensor calibration (v2):
        // linear frame subtraction (dark/ambient/OOB-IR), PDAF horizontal line suppression,
        // and diffused PTFE linear flat-fielding before demosaicing.
        apply_uv_pre_demosaic(&mut raw, with.uv_pre)?;
        // the camera look is fitted with the profile the render applies: one chosen by hand over one looked up here, as a
        // looked-up one would be (the share its camera JPEG shows); a file's own correction is what that JPEG shows, so
        // it stays (issue #1049)
        let fitted = match (lens, with.lens) {
            (Some(own), _) if own.source == lightcraft_develop::LensSource::File => Some(own),
            (_, Some(chosen)) => Some(*chosen),
            (lens, None) => lens,
        };
        // (the camera look still pairs the sensor with the camera JPEG through the warp the camera applied to it)
        let lens_geometry = crate::camera_preview::lens_geometry(&raw.opcodes.list3);
        // A DNG's preview already has its lens opcodes applied. Keep them for its single tone fit,
        // then remove them again: the rendered source leaves those corrections to the pipeline.
        let dng_lens_ops = (raw.format == lightcraft_raw::RawFormat::Dng && raw.opcodes.list3.iter().any(|op| op.is_lens_correction()))
            .then(|| raw.opcodes.list3.clone());
        raw.opcodes.list3.retain(|op| !op.is_lens_correction());
        // A camera profile without a tone curve of its own (most chart-made ones: a matrix, maybe a hue/saturation map)
        // keeps the contrast the photo has without it: the file's own DNG tone curve, else the tone of the look fitted
        // to its camera JPEG. (A chart pins colour, not a rendering: its curve would be a choice, and this one is the
        // camera's.)
        let kept_tone = match dcp {
            Some(p) if p.color.profile.tone_curve.is_none() => raw.color.profile.tone_curve.as_ref().and_then(dng_tone_curve).or_else(|| {
                let own = raw.color.clone();
                // the same proxy as the starting colour's fit below: the DNG's lens opcodes back in, no embedded lens
                // (fitted with the file's baseline exposure on, as this profile's render keeps it: `applied_to` adds it)
                let tone = with_dng_lens_ops(&mut raw, dng_lens_ops.as_ref(), fitted.as_ref(), list3, |raw, embedded| {
                    crate::camera_preview::starting_colour_at_file_gain(raw, &bytes, lens_geometry.as_ref(), embedded)
                })
                .2
                .map(|look| look.tone);
                raw.color = own;
                tone
            }),
            _ => None,
        };
        // An imported camera profile replaces the file's colour model (its matrices and look; the shot's white stays), so
        // the starting colour and the white balance scale below come from it, not from a fitted or built-in look.
        // When the DCP supplies colour matrices (`own_matrix`), Kelvin WB and camera-space matrix rebalancing are
        // unlocked even for cameras without built-in matrices (`keeping_classification_of`), preserving `legacy_relative`
        // so existing relative-scale edits (6500 K / 0 = as shot) map cleanly onto the DCP's Kelvin scale.
        let own_scale = dcp.map(|_| WbScaleOf::new(raw.format, &raw.color, raw.wb_multipliers, &raw.metadata));
        if let Some(p) = dcp {
            raw.color = p.applied_to(&raw.color);
        }
        // Which scale white balance is edited on, and the as-shot white on it, from the file's own colour tags or
        // the camera's measured matrices (`Photo::relative_wb` decides the same from the catalog's camera)
        let scale = WbScaleOf::new(raw.format, &raw.color, raw.wb_multipliers, &raw.metadata);
        let scale = match &own_scale {
            Some(own) => scale.keeping_classification_of(own),
            None => scale,
        };
        // the source's segmentation mattes (DNG semantic masks), read while the starting colour is fitted
        let ((xy, t, camera_look), mattes) = rayon::join(
            || {
                with_dng_lens_ops(&mut raw, dng_lens_ops.as_ref(), fitted.as_ref(), list3, |raw, embedded| {
                    crate::camera_preview::starting_colour_for_photo(raw, &bytes, lens_geometry.as_ref(), embedded, with.infrared && dcp.is_none())
                })
            },
            || dng_mattes(&bytes, &info),
        );
        drop(bytes);
        // Previews and thumbnails bin the mosaic straight to (about) the size they need; only
        // larger levels (exports, 1:1) demosaic the whole sensor.
        let t0 = web_time::Instant::now();
        let force_color = matches!(with.debayer.mode, lightcraft_develop::DebayerMode::ColorAhd | lightcraft_develop::DebayerMode::ColorBilinear);
        let bin = if force_color { None } else { bin_factor(&raw, max_edge) };
        // (binned: block means, and which colours had a clipped sample in each block)
        let binned = match bin {
            Some(k) => raw.develop_binned_masked(k, HIGHLIGHT_CLIP).map_err(|e| e.to_string())?,
            None => None,
        };
        let factor = if binned.is_some() { bin.unwrap_or(1) } else { 1 };
        let use_twin_mask = binned.is_some();
        let (img, clip_mask) = match binned {
            Some((img, mask)) => (img, Some(mask)),
            None => {
                let method = match with.debayer.mode {
                    lightcraft_develop::DebayerMode::ColorAhd => lightcraft_raw::Method::Ahd,
                    lightcraft_develop::DebayerMode::ColorBilinear => lightcraft_raw::Method::Bilinear,
                    _ if max_edge <= 600 => lightcraft_raw::Method::Bilinear,
                    _ => lightcraft_raw::Method::Ahd,
                };
                // demosaiced white balanced (the as-shot white the colour model below applies), camera RGB after it
                // (demosaiced on the sensor's own scale, neutral edges get coloured outlines), and which channels
                // were interpolated from clipped samples (issue #1328)
                raw.take_develop_balanced_masked(method, t.wb, HIGHLIGHT_CLIP).map_err(|e| e.to_string())?
            }
        };
        // the same development from the denoised mosaic, when the photo has been denoised
        let twin = denoise.and_then(|spec| denoised_camera_rgb(&raw, spec, factor)).filter(|d| d.width == img.width && d.height == img.height);
        // the samples aren't needed any more (the colour model below reads only the tags)
        raw.data = lightcraft_raw::RawData::U16(Vec::new());
        let hue_sat = camera_look.as_ref().and_then(|p| p.hue_sat.as_ref()).and_then(crate::camera_preview::HueSat::new);
        // A DNG's own profile look (hue/saturation map, look table), DNG spec chapter 6.
        // Defer HueSatMap / LookTable until after WB for both imported DCPs and DNGs carrying
        // embedded profile tables so large WB shifts (especially infrared WB eyedropper picks)
        // are not warped non-linearly across value slices by tables baked at as-shot WB.
        let has_profile_tables = raw.color.profile.hue_sat_map.iter().any(Option::is_some) || raw.color.profile.look_table.is_some();
        let defer_profile_look = has_profile_tables;
        let tables = (!defer_profile_look)
            .then(|| lightcraft_raw::profile::ProfileTables::new(&raw.color.profile, lightcraft_raw::color::illuminant_weight(&raw.color, xy)))
            .flatten();
        // In infrared RAWs (Wood effect), foliage is bright in Red/IR (above highlight.rs's
        // SOURCE_LO = 0.25 visible-light darkness assumption), so neighbour-borrowed chromaticity
        // reconstruction smears bright orange/green tree stains 50-100+ px into clipped white
        // waterfalls and skies. Reconstruct clipped channels neutrally on extreme-IR-WB raws so
        // full luminance detail survives without distant neighbour colour bleed.
        let extreme_ir_wb = crate::camera_preview::is_extreme_ir_wb(&raw);
        let colour = CameraColourModel {
            wb: t.wb,
            matrix: camera_look.as_ref().map(|p| p.matrix.mul(&t.matrix)).unwrap_or(t.matrix),
            gain: 2f32.powf(t.baseline_exposure as f32),
            tables: tables.as_ref(),
            hue_sat: hue_sat.as_ref(),
        };
        // camera RGB → what the pipeline takes: clipped highlights rebuilt, white balance and the colour model applied,
        // fitted to `max_edge` and upright (the same for the plain and the denoised picture)
        // Unbinned denoised twins are already RGB (the product's cell-protected representation). The
        // ordinary demosaic's sensor mask does not describe them; applying it would put Bayer-pattern
        // colour into a uniform protected cell. Binned twins keep the existing block mask.
        let finish = |mut img: Rgb32f, use_mask: bool, record_clip: bool| {
            let mut stages = vec![("develop", t0.elapsed())];
            stages.push(("transform", t0.elapsed()));
            let mask = if use_mask { clip_mask.as_deref() } else { None };
            let sat_count = if record_clip {
                use lightcraft_raw::highlight::{CLIPPED_B, CLIPPED_G, CLIPPED_R, FROM_CLIPPED_B, FROM_CLIPPED_G, FROM_CLIPPED_R};
                let mut any = false;
                let counts: Vec<u8> = img
                    .data
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let m = mask.and_then(|m| m.get(i).copied()).unwrap_or(0);
                        let n = ((p[0] >= HIGHLIGHT_CLIP || (m & (CLIPPED_R | FROM_CLIPPED_R)) != 0) as u8)
                            + ((p[1] >= HIGHLIGHT_CLIP || (m & (CLIPPED_G | FROM_CLIPPED_G)) != 0) as u8)
                            + ((p[2] >= HIGHLIGHT_CLIP || (m & (CLIPPED_B | FROM_CLIPPED_B)) != 0) as u8);
                        any |= n > 0;
                        n
                    })
                    .collect();
                any.then_some(counts)
            } else {
                None
            };
            if extreme_ir_wb {
                reconstruct_ir_masked(&mut img, colour.wb, HIGHLIGHT_CLIP, super::clipped_white(&colour.matrix), mask);
            } else {
                match (use_mask, &clip_mask) {
                    (true, Some(mask)) => colour.rebuild_highlights_masked(&mut img, mask),
                    _ => colour.rebuild_highlights(&mut img),
                }
            }
            stages.push(("highlights", t0.elapsed()));
            colour.apply(&mut img);
            stages.push(("colour", t0.elapsed()));
            let (src_w, src_h) = (img.width, img.height);
            let unclipped_highlight = sat_count.as_deref().and_then(|sat| measure_unclipped_highlight(&img.data, sat));
            let clip_weights = sat_count.and_then(|sat| build_highlight_clip_weights(&img.data, &sat));
            // a full-size render keeps the picture (fitting it to its own size would copy it, ~390 MB at 33 MP)
            let img = if img.width.max(img.height) > max_edge { fit(&img, max_edge, max_edge, Filter::Box) } else { img };
            stages.push(("fit", t0.elapsed()));
            let (dst_w, dst_h) = (img.width, img.height);
            let highlight_clip = clip_weights.map(|weights| {
                let scaled = if (dst_w, dst_h) == (src_w, src_h) { weights } else { box_downsample_u8(&weights, src_w, src_h, dst_w, dst_h) };
                let radius = (dst_w.max(dst_h) / 400).clamp(2, 6);
                let feathered = feather_u8(&scaled, dst_w, dst_h, radius);
                let map = lightcraft_raster::Image { width: dst_w, height: dst_h, data: feathered }.into_oriented(raw.orientation);
                Arc::new(lightcraft_pipeline::HighlightClipMap::with_reference(map, unclipped_highlight))
            });
            let img = img.into_oriented(raw.orientation);
            stages.push(("orient", t0.elapsed()));
            (img, highlight_clip, stages)
        };
        let (img, highlight_clip, stages) = finish(img, true, true);
        if lightcraft_pipeline::profiling() {
            let mut prev = std::time::Duration::ZERO;
            let parts: Vec<String> = stages
                .iter()
                .map(|(n, t)| {
                    let d = *t - prev;
                    prev = *t;
                    format!("{n} {:.1}", d.as_secs_f64() * 1e3)
                })
                .collect();
            eprintln!("[profile] raw source {}×{} (max {max_edge}, ms after decode): {}", img.width, img.height, parts.join(", "));
        }
        let twin = twin.map(|picture| finish(picture, use_twin_mask, false).0);
        // White balance re-evaluates the file's own colour model (when it has one and no file-local look matrix sits
        // on top of it). A model's measured matrices never do: they only give the Kelvin scale its numbers, and the
        // picture is adapted from the as-shot white as every fitted look is (so settings from before that scale
        // existed render exactly as they did, `lightcraft_pipeline::local::legacy_white`).
        let camera_color = (scale.own_matrix && !t.matrix_is_fallback && (camera_look.is_none() || raw.format == lightcraft_raw::RawFormat::Dng))
            .then(|| {
                let tags = lightcraft_raw::ColorData { profile: Default::default(), ..raw.color.clone() };
                Arc::new(lightcraft_pipeline::CameraColor { tags, developed_for: xy })
            });
        let profile_curve = raw.color.profile.tone_curve.as_ref().and_then(dng_tone_curve);
        // an imported profile's own curve is applied per channel, as Adobe applies it (issue #5147)
        let camera_tone_rgb = dcp.is_some() && profile_curve.is_some();
        let camera_tone = camera_tone_of(dcp.is_some(), camera_look.as_ref().map(|p| p.tone), profile_curve, kept_tone);
        // Apple ProRAW's own profile curve renders in Lightroom's chain from process V17, whose
        // Contrast adapts to the image as decoded (at its own exposure, before any edit)
        let proraw =
            (dcp.is_none() && camera_look.is_none()).then(|| proraw_tone(&raw, t.baseline_exposure as f32, &img.data)).flatten().map(Arc::new);
        let local_tone = local_tone(&raw);
        // From process V18 a profile without a tone curve of its own (Adobe Standard) renders with the fitted
        // default curve, shifted by the camera's measured exposure offset (`lightcraft_pipeline::default_tone`).
        let default_tone = dcp.filter(|p| p.color.profile.tone_curve.is_none()).map(|_| {
            let m = &raw.metadata;
            lightcraft_pipeline::default_tone::camera_ev(m.make.as_deref().unwrap_or(""), m.model.as_deref().unwrap_or(""))
        });
        let has_fitted_colour_look = raw.format != lightcraft_raw::RawFormat::Dng
            && camera_look.as_ref().is_some_and(|p| p.hue_sat.is_some() || p.matrix.0 != lightcraft_color::Mat3::IDENTITY.0);
        let (temp, tint) = scale.as_shot(balanced_white(&raw.color, xy));
        return Ok((
            img,
            twin,
            SourceInfo {
                raw: true,
                as_shot_temp: temp,
                as_shot_tint: tint,
                lens,
                relative_wb: scale.relative,
                legacy_relative_wb: scale.legacy_relative,
                camera_color,
                develop_matrix: (!has_fitted_colour_look).then_some(colour.matrix),
                camera_tone,
                camera_tone_rgb,
                default_tone,
                profile_look: defer_profile_look
                    .then(|| Arc::new(lightcraft_raw::profile::ProfileLook { tone_curve: None, gain_table_map: None, ..raw.color.profile.clone() })),
                mattes,
                local_tone,
                proraw,
                // (the catalog knows the original's size: `media::source_info`)
                native_long: None,
                native_size: None,
                // (the render job's snapshot: `MediaCache::with_profiles`)
                profiles: Default::default(),
                is_mono_source: false,
                mono_diagnostics: None,
                highlight_clip,
                channel_clip: Some(channel_clip),
            },
            used_reduced,
        ));
    }
    let d = lightcraft_codecs::decode(&bytes, fit_box(max_edge)).map_err(|e| e.to_string())?;
    drop(bytes);
    let orientation = d.orientation;
    let img = d.into_working();
    let img = if img.width.max(img.height) > max_edge { fit(&img, max_edge, max_edge, Filter::Mitchell) } else { img };
    let channel_clip =
        lightcraft_pipeline::measure_rendered_channel_clip(&img, lightcraft_pipeline::ChannelClipMeasuredOn::RenderedImage, HIGHLIGHT_CLIP);
    Ok((img.into_oriented(Orientation::from_exif(orientation)), None, SourceInfo { channel_clip: Some(channel_clip), ..Default::default() }, false))
}

/// Which white-balance scale a raw is edited on, decided from the file alone, the way the catalog decides it from
/// the photo's format and camera (`lightcraft_catalog::relative_wb_camera`; a test keeps the two in step).
///
/// A file with colour matrices of its own (DNG) has an absolute scale from its tags. A file without
/// (`camera_preview::file_local_look`) has one when its camera's matrices are measured
/// (`lightcraft_raw::spectral`), else when its camera's white-balance presets give one
/// (`lightcraft_raw::kelvin_presets`): either turns its as-shot multipliers into Kelvin and tint, nothing else — the
/// look stays the file's fit. Any other raw is edited relative to its as-shot look (6500 K / 0 means as shot).
pub(crate) struct WbScaleOf {
    pub(super) own_matrix: bool,
    pub(super) relative: bool,
    /// Kelvin through the camera's measured matrices or presets: edited on the relative scale before those were used.
    pub(super) legacy_relative: bool,
    /// The as-shot white through the measured matrices or the presets, when that is where the scale comes from.
    pub(super) scale_white: Option<lightcraft_color::Xy>,
    /// The camera's measured matrices, when they give the scale.
    camera: Option<&'static lightcraft_raw::spectral::Camera>,
}

/// The white balance a DNG of a raw's camera RGB (Photo Merge) declares so that it shows as its source does
/// ([`WbScaleOf::dng_white`]).
pub(crate) enum DngWhite {
    /// Colour tags with the camera's measured matrices: the DNG reads every white through them, as the source does.
    Matrices(Box<lightcraft_raw::ColorData>),
    /// The white the source's scale shows at As Shot.
    At(lightcraft_color::Xy),
}

impl WbScaleOf {
    pub(crate) fn new(
        format: lightcraft_raw::RawFormat,
        color: &lightcraft_raw::ColorData,
        wb_multipliers: Option<[f32; 3]>,
        meta: &lightcraft_meta::Metadata,
    ) -> Self {
        let own_matrix = lightcraft_raw::color::has_matrix(color);
        let fitted = crate::camera_preview::file_local_look(format) && !own_matrix;
        let model = meta.model.as_deref().filter(|_| fitted);
        let camera = model.and_then(|model| lightcraft_raw::spectral::find(meta.make.as_deref(), model));
        let presets = camera.is_none() && model.is_some_and(|model| lightcraft_raw::kelvin_presets::covers(meta.make.as_deref(), model));
        // For Sony M / S ARWs the converter folds the recorded balance into AnalogBalance.
        // The unit multipliers then give the shot white through the adjusted matrices (#4078).
        let as_shot = usable_balance(color).or(wb_multipliers);
        let scale_white = match camera {
            Some(c) => lightcraft_raw::spectral::as_shot_white_through(c, color, as_shot),
            None if presets => lightcraft_raw::kelvin_presets::as_shot_white(color, as_shot),
            None => None,
        };
        let covered = camera.is_some() || presets;
        WbScaleOf { own_matrix, relative: fitted && !covered, legacy_relative: fitted && covered, scale_white, camera }
    }

    /// Combine a profile-applied scale (`self`) with the raw's own scale (`own`).
    ///
    /// Fork (irchrome/lightcraft): when an imported DCP supplies colour matrices (`self.own_matrix`),
    /// unlock the Kelvin white-balance scale and camera-space rebalancing (`relative = false`) even
    /// for cameras without built-in spectral matrices or Kelvin presets; set `legacy_relative = true`
    /// when the raw was previously relative so existing `WbScale::Legacy` edits (6500 K / 0 = as shot)
    /// compose cleanly onto the DCP's Kelvin scale via `legacy_to_kelvin`.
    pub(super) fn keeping_classification_of(self, own: &WbScaleOf) -> Self {
        if self.own_matrix {
            WbScaleOf { relative: false, legacy_relative: own.relative || own.legacy_relative, ..self }
        } else {
            WbScaleOf { relative: own.relative, legacy_relative: own.legacy_relative, ..self }
        }
    }

    /// What a DNG of this raw's camera RGB declares so that it shows the white balance as this scale does: the
    /// camera's measured matrices when they give the scale, else the white the scale shows at As Shot (the presets'
    /// reading; 6500 K / 0 on the relative scale; else `own`, the white the file's tags give).
    pub(crate) fn dng_white(&self, color: &lightcraft_raw::ColorData, own: lightcraft_color::Xy) -> DngWhite {
        if let Some(camera) = self.camera {
            let mut c = lightcraft_raw::ColorData { profile: Default::default(), kelvin_presets: None, ..color.clone() };
            if camera.fill(&mut c) {
                return DngWhite::Matrices(Box::new(c));
            }
        }
        if self.relative {
            return DngWhite::At(lightcraft_color::cct::temp_tint_to_xy(6500.0, 0.0));
        }
        DngWhite::At(self.scale_white.unwrap_or(own))
    }
    /// The as-shot temperature and tint on the file's scale: the relative scale's reference, the white through
    /// the measured matrices or the presets, else `own` (the white the file's own tags give). Whole numbers, as the
    /// catalog keeps them. A covered camera whose file names no white (no multipliers, or no presets) falls back to
    /// `own`, D65.
    pub(super) fn as_shot(&self, own: lightcraft_color::Xy) -> (f64, f64) {
        if self.relative {
            return (6500.0, 0.0);
        }
        let (t, tint) = xy_to_temp_tint(self.scale_white.unwrap_or(own));
        (t.round(), tint.round())
    }
}

/// The as-shot white `xy` (read from the file's tags or its multipliers) unless the samples were balanced before
/// they reached us ([`lightcraft_raw::ColorData::balanced_with`], Sony M / S ARWs): then the white they were balanced
/// to, through `color`'s matrices, explicit as-shot tags first. [`WbScaleOf`] does this through the camera's measured
/// matrices; this covers an imported camera profile's, where the scale has no white of its own (issue #4078).
/// It sets As Shot only: under a camera profile the picture is still developed for `xy`
/// ([`lightcraft_pipeline::CameraColor::developed_for`]), so the converter must not set `balanced_with` before
/// that follows.
pub(super) fn balanced_white(color: &lightcraft_raw::ColorData, xy: lightcraft_color::Xy) -> lightcraft_color::Xy {
    match usable_balance(color) {
        Some(m) => lightcraft_raw::color::as_shot_white_of(color, Some(m)),
        None => xy,
    }
}

/// The multipliers a pre-balanced raw's samples were balanced with, when every gain is positive and finite.
fn usable_balance(color: &lightcraft_raw::ColorData) -> Option<[f32; 3]> {
    color.balanced_with.filter(|m| m.iter().all(|v| *v > 0.0 && v.is_finite()))
}

/// The raw's gain table map with where its developed picture (the default crop, oriented) sits in
/// the active area: rendered when the photo's "Camera local tone mapping" option is on.
fn local_tone(raw: &lightcraft_raw::RawImage) -> Option<Arc<lightcraft_pipeline::local_tone::LocalTone>> {
    let map = raw.color.profile.gain_table_map.clone()?;
    let a = raw.active_area;
    let (aw, ah) = (a.width.max(1) as f64, a.height.max(1) as f64);
    let c = raw.develop_crop(a.width, a.height);
    let rect = [c.x as f64 / aw, c.y as f64 / ah, c.width as f64 / aw, c.height as f64 / ah];
    let placement = lightcraft_raw::gaintable::SourcePlacement { rect, orientation: raw.orientation };
    Some(Arc::new(lightcraft_pipeline::local_tone::LocalTone { map, placement }))
}

/// The semantic masks of a DNG that AI masks understand, over the developed image (default crop,
/// oriented like it). Person mattes without a confidently selected pixel are left out (the
/// Subject mask then falls back to its heuristic); a sky matte counts even when empty (no sky).
fn dng_mattes(bytes: &[u8], raw: &lightcraft_raw::RawInfo) -> Option<Arc<lightcraft_pipeline::masks::Mattes>> {
    use lightcraft_pipeline::masks::{MatteKind, Mattes};
    use lightcraft_raw::semantic::SemanticMaskExt;
    if raw.format != lightcraft_raw::RawFormat::Dng {
        return None;
    }
    let mut mattes = Mattes::default();
    for m in lightcraft_raw::semantic_masks(bytes) {
        let Some(kind) = matte_kind(&m.name) else { continue };
        let Some(img) = m.developed(raw.active_area, raw.crop) else { continue };
        if kind != MatteKind::Sky && !img.data.iter().any(|&v| v >= 128) {
            continue;
        }
        mattes.push(kind, img.into_oriented(raw.orientation));
    }
    (!mattes.is_empty()).then(|| Arc::new(mattes))
}

/// What a semantic mask selects, by its `SemanticName`: Apple's (iPhone ProRAW) are named after
/// their auxiliary image types, `urn:com:apple:photo:<year>:aux:<type>`. Other names: `None`.
fn matte_kind(name: &str) -> Option<lightcraft_pipeline::masks::MatteKind> {
    use lightcraft_pipeline::masks::MatteKind::*;
    let kind = name.strip_prefix("urn:com:apple:photo:")?.rsplit(':').next()?;
    Some(match kind {
        "semanticskymatte" => Sky,
        "semanticskinmatte" => Skin,
        "semantichairmatte" => Hair,
        "semanticteethmatte" => Teeth,
        "semanticglassesmatte" => Glasses,
        "portraiteffectsmatte" => Person,
        _ => return None,
    })
}

/// A DNG `ProfileToneCurve` (linear in, linear out, 1.0 = white after exposure compensation) as the
/// finish stage's camera tone curve: 32 knots, log-spaced over 12 stops below white; above white
/// the camera tone's shoulder continues it.
pub(crate) fn dng_tone_curve(curve: &lightcraft_raw::profile::ToneCurve) -> Option<lightcraft_pipeline::tone::CameraTone> {
    use lightcraft_raw::profile::ToneCurveEval;
    let knots: [[f32; 2]; 32] = std::array::from_fn(|i| {
        let x = 2f32.powf(-12.0 + 12.0 * i as f32 / 31.0);
        [x, curve.eval(x).min(0.9995)]
    });
    lightcraft_pipeline::tone::CameraTone::new(knots)
}

/// Apple ProRAW: a DNG whose EXIF `Make` is Apple and that carries a `ProfileToneCurve`, the one
/// camera Lightroom's tone operators were measured on (`lightcraft_pipeline::proraw`).
pub(crate) fn is_apple_proraw(raw: &lightcraft_raw::RawImage) -> bool {
    raw.format == lightcraft_raw::RawFormat::Dng
        && raw.color.profile.tone_curve.is_some()
        && raw.metadata.make.as_deref().is_some_and(|m| m.trim().eq_ignore_ascii_case("apple"))
}

/// Apple ProRAW's `ProfileToneCurve` for Lightroom's tone chain: [`PRORAW_TONE_KNOTS`] knots
/// (within 0.03 L* of its 257-point curve), log-spaced over 12 stops below white, with the file's
/// BaselineExposure `baseline_ev` and the Contrast key of its decoded `pixels` (scene-linear, with
/// that exposure in them). `None` for any other raw.
///
/// [`PRORAW_TONE_KNOTS`]: lightcraft_pipeline::proraw::PRORAW_TONE_KNOTS
pub(crate) fn proraw_tone(raw: &lightcraft_raw::RawImage, baseline_ev: f32, pixels: &[[f32; 3]]) -> Option<lightcraft_pipeline::proraw::ProRawTone> {
    use lightcraft_pipeline::proraw::{PRORAW_TONE_KNOTS, ProRawTone, lr_key};
    use lightcraft_raw::profile::ToneCurveEval;
    let curve = raw.color.profile.tone_curve.as_ref().filter(|_| is_apple_proraw(raw))?;
    let last = (PRORAW_TONE_KNOTS - 1) as f32;
    let knots = (0..PRORAW_TONE_KNOTS)
        .map(|i| {
            let x = 2f32.powf(-12.0 + 12.0 * i as f32 / last);
            [x, curve.eval(x).min(0.9995)]
        })
        .collect();
    let tone = ProRawTone::new(knots, baseline_ev, None)?;
    let key = lr_key(pixels, tone.baseline_exposure());
    Some(tone.with_key(key))
}

/// A raw's `OpcodeList3`.
fn list3(raw: &mut lightcraft_raw::RawImage) -> &mut Vec<lightcraft_raw::Opcode> {
    &mut raw.opcodes.list3
}

/// `fit(raw, embedded)` with a DNG's lens opcodes `ops` back in `raw`'s `OpcodeList3` (`list3`), as its preview has
/// them applied, and the list as it was afterwards. With the opcodes restored the proxy already includes the
/// vignetting, so `embedded` is `None` then (else `lens`): every tone fit of one photo sees the same proxy.
fn with_dng_lens_ops<R, L, T>(
    raw: &mut R,
    ops: Option<&Vec<lightcraft_raw::Opcode>>,
    lens: Option<&L>,
    list3: fn(&mut R) -> &mut Vec<lightcraft_raw::Opcode>,
    fit: impl FnOnce(&mut R, Option<&L>) -> T,
) -> T {
    let removed = ops.map(|ops| std::mem::replace(list3(raw), ops.clone()));
    let embedded = if removed.is_some() { None } else { lens };
    let out = fit(raw, embedded);
    if let Some(ops) = removed {
        *list3(raw) = ops;
    }
    out
}

/// Estimate the representative white-balanced chromaticity (summing to 1) of bright, pale,
/// unclipped, low-contrast highlight pixels (e.g. unclipped waterfall/clouds/pale sky just below
/// sensor clip) while strictly excluding dark/midtone foliage (`top < 0.62 * clip`), saturated
/// bright IR leaves (`min(u)/max(u) < 0.55`), clipped margins, and steep edges. Falls back to
/// `neutral` when too few qualifying pixels exist (e.g. strongly red 590/720 nm raws).
fn estimate_highlight_chroma(img: &Rgb32f, wb: [f32; 3], clip: f32, white: [f32; 3], mask: Option<&[u8]>) -> [f32; 3] {
    let total = white[0] + white[1] + white[2];
    let neutral = [white[0] / total, white[1] / total, white[2] / total];
    let (w, h) = (img.width, img.height);
    if w < 5 || h < 5 {
        return neutral;
    }
    let scale = [wb[0] / white[0], wb[1] / white[1], wb[2] / white[2]];
    let smoothstep = |e0: f32, e1: f32, x: f32| -> f32 {
        let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let unclipped_px = |idx: usize| -> Option<[f32; 3]> {
        if mask.is_some_and(|m| m[idx] != 0) {
            return None;
        }
        let p = img.data[idx];
        (p.iter().all(|v| v.is_finite() && *v < 0.97 * clip)).then_some(p)
    };
    let stride = (((w * h) as f64 / 24_000.0).sqrt().floor() as usize).max(1);
    let (mut sum, mut w_sum, mut count) = ([0.0f64; 3], 0.0f64, 0usize);
    let mut y = 2;
    while y + 2 < h {
        let mut x = 2;
        while x + 2 < w {
            let idx = y * w + x;
            if let Some(p) = unclipped_px(idx) {
                let top = p[0].max(p[1]).max(p[2]);
                if top > 0.62 * clip {
                    let u = [(p[0] * scale[0]).max(0.0), (p[1] * scale[1]).max(0.0), (p[2] * scale[2]).max(0.0)];
                    let u_lo = u[0].min(u[1]).min(u[2]);
                    let u_hi = u[0].max(u[1]).max(u[2]);
                    let pale = if u_hi > 1e-6 { smoothstep(0.55, 0.78, u_lo / u_hi) } else { 0.0 };
                    if pale > 0.0
                        && let (Some(nl), Some(nr), Some(nu), Some(nd)) =
                            (unclipped_px(idx - 2), unclipped_px(idx + 2), unclipped_px(idx - 2 * w), unclipped_px(idx + 2 * w))
                    {
                        let luma = |c: [f32; 3]| (c[0] * wb[0]).max(0.0) + (c[1] * wb[1]).max(0.0) + (c[2] * wb[2]).max(0.0);
                        let lc = luma(p);
                        let mut lo = lc;
                        let mut hi = lc;
                        for n in [nl, nr, nu, nd] {
                            let ln = luma(n);
                            lo = lo.min(ln);
                            hi = hi.max(ln);
                        }
                        if lc > 1e-4 && hi <= lo.max(1e-6) * 1.35 {
                            let bright = ((top / clip - 0.62) / 0.35).clamp(0.0, 1.0);
                            let wt = f64::from(bright * bright * pale);
                            let q = [(p[0] * wb[0]).max(0.0), (p[1] * wb[1]).max(0.0), (p[2] * wb[2]).max(0.0)];
                            let qs = f64::from(q[0] + q[1] + q[2]);
                            if qs > 1e-6 {
                                sum[0] += wt * f64::from(q[0]) / qs;
                                sum[1] += wt * f64::from(q[1]) / qs;
                                sum[2] += wt * f64::from(q[2]) / qs;
                                w_sum += wt;
                                count += 1;
                            }
                        }
                    }
                }
            }
            x += stride;
        }
        y += stride;
    }
    if count < 12 || w_sum <= 1e-9 {
        return neutral;
    }
    let est = [(sum[0] / w_sum) as f32, (sum[1] / w_sum) as f32, (sum[2] / w_sum) as f32];
    let es = est[0] + est[1] + est[2];
    if !est.iter().all(|v| v.is_finite() && *v > 1e-3) || es <= 1e-6 {
        return neutral;
    }
    let est = [est[0] / es, est[1] / es, est[2] / es];
    let blend = (count as f32 / 32.0).clamp(0.0, 1.0);
    let mixed = std::array::from_fn::<f32, 3, _>(|c| neutral[c] + (est[c] - neutral[c]) * blend);
    let ms = mixed[0] + mixed[1] + mixed[2];
    [mixed[0] / ms, mixed[1] / ms, mixed[2] / ms]
}

/// Quarter-resolution rim pyramid level (`w × h` cells of `[wb_r, wb_g, wb_b, weight]`).
struct IrRimLevel {
    w: usize,
    h: usize,
    cells: Vec<[f32; 4]>,
}

fn sample_ir_rim(l: &IrRimLevel, scale: f32, x: usize, y: usize) -> [f32; 4] {
    let (cv, cw, ch) = (&l.cells, l.w, l.h);
    let fx = ((x as f32 + 0.5) / scale - 0.5).clamp(0.0, cw.saturating_sub(1) as f32);
    let fy = ((y as f32 + 0.5) / scale - 0.5).clamp(0.0, ch.saturating_sub(1) as f32);
    let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(cw.saturating_sub(1)), (y0 + 1).min(ch.saturating_sub(1)));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let g = |xx: usize, yy: usize| cv.get(yy * cw + xx).copied().unwrap_or([0.0; 4]);
    let (a, b, c, d) = (g(x0, y0), g(x1, y0), g(x0, y1), g(x1, y1));
    std::array::from_fn(|k| {
        let top = a[k] + (b[k] - a[k]) * tx;
        let bot = c[k] + (d[k] - c[k]) * tx;
        top + (bot - top) * ty
    })
}

fn ir_pixel_clipped(p: [f32; 3], clip: f32, mask: Option<&[u8]>, idx: usize) -> bool {
    use lightcraft_raw::highlight::{CLIPPED_B, CLIPPED_G, CLIPPED_R, FROM_CLIPPED_B, FROM_CLIPPED_G, FROM_CLIPPED_R, MEASURED_SHIFT};
    const CLIPPED_BITS: [u8; 3] = [CLIPPED_R, CLIPPED_G, CLIPPED_B];
    const FROM_BITS: [u8; 3] = [FROM_CLIPPED_R, FROM_CLIPPED_G, FROM_CLIPPED_B];
    let Some(m) = mask else {
        return p[0] >= clip || p[1] >= clip || p[2] >= clip;
    };
    let bits = m[idx];
    if (0..3).any(|c| p[c] >= clip || (bits & CLIPPED_BITS[c]) != 0) {
        return true;
    }
    let mut unk = std::array::from_fn::<bool, 3, _>(|c| (bits & FROM_BITS[c]) != 0);
    if let Some(own) = ((bits >> MEASURED_SHIFT) as usize).checked_sub(1) {
        let from_measured = std::mem::take(&mut unk[own]);
        if unk.iter().any(|&u| u) || from_measured {
            return true;
        }
    }
    unk.iter().any(|&u| u)
}

/// Half-resolution dilated clip-touch mask and luminance grid used to reject pixels adjacent to
/// clipped regions or sitting on steep dark-branch/bright-waterfall edges.
fn ir_rim_half_grid(img: &Rgb32f, wb: [f32; 3], clip: f32, mask: Option<&[u8]>) -> (usize, usize, Vec<bool>, Vec<f32>) {
    let (w, h) = (img.width, img.height);
    let (hw, hh) = (w.div_ceil(2), h.div_ceil(2));
    let mut touched = vec![false; hw * hh];
    let mut lum = vec![1e-6f32; hw * hh];
    for hy in 0..hh {
        for hx in 0..hw {
            let (mut sum, mut n, mut hit) = (0.0f32, 0usize, false);
            for sy in 2 * hy..(2 * hy + 2).min(h) {
                for sx in 2 * hx..(2 * hx + 2).min(w) {
                    let idx = sy * w + sx;
                    let p = img.data[idx];
                    if p.iter().all(|v| v.is_finite()) {
                        sum += (p[0] * wb[0]).max(0.0) + (p[1] * wb[1]).max(0.0) + (p[2] * wb[2]).max(0.0);
                        hit |= ir_pixel_clipped(p, clip, mask, idx);
                    }
                    n += 1;
                }
            }
            touched[hy * hw + hx] = hit;
            lum[hy * hw + hx] = (sum / n.max(1) as f32).max(1e-6);
        }
    }
    let mut near = vec![false; hw * hh];
    for hy in 0..hh {
        let (ya, yb) = (hy.saturating_sub(1), (hy + 1).min(hh - 1));
        for hx in 0..hw {
            let (xa, xb) = (hx.saturating_sub(1), (hx + 1).min(hw - 1));
            near[hy * hw + hx] = (ya..=yb).any(|yy| (xa..=xb).any(|xx| touched[yy * hw + xx]));
        }
    }
    (hw, hh, near, lum)
}

/// Pull-push pyramid over a quarter-resolution rim field so sparse pale highlight rims smoothly
/// propagate their local chromaticity across clipped highlight interiors.
fn pull_push_ir_rim(base: IrRimLevel) -> Option<IrRimLevel> {
    const PRIOR: f32 = 0.01;
    let mut levels = vec![base];
    while let Some(l) = levels.last().filter(|l| l.w > 1 || l.h > 1) {
        let (nw, nh) = (l.w.div_ceil(2), l.h.div_ceil(2));
        let mut next = vec![[0.0f32; 4]; nw * nh];
        for y in 0..nh {
            for x in 0..nw {
                let (mut s, mut n) = ([0.0f32; 4], 0usize);
                for (sx, sy) in [(2 * x, 2 * y), (2 * x + 1, 2 * y), (2 * x, 2 * y + 1), (2 * x + 1, 2 * y + 1)] {
                    if sx < l.w && sy < l.h {
                        let c = l.cells[sy * l.w + sx];
                        for k in 0..4 {
                            s[k] += c[k];
                        }
                        n += 1;
                    }
                }
                next[y * nw + x] = s.map(|v| v / n.max(1) as f32);
            }
        }
        levels.push(IrRimLevel { w: nw, h: nh, cells: next });
    }
    if let Some(last) = levels.last_mut() {
        for c in &mut last.cells {
            let wt = c[3];
            *c = if wt > 0.0 { [c[0] / wt, c[1] / wt, c[2] / wt, wt] } else { [0.0; 4] };
        }
    }
    for i in (0..levels.len().saturating_sub(1)).rev() {
        let (fine, coarse) = levels.split_at_mut(i + 1);
        let (Some(fine), Some(coarse)) = (fine.last_mut(), coarse.first()) else { continue };
        let fw = fine.w;
        for y in 0..fine.h {
            for x in 0..fw {
                let cell = fine.cells[y * fw + x];
                let prior = sample_ir_rim(coarse, 2.0, x, y);
                let wt = cell[3];
                let d = wt + PRIOR;
                fine.cells[y * fw + x] = [(cell[0] + PRIOR * prior[0]) / d, (cell[1] + PRIOR * prior[1]) / d, (cell[2] + PRIOR * prior[2]) / d, wt];
            }
        }
    }
    levels.into_iter().next()
}

/// Build a quarter-resolution rim field of smooth, pale, unclipped highlight pixels just below
/// clip (`top / clip in 0.85..1.0`, away from clipped margins, steep branch edges, and saturated
/// IR foliage) so every local highlight surface preserves its own chromaticity across clip.
fn build_ir_rim(img: &Rgb32f, wb: [f32; 3], clip: f32, white: [f32; 3], mask: Option<&[u8]>) -> Option<IrRimLevel> {
    const RIM_LO: f32 = 0.85;
    let (w, h) = (img.width, img.height);
    if w < 4 || h < 4 {
        return None;
    }
    let scale = [wb[0] / white[0], wb[1] / white[1], wb[2] / white[2]];
    let smoothstep = |e0: f32, e1: f32, x: f32| -> f32 {
        let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let (hw, hh, near, lum) = ir_rim_half_grid(img, wb, clip, mask);
    let (cw, ch) = (w.div_ceil(4), h.div_ceil(4));
    let mut cells = vec![[0.0f32; 4]; cw * ch];
    let mut any_rim = false;
    for cy in 0..ch {
        for cx in 0..cw {
            let (mut a, mut n) = ([0.0f32; 4], 0usize);
            for sy in 4 * cy..(4 * cy + 4).min(h) {
                for sx in 4 * cx..(4 * cx + 4).min(w) {
                    n += 1;
                    let idx = sy * w + sx;
                    let p = img.data[idx];
                    if !p.iter().all(|v| v.is_finite()) {
                        continue;
                    }
                    let top = p[0].max(p[1]).max(p[2]) / clip;
                    let (hx, hy) = (sx / 2, sy / 2);
                    if !(RIM_LO..1.0).contains(&top) || near[hy * hw + hx] || ir_pixel_clipped(p, clip, mask, idx) {
                        continue;
                    }
                    let u = [(p[0] * scale[0]).max(0.0), (p[1] * scale[1]).max(0.0), (p[2] * scale[2]).max(0.0)];
                    let (u_lo, u_hi) = (u[0].min(u[1]).min(u[2]), u[0].max(u[1]).max(u[2]));
                    let pale = if u_hi > 1e-6 { smoothstep(0.50, 0.72, u_lo / u_hi) } else { 0.0 };
                    if pale <= 0.0 {
                        continue;
                    }
                    let lc = lum[hy * hw + hx];
                    let (mut lo, mut hi) = (lc, lc);
                    for yy in hy.saturating_sub(1)..=(hy + 1).min(hh - 1) {
                        for xx in hx.saturating_sub(1)..=(hx + 1).min(hw - 1) {
                            let v = lum[yy * hw + xx];
                            lo = lo.min(v);
                            hi = hi.max(v);
                        }
                    }
                    let edge_keep = 1.0 - smoothstep(1.20, 1.50, (hi / lc).max(lc / lo));
                    if edge_keep <= 0.0 {
                        continue;
                    }
                    let k = ((top - RIM_LO) / (1.0 - RIM_LO)).powi(4) * pale * edge_keep;
                    a[0] += k * p[0] * wb[0];
                    a[1] += k * p[1] * wb[1];
                    a[2] += k * p[2] * wb[2];
                    a[3] += k;
                    any_rim = true;
                }
            }
            cells[cy * cw + cx] = a.map(|v| v / n.max(1) as f32);
        }
    }
    any_rim.then(|| pull_push_ir_rim(IrRimLevel { w: cw, h: ch, cells })).flatten()
}

/// Highlight reconstruction for extreme-IR-WB raws without foliage chromaticity bleed.
///
/// Upstream's pyramid reconstruction assumes foliage is dark (`top < SOURCE_LO = 0.25`); in
/// infrared (Wood effect), bright foliage exceeds `SOURCE_LO` and diffuses 50-100 px orange or
/// green stains into clipped waterfalls and skies. Rebuilding clipped pixels with a pale-only,
/// low-edge rim pyramid ([`build_ir_rim`], falling back to [`estimate_highlight_chroma`] when no
/// clean rim exists, and to `white` where a pixel contradicts it) preserves each local highlight
/// region's exact hue across both 1st- and 2nd-channel clip boundaries while blocking foliage
/// bleed. Desaturation toward as-shot `white` waits until the final unclipped channel approaches
/// clip (`way >= 0.5`) so extreme in-camera IR white balances do not prematurely tint 1- and
/// 2-channel clipped cores away from their unclipped surroundings.
fn reconstruct_ir_masked(img: &mut Rgb32f, wb: [f32; 3], clip: f32, white: [f32; 3], mask: Option<&[u8]>) {
    use lightcraft_raw::highlight::{CLIPPED_B, CLIPPED_G, CLIPPED_R, FROM_CLIPPED_B, FROM_CLIPPED_G, FROM_CLIPPED_R, MEASURED_SHIFT};
    const CLIPPED_BITS: [u8; 3] = [CLIPPED_R, CLIPPED_G, CLIPPED_B];
    const FROM_BITS: [u8; 3] = [FROM_CLIPPED_R, FROM_CLIPPED_G, FROM_CLIPPED_B];
    const FLOOR_LO: f32 = 0.75;
    const SECOND_CLIP_LO: f32 = 0.80;
    const AGREE: (f32, f32) = (0.15, 0.4);
    const CONTINUITY: f32 = 0.8;
    const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

    if img.width == 0 || img.height == 0 || !wb.iter().all(|v| v.is_finite() && *v > 1e-6) {
        return;
    }
    let white = if white.iter().all(|v| v.is_finite() && (1.0 / 16.0..=16.0).contains(v)) { white } else { [1.0; 3] };
    let total = white[0] + white[1] + white[2];
    let neutral = [white[0] / total, white[1] / total, white[2] / total];
    let mask = mask.filter(|m| m.len() == img.data.len());
    let highlight_chroma = estimate_highlight_chroma(img, wb, clip, white, mask);
    let rim_field = build_ir_rim(img, wb, clip, white, mask);
    let max_level = wb[0].max(wb[1]).max(wb[2]) * clip;

    let smoothstep = |e0: f32, e1: f32, x: f32| -> f32 {
        let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };

    let rebuild_r = |p: [f32; 3], q: [f32; 3], clipped: [bool; 3], saturated: [bool; 3], r: [f32; 3]| -> Option<[f32; 3]> {
        let (mut sum, mut w_sum, mut near_clip, mut any_free) = (0.0f32, 0.0f32, 0.0f32, false);
        for c in 0..3 {
            if !clipped[c] && r[c] > 1e-3 {
                let s = q[c] / r[c];
                let cw = smoothstep(FLOOR_LO, 1.0, p[c] / clip);
                let wf = 1.0 - cw;
                sum += s * wf;
                w_sum += wf;
                near_clip = near_clip.max(s * cw);
                any_free = true;
            }
        }
        if !any_free {
            return None;
        }
        let floor = (0..3).filter(|&c| saturated[c]).map(|c| q[c] / r[c].max(1e-3)).fold(0.0f32, f32::max);
        let top = r[0].max(r[1]).max(r[2]).max(1e-3);
        let base = if w_sum > 1e-6 { sum / w_sum } else { near_clip.max(floor) };
        let s = base.max(near_clip.max(floor).min(max_level / top));
        Some(std::array::from_fn(|c| match (clipped[c], saturated[c]) {
            (true, true) => q[c].max(s * r[c]),
            (true, false) => s * r[c],
            _ => {
                // Smoothly blend an unclipped channel approaching its clip ceiling toward the
                // reconstructed ratio so crossing the 2nd clip boundary has zero step.
                let cw = smoothstep(SECOND_CLIP_LO, 1.0, p[c] / clip);
                q[c] + (q[c].max(s * r[c]) - q[c]) * cw
            }
        }))
    };

    let contradiction = |p: [f32; 3], q: [f32; 3], clipped: [bool; 3], saturated: [bool; 3], r: [f32; 3]| -> f32 {
        let (mut lo, mut hi) = (f32::INFINITY, 0.0f32);
        for c in 0..3 {
            if clipped[c] && !saturated[c] {
                continue;
            }
            let level = q[c] / r[c].max(1e-3);
            hi = hi.max(level);
            let w = if clipped[c] { 1.0 } else { smoothstep(FLOOR_LO, 1.0, p[c] / clip) };
            if r[c] > 1e-3 && w < 1.0 {
                lo = lo.min(level / (1.0 - w));
            }
        }
        if hi > 0.0 && lo > 0.0 && lo.is_finite() { (hi / lo).log2().max(0.0) } else { 0.0 }
    };

    let solve = |x: usize, y: usize, p: [f32; 3], clipped: [bool; 3], saturated: [bool; 3]| -> [f32; 3] {
        let q = [p[0] * wb[0], p[1] * wb[1], p[2] * wb[2]];
        let unknown = |c: usize| clipped[c] && !saturated[c];
        let known_top = (0..3).filter(|&c| !unknown(c)).map(|c| q[c]).fold(0.0f32, f32::max);

        let r_local = rim_field
            .as_ref()
            .and_then(|rf| {
                let edge = sample_ir_rim(rf, 4.0, x, y);
                let s = edge[0] + edge[1] + edge[2];
                (s > 1e-6).then_some([edge[0] / s, edge[1] / s, edge[2] / s])
            })
            .unwrap_or(highlight_chroma);

        let off = contradiction(p, q, clipped, saturated, r_local);
        let trust = 1.0 - smoothstep(AGREE.0, AGREE.1, off);
        let local = (trust > 0.0).then(|| rebuild_r(p, q, clipped, saturated, r_local)).flatten();
        let plain = (trust < 1.0).then(|| rebuild_r(p, q, clipped, saturated, neutral)).flatten();
        let mut out = match (local, plain) {
            (Some(a), Some(b)) => std::array::from_fn(|c| b[c] + (a[c] - b[c]) * trust),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => {
                let v = known_top.max(max_level);
                white.map(|c| c * v)
            }
        };

        let above = (0..3).filter(|&c| saturated[c]).map(|c| (out[c] / q[c].max(1e-9)).max(1.0).log2()).fold(0.0f32, f32::max);
        let lowest = (0..3).filter(|&c| !clipped[c]).map(|c| p[c]).fold(f32::MAX, f32::min);
        let below = (clip / lowest.max(1e-6)).log2().max(0.0);
        let way = if above > 0.0 && lowest < clip { above / (above + below) } else { 0.0 };
        let t = smoothstep(0.5, 1.0, way);
        if t > 0.0 {
            let level = (out[0] + out[1] + out[2]) / total;
            let full = known_top.max(max_level);
            let v = level + (full - level) * t;
            out = std::array::from_fn(|c| out[c] + (white[c] * v - out[c]) * t);
        }
        out
    };

    let w = img.width;
    lightcraft_raster::par_rows(&mut img.data, w, |y, row| {
        for (x, px) in row.iter_mut().enumerate() {
            let p = *px;
            if !p.iter().all(|v| v.is_finite()) {
                continue;
            }
            let (clipped, saturated) = match mask {
                Some(m) => {
                    let bits = m[y * w + x];
                    let sat = std::array::from_fn::<bool, 3, _>(|c| p[c] >= clip || (bits & CLIPPED_BITS[c]) != 0);
                    let mut unk = std::array::from_fn::<bool, 3, _>(|c| (bits & FROM_BITS[c]) != 0 && !sat[c]);
                    if let Some(own) = ((bits >> MEASURED_SHIFT) as usize).checked_sub(1).filter(|&c| !sat[c]) {
                        let from_measured = std::mem::take(&mut unk[own]);
                        if unk.iter().any(|&u| u) || (from_measured && !sat.iter().any(|&c| c)) {
                            unk = std::array::from_fn(|c| c != own && !sat[c]);
                        }
                    }
                    (std::array::from_fn(|c| sat[c] || unk[c]), sat)
                }
                None => {
                    let sat = p.map(|v| v >= clip);
                    (sat, sat)
                }
            };
            if !clipped.iter().any(|&b| b) {
                continue;
            }
            let mut out = solve(x, y, p, clipped, saturated);
            if (0..3).any(|c| clipped[c] && !saturated[c]) {
                let sat_val = p.map(|v| v >= clip);
                let alt = if sat_val.iter().any(|&b| b) { solve(x, y, p, sat_val, sat_val) } else { [p[0] * wb[0], p[1] * wb[1], p[2] * wb[2]] };
                let luma = |c: [f32; 3]| LUMA[0] * c[0] + LUMA[1] * c[1] + LUMA[2] * c[2];
                let ratio = luma(out) / luma(alt).max(1e-9);
                if !ratio.is_finite() || ratio < CONTINUITY {
                    out = alt;
                }
            }
            *px = [out[0] / wb[0], out[1] / wb[1], out[2] / wb[2]];
        }
    });
}

/// Measure the representative pre-WB linear Rec.2020 chromaticity (normalized to luma = 1) of the
/// brightest unclipped pixels (`sat == 0`) in `pixels`. Returns `None` if too few bright unclipped
/// pixels exist.
fn measure_unclipped_highlight(pixels: &[[f32; 3]], sat: &[u8]) -> Option<[f32; 3]> {
    if pixels.len() != sat.len() || pixels.is_empty() {
        return None;
    }
    let step = (pixels.len() / 16384).max(1);
    let mut bright: Vec<(f32, [f32; 3])> = Vec::with_capacity(2048);
    for i in (0..pixels.len()).step_by(step) {
        if sat[i] != 0 {
            continue;
        }
        let p = pixels[i];
        if !p.iter().all(|v| v.is_finite()) {
            continue;
        }
        let c = p.map(|v| v.max(0.0));
        let hi = c[0].max(c[1]).max(c[2]);
        if hi > 0.08 {
            bright.push((hi, c));
        }
    }
    if bright.len() < 16 {
        return None;
    }
    bright.sort_by(|a, b| a.0.total_cmp(&b.0));
    let start = bright.len() * 9 / 10;
    let mut sum = [0.0f64; 3];
    for &(_, c) in &bright[start..] {
        sum[0] += f64::from(c[0]);
        sum[1] += f64::from(c[1]);
        sum[2] += f64::from(c[2]);
    }
    let luma = sum[0] * 0.2627 + sum[1] * 0.6780 + sum[2] * 0.0593;
    if !luma.is_finite() || luma <= 1e-6 {
        return None;
    }
    Some([(sum[0] / luma) as f32, (sum[1] / luma) as f32, (sum[2] / luma) as f32])
}

fn build_highlight_clip_weights(pixels: &[[f32; 3]], sat: &[u8]) -> Option<Vec<u8>> {
    let smoothstep = |edge0: f32, edge1: f32, x: f32| -> f32 {
        let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let mut any = false;
    let weights: Vec<u8> = pixels
        .iter()
        .zip(sat.iter().copied())
        .map(|(p, n_sat)| {
            let w = match n_sat {
                0 => 0,
                3 => 255,
                1 | 2 => {
                    let mut ch = [p[0].max(0.0), p[1].max(0.0), p[2].max(0.0)];
                    if !ch.iter().all(|v| v.is_finite()) {
                        0
                    } else {
                        ch.sort_by(f32::total_cmp);
                        let [lo, mid, hi] = ch;
                        let ratio = if hi > 1e-6 { lo / hi } else { 0.0 };
                        // Saturated sunlit IR foliage has 1 clipped channel with dark remaining
                        // channels (`mid < 0.45`, `lo/hi < 0.20`), whereas blown-out white
                        // highlights transitioning into 3-channel clip have >= 2 bright channels
                        // (`mid >= 0.50`) even when clip reconstruction leaves a cyan/magenta cast.
                        let by_ratio = if n_sat == 2 { smoothstep(0.08, 0.40, ratio) } else { smoothstep(0.22, 0.55, ratio) };
                        let by_mid = if n_sat == 2 { smoothstep(0.35, 0.72, mid) } else { smoothstep(0.50, 0.85, mid) };
                        let s = by_ratio.max(by_mid);
                        (s * 255.0).round() as u8
                    }
                }
                _ => 0,
            };
            any |= w > 0;
            w
        })
        .collect();
    any.then_some(weights)
}

fn box_downsample_u8(src: &[u8], src_w: usize, src_h: usize, dst_w: usize, dst_h: usize) -> Vec<u8> {
    let mut out = vec![0u8; dst_w * dst_h];
    if dst_w == 0 || dst_h == 0 || src_w == 0 || src_h == 0 {
        return out;
    }
    for dy in 0..dst_h {
        let y0 = dy * src_h / dst_h;
        let y1 = ((dy + 1) * src_h / dst_h).max(y0 + 1).min(src_h);
        for dx in 0..dst_w {
            let x0 = dx * src_w / dst_w;
            let x1 = ((dx + 1) * src_w / dst_w).max(x0 + 1).min(src_w);
            let mut sum = 0u32;
            let mut count = 0u32;
            for sy in y0..y1 {
                let row = sy * src_w;
                for sx in x0..x1 {
                    sum += u32::from(src[row + sx]);
                    count += 1;
                }
            }
            out[dy * dst_w + dx] = ((sum + count / 2) / count.max(1)) as u8;
        }
    }
    out
}

/// Two-pass separable box blur on a `u8` mask so `HighlightClipMap` transitions smoothly
/// instead of leaving a 1-pixel binary contour around clipped waterfalls or skies.
fn feather_u8(src: &[u8], w: usize, h: usize, radius: usize) -> Vec<u8> {
    if w == 0 || h == 0 || radius == 0 || src.len() != w * h {
        return src.to_vec();
    }
    let mut a = src.to_vec();
    let mut b = vec![0u8; w * h];
    for _ in 0..2 {
        // horizontal pass: a -> b
        for y in 0..h {
            let row = y * w;
            let mut sum = 0u32;
            let mut count = 0u32;
            let init = radius.min(w - 1);
            for x in 0..=init {
                sum += u32::from(a[row + x]);
                count += 1;
            }
            for x in 0..w {
                b[row + x] = ((sum + count / 2) / count) as u8;
                if x + radius + 1 < w {
                    sum += u32::from(a[row + x + radius + 1]);
                    count += 1;
                }
                if x >= radius {
                    sum -= u32::from(a[row + x - radius]);
                    count -= 1;
                }
            }
        }
        // vertical pass: b -> a
        for x in 0..w {
            let mut sum = 0u32;
            let mut count = 0u32;
            let init = radius.min(h - 1);
            for y in 0..=init {
                sum += u32::from(b[y * w + x]);
                count += 1;
            }
            for y in 0..h {
                a[y * w + x] = ((sum + count / 2) / count) as u8;
                if y + radius + 1 < h {
                    sum += u32::from(b[(y + radius + 1) * w + x]);
                    count += 1;
                }
                if y >= radius {
                    sum -= u32::from(b[(y - radius) * w + x]);
                    count -= 1;
                }
            }
        }
    }
    a
}

/// The tone a raw's starting look gets from its camera: `look` (the tone of the look fitted to the camera JPEG),
/// `curve` (the colour model's own tone curve: the file's, or with an imported camera profile, the profile's) and
/// `kept` (the photo's own tone, kept for a profile without a curve). With a camera profile (`profile`), its curve
/// comes first, then the kept tone, and the fitted look's only last: the look was fitted without the profile, so it
/// must not replace the profile's curve or the contrast kept for it. Without one, the fitted look leads as before.
fn camera_tone_of<T>(profile: bool, look: Option<T>, curve: Option<T>, kept: Option<T>) -> Option<T> {
    if profile { curve.or(kept).or(look) } else { look.or(curve).or(kept) }
}

#[cfg(test)]
mod camera_tone_tests {
    use super::camera_tone_of;

    /// CodeRabbit on #1063: with an imported camera profile, a fitted camera look's tone replaced the profile's own
    /// tone curve and the tone kept for a profile without one. Without a profile the order is unchanged.
    #[test]
    fn a_camera_profiles_curve_and_kept_tone_come_before_the_fitted_look() {
        assert_eq!(camera_tone_of(true, Some("look"), Some("profile"), Some("kept")), Some("profile"));
        assert_eq!(camera_tone_of(true, Some("look"), None, Some("kept")), Some("kept"));
        assert_eq!(camera_tone_of(true, Some("look"), None, None), Some("look"));
        assert_eq!(camera_tone_of(false, Some("look"), Some("file"), Some("kept")), Some("look"));
        assert_eq!(camera_tone_of(false, None, Some("file"), Some("kept")), Some("file"));
        assert_eq!(camera_tone_of::<&str>(false, None, None, None), None);
    }
}

#[cfg(test)]
mod wb_scale_tests {
    use super::WbScaleOf;

    /// Fork (irchrome/lightcraft): a matrix-bearing DCP unlocks Kelvin white balance and camera-space matrix
    /// rebalancing on a relative-WB raw (marking `legacy_relative = true` so prior 6500/0 edits stay as shot),
    /// whereas a DCP without matrices keeps the raw on the relative scale.
    #[test]
    fn a_matrix_dcp_unlocks_kelvin_wb_while_a_matrixless_dcp_stays_relative() {
        let format = lightcraft_raw::RawFormat::Cr3;
        let meta = lightcraft_meta::Metadata::default();
        let own_color = lightcraft_raw::ColorData::default();
        let own = WbScaleOf::new(format, &own_color, Some([2.0, 1.0, 1.5]), &meta);
        assert!(own.relative && !own.own_matrix, "a matrix-less raw of an unmeasured camera is relative");
        let m = lightcraft_color::Mat3([[0.9, 0.1, 0.0], [0.1, 0.8, 0.1], [0.0, 0.2, 0.8]]);
        let profiled = lightcraft_raw::ColorData { illuminant: [21, 0], color_matrix: [Some(m), None], ..Default::default() };
        let with = WbScaleOf::new(format, &profiled, Some([2.0, 1.0, 1.5]), &meta);
        assert!(!with.relative, "the profile's matrices unlock Kelvin WB");
        let kept = with.keeping_classification_of(&own);
        assert!(!kept.relative && kept.legacy_relative && kept.own_matrix, "Kelvin, legacy-relative, with the profile's matrices");
        let d65 = lightcraft_color::Xy { x: 0.3127, y: 0.329 };
        let (as_t, _) = kept.as_shot(lightcraft_color::cct::temp_tint_to_xy(4200.0, 0.0));
        assert!((as_t - 4200.0).abs() < 2.0, "expected DCP Kelvin as-shot (~4200 K), got {as_t}");

        let without_matrices = WbScaleOf::new(format, &own_color, Some([2.0, 1.0, 1.5]), &meta);
        let kept_rel = without_matrices.keeping_classification_of(&own);
        assert!(kept_rel.relative && !kept_rel.legacy_relative && !kept_rel.own_matrix);
        assert_eq!(kept_rel.as_shot(d65), (6500.0, 0.0));
    }
}

#[cfg(test)]
mod lens_ops_tests {
    use lightcraft_raw::Opcode;

    use super::with_dng_lens_ops;

    fn same(v: &mut Vec<Opcode>) -> &mut Vec<Opcode> {
        v
    }

    /// Both tone fits of a DNG (the kept tone for a camera profile without a curve, and the starting colour) see its
    /// lens opcodes restored and no embedded lens; the list is as it was afterwards (CodeRabbit on #1063: the
    /// kept-tone fit ran without the opcodes and with the embedded lens).
    #[test]
    fn a_dngs_tone_fit_sees_its_lens_opcodes_and_no_embedded_lens() {
        let vignette = Opcode::FixVignetteRadial { k: [0.1, 0.0, 0.0, 0.0, 0.0], center: [0.5, 0.5] };
        let ops = vec![vignette.clone()];
        let mut list: Vec<Opcode> = Vec::new();
        let lens = 7;
        let seen = with_dng_lens_ops(&mut list, Some(&ops), Some(&lens), same, |l, embedded| (l.clone(), embedded.copied()));
        assert_eq!(seen, (vec![vignette], None), "the opcodes are in, the embedded lens is not");
        assert!(list.is_empty(), "the list is as it was");
        let seen = with_dng_lens_ops(&mut list, None, Some(&lens), same, |l, embedded| (l.len(), embedded.copied()));
        assert_eq!(seen, (0, Some(7)), "without DNG lens opcodes the embedded lens is used");
    }

    #[test]
    fn highlight_clip_weights_neutralize_blown_cyan_magenta_but_keep_saturated_ir_foliage() {
        let pixels = [
            [0.35, 0.85, 0.92], // 1-ch clipped blown waterfall (cyan cast, mid=0.85)
            [0.95, 0.35, 0.90], // 2-ch clipped blown fender (magenta cast, mid=0.90)
            [1.05, 0.22, 0.12], // 1-ch clipped saturated sunlit IR foliage (mid=0.22)
            [1.10, 1.10, 1.10], // 3-ch clipped core
            [0.50, 0.50, 0.50], // unclipped
        ];
        let sat = [1u8, 2, 1, 3, 0];
        let weights = super::build_highlight_clip_weights(&pixels, &sat).expect("weights");
        assert!(weights[0] > 200, "blown 1-ch cyan highlight should neutralize smoothly, got {}", weights[0]);
        assert!(weights[1] > 230, "blown 2-ch magenta highlight should neutralize strongly, got {}", weights[1]);
        assert_eq!(weights[2], 0, "saturated sunlit IR foliage must stay untouched");
        assert_eq!(weights[3], 255);
        assert_eq!(weights[4], 0);
    }

    #[test]
    fn ir_highlight_reconstruction_avoids_foliage_stain_and_keeps_smooth_transition() {
        // Synthetic IR Chrome Lite waterfall (`wb = [4.97, 1.0, 1.23]`):
        // left half is bright orange IR foliage (`top = 0.45 > SOURCE_LO = 0.25`),
        // middle strip is cool-neutral unclipped waterfall (`q = [0.80, 0.87, 0.99]`),
        // right half is 1-ch and 2-ch clipped waterfall (`p = [0.22..0.35, 1.0, 1.0]`).
        let wb = [4.97f32, 1.0, 1.23];
        let (w, h) = (96usize, 48usize);
        let mut img = lightcraft_raster::Rgb32f::from_fn(w, h, |x, _| {
            if x < 32 {
                [0.14, 0.40, 0.25] // bright orange IR tree (q = [0.70, 0.40, 0.31])
            } else if x < 64 {
                [0.161, 0.865, 0.811] // unclipped waterfall (q = [0.80, 0.87, 0.99])
            } else if x < 76 {
                [0.206, 1.0, 0.969] // 1-ch G-clipped waterfall
            } else {
                [0.315, 1.0, 1.0] // 2-ch G+B-clipped waterfall right beside foliage
            }
        });
        super::reconstruct_ir_masked(&mut img, wb, super::HIGHLIGHT_CLIP, [1.0; 3], None);
        // 1-ch clipped pixel stays smooth with the unclipped waterfall (no neon-green spike: G <= B)
        let g1 = img.get(70, 24);
        let q1 = [g1[0] * wb[0], g1[1] * wb[1], g1[2] * wb[2]];
        assert!(q1[1] <= q1[2] + 0.02 && q1[1] >= q1[0] - 0.02, "1-ch clipped waterfall should stay smooth: {q1:?}");
        // 2-ch clipped pixel must NOT pick up the orange tree stain (`R >> G, B`)
        let g2 = img.get(84, 24);
        let q2 = [g2[0] * wb[0], g2[1] * wb[1], g2[2] * wb[2]];
        assert!(q2[0] - q2[1] < 0.05 && q2[0] - q2[2] < 0.05, "2-ch clipped waterfall must stay clean of orange tree bleed: {q2:?}");
        // Unclipped foliage pixel must stay completely untouched
        assert_eq!(img.get(16, 24), [0.14, 0.40, 0.25]);
    }

    #[test]
    fn ir_highlight_reconstruction_is_continuous_across_first_and_second_clip() {
        // A slightly warm waterfall ramp (`q = [1.20, 0.99, 1.02] * k`, k from 0.85 to 1.40) on
        // extreme IR WB `[4.97, 1.0, 1.23]` crosses both G-clip (k=1.0) and B-clip (k=1.20)
        // beside a cooler waterfall strip (`[0.80, 0.87, 0.99]`). Neither clip boundary may jump,
        // and the 2-ch clipped core must preserve its local rim chromaticity instead of drifting
        // to the cooler strip's global average or arbitrary as-shot white.
        let wb = [4.97f32, 1.0, 1.23];
        let (w, h) = (256usize, 64usize);
        let mut img = lightcraft_raster::Rgb32f::from_fn(w, h, |x, y| {
            if y < 24 {
                [0.161, 0.865, 0.811]
            } else {
                let k = 0.85 + 0.55 * x as f32 / (w - 1) as f32;
                [(1.20 * k / wb[0]).min(1.0), (0.99 * k / wb[1]).min(1.0), (1.02 * k / wb[2]).min(1.0)]
            }
        });
        super::reconstruct_ir_masked(&mut img, wb, super::HIGHLIGHT_CLIP, [1.0; 3], None);
        let row = 48usize;
        let mut max_step = 0.0f32;
        for x in 1..w {
            let a = img.get(x - 1, row);
            let b = img.get(x, row);
            for c in 0..3 {
                max_step = max_step.max(((b[c] - a[c]) * wb[c]).abs());
            }
        }
        assert!(max_step < 0.04, "clip boundary step must stay smooth, got max channel jump {max_step:.4}");
        let deep = img.get(w - 1, row);
        let qd = [deep[0] * wb[0], deep[1] * wb[1], deep[2] * wb[2]];
        let rg = qd[0] / qd[1];
        let bg = qd[2] / qd[1];
        assert!(
            (rg - 1.20 / 0.99).abs() < 0.03 && (bg - 1.02 / 0.99).abs() < 0.03,
            "2-ch clipped core must keep local rim chroma (expected R/G=1.212 B/G=1.030, got R/G={rg:.3} B/G={bg:.3})"
        );
    }
}
