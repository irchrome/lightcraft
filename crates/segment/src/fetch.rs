//! Downloading the SAM 3 model, only when the user asked for it. The downloader itself (mirrors,
//! resuming, checks, the pure-Rust HTTPS client) is the `lightcraft-fetch` crate; this module
//! says what SAM 3 needs and where it may come from.
//!
//! The weights are never part of LightCraft (SAM License, see docs/ai-masks.md); where they are
//! downloaded from is configured by [`DEFAULT_MIRRORS`] and the user's own list.

pub use lightcraft_fetch::*;

use std::path::Path;

/// The `facebook/sam3` checkpoint files [`crate::Sam3::load`] needs.
///
/// All three are pinned (exact size + SHA-256) to the official `facebook/sam3` checkpoint files,
/// checked against a copy of them on 2026-10-13.
pub const SAM3_FILES: &[FileSpec] = &[
    FileSpec {
        name: "vocab.json",
        size: Some(862_328),
        sha256: Some("5047b556ce86ccaf6aa22b3ffccfc52d391ea4accdab9c2f2407da5b742d4363"),
        max: 4 << 20,
    },
    FileSpec {
        name: "merges.txt",
        size: Some(524_619),
        sha256: Some("9fd691f7c8039210e0fced15865466c65820d09b63988b0174bfe25de299051a"),
        max: 4 << 20,
    },
    FileSpec {
        name: crate::WEIGHTS_FILE,
        size: Some(SAM3_WEIGHTS_SIZE),
        sha256: Some("6d06f0a5f84e435071fe6603e61d0b4cc7b40e0d39d487cfd4d67d8cc11cc14a"),
        max: SAM3_WEIGHTS_SIZE,
    },
];

/// Size of the official `model.safetensors` (3.44 GB).
pub const SAM3_WEIGHTS_SIZE: u64 = 3_439_938_512;

/// Where LightCraft downloads the model from, in order: each is a base URL, and file `f` is at
/// `<base>/<f>`.
/// Hugging Face's `facebook/sam3` can't be a default: it is gated (each user must accept the
/// SAM License there and download with their own token).
// TODO(maintainer): add LightCraft's CDN locations (https, primary first), e.g.
// "https://<cdn-host>/models/sam3/<revision>" — the files there must match `SAM3_FILES`.
pub const DEFAULT_MIRRORS: &[&str] = &[];

/// Environment variable with extra mirrors (base URLs separated by commas, spaces or newlines),
/// tried before the defaults.
pub const MIRRORS_ENV: &str = "LIGHTCRAFT_SAM3_MIRRORS";

/// The mirrors to try for SAM 3, in order: the environment variable's, then the mirrors file's
/// (one base URL per line, `#` comments), then [`DEFAULT_MIRRORS`].
pub fn mirrors(env: Option<&str>, file: Option<&Path>) -> Vec<String> {
    lightcraft_fetch::mirrors(env, file, DEFAULT_MIRRORS)
}

/// Download settings for SAM 3: the defaults, plus [`TOKEN_ENV`] for a gated mirror.
pub fn options() -> Options {
    Options { token_env: Some(TOKEN_ENV), ..Options::default() }
}

/// Environment variable with a bearer token for the SAM 3 mirror's own host (a gated Hugging Face repository).
pub const TOKEN_ENV: &str = "LIGHTCRAFT_SAM3_TOKEN";

/// What to tell the user when there is no mirror for the SAM 3 model.
pub fn no_mirrors_message() -> String {
    format!(
        "no download location is configured for the SAM 3 model in this build (set {MIRRORS_ENV}, or put the files in the model folder yourself; see docs/ai-masks.md)"
    )
}

