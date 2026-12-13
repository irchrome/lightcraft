//! Pure MIDI codec for the Behringer X-Touch Mini in Mackie Control (MC) mode.
//!
//! ## Protocol summary
//! - **Mode switch (Host → Device):** Global Channel 11 (`0xBA`), CC 127 (`0x7F`), value `1` = MC mode, `0` = Standard mode.
//! - **Encoders 1..=8 turn (Device → Host):** Ch 1 CC `16..=23` (`0xB0, 0x10..=0x17, val`).
//!   Values `1..=63` are clockwise (`+val`), `65..=127` are counter-clockwise (`-(val - 64)`).
//! - **Encoders 1..=8 push (Device → Host):** Ch 1 Note `32..=39` (`0x90, 0x20..=0x27, vel`).
//! - **Buttons (Device → Host & Host → Device LEDs):** Ch 1 Note On (`0x90, note, vel`).
//!   LED velocity: `0` = off, `1` = blink, `127` = on.
//! - **Encoder 1..=8 LED rings (Host → Device):** Ch 1 CC `48..=55` (`0xB0, 0x30..=0x37, val`).
//! - **60mm fader (Device → Host):** Ch 9 Pitch Bend (`0xE8, lsb, msb`), 14-bit `0..=16383`.

use serde::{Deserialize, Serialize};

/// Number of endless rotary encoders on the X-Touch Mini.
pub const ENCODER_COUNT: usize = 8;
/// Number of addressable LED buttons (16 grid buttons + Layer A + Layer B).
pub const BUTTON_COUNT: usize = 18;

/// Top-row button note numbers (left to right, buttons 1..=8) in MC mode.
const TOP_ROW_NOTES: [u8; 8] = [89, 90, 40, 41, 42, 43, 44, 45];
/// Bottom-row button note numbers (left to right, buttons 9..=16) in MC mode.
const BOTTOM_ROW_NOTES: [u8; 8] = [87, 88, 91, 92, 86, 93, 94, 95];
/// Layer A / Layer B note numbers in MC mode.
const LAYER_A_NOTE: u8 = 84;
const LAYER_B_NOTE: u8 = 85;

/// Logical identifier for every physical button on the X-Touch Mini (excluding encoder pushes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ButtonId {
    Top1,
    Top2,
    Top3,
    Top4,
    Top5,
    Top6,
    Top7,
    Top8,
    Bottom1,
    Bottom2,
    Bottom3,
    Bottom4,
    Bottom5,
    Bottom6,
    Bottom7,
    Bottom8,
    LayerA,
    LayerB,
}

impl ButtonId {
    /// All 18 addressable buttons in canonical index order `0..18`.
    pub const ALL: [Self; BUTTON_COUNT] = [
        Self::Top1,
        Self::Top2,
        Self::Top3,
        Self::Top4,
        Self::Top5,
        Self::Top6,
        Self::Top7,
        Self::Top8,
        Self::Bottom1,
        Self::Bottom2,
        Self::Bottom3,
        Self::Bottom4,
        Self::Bottom5,
        Self::Bottom6,
        Self::Bottom7,
        Self::Bottom8,
        Self::LayerA,
        Self::LayerB,
    ];

    /// Dense array index `0..18`.
    pub const fn index(self) -> usize {
        match self {
            Self::Top1 => 0,
            Self::Top2 => 1,
            Self::Top3 => 2,
            Self::Top4 => 3,
            Self::Top5 => 4,
            Self::Top6 => 5,
            Self::Top7 => 6,
            Self::Top8 => 7,
            Self::Bottom1 => 8,
            Self::Bottom2 => 9,
            Self::Bottom3 => 10,
            Self::Bottom4 => 11,
            Self::Bottom5 => 12,
            Self::Bottom6 => 13,
            Self::Bottom7 => 14,
            Self::Bottom8 => 15,
            Self::LayerA => 16,
            Self::LayerB => 17,
        }
    }

