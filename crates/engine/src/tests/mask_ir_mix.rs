//! S1–S5: Storage, commands, duplication, sync, and mask effect presets for per-mask IR channel mixes
//! (`docs/ir-mask-channel-mix-tests.md`).

use lightcraft_develop::{ChannelMixer, DevelopSettings, LocalAdjustments, MaskIrMix, MixRow};
use serde_json::json;

use crate::Session;

fn mask_adjust(s: &Session, id: u32) -> LocalAdjustments {
    let pid = s.active().unwrap();
    s.develop_of(pid).unwrap().masks.iter().find(|m| m.id == id).unwrap().adjust
}

/// S1: Legacy settings without new fields keep identical JSON and hash; setting a mix and resetting
/// back to `inherit` restores the exact original JSON and hash.
#[test]
fn s1_legacy_json_roundtrip_and_reset_restore_exact_json() {
    let legacy = json!({
        "temp": 0.0, "tint": 0.0, "exposure": 0.5, "contrast": 0.0,
        "highlights": 0.0, "shadows": 0.0, "whites": 0.0, "blacks": 0.0,
        "texture": 0.0, "clarity": 0.0, "dehaze": 0.0, "hue": 0.0,
        "saturation": 0.0, "sharpness": 0.0, "noise": 0.0, "moire": 0.0,
        "defringe": 0.0, "color_hue": 0.0, "color_sat": 0.0, "amount": 100.0
    });
    let parsed: LocalAdjustments = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(parsed.ir_mix, MaskIrMix::Inherit);
    assert_eq!(parsed.ir_strength, 100.0);
    assert!(!parsed.ir_preserve_luminance);
    // Serializing back omits all three defaults -> exact JSON match!
    assert_eq!(serde_json::to_value(parsed).unwrap(), legacy);

    let mut s = Session::with_demo();
    s.execute("mask.add", &json!({"kind": "radial"})).unwrap();
    s.execute("mask.adjust", &json!({"values": {"exposure": 0.5}})).unwrap();
    let pid = s.active().unwrap();
    let before_json = s.develop_of(pid).unwrap().to_json();

    s.execute("mask.adjust", &json!({"values": {"ir_mix": "swapRG", "ir_strength": 75, "ir_preserve_luminance": true}})).unwrap();
    assert_ne!(s.develop_of(pid).unwrap().to_json(), before_json);

    // Resetting ir_mix to inherit resets the entire group and restores exact original JSON.
    s.execute("mask.adjust", &json!({"values": {"ir_mix": "inherit"}})).unwrap();
    assert_eq!(s.develop_of(pid).unwrap().to_json(), before_json);
}

/// S2: `mask.adjust` targets a non-active mask by explicit `id`; sending only `ir_strength` keeps
/// the chosen permutation; undo/redo work one step per operation; global settings stay untouched.
#[test]
fn s2_mask_adjust_by_id_partial_update_and_undo_redo() {
    let mut s = Session::with_demo();
    s.execute("mask.add", &json!({"kind": "radial"})).unwrap();
    let m1 = s.active_mask.unwrap();
    s.execute("mask.add", &json!({"kind": "linear"})).unwrap();
    let m2 = s.active_mask.unwrap();
    assert_ne!(m1, m2);

    let pid = s.active().unwrap();
    let global_before = s.develop_of(pid).unwrap().channel_mixer;

    // Modify m1 by explicit id while m2 is active.
    s.execute("mask.adjust", &json!({"id": m1, "values": {"ir_mix": "rotateRGB", "ir_preserve_luminance": true}})).unwrap();
    assert_eq!(mask_adjust(&s, m1).ir_mix, MaskIrMix::RotateRGB);
    assert!(mask_adjust(&s, m1).ir_preserve_luminance);
    assert_eq!(mask_adjust(&s, m2).ir_mix, MaskIrMix::Inherit, "other mask untouched");
    assert_eq!(s.develop_of(pid).unwrap().channel_mixer, global_before, "global mixer untouched");

    // Second request sends only ir_strength -> keeps rotateRGB and preserve_luminance.
    s.execute("mask.adjust", &json!({"id": m1, "values": {"ir_strength": 65}})).unwrap();
    assert_eq!(mask_adjust(&s, m1).ir_mix, MaskIrMix::RotateRGB);
    assert_eq!(mask_adjust(&s, m1).ir_strength, 65.0);
    assert!(mask_adjust(&s, m1).ir_preserve_luminance);

    // Undo / redo
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(mask_adjust(&s, m1).ir_strength, 100.0);
    assert_eq!(mask_adjust(&s, m1).ir_mix, MaskIrMix::RotateRGB);

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(mask_adjust(&s, m1).ir_mix, MaskIrMix::Inherit);

    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(mask_adjust(&s, m1).ir_mix, MaskIrMix::RotateRGB);
    assert_eq!(mask_adjust(&s, m1).ir_strength, 65.0);
}