/// The `facebook/sam2.1-hiera-large` checkpoint (Apache-2.0, ungated).
///
/// Pinned (exact size + SHA-256) to revision `665f8e2ad61cf5f53d65644ff27c8ee525124610`.
pub const SAM2_FILES: &[FileSpec] = &[FileSpec {
    name: crate::WEIGHTS_FILE,
    size: Some(SAM2_WEIGHTS_SIZE),
    sha256: Some("dc407dce21301fd94abb395c5099b4f2c455fdc8a8f261ac3d0ea6d4cd197230"),
    max: SAM2_WEIGHTS_SIZE,
}];

/// Size of `facebook/sam2.1-hiera-large/model.safetensors` (~898 MB).
pub const SAM2_WEIGHTS_SIZE: u64 = 897_897_416;

/// Built-in Hugging Face location for `facebook/sam2.1-hiera-large` (Apache-2.0, ungated).
pub const SAM2_DEFAULT_MIRRORS: &[&str] = &["https://huggingface.co/facebook/sam2.1-hiera-large/resolve/665f8e2ad61cf5f53d65644ff27c8ee525124610"];

/// Environment variable overriding mirrors for SAM 2.1.
pub const SAM2_MIRRORS_ENV: &str = "LIGHTCRAFT_SAM2_MIRRORS";

/// Mirrors to try for SAM 2.1, in order: env var, mirrors file, built-in Hugging Face URL.
pub fn sam2_mirrors(env: Option<&str>, file: Option<&Path>) -> Vec<String> {
    lightcraft_fetch::mirrors(env, file, SAM2_DEFAULT_MIRRORS)
}

/// The `PramaLLC/BEN2` salient foreground matting checkpoint (MIT, ungated).
///
/// Pinned (exact size + SHA-256) to revision `e48a20765fb421d19dcdb0bf3cc61e802ca5ec8f`.
pub const BEN2_FILES: &[FileSpec] = &[FileSpec {
    name: crate::WEIGHTS_FILE,
    size: Some(BEN2_WEIGHTS_SIZE),
    sha256: Some("ea8b7907176a09667c86343dc7d00de6a6d871076cb90bb5f753618fd6fb3ebb"),
    max: BEN2_WEIGHTS_SIZE,
}];

/// Size of `PramaLLC/BEN2/model.safetensors` (~381 MB).
pub const BEN2_WEIGHTS_SIZE: u64 = 380_577_976;

pub const BEN2_DEFAULT_MIRRORS: &[&str] = &["https://huggingface.co/PramaLLC/BEN2/resolve/e48a20765fb421d19dcdb0bf3cc61e802ca5ec8f"];
pub const BEN2_MIRRORS_ENV: &str = "LIGHTCRAFT_BEN2_MIRRORS";

pub fn ben2_mirrors(env: Option<&str>, file: Option<&Path>) -> Vec<String> {
    lightcraft_fetch::mirrors(env, file, BEN2_DEFAULT_MIRRORS)
}

/// The `tue-mps/coco_panoptic_eomt_base_640_2x` checkpoint (MIT, ungated).
///
/// Pinned (exact size + SHA-256) to revision `1ac497947a2410fdb05279c5907c5209af37b9f1`.
pub const EOMT_FILES: &[FileSpec] = &[FileSpec {
    name: crate::WEIGHTS_FILE,
    size: Some(EOMT_WEIGHTS_SIZE),
    sha256: Some("a218e385e5519f05c6d6fc8175f9dac132f4545682ed432be6285e9dc91e9461"),
    max: EOMT_WEIGHTS_SIZE,
}];

/// Size of `tue-mps/coco_panoptic_eomt_base_640_2x/model.safetensors` (~375 MB).
pub const EOMT_WEIGHTS_SIZE: u64 = 374_676_836;

pub const EOMT_DEFAULT_MIRRORS: &[&str] =
    &["https://huggingface.co/tue-mps/coco_panoptic_eomt_base_640_2x/resolve/1ac497947a2410fdb05279c5907c5209af37b9f1"];
pub const EOMT_MIRRORS_ENV: &str = "LIGHTCRAFT_EOMT_MIRRORS";