    /// MIDI note number for this button in MC mode.
    pub const fn mc_note(self) -> u8 {
        match self {
            Self::Top1 => TOP_ROW_NOTES[0],
            Self::Top2 => TOP_ROW_NOTES[1],
            Self::Top3 => TOP_ROW_NOTES[2],
            Self::Top4 => TOP_ROW_NOTES[3],
            Self::Top5 => TOP_ROW_NOTES[4],
            Self::Top6 => TOP_ROW_NOTES[5],
            Self::Top7 => TOP_ROW_NOTES[6],
            Self::Top8 => TOP_ROW_NOTES[7],
            Self::Bottom1 => BOTTOM_ROW_NOTES[0],
            Self::Bottom2 => BOTTOM_ROW_NOTES[1],
            Self::Bottom3 => BOTTOM_ROW_NOTES[2],
            Self::Bottom4 => BOTTOM_ROW_NOTES[3],
            Self::Bottom5 => BOTTOM_ROW_NOTES[4],
            Self::Bottom6 => BOTTOM_ROW_NOTES[5],
            Self::Bottom7 => BOTTOM_ROW_NOTES[6],
            Self::Bottom8 => BOTTOM_ROW_NOTES[7],
            Self::LayerA => LAYER_A_NOTE,
            Self::LayerB => LAYER_B_NOTE,
        }
    }

    /// Decode an MC-mode MIDI note number back into a button identifier.
    pub const fn from_mc_note(note: u8) -> Option<Self> {
        match note {
            89 => Some(Self::Top1),
            90 => Some(Self::Top2),
            40 => Some(Self::Top3),
            41 => Some(Self::Top4),
            42 => Some(Self::Top5),
            43 => Some(Self::Top6),
            44 => Some(Self::Top7),
            45 => Some(Self::Top8),
            87 => Some(Self::Bottom1),
            88 => Some(Self::Bottom2),
            91 => Some(Self::Bottom3),
            92 => Some(Self::Bottom4),
            86 => Some(Self::Bottom5),
            93 => Some(Self::Bottom6),
            94 => Some(Self::Bottom7),
            95 => Some(Self::Bottom8),
            84 => Some(Self::LayerA),
            85 => Some(Self::LayerB),
            _ => None,
        }
    }
}

/// Decoded hardware event from an X-Touch Mini in MC mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum XTouchEvent {
    /// Relative turn of encoder `0..8`; positive is clockwise, negative is counter-clockwise.
    EncoderTurn { index: u8, delta: i8 },
    /// Push switch on encoder `0..8`.
    EncoderPress { index: u8, pressed: bool },
    /// Any of the 16 grid buttons or Layer A / Layer B.
    Button { button: ButtonId, pressed: bool },
    /// 60mm fader normalized to `0.0..=1.0` (bottom = 0.0, top = 1.0).
    Fader { normalized: f32 },
}

/// Visual LED state of a button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LedState {
    #[default]
    Off,
    Blink,
    On,
}

impl LedState {
    /// Velocity byte sent with Note On (`0x90, note, velocity`) in MC mode.
    pub const fn velocity(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Blink => 1,
            Self::On => 127,
        }
    }
}

/// Visual style of an encoder's 11-step MC-mode LED ring.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RingStyle {
    /// Ring completely dark.
    #[default]
    Off,
    /// Single lit LED along the arc (1..=11).
    Single,
    /// Center-anchored bar (17..=27) — ideal for bipolar/centered sliders (`-100..+100`, Exposure, WB).
    Trim,
    /// Fill from left to current position (33..=43) — ideal for unipolar `0..100` sliders.
    Fan,
    /// Symmetric spread from center (49..=54).
    Spread,
}

/// Complete desired LED state for the entire X-Touch Mini surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XTouchLedFrame {
    /// Raw MC-mode CC values (`0..=127`) for encoder rings `0..8`.
    pub rings: [u8; ENCODER_COUNT],
    /// LED states for all 18 buttons in [`ButtonId::ALL`] order.
    pub buttons: [LedState; BUTTON_COUNT],
}