/// S3: Invalid mask id, unknown ir_mix combined with valid exposure, non-number strength, non-bool
/// preserve_luminance are rejected atomically without partial writes or history entries; finite
/// out-of-range strength is clamped to 0..100.
#[test]
fn s3_invalid_mask_adjust_rejected_atomically_and_strength_clamped() {
    let mut s = Session::with_demo();
    s.execute("mask.add", &json!({"kind": "radial"})).unwrap();
    let mid = s.active_mask.unwrap();
    let pid = s.active().unwrap();
    let before = s.develop_of(pid).unwrap();
    let undo_before = s.catalog.photo(pid).unwrap().history.len();

    for bad_params in [
        json!({"id": 9999, "values": {"ir_mix": "swapRB"}}),
        json!({"id": mid, "values": {"exposure": 1.5, "ir_mix": "notAMix"}}),
        json!({"id": mid, "values": {"exposure": 1.5, "ir_strength": "eighty"}}),
        json!({"id": mid, "values": {"exposure": 1.5, "ir_preserve_luminance": "yes"}}),
        json!({"id": mid, "values": {"ir_mix": 42}}),
    ] {
        assert!(s.execute("mask.adjust", &bad_params).is_err(), "expected error for {bad_params}");
        assert_eq!(s.develop_of(pid).unwrap(), before, "no partial write for {bad_params}");
        assert_eq!(s.catalog.photo(pid).unwrap().history.len(), undo_before, "no history step for {bad_params}");
    }

    // Finite out-of-range strength is clamped to 0..100.
    s.execute("mask.adjust", &json!({"id": mid, "values": {"ir_mix": "swapGB", "ir_strength": 250.0}})).unwrap();
    assert_eq!(mask_adjust(&s, mid).ir_strength, 100.0);
    s.execute("mask.adjust", &json!({"id": mid, "values": {"ir_strength": -50.0}})).unwrap();
    assert_eq!(mask_adjust(&s, mid).ir_strength, 0.0);

    // R10 via command: scaling past ±200% returns `darker > 0`.
    let strong = ChannelMixer { red: MixRow { red: 200.0, ..MixRow::default() }, ..ChannelMixer::default() };
    let mut d = (*s.develop_of(pid).unwrap()).clone();
    d.channel_mixer = strong;
    s.set_develop(pid, d, "Strong").unwrap();
    let res = s.execute("mask.adjust", &json!({"id": mid, "values": {"ir_mix": "swapRB", "ir_strength": 100}})).unwrap();
    assert!(res["darker"].as_f64().unwrap_or(0.0) > 0.0, "command reports darker EV: {res}");
}

