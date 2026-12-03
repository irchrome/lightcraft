//! Open AI mask stack (`SAM 2.1 Large` + `BEN2` + `EoMT` + `OWLv2`) numerical parity against Hugging Face / Python reference.
//!
//! Skips cleanly unless `LIGHTCRAFT_SAM2_DIR`, `LIGHTCRAFT_BEN2_DIR`, `LIGHTCRAFT_EOMT_DIR`,
//! `LIGHTCRAFT_OWLV2_DIR`, and `LIGHTCRAFT_OPEN_MASKS_REF` are set.

use std::collections::HashMap;
use std::path::PathBuf;

use candle_core::{Device, Tensor};
use lightcraft_segment::{Click, ben2::Ben2, best_device, eomt::Eomt, owlv2::Owlv2, sam2::Sam2};

struct Setup {
    sam2: PathBuf,
    ben2: PathBuf,
    eomt: PathBuf,
    owlv2: PathBuf,
    ref_tensors: HashMap<String, Tensor>,
}

fn setup() -> Option<Setup> {
    let sam2 = PathBuf::from(std::env::var_os("LIGHTCRAFT_SAM2_DIR")?);
    let ben2 = PathBuf::from(std::env::var_os("LIGHTCRAFT_BEN2_DIR")?);
    let eomt = PathBuf::from(std::env::var_os("LIGHTCRAFT_EOMT_DIR")?);
    let owlv2 = PathBuf::from(std::env::var_os("LIGHTCRAFT_OWLV2_DIR")?);
    let reference = PathBuf::from(std::env::var_os("LIGHTCRAFT_OPEN_MASKS_REF")?);
    let ref_tensors = candle_core::safetensors::load(&reference, &Device::Cpu).ok()?;
    Some(Setup { sam2, ben2, eomt, owlv2, ref_tensors })
}

fn to_vec(t: &Tensor) -> Vec<f32> {
    t.to_device(&Device::Cpu).unwrap().flatten_all().unwrap().to_vec1::<f32>().unwrap()
}

fn rel_err(name: &str, a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len(), "{name}: length mismatch ({} vs {})", a.len(), b.len());
    let scale = b.iter().fold(0f32, |m, v| m.max(v.abs())).max(1e-6);
    let err = a.iter().zip(b).fold(0f32, |m, (x, y)| m.max((x - y).abs()));
    eprintln!("{name:>24}: max abs {err:.2e}, rel {:.2e} (scale {scale:.2e})", err / scale);
    err / scale
}

fn mask_disagreement(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).filter(|(x, y)| (**x > 0.0) != (**y > 0.0)).count() as f32 / a.len() as f32
}

#[test]
fn open_masks_match_python_reference() {
    let Some(s) = setup() else {
        lightcraft_testkit::skip!(
            Model,
            "set LIGHTCRAFT_SAM2_DIR, LIGHTCRAFT_BEN2_DIR, LIGHTCRAFT_EOMT_DIR, LIGHTCRAFT_OWLV2_DIR, and LIGHTCRAFT_OPEN_MASKS_REF"
        );
        return;
    };
    let r = &s.ref_tensors;
    let mut devices = vec![Device::Cpu];
    let best = best_device();
    if !best.is_cpu() {
        devices.push(best);
    }

    for dev in devices {
        eprintln!("=== Testing on {:?} ===", dev);

        // 1. SAM 2.1 Large (1-click, 2-click, box + click)
        let sam2 = Sam2::load_on(&s.sam2, dev.clone()).unwrap();
        assert!(sam2.is_large(), "expected sam2.1-hiera-large");
        let enc = sam2.encode_pixels(&r["sam2_pixels"]).unwrap();

        let p1 = sam2.segment_clicks(&enc, &[Click { x: 0.5, y: 0.72, positive: true }]).unwrap();
        let want1 = to_vec(&r["sam2_logits_1click"]);
        assert!(rel_err("sam2 1-click", &p1.logits, &want1) < 5e-3);
        assert!(mask_disagreement(&p1.logits, &want1) < 2e-3);

        let p2 = sam2.segment_clicks(&enc, &[Click { x: 0.5, y: 0.72, positive: true }, Click { x: 0.5, y: 0.2, positive: false }]).unwrap();
        let want2 = to_vec(&r["sam2_logits_2click"]);
        assert!(rel_err("sam2 2-click", &p2.logits, &want2) < 5e-3);
        assert!(mask_disagreement(&p2.logits, &want2) < 2e-3);

        let pb = sam2.segment_box(&enc, [0.15, 0.25, 0.85, 0.80], &[Click { x: 0.35, y: 0.52, positive: true }]).unwrap();
        let want_box = to_vec(&r["sam2_logits_box"]);
        assert!(rel_err("sam2 box+click", &pb.logits, &want_box) < 5e-3);
        assert!(mask_disagreement(&pb.logits, &want_box) < 2e-3);

        // 2. BEN2 (raw 1024×1024 pre-sigmoid logits)
        let ben2 = Ben2::load_on(&s.ben2, dev.clone()).unwrap();
        let got_ben = to_vec(&ben2.forward_pixels(&r["ben2_pixels"]).unwrap());
        let want_ben = to_vec(&r["ben2_logits"]);
        assert!(rel_err("ben2 logits", &got_ben, &want_ben) < 5e-3);
        assert!(mask_disagreement(&got_ben, &want_ben) < 2e-3);

        // 3. EoMT (raw 200×160×160 mask logits & 200×134 class logits)
        let eomt = Eomt::load_on(&s.eomt, dev.clone()).unwrap();
        let (got_masks, got_cls) = eomt.forward_raw(&r["eomt_pixels"]).unwrap();
        let want_masks = to_vec(&r["eomt_masks"]);
        let want_cls = to_vec(&r["eomt_classes"]);
        assert!(rel_err("eomt classes", &got_cls, &want_cls) < 5e-3);
        assert!(rel_err("eomt masks", &got_masks, &want_masks) < 5e-3);

        // 4. OWLv2 (box detections for "praying mantis")
        let owlv2 = Owlv2::load_on(&s.owlv2, dev.clone()).unwrap();
        let oenc = owlv2.encode_pixels(&r["owl_pixels"], 640, 480).unwrap();
        let dets = owlv2.detect(&oenc, "praying mantis", 0.15).unwrap();
        let want_top = to_vec(&r["owl_top_box"]);
        let want_score = to_vec(&r["owl_top_score"])[0];
        assert!(!dets.is_empty(), "expected OWLv2 detection on mantis");
        eprintln!("        owl top det: box={:?} score={:.4} vs ref box={:?} score={:.4}", dets[0].0, dets[0].1, want_top, want_score);
        assert!((dets[0].1 - want_score).abs() < 2e-3);
        for (a, b) in dets[0].0.iter().zip(&want_top) {
            assert!((a - b).abs() < 2e-3, "box mismatch {a} vs {b}");
        }
    }
}