pub fn eomt_mirrors(env: Option<&str>, file: Option<&Path>) -> Vec<String> {
    lightcraft_fetch::mirrors(env, file, EOMT_DEFAULT_MIRRORS)
}

/// The `google/owlv2-base-patch16-ensemble` checkpoint and CLIP BPE tokenizer (Apache-2.0, ungated).
///
/// Pinned (exact size + SHA-256) to revision `cfd3195ba4ea9592eec887ded089f4c08eff231d`.
pub const OWLV2_FILES: &[FileSpec] = &[
    FileSpec {
        name: "vocab.json",
        size: Some(1_059_962),
        sha256: Some("e089ad92ba36837a0d31433e555c8f45fe601ab5c221d4f607ded32d9f7a4349"),
        max: 4 << 20,
    },
    FileSpec {
        name: "merges.txt",
        size: Some(524_619),
        sha256: Some("9fd691f7c8039210e0fced15865466c65820d09b63988b0174bfe25de299051a"),
        max: 4 << 20,
    },
    FileSpec {
        name: crate::WEIGHTS_FILE,
        size: Some(OWLV2_WEIGHTS_SIZE),
        sha256: Some("e1e130b9e404cf91a75ad45644c1da9d7fa5284085eecc864266a6923efb99e7"),
        max: OWLV2_WEIGHTS_SIZE,
    },
];

/// Size of `google/owlv2-base-patch16-ensemble/model.safetensors` (~620 MB).
pub const OWLV2_WEIGHTS_SIZE: u64 = 619_918_824;

pub const OWLV2_DEFAULT_MIRRORS: &[&str] =
    &["https://huggingface.co/google/owlv2-base-patch16-ensemble/resolve/cfd3195ba4ea9592eec887ded089f4c08eff231d"];
pub const OWLV2_MIRRORS_ENV: &str = "LIGHTCRAFT_OWLV2_MIRRORS";

pub fn owlv2_mirrors(env: Option<&str>, file: Option<&Path>) -> Vec<String> {
    lightcraft_fetch::mirrors(env, file, OWLV2_DEFAULT_MIRRORS)
}

/// Combined download size of the open Apache-2.0 / MIT stack (`SAM 2.1 Large` + `BEN2` + `EoMT` + `OWLv2`).
pub const OPEN_MASK_BYTES: u64 = SAM2_WEIGHTS_SIZE + BEN2_WEIGHTS_SIZE + EOMT_WEIGHTS_SIZE + OWLV2_WEIGHTS_SIZE + 1_059_962 + 524_619;

/// Licence of the open AI mask stack.
pub const OPEN_LICENSE_NAME: &str = "Apache-2.0 / MIT";
pub const OPEN_LICENSE_URL: &str = "https://www.apache.org/licenses/LICENSE-2.0";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sam3_mirrors_come_from_the_environment_the_file_and_the_defaults() {
        let m = mirrors(Some("https://a.example/x/"), Some(Path::new("/nonexistent/mirrors.txt")));
        assert_eq!(m.len(), 1 + DEFAULT_MIRRORS.len());
        assert!(no_mirrors_message().contains(MIRRORS_ENV));
    }

    #[test]
    fn without_a_configured_mirror_the_message_names_where_to_set_one() {
        assert!(mirrors(None, None).is_empty(), "no download location is built in until the maintainer adds one");
        assert!(no_mirrors_message().contains(MIRRORS_ENV));
    }

    #[test]
    fn open_stack_defaults_include_hugging_face_and_pinned_sizes() {
        assert_eq!(sam2_mirrors(None, None), SAM2_DEFAULT_MIRRORS);
        assert_eq!(ben2_mirrors(None, None), BEN2_DEFAULT_MIRRORS);
        assert_eq!(eomt_mirrors(None, None), EOMT_DEFAULT_MIRRORS);
        assert_eq!(owlv2_mirrors(None, None), OWLV2_DEFAULT_MIRRORS);
        assert_eq!(OPEN_MASK_BYTES, 2_274_655_633);
    }
}
