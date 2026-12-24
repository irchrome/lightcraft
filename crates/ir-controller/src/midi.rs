//! Native USB MIDI transport (`midir`: CoreMIDI on macOS, WinMM on Windows).
//!
//! Runs a lightweight background worker thread that:
//! - Discovers and auto-connects to the Behringer X-Touch Mini (with hot-plug and hot-unplug).
//! - Automatically switches the device into Mackie Control (MC) mode (`BA 7F 01`).
//! - Forwards decoded [`XTouchEvent`]s over an `mpsc` channel and wakes the UI thread immediately.
//! - Applies outgoing [`XTouchLedFrame`] updates via [`LedDiffCache`] so only changed LEDs hit the wire.
//! - Turns off all LEDs cleanly on shutdown.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

use crate::xtouch::{LedDiffCache, XTouchEvent, XTouchLedFrame, decode_mc_message, is_xtouch_mini_port, mc_mode_broadcast_messages};

/// How often to scan for a newly plugged-in (or unplugged) X-Touch Mini.
const SCAN_INTERVAL: Duration = Duration::from_millis(1200);
/// Worker tick cadence while connected.
const WORKER_POLL: Duration = Duration::from_millis(16);

/// High-level events delivered from the MIDI worker to the UI thread.
#[derive(Clone, Debug, PartialEq)]
pub enum MidiEvent {
    /// Connected to a matching MIDI device (port name included).
    Connected { port_name: String },
    /// Previously connected device disappeared or failed I/O.
    Disconnected,
    /// Received repeated non-MC MIDI packets (likely Standard mode with Global Channel off).
    StandardModeDetected,
    /// Decoded X-Touch Mini hardware input.
    Input(XTouchEvent),
}

enum WorkerCommand {
    SetLeds(XTouchLedFrame),
    Shutdown,
}

/// Handle to the background X-Touch Mini MIDI worker.
pub struct XTouchMidiHandle {
    rx: Receiver<MidiEvent>,
    cmd_tx: Sender<WorkerCommand>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl XTouchMidiHandle {
    /// Spawn the background MIDI auto-connect worker.
    ///
    /// `wake` is called whenever a new [`MidiEvent`] is queued (e.g. `ctx.request_repaint()`).
    pub fn spawn(wake: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        let (event_tx, event_rx) = mpsc::channel();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop);
        let wake = Arc::new(wake);

        let worker = thread::Builder::new().name("lc-xtouch-midi".into()).spawn(move || worker_loop(event_tx, cmd_rx, stop_worker, wake)).ok()?;

        Some(Self { rx: event_rx, cmd_tx, stop, worker: Some(worker) })
    }

