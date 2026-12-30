//! In-memory `(path, size, mtime)` LRU cache for decoded UV pre-demosaic calibration RAWs.
//!
//! Flat-field frames are cached as compact `48×32` per-CFA-phase models (~24 KB each, up to 16
//! entries), and reference subtraction frames as linear float buffers (up to 2 entries so active
//! `subtractWeight` drags stay hot without retaining unbounded 50 MP buffers).

#[cfg(not(target_arch = "wasm32"))]
use std::collections::VecDeque;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Mutex, OnceLock};
#[cfg(not(target_arch = "wasm32"))]
use std::time::SystemTime;

use lightcraft_raw::uv_predemosaic::{UvFlatFieldModel, UvReferenceFrame};

#[cfg(not(target_arch = "wasm32"))]
const FLAT_CACHE_CAP: usize = 16;
#[cfg(not(target_arch = "wasm32"))]
const REF_CACHE_CAP: usize = 2;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileKey {
    path: PathBuf,
    len: u64,
    mtime: Option<SystemTime>,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileKey {
    fn of(path: &str, label: &str) -> Result<Self, String> {
        let meta = std::fs::metadata(path).map_err(|e| format!("could not stat UV {label} RAW `{path}`: {e}"))?;
        Ok(Self { path: PathBuf::from(path), len: meta.len(), mtime: meta.modified().ok() })
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct LruCache<V> {
    cap: usize,
    entries: VecDeque<(FileKey, Arc<V>)>,
}

#[cfg(not(target_arch = "wasm32"))]
impl<V> LruCache<V> {
    const fn new(cap: usize) -> Self {
        Self { cap, entries: VecDeque::new() }
    }

    fn get(&mut self, key: &FileKey) -> Option<Arc<V>> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        let (k, v) = self.entries.remove(pos)?;
        let out = Arc::clone(&v);
        self.entries.push_front((k, v));
        Some(out)
    }

    fn insert(&mut self, key: FileKey, value: Arc<V>) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(pos);
        }
        self.entries.push_front((key, value));
        while self.entries.len() > self.cap {
            self.entries.pop_back();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn flat_cache() -> &'static Mutex<LruCache<UvFlatFieldModel>> {
    static CACHE: OnceLock<Mutex<LruCache<UvFlatFieldModel>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(LruCache::new(FLAT_CACHE_CAP)))
}

#[cfg(not(target_arch = "wasm32"))]
fn ref_cache() -> &'static Mutex<LruCache<UvReferenceFrame>> {
    static CACHE: OnceLock<Mutex<LruCache<UvReferenceFrame>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(LruCache::new(REF_CACHE_CAP)))
}

#[cfg(not(target_arch = "wasm32"))]
static FLAT_DECODES: AtomicU64 = AtomicU64::new(0);
#[cfg(not(target_arch = "wasm32"))]
static REF_DECODES: AtomicU64 = AtomicU64::new(0);

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn flat_decodes() -> u64 {
    FLAT_DECODES.load(Ordering::Relaxed)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn ref_decodes() -> u64 {
    REF_DECODES.load(Ordering::Relaxed)
}

#[cfg(not(target_arch = "wasm32"))]
fn read_and_decode(label: &str, path: &str) -> Result<lightcraft_raw::RawImage, String> {
    let data = std::fs::read(path).map_err(|e| format!("could not read UV {label} RAW `{path}`: {e}"))?;
    lightcraft_raw::decode(&data).map_err(|e| format!("could not decode UV {label} RAW `{path}`: {e}"))
}

/// Load a cached `48×32` per-phase flat-field model keyed by `(path, size, mtime)`.
pub(crate) fn load_flat_model(path: &str) -> Result<Arc<UvFlatFieldModel>, String> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        Err("UV flat-field RAW files require the native desktop app".to_owned())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let key = FileKey::of(path, "flat-field")?;
        {
            let mut guard = flat_cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(hit) = guard.get(&key) {
                return Ok(hit);
            }
        }
        let raw = read_and_decode("flat-field", path)?;
        let model = Arc::new(UvFlatFieldModel::from_raw(&raw).map_err(|e| format!("could not build UV flat-field `{path}`: {e}"))?);
        FLAT_DECODES.fetch_add(1, Ordering::Relaxed);
        let mut guard = flat_cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.insert(key, Arc::clone(&model));
        Ok(model)
    }
}