/// S4: Duplicate mask, modify copy independently, persist & reload catalog, copy/paste only masks
/// to another photo with a different global base without overwriting its global settings.
#[test]
fn s4_duplicate_persist_and_copy_masks_preserve_recipient_global() {
    let dir = std::env::temp_dir().join(format!("lightcraft-mask-ir-s4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut s = Session::new();
    s.open_library(&dir, false).unwrap();
    let pixels = vec![120u8; 32 * 32 * 3];
    let enc = lightcraft_codecs::EncodeImage::new(32, 32, 3, lightcraft_codecs::Samples::U8(&pixels));
    let png = lightcraft_codecs::encode_png(&enc, &lightcraft_codecs::EncodeMeta::default()).unwrap();
    let p1 = dir.join("p1.png");
    let p2 = dir.join("p2.png");
    std::fs::write(&p1, &png).unwrap();
    std::fs::write(&p2, &png).unwrap();
    s.execute("library.import", &json!({"paths": [p1.to_string_lossy(), p2.to_string_lossy()]})).unwrap();
    let ids: Vec<_> = s.catalog.photos().map(|p| p.id).collect();
    assert_eq!(ids.len(), 2);

    s.selection = crate::Selection::single(ids[0]);
    s.execute("mask.add", &json!({"kind": "radial"})).unwrap();
    let m1 = s.active_mask.unwrap();
    s.execute("mask.adjust", &json!({"id": m1, "values": {"ir_mix": "swapRG", "ir_strength": 80, "ir_preserve_luminance": true}})).unwrap();
    s.execute("mask.duplicate", &json!({"id": m1})).unwrap();
    let m2 = s.active_mask.unwrap();
    assert_ne!(m1, m2);
    assert_eq!(mask_adjust(&s, m2).ir_mix, MaskIrMix::SwapRG);

    // Modify copy independently.
    s.execute("mask.adjust", &json!({"id": m2, "values": {"ir_mix": "base", "ir_strength": 50}})).unwrap();
    assert_eq!(mask_adjust(&s, m1).ir_mix, MaskIrMix::SwapRG);
    assert_eq!(mask_adjust(&s, m1).ir_strength, 80.0);
    assert_eq!(mask_adjust(&s, m2).ir_mix, MaskIrMix::Base);
    assert_eq!(mask_adjust(&s, m2).ir_strength, 50.0);

    // Give photo 2 a different global channel mixer, then copy ONLY masks from photo 1 to photo 2.
    let mut d2 = DevelopSettings::default();
    d2.channel_mixer.red.red = 140.0;
    s.set_develop(ids[1], d2.clone(), "Custom global").unwrap();

    s.execute("develop.copy", &json!({"groups": ["masks"]})).unwrap();
    s.selection = crate::Selection::single(ids[1]);
    s.execute("develop.paste", &json!({})).unwrap();
    let pasted = s.develop_of(ids[1]).unwrap();
    assert_eq!(pasted.channel_mixer, d2.channel_mixer, "recipient global mixer preserved");
    assert_eq!(pasted.masks.len(), 2);
    assert_eq!(pasted.masks[0].adjust.ir_mix, MaskIrMix::SwapRG);
    assert_eq!(pasted.masks[1].adjust.ir_mix, MaskIrMix::Base);
    drop(s);

    // Reopen catalog and verify persistence.
    let mut s2 = Session::new();
    s2.open_library(&dir, false).unwrap();
    let reloaded = s2.develop_of(ids[1]).unwrap();
    assert_eq!(reloaded.masks.len(), 2);
    assert_eq!(reloaded.masks[0].adjust.ir_mix, MaskIrMix::SwapRG);
    assert_eq!(reloaded.masks[0].adjust.ir_strength, 80.0);
    assert!(reloaded.masks[0].adjust.ir_preserve_luminance);
    assert_eq!(reloaded.masks[1].adjust.ir_mix, MaskIrMix::Base);
    assert_eq!(reloaded.masks[1].adjust.ir_strength, 50.0);

    let _ = std::fs::remove_dir_all(&dir);
}

/// S5: Full mask effect, partial effect with only `ir_mix`, legacy partial effect with only `exposure`,
/// and `.lceffect` export/import roundtrip.
#[test]
fn s5_mask_effects_full_partial_legacy_and_export_import() {
    let dir = std::env::temp_dir().join(format!("lightcraft-mask-ir-s5-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut s = Session::with_demo();
    s.execute("mask.add", &json!({"kind": "radial"})).unwrap();
    let mid = s.active_mask.unwrap();

    // Save partial effect containing ONLY the IR mix group.
    s.execute("mask.adjust", &json!({"values": {"exposure": 0.75, "ir_mix": "rotateRBG", "ir_strength": 70, "ir_preserve_luminance": true}}))
        .unwrap();
    s.execute("mask.saveEffect", &json!({"name": "Only IR", "fields": ["ir_mix"]})).unwrap();

    // Save legacy-like partial effect containing ONLY exposure (no ir_mix).
    s.execute("mask.saveEffect", &json!({"name": "Only Exposure", "fields": ["exposure"]})).unwrap();

    // Save full effect.
    s.execute("mask.saveEffect", &json!({"name": "Full IR"})).unwrap();

    // Reset mask, set exposure=-1.0, apply "Only IR" -> exposure stays -1.0, IR group applied!
    s.execute("mask.adjust", &json!({"values": {"exposure": -1.0, "ir_mix": "inherit"}})).unwrap();
    s.execute("mask.applyEffect", &json!({"name": "Only IR"})).unwrap();
    let a = mask_adjust(&s, mid);
    assert_eq!(a.exposure, -1.0);
    assert_eq!(a.ir_mix, MaskIrMix::RotateRBG);
    assert_eq!(a.ir_strength, 70.0);
    assert!(a.ir_preserve_luminance);

    // Apply "Only Exposure" -> IR group stays untouched!
    s.execute("mask.applyEffect", &json!({"name": "Only Exposure"})).unwrap();
    let a = mask_adjust(&s, mid);
    assert_eq!(a.exposure, 0.75);
    assert_eq!(a.ir_mix, MaskIrMix::RotateRBG);
    assert_eq!(a.ir_strength, 70.0);
    assert!(a.ir_preserve_luminance);

    // Export and re-import .lceffect file.
    let out = dir.join("ir-effects.lceffect");
    s.execute("mask.exportEffects", &json!({"path": out.to_string_lossy()})).unwrap();
    let saved_effects = s.mask_effects.clone();
    s.execute("mask.deleteEffect", &json!({"names": ["Only IR", "Only Exposure", "Full IR"]})).unwrap();
    assert!(s.mask_effects.is_empty());
    s.execute("mask.importEffects", &json!({"path": out.to_string_lossy()})).unwrap();
    assert_eq!(s.mask_effects, saved_effects);

    let _ = std::fs::remove_dir_all(&dir);
}

/// Global IR swap preset changes keep `segment_key` stable and feed the pre-IR base mixer
/// (not degenerate `monoRed` or swapped false-colour channels) into AI segmentation models.
#[test]
fn global_ir_swap_keeps_segment_key_and_uses_base_mixer_for_ai_masks() {
    use lightcraft_pipeline::ir_swap::{IrMix, choose_ir_mix};

    let mut s = Session::with_demo();
    let id = s.active().unwrap();
    let (key_base, d_base) = s.segment_key(id).unwrap();

    for preset in [IrMix::SwapRB, IrMix::SwapRG, IrMix::RotateRBG, IrMix::MonoRed] {
        let mut d = (*s.develop_of(id).unwrap()).clone();
        choose_ir_mix(&mut d, preset).unwrap();
        s.set_develop(id, d, "IR Swap").unwrap();

        let (key_after, seg_d) = s.segment_key(id).unwrap();
        assert_eq!(key_after, key_base, "global IR preset {preset:?} must not invalidate AI embedding cache");
        assert_eq!(seg_d.channel_mixer, d_base.channel_mixer, "AI segmentation sees pre-IR base mixer for {preset:?}");
        assert!(seg_d.ir_mix.is_none());
    }
}

/// Adding a second Object component after setting `ir_mix` on a mask (including with an empty
/// waiting Object component in between, as happens when clicking `+ -> Object` twice) applies
/// the mask's local IR swap across both objects identically.
#[test]
fn adding_second_object_to_already_swapped_mask_applies_swap_to_both_objects() {
    use lightcraft_develop::SegMask;
    use lightcraft_pipeline::{RenderRequest, SourceInfo, ir_swap::IrMix, ir_swap::choose_ir_mix, render};
    use lightcraft_raster::Rgb32f;

    let seg_rect = |x0: usize, x1: usize| {
        let side = 32usize;
        let mut logits = vec![-12.0f32; side * side];
        for y in 8..24 {
            for x in x0..x1 {
                logits[y * side + x] = 12.0;
            }
        }
        serde_json::to_value(SegMask::from_logits(side, &logits)).unwrap()
    };

    let mut s = Session::with_demo();
    let id = s.active().unwrap();
    let mut d = (*s.develop_of(id).unwrap()).clone();
    choose_ir_mix(&mut d, IrMix::SwapRB).unwrap();
    s.set_develop(id, d, "Global SwapRB").unwrap();

    // 1. Add Object 1 (left side x in 4..12), then set mask IR swap to RotateRBG.
    s.execute("mask.add", &json!({"kind": "object", "points": [[0.25, 0.5]], "seg": seg_rect(4, 12)})).unwrap();
    let mid = s.active_mask.unwrap();
    s.execute("mask.adjust", &json!({"id": mid, "values": {"ir_mix": "rotateRBG"}})).unwrap();

    // 2. Add an empty waiting Object component, then add Object 2 (right side x in 20..28).
    s.segmenter.dir = None;
    let mut d = (*s.develop_of(id).unwrap()).clone();
    d.masks[0].components.push(lightcraft_develop::MaskComponent {
        name: None,
        op: lightcraft_develop::MaskOp::Add,
        invert: false,
        shape: lightcraft_develop::MaskShape::Object { hint: vec![], exclude: vec![], seg: None, detail: vec![], edge: 0.0 },
    });
    s.set_develop(id, d, "Waiting Object").unwrap();
    s.execute("mask.addComponent", &json!({"id": mid, "op": "add", "kind": "object", "points": [[0.75, 0.5]], "seg": seg_rect(20, 28)})).unwrap();

    let final_d = (*s.develop_of(id).unwrap()).clone();
    assert_eq!(final_d.masks[0].adjust.ir_mix, MaskIrMix::RotateRBG);
    assert_eq!(final_d.masks[0].components.len(), 3);

    // Uniform chromatic foliage-like IR scene: both objects must render the exact same RotateRBG colour,
    // distinct from the unmasked SwapRB background.
    let (w, h) = (64, 64);
    let src = Rgb32f { width: w, height: h, data: vec![[0.62, 0.24, 0.14]; w * h] };
    let info = SourceInfo { raw: true, ..Default::default() };
    let out = render(&src, &info, &final_d, &RenderRequest::fit(w, h)).image;

    let bg = out.data[2 * w + 2];
    let obj1 = out.data[32 * w + 16]; // x = 0.25 (inside Object 1)
    let obj2 = out.data[32 * w + 48]; // x = 0.75 (inside Object 2)
    assert_eq!(obj1, obj2, "second added object must receive the exact same local IR swap as the first object");
    assert_ne!(obj2, bg, "second added object must differ from the global swap background");
}