impl Default for XTouchLedFrame {
    fn default() -> Self {
        Self { rings: [0; ENCODER_COUNT], buttons: [LedState::Off; BUTTON_COUNT] }
    }
}

impl XTouchLedFrame {
    /// Set the LED state of a specific button.
    pub fn set_button(&mut self, button: ButtonId, state: LedState) {
        self.buttons[button.index()] = state;
    }

    /// Set the LED ring of encoder `index` (`0..8`) using normalized track position `0.0..=1.0`.
    pub fn set_ring(&mut self, index: usize, style: RingStyle, normalized: f64) {
        if let Some(slot) = self.rings.get_mut(index) {
            *slot = encode_ring_value(style, normalized);
        }
    }
}

/// True when a MIDI port name identifies a Behringer X-Touch Mini on macOS or Windows.
pub fn is_xtouch_mini_port(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("x-touch mini") || lower.contains("xtouch mini")
}

/// MIDI message switching the X-Touch Mini into (`true`) or out of (`false`) MC mode.
///
/// Uses Global Channel 11 (`0xBA`), CC 127 (`0x7F`), value `1` (MC) or `0` (Standard).
pub const fn mc_mode_message(enable: bool) -> [u8; 3] {
    [0xBA, 0x7F, if enable { 1 } else { 0 }]
}

/// MIDI messages switching the X-Touch Mini into (`true`) or out of (`false`) MC mode
/// across all 16 MIDI channels (starting with factory default Global Channel 11).
///
/// Units configured to a non-default Global Channel (e.g. Ch 1 instead of Ch 11) ignore
/// a single-channel `0xBA` message; CC 127 is unused by MCU LED rings/buttons, so
/// broadcasting across `0xB0..=0xBF` safely reaches any enabled Global Channel.
pub fn mc_mode_broadcast_messages(enable: bool) -> [[u8; 3]; 16] {
    let val = if enable { 1 } else { 0 };
    let mut out = [[0u8; 3]; 16];
    // Start with factory default Global Channel 11 (index 10), then channels 0..16 skipping 10.
    out[0] = [0xBA, 0x7F, val];
    let mut slot = 1usize;
    for ch in 0..16u8 {
        if ch == 10 {
            continue;
        }
        out[slot] = [0xB0 | ch, 0x7F, val];
        slot += 1;
    }
    out
}

/// Encode an encoder LED ring style + normalized `0.0..=1.0` position into the MC-mode CC byte.
pub fn encode_ring_value(style: RingStyle, normalized: f64) -> u8 {
    if !normalized.is_finite() {
        return 0;
    }
    let t = normalized.clamp(0.0, 1.0);
    match style {
        RingStyle::Off => 0,
        RingStyle::Single => 1 + (t * 10.0).round() as u8,
        RingStyle::Trim => 17 + (t * 10.0).round() as u8,
        RingStyle::Fan => 33 + (t * 10.0).round() as u8,
        RingStyle::Spread => 49 + (t * 5.0).round() as u8,
    }
}

/// MIDI message updating encoder `index` (`0..8`) LED ring with a pre-encoded CC value.
pub const fn ring_message(index: u8, value: u8) -> [u8; 3] {
    [0xB0, 0x30 + (index & 0x07), value & 0x7F]
}

/// MIDI message updating a button's LED state.
pub const fn button_led_message(button: ButtonId, state: LedState) -> [u8; 3] {
    [0x90, button.mc_note(), state.velocity()]
}

