//! Hardware MIDI controller support for LightCraft IR.
//!
//! Currently targets the **Behringer X-Touch Mini** in Mackie Control (MC) mode,
//! using standard class-compliant USB MIDI via `midir` (CoreMIDI on macOS, WinMM on Windows).
//!
//! Protocol decoding, LED ring encoding, and bank/action mapping are pure Rust and platform-neutral
//! so they compile and test on every target (including `wasm32-unknown-unknown`).
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod mapping;
pub mod xtouch;

#[cfg(any(target_os = "macos", windows))]
pub mod midi;

pub use mapping::{BankSpec, ButtonAction, ControllerProfile, EncoderSlot, FaderAction, ProfileSource, ring_for_control};
pub use xtouch::{ButtonId, LedState, RingStyle, XTouchEvent, XTouchLedFrame, is_xtouch_mini_port};
