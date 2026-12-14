//! Interactive hardware probe for the Behringer X-Touch Mini.
//!
//! Run with: `cargo run -p lightcraft-ir-controller --example xtouch_probe`
//! Lists MIDI ports, connects to X-Touch Mini, enters MC mode, runs a brief LED sweep,
//! and prints live events for a few seconds.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

#[cfg(any(target_os = "macos", windows))]
fn main() {
    use std::time::{Duration, Instant};

    use lightcraft_ir_controller::midi::{MidiEvent, XTouchMidiHandle, list_midi_ports};
    use lightcraft_ir_controller::{ButtonId, LedState, RingStyle, XTouchLedFrame};

    let (ins, outs) = list_midi_ports();
    println!("MIDI inputs:  {ins:?}");
    println!("MIDI outputs: {outs:?}");

    let Some(mut handle) = XTouchMidiHandle::spawn(|| {}) else {
        eprintln!("failed to spawn MIDI worker");
        return;
    };

    let start = Instant::now();
    let mut connected = false;
    while start.elapsed() < Duration::from_secs(3) {
        for ev in handle.drain_events() {
            println!("event: {ev:?}");
            if matches!(ev, MidiEvent::Connected { .. }) {
                connected = true;
            }
        }
        if connected {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    if !connected {
        println!("X-Touch Mini not detected within 3 s.");
        return;
    }

    println!("Connected! Running quick LED ring & button sweep...");
    for step in 0..=10u8 {
        let mut frame = XTouchLedFrame::default();
        let pos = f64::from(step) / 10.0;
        for i in 0..8 {
            frame.set_ring(i, RingStyle::Trim, pos);
        }
        if let Some(&btn) = ButtonId::ALL.get(usize::from(step) % ButtonId::ALL.len()) {
            frame.set_button(btn, LedState::On);
        }
        handle.send_leds(frame);
        std::thread::sleep(Duration::from_millis(70));
    }

    // Leave Bank 1 + centered rings lit briefly, then clean up on drop.
    let mut ready = XTouchLedFrame::default();
    ready.set_button(ButtonId::Top1, LedState::On);
    for i in 0..8 {
        ready.set_ring(i, RingStyle::Trim, 0.5);
    }
    handle.send_leds(ready);
    std::thread::sleep(Duration::from_millis(300));
    handle.shutdown();
    println!("Probe complete (all LEDs cleared).");
}

#[cfg(not(any(target_os = "macos", windows)))]
fn main() {
    println!("xtouch_probe is only supported on macOS and Windows.");
}