/// Decode a raw 3-byte MIDI message from an X-Touch Mini in MC mode.
///
/// Returns `None` for unrecognized, system, or truncated messages.
pub fn decode_mc_message(msg: &[u8]) -> Option<XTouchEvent> {
    if msg.len() < 3 {
        return None;
    }
    let status = msg[0];
    let d1 = msg[1] & 0x7F;
    let d2 = msg[2] & 0x7F;

    match status {
        // Channel 1 Control Change: encoders 1..=8 (CC 16..=23)
        0xB0 if (0x10..=0x17).contains(&d1) => {
            let delta = decode_mc_relative(d2)?;
            Some(XTouchEvent::EncoderTurn { index: d1 - 0x10, delta })
        }
        // Channel 1 Note On: encoder pushes (32..=39) and buttons
        0x90 => {
            let pressed = d2 > 0;
            if (0x20..=0x27).contains(&d1) {
                Some(XTouchEvent::EncoderPress { index: d1 - 0x20, pressed })
            } else {
                ButtonId::from_mc_note(d1).map(|button| XTouchEvent::Button { button, pressed })
            }
        }
        // Channel 1 Note Off (some firmware revisions send 0x80 on release)
        0x80 => {
            if (0x20..=0x27).contains(&d1) {
                Some(XTouchEvent::EncoderPress { index: d1 - 0x20, pressed: false })
            } else {
                ButtonId::from_mc_note(d1).map(|button| XTouchEvent::Button { button, pressed: false })
            }
        }
        // Channel 9 Pitch Bend: 60mm master fader (14-bit value)
        0xE8 => {
            let raw = (u16::from(d2) << 7) | u16::from(d1);
            let normalized = (f32::from(raw) / 16383.0).clamp(0.0, 1.0);
            Some(XTouchEvent::Fader { normalized })
        }
        _ => None,
    }
}

/// Decode Mackie Control relative V-Pot byte: `1..=63` → `+n`, `65..=127` → `-(n - 64)`.
fn decode_mc_relative(val: u8) -> Option<i8> {
    match val {
        1..=63 => Some(val as i8),
        65..=127 => Some(-((val - 64) as i8)),
        _ => None,
    }
}

/// Diff cache that emits only MIDI messages whose LED state actually changed.
#[derive(Clone, Debug, Default)]
pub struct LedDiffCache {
    last: Option<XTouchLedFrame>,
}

impl LedDiffCache {
    /// Reset cache so the next [`Self::diff`] sends the entire surface state.
    pub fn invalidate(&mut self) {
        self.last = None;
    }