/// Load a cached linear reference RAW buffer keyed by `(path, size, mtime)`.
pub(crate) fn load_reference_frame(path: &str) -> Result<Arc<UvReferenceFrame>, String> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        Err("UV reference RAW files require the native desktop app".to_owned())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let key = FileKey::of(path, "reference")?;
        {
            let mut guard = ref_cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(hit) = guard.get(&key) {
                return Ok(hit);
            }
        }
        let raw = read_and_decode("reference", path)?;
        let frame = Arc::new(UvReferenceFrame::from_raw(&raw).map_err(|e| format!("could not normalize UV reference `{path}`: {e}"))?);
        REF_DECODES.fetch_add(1, Ordering::Relaxed);
        let mut guard = ref_cache().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.insert(key, Arc::clone(&frame));
        Ok(frame)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// Build a minimal valid uncompressed single-plane 16-bit Bayer DNG buffer (`w × h`, RGGB).
    fn tiny_dng(w: u16, h: u16, fill: u16) -> Vec<u8> {
        let mut buf = Vec::new();
        let write_u16 = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_le_bytes());
        let write_u32 = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
        let write_entry = |b: &mut Vec<u8>, tag: u16, typ: u16, count: u32, val: u32| {
            write_u16(b, tag);
            write_u16(b, typ);
            write_u32(b, count);
            write_u32(b, val);
        };

        // Little-endian TIFF header pointing to IFD0 at offset 8.
        buf.extend_from_slice(b"II");
        write_u16(&mut buf, 42);
        write_u32(&mut buf, 8);

        let num_entries: u16 = 13;
        write_u16(&mut buf, num_entries);
        let ifd_end = 8 + 2 + usize::from(num_entries) * 12 + 4;
        let cfa_offset = ifd_end as u32;
        let version_val = u32::from_le_bytes([1, 4, 0, 0]);
        let pixel_bytes = usize::from(w) * usize::from(h) * 2;
        let strip_offset = (ifd_end + 4) as u32;

        // Tags in strictly ascending order:
        write_entry(&mut buf, 254, 4, 1, 0); // NewSubfileType = 0
        write_entry(&mut buf, 256, 3, 1, u32::from(w)); // ImageWidth
        write_entry(&mut buf, 257, 3, 1, u32::from(h)); // ImageLength
        write_entry(&mut buf, 258, 3, 1, 16); // BitsPerSample
        write_entry(&mut buf, 259, 3, 1, 1); // Compression = Uncompressed
        write_entry(&mut buf, 262, 3, 1, 32803); // PhotometricInterpretation = CFA
        write_entry(&mut buf, 273, 4, 1, strip_offset); // StripOffsets
        write_entry(&mut buf, 277, 3, 1, 1); // SamplesPerPixel
        write_entry(&mut buf, 278, 3, 1, u32::from(h)); // RowsPerStrip
        write_entry(&mut buf, 279, 4, 1, pixel_bytes as u32); // StripByteCounts
        write_entry(&mut buf, 33421, 3, 2, u32::from(2u16) | (u32::from(2u16) << 16)); // CFARepeatPatternDim = [2, 2]
        write_entry(&mut buf, 33422, 1, 4, u32::from_le_bytes([0, 1, 1, 2])); // CFAPattern = RGGB
        write_entry(&mut buf, 50706, 1, 4, version_val); // DNGVersion = 1.4.0.0
        write_u32(&mut buf, 0); // next IFD
        let _ = cfa_offset;
        buf.extend_from_slice(&[0u8; 4]);
        for _ in 0..(usize::from(w) * usize::from(h)) {
            write_u16(&mut buf, fill);
        }
        buf
    }

    #[test]
    fn flat_and_ref_cache_hits_and_invalidates_on_file_change() {
        let dir = std::env::temp_dir().join(format!("lc-uv-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let flat_path = dir.join("flat.dng");
        let ref_path = dir.join("ref.dng");
        std::fs::write(&flat_path, tiny_dng(8, 8, 2000)).unwrap();
        std::fs::write(&ref_path, tiny_dng(8, 8, 100)).unwrap();

        let flat_str = flat_path.to_str().unwrap();
        let ref_str = ref_path.to_str().unwrap();

        let f0 = flat_decodes();
        let r0 = ref_decodes();
        let fm1 = load_flat_model(flat_str).unwrap();
        let fm2 = load_flat_model(flat_str).unwrap();
        assert_eq!(flat_decodes(), f0 + 1, "second flat lookup must hit memory cache");
        assert!(Arc::ptr_eq(&fm1, &fm2));

        let rm1 = load_reference_frame(ref_str).unwrap();
        let rm2 = load_reference_frame(ref_str).unwrap();
        assert_eq!(ref_decodes(), r0 + 1, "second ref lookup must hit memory cache");
        assert!(Arc::ptr_eq(&rm1, &rm2));

        // Changing file size invalidates the cached flat model.
        std::fs::write(&flat_path, tiny_dng(12, 8, 2500)).unwrap();
        let fm3 = load_flat_model(flat_str).unwrap();
        assert_eq!(flat_decodes(), f0 + 2, "modified flat RAW must re-decode");
        assert!(!Arc::ptr_eq(&fm1, &fm3));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