    /// Drain all pending events without blocking.
    pub fn drain_events(&self) -> Vec<MidiEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
        out
    }

    /// Push the latest desired LED surface state to the device.
    pub fn send_leds(&self, frame: XTouchLedFrame) {
        let _ = self.cmd_tx.send(WorkerCommand::SetLeds(frame));
    }

    /// Cleanly shut down the worker thread and blank all LEDs.
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.cmd_tx.send(WorkerCommand::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for XTouchMidiHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// List all MIDI input and output port names currently visible to the OS.
pub fn list_midi_ports() -> (Vec<String>, Vec<String>) {
    let ins = MidiInput::new("lc-midi-scan-in").map(|m| m.ports().iter().filter_map(|p| m.port_name(p).ok()).collect()).unwrap_or_default();
    let outs = MidiOutput::new("lc-midi-scan-out").map(|m| m.ports().iter().filter_map(|p| m.port_name(p).ok()).collect()).unwrap_or_default();
    (ins, outs)
}

struct ActiveConnection {
    port_name: String,
    out_port_name: String,
    _in_conn: MidiInputConnection<()>,
    out_conn: MidiOutputConnection,
}

impl ActiveConnection {
    fn send_bytes(&mut self, bytes: &[u8]) -> bool {
        self.out_conn.send(bytes).is_ok()
    }

    fn clear_leds(&mut self) {
        let mut cache = LedDiffCache::default();
        for msg in cache.diff(&XTouchLedFrame::default()) {
            let _ = self.out_conn.send(&msg);
        }
    }
}

fn try_connect(event_tx: &Sender<MidiEvent>, wake: &Arc<dyn Fn() + Send + Sync>) -> Option<ActiveConnection> {
    let mut midi_in = MidiInput::new("LightCraft IR X-Touch In").ok()?;
    midi_in.ignore(Ignore::SysexAndTime);
    let in_ports = midi_in.ports();
    let (in_port, port_name) = in_ports.iter().find_map(|p| {
        let name = midi_in.port_name(p).ok()?;
        is_xtouch_mini_port(&name).then_some((p.clone(), name))
    })?;

    let midi_out = MidiOutput::new("LightCraft IR X-Touch Out").ok()?;
    let out_ports = midi_out.ports();
    let (out_port, out_port_name) = out_ports.iter().find_map(|p| {
        let name = midi_out.port_name(p).ok()?;
        is_xtouch_mini_port(&name).then_some((p.clone(), name))
    })?;

    let mut out_conn = match midi_out.connect(&out_port, "lc-xtouch-out") {
        Ok(c) => c,
        Err(e) => {
            log::debug!("ir-controller: could not open MIDI output `{out_port_name}`: {e}");
            return None;
        }
    };
    // Switch the X-Touch Mini into Mackie Control mode across all Global Channels (starting with Ch 11).
    for msg in mc_mode_broadcast_messages(true) {
        if let Err(e) = out_conn.send(&msg) {
            log::warn!("ir-controller: failed to send MC mode switch {msg:02X?}: {e}");
            break;
        }
    }
    thread::sleep(Duration::from_millis(30));

    let tx_cb = event_tx.clone();
    let wake_cb = Arc::clone(wake);
    let non_mc_streak = AtomicU8::new(0);
    let warned_standard = AtomicBool::new(false);
    let in_conn = match midi_in.connect(
        &in_port,
        "lc-xtouch-in",
        move |_ts, msg, ()| {
            if let Some(ev) = decode_mc_message(msg) {
                non_mc_streak.store(0, Ordering::Relaxed);
                if tx_cb.send(MidiEvent::Input(ev)).is_ok() {
                    wake_cb();
                }
            } else if msg.first().is_some_and(|&s| (0x80..0xF0).contains(&s)) {
                let count = non_mc_streak.fetch_add(1, Ordering::Relaxed).saturating_add(1);
                if count >= 3 && !warned_standard.swap(true, Ordering::Relaxed) {
                    log::warn!(
                        "ir-controller: received non-MC MIDI message {msg:02X?}; unit may be in Standard mode (hold MC while reconnecting USB)"
                    );
                    if tx_cb.send(MidiEvent::StandardModeDetected).is_ok() {
                        wake_cb();
                    }
                }
            }
        },
        (),
    ) {
        Ok(c) => c,
        Err(e) => {
            log::debug!("ir-controller: could not open MIDI input `{port_name}`: {e}");
            return None;
        }
    };

    log::info!("ir-controller: connected to in=`{port_name}` out=`{out_port_name}` (MC mode enabled)");
    Some(ActiveConnection { port_name, out_port_name, _in_conn: in_conn, out_conn })
}

fn port_still_present(target_name: &str) -> bool {
    let Ok(midi_out) = MidiOutput::new("lc-midi-health") else {
        return true;
    };
    midi_out.ports().iter().any(|p| midi_out.port_name(p).ok().is_some_and(|n| n == target_name))
}

fn worker_loop(event_tx: Sender<MidiEvent>, cmd_rx: Receiver<WorkerCommand>, stop: Arc<AtomicBool>, wake: Arc<dyn Fn() + Send + Sync>) {
    let mut active: Option<ActiveConnection> = None;
    let mut led_cache = LedDiffCache::default();
    let mut latest_frame = XTouchLedFrame::default();
    let mut last_scan = Instant::now().checked_sub(SCAN_INTERVAL).unwrap_or_else(Instant::now);

    while !stop.load(Ordering::Relaxed) {
        // 1. Drain commands from the UI thread (coalescing LED updates to the freshest frame).
        let mut leds_dirty = false;
        loop {
            match cmd_rx.try_recv() {
                Ok(WorkerCommand::SetLeds(frame)) => {
                    latest_frame = frame;
                    leds_dirty = true;
                }
                Ok(WorkerCommand::Shutdown) | Err(TryRecvError::Disconnected) => {
                    stop.store(true, Ordering::SeqCst);
                    break;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }

        // 2. Periodic connect / hot-unplug check.
        if last_scan.elapsed() >= SCAN_INTERVAL {
            last_scan = Instant::now();
            if let Some(conn) = active.as_ref() {
                if !port_still_present(&conn.out_port_name) {
                    log::info!("ir-controller: `{}` disconnected", conn.port_name);
                    active = None;
                    led_cache.invalidate();
                    let _ = event_tx.send(MidiEvent::Disconnected);
                    wake();
                }
            } else if let Some(conn) = try_connect(&event_tx, &wake) {
                let name = conn.port_name.clone();
                active = Some(conn);
                led_cache.invalidate();
                leds_dirty = true;
                let _ = event_tx.send(MidiEvent::Connected { port_name: name });
                wake();
            }
        }

        // 3. Flush LED diff if connected and dirty.
        if leds_dirty && let Some(conn) = active.as_mut() {
            let mut failed = false;
            for msg in led_cache.diff(&latest_frame) {
                if !conn.send_bytes(&msg) {
                    failed = true;
                    break;
                }
            }
            if failed {
                log::warn!("ir-controller: MIDI send failed; dropping connection");
                active = None;
                led_cache.invalidate();
                let _ = event_tx.send(MidiEvent::Disconnected);
                wake();
            }
        }

        thread::sleep(WORKER_POLL);
    }

    if let Some(mut conn) = active {
        conn.clear_leds();
    }
}