    /// Produce the minimal sequence of 3-byte MIDI messages to transition hardware to `next`.
    pub fn diff(&mut self, next: &XTouchLedFrame) -> Vec<[u8; 3]> {
        let mut out = Vec::new();
        let prev = self.last;
        for (i, &val) in next.rings.iter().enumerate() {
            if prev.is_none_or(|p| p.rings[i] != val) {
                out.push(ring_message(i as u8, val));
            }
        }
        for button in ButtonId::ALL {
            let state = next.buttons[button.index()];
            if prev.is_none_or(|p| p.buttons[button.index()] != state) {
                out.push(button_led_message(button, state));
            }
        }
        self.last = Some(*next);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoder_relative_turns_decode_clockwise_and_counterclockwise() {
        assert_eq!(decode_mc_message(&[0xB0, 0x10, 0x01]), Some(XTouchEvent::EncoderTurn { index: 0, delta: 1 }));
        assert_eq!(decode_mc_message(&[0xB0, 0x17, 0x04]), Some(XTouchEvent::EncoderTurn { index: 7, delta: 4 }));
        assert_eq!(decode_mc_message(&[0xB0, 0x12, 0x41]), Some(XTouchEvent::EncoderTurn { index: 2, delta: -1 }));
        assert_eq!(decode_mc_message(&[0xB0, 0x13, 0x45]), Some(XTouchEvent::EncoderTurn { index: 3, delta: -5 }));
        assert_eq!(decode_mc_message(&[0xB0, 0x10, 0x00]), None);
        assert_eq!(decode_mc_message(&[0xB0, 0x10, 0x40]), None);
    }

    #[test]
    fn encoder_press_and_all_buttons_round_trip() {
        for idx in 0..8u8 {
            assert_eq!(decode_mc_message(&[0x90, 0x20 + idx, 0x7F]), Some(XTouchEvent::EncoderPress { index: idx, pressed: true }));
            assert_eq!(decode_mc_message(&[0x90, 0x20 + idx, 0x00]), Some(XTouchEvent::EncoderPress { index: idx, pressed: false }));
        }
        for button in ButtonId::ALL {
            let note = button.mc_note();
            assert_eq!(ButtonId::from_mc_note(note), Some(button));
            assert_eq!(decode_mc_message(&[0x90, note, 0x7F]), Some(XTouchEvent::Button { button, pressed: true }));
            assert_eq!(decode_mc_message(&[0x80, note, 0x00]), Some(XTouchEvent::Button { button, pressed: false }));
        }
    }

    #[test]
    fn fader_pitch_bend_normalizes_full_14_bit_range() {
        assert_eq!(decode_mc_message(&[0xE8, 0x00, 0x00]), Some(XTouchEvent::Fader { normalized: 0.0 }));
        assert_eq!(decode_mc_message(&[0xE8, 0x7F, 0x7F]), Some(XTouchEvent::Fader { normalized: 1.0 }));
        let Some(XTouchEvent::Fader { normalized }) = decode_mc_message(&[0xE8, 0x00, 0x40]) else {
            return;
        };
        assert!((normalized - 0.5).abs() < 0.01);
    }

    #[test]
    fn ring_encoding_respects_styles_and_bounds() {
        assert_eq!(encode_ring_value(RingStyle::Off, 0.5), 0);
        assert_eq!(encode_ring_value(RingStyle::Trim, 0.0), 17);
        assert_eq!(encode_ring_value(RingStyle::Trim, 0.5), 22);
        assert_eq!(encode_ring_value(RingStyle::Trim, 1.0), 27);
        assert_eq!(encode_ring_value(RingStyle::Fan, 0.0), 33);
        assert_eq!(encode_ring_value(RingStyle::Fan, 1.0), 43);
        assert_eq!(encode_ring_value(RingStyle::Trim, f64::NAN), 0);
    }

    #[test]
    fn diff_cache_only_emits_changed_leds() {
        let mut cache = LedDiffCache::default();
        let mut frame = XTouchLedFrame::default();
        frame.set_ring(0, RingStyle::Trim, 0.5);
        frame.set_button(ButtonId::Top1, LedState::On);

        let first = cache.diff(&frame);
        assert_eq!(first.len(), ENCODER_COUNT + BUTTON_COUNT);

        // Identical frame produces zero MIDI messages.
        assert!(cache.diff(&frame).is_empty());

        // Single change produces exactly one MIDI message.
        frame.set_button(ButtonId::Top5, LedState::On);
        let delta = cache.diff(&frame);
        assert_eq!(delta, vec![button_led_message(ButtonId::Top5, LedState::On)]);
    }

    #[test]
    fn mc_mode_broadcast_covers_all_channels_starting_with_default_ch11() {
        let msgs = mc_mode_broadcast_messages(true);
        assert_eq!(msgs[0], [0xBA, 0x7F, 0x01]);
        let mut seen = [false; 16];
        for [status, cc, val] in msgs {
            assert_eq!(status & 0xF0, 0xB0);
            assert_eq!(cc, 0x7F);
            assert_eq!(val, 0x01);
            seen[usize::from(status & 0x0F)] = true;
        }
        assert!(seen.iter().all(|&s| s));
    }

    #[test]
    fn port_name_matching_handles_macos_and_windows_variants() {
        assert!(is_xtouch_mini_port("X-TOUCH MINI"));
        assert!(is_xtouch_mini_port("X-TOUCH MINI 0"));
        assert!(is_xtouch_mini_port("Behringer X-Touch Mini"));
        assert!(!is_xtouch_mini_port("IAC Driver Bus 1"));
    }
}
