//! Hardware MIDI controller support for LightCraft IR (v2 mode-centric architecture).
//!
//! Targets the **Behringer X-Touch Mini** in Mackie Control (MC) mode using standard
//! class-compliant USB MIDI via `midir` (CoreMIDI on macOS, WinMM on Windows).
//!
//! Protocol decoding, LED ring encoding, and the 5-mode × 7-group mapping tables are pure
//! Rust and platform-neutral so they compile and test on every target (including `wasm32`).
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod mapping;
pub mod xtouch;

#[cfg(any(target_os = "macos", windows))]
pub mod midi;

pub use mapping::{
    ChromeSubGroup, EncoderBinding, EncoderSlot, FcFamily, GroupSpec, HslChannel, MaskExtraKind, MaskKnob, ProcessingMode, ToggleAction, group_for,
    ring_for_control,
};
pub use xtouch::{ButtonId, LedState, RingStyle, XTouchEvent, XTouchLedFrame, is_xtouch_mini_port};
