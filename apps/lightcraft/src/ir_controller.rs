//! Desktop host integration for hardware MIDI controllers (`lightcraft-ir-controller`).
//!
//! Bridges the Behringer X-Touch Mini (MC mode) directly into [`LightcraftApp`]:
//! - Drives every edit and view toggle through registered commands (`app.run`).
//! - Coalesces rapid encoder ticks per frame and groups continuous turns into a single
//!   Undo step via `develop.beginInteraction` / `develop.endInteraction`.
//! - Syncs all 8 LED rings (using `ControlSpec::position`) and 18 button LEDs to the
//!   active photo's live develop settings and UI toggle states.
//! - Loads optional user overrides from `<settings_dir>/xtouch-mini.json`.

#[cfg(any(target_os = "macos", windows))]
mod native {
    use std::time::{Duration, Instant};

    use lightcraft_engine::catalog::Flag;
    use lightcraft_engine::develop::{DevelopSettings, LocalAdjustments, controls};
    use lightcraft_engine::pipeline::local::{active_channel_permutation, ir_wb_from_display, ir_wb_to_display};
    use lightcraft_ir_controller::midi::{MidiEvent, XTouchMidiHandle};
    use lightcraft_ir_controller::{
        ButtonAction, ButtonId, ControllerProfile, FaderAction, LedState, RingStyle, XTouchEvent, XTouchLedFrame, ring_for_control,
    };
    use lightcraft_ui_egui::LightcraftApp;
    use lightcraft_ui_egui::state::{BeforeAfter, RightPanel, ViewMode, Zoom};
    use serde_json::json;

    /// End an active knob-turn interaction after this much quiet time so it commits as one Undo step.
    const INTERACTION_IDLE: Duration = Duration::from_millis(600);
    /// Minimum normalized fader delta required to act (suppresses analog potentiometer jitter).
    const FADER_DEADBAND: f32 = 0.008;

    /// Local mask adjustment binding used automatically on Banks 1–2 while the Masking panel is open.
    #[derive(Clone, Copy)]
    struct MaskSlot {
        key: &'static str,
        label: &'static str,
        min: f64,
        max: f64,
        default: f64,
        step: f64,
        fine_step: f64,
        decimals: usize,
        ring: RingStyle,
    }

    impl MaskSlot {
        const fn centered(key: &'static str, label: &'static str) -> Self {
            Self { key, label, min: -100.0, max: 100.0, default: 0.0, step: 2.0, fine_step: 1.0, decimals: 0, ring: RingStyle::Trim }
        }

        fn read(self, a: &LocalAdjustments) -> f64 {
            match self.key {
                "exposure" => a.exposure,
                "contrast" => a.contrast,
                "highlights" => a.highlights,
                "shadows" => a.shadows,
                "whites" => a.whites,
                "blacks" => a.blacks,
                "temp" => a.temp,
                "tint" => a.tint,
                "texture" => a.texture,
                "clarity" => a.clarity,
                "dehaze" => a.dehaze,
                "amount" => a.amount,
                "saturation" => a.saturation,
                "hue" => a.hue,
                _ => self.default,
            }
        }

        fn compute_delta(self, ticks: i8, fine: bool) -> f64 {
            let base = if fine { self.fine_step } else { self.step };
            let mag = f64::from(ticks.unsigned_abs());
            let accel = if fine || mag <= 1.0 { mag } else { mag * (1.0 + 0.35 * (mag - 1.0)) };
            let sign = if ticks < 0 { -1.0 } else { 1.0 };
            sign * base * accel
        }

        fn position(self, val: f64) -> f64 {
            let span = self.max - self.min;
            if span <= 0.0 { 0.5 } else { ((val - self.min) / span).clamp(0.0, 1.0) }
        }

        fn format(self, val: f64) -> String {
            let v = if val.abs() < 1e-6 { 0.0 } else { val };
            if self.min >= 0.0 { format!("{:.*}", self.decimals, v) } else { format!("{:+.*}", self.decimals, v) }
        }
    }

    const MASK_BANKS: [[MaskSlot; 8]; 2] = [
        // Bank 1 (Mask): Light & WB
        [
            MaskSlot {
                key: "exposure",
                label: "Exposure",
                min: -4.0,
                max: 4.0,
                default: 0.0,
                step: 0.05,
                fine_step: 0.01,
                decimals: 2,
                ring: RingStyle::Trim,
            },
            MaskSlot::centered("contrast", "Contrast"),
            MaskSlot::centered("highlights", "Highlights"),
            MaskSlot::centered("shadows", "Shadows"),
            MaskSlot::centered("whites", "Whites"),
            MaskSlot::centered("blacks", "Blacks"),
            MaskSlot::centered("temp", "Temp"),
            MaskSlot::centered("tint", "Tint"),
        ],
        // Bank 2 (Mask): Effects & Color
        [
            MaskSlot::centered("texture", "Texture"),
            MaskSlot::centered("clarity", "Clarity"),
            MaskSlot::centered("dehaze", "Dehaze"),
            MaskSlot {
                key: "amount",
                label: "Amount",
                min: 0.0,
                max: 200.0,
                default: 100.0,
                step: 2.0,
                fine_step: 1.0,
                decimals: 0,
                ring: RingStyle::Fan,
            },
            MaskSlot::centered("saturation", "Saturation"),
            MaskSlot { ring: RingStyle::Single, ..MaskSlot::centered("hue", "Hue") },
            MaskSlot::centered("temp", "Temp"),
            MaskSlot::centered("tint", "Tint"),
        ],
    ];

    /// Live controller host owned by the desktop `App`.
    pub struct IrControllerHost {
        handle: XTouchMidiHandle,
        state: ControllerState,
    }

    pub(super) struct ControllerState {
        profile: ControllerProfile,
        connected: bool,
        active_bank: usize,
        fine_mode: bool,
        active_interaction: Option<ActiveInteraction>,
        last_fader: Option<f32>,
        fader_picked_up: bool,
    }

    struct ActiveInteraction {
        control: String,
        last_tick: Instant,
    }

    impl IrControllerHost {
        /// Start the MIDI auto-connect worker unless `LIGHTCRAFT_NO_CONTROLLER=1` is set.
        pub fn start(ctx: &egui::Context) -> Option<Self> {
            if std::env::var_os("LIGHTCRAFT_NO_CONTROLLER").is_some_and(|v| v == "1") {
                return None;
            }
            let profile_path = lightcraft_engine::config::config_dir().map(|d| d.join("xtouch-mini.json"));
            let (profile, source) = ControllerProfile::load_or_default(profile_path.as_deref());
            log::info!("ir-controller: loaded profile ({source:?}, {} banks)", profile.banks.len());

            let ctx_wake = ctx.clone();
            let handle = XTouchMidiHandle::spawn(move || ctx_wake.request_repaint())?;
            Some(Self { handle, state: ControllerState::new(profile) })
        }

        /// Process pending MIDI events and sync LED feedback to the current app state.
        pub fn tick(&mut self, app: &mut LightcraftApp, ctx: &egui::Context) {
            let events = self.handle.drain_events();
            if !events.is_empty() {
                self.state.handle_events(app, ctx, events);
            }
            self.state.tick_interaction_timeout(app, ctx);
            if self.state.connected {
                let frame = self.state.build_led_frame(app);
                self.handle.send_leds(frame);
            }
        }

        /// Cleanly end any open interaction and blank hardware LEDs on app quit.
        pub fn shutdown(&mut self, app: &mut LightcraftApp) {
            self.state.finish_interaction(app);
            self.handle.shutdown();
        }
    }

    impl ControllerState {
        pub(super) fn new(profile: ControllerProfile) -> Self {
            Self { profile, connected: false, active_bank: 0, fine_mode: false, active_interaction: None, last_fader: None, fader_picked_up: false }
        }

        pub(super) fn tick_interaction_timeout(&mut self, app: &mut LightcraftApp, ctx: &egui::Context) {
            if let Some(inter) = self.active_interaction.as_ref() {
                if inter.last_tick.elapsed() >= INTERACTION_IDLE {
                    self.finish_interaction(app);
                } else {
                    ctx.request_repaint_after(Duration::from_millis(120));
                }
            }
        }

        pub(super) fn handle_events(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, events: Vec<MidiEvent>) {
            // Coalesce multiple ticks of the same encoder within a single frame.
            let mut encoder_deltas = [0i16; 8];
            let mut pending_fader: Option<f32> = None;

            for ev in events {
                match ev {
                    MidiEvent::Connected { port_name } => {
                        self.connected = true;
                        self.last_fader = None;
                        self.fader_picked_up = false;
                        let bank_name = self.current_bank_name();
                        app.toast(ctx, format!("{port_name} connected — {bank_name}"));
                    }
                    MidiEvent::Disconnected => {
                        self.connected = false;
                        self.finish_interaction(app);
                        app.toast(ctx, "X-Touch Mini disconnected");
                    }
                    MidiEvent::StandardModeDetected => {
                        app.toast_for(ctx, "X-Touch Mini is in Standard mode — hold MC while reconnecting USB", 6.0);
                    }
                    MidiEvent::Input(XTouchEvent::EncoderTurn { index, delta }) => {
                        if let Some(acc) = encoder_deltas.get_mut(usize::from(index)) {
                            *acc = acc.saturating_add(i16::from(delta));
                        }
                    }
                    MidiEvent::Input(XTouchEvent::EncoderPress { index, pressed: true }) => {
                        self.flush_encoder_deltas(app, ctx, &mut encoder_deltas);
                        self.reset_encoder(app, ctx, usize::from(index));
                    }
                    MidiEvent::Input(XTouchEvent::EncoderPress { pressed: false, .. }) => {}
                    MidiEvent::Input(XTouchEvent::Button { button, pressed: true }) => {
                        self.flush_encoder_deltas(app, ctx, &mut encoder_deltas);
                        self.handle_button(app, ctx, button);
                    }
                    MidiEvent::Input(XTouchEvent::Button { pressed: false, .. }) => {}
                    MidiEvent::Input(XTouchEvent::Fader { normalized }) => {
                        pending_fader = Some(normalized);
                    }
                }
            }

            self.flush_encoder_deltas(app, ctx, &mut encoder_deltas);
            if let Some(norm) = pending_fader {
                self.handle_fader(app, norm);
            }
        }

        fn flush_encoder_deltas(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, deltas: &mut [i16; 8]) {
            for (idx, acc) in deltas.iter_mut().enumerate() {
                let ticks = *acc;
                *acc = 0;
                if ticks != 0 {
                    let clamped = ticks.clamp(i16::from(i8::MIN), i16::from(i8::MAX)) as i8;
                    self.apply_encoder_turn(app, ctx, idx, clamped);
                }
            }
        }

        fn apply_encoder_turn(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, index: usize, ticks: i8) {
            if app.session.active().is_none() {
                return;
            }
            if app.ui.right == RightPanel::Masking {
                self.apply_mask_encoder_turn(app, ctx, index, ticks);
                return;
            }
            let Some(slot) = self.profile.banks.get(self.active_bank).and_then(|b| b.encoders.get(index)).cloned() else {
                return;
            };
            let Some(spec) = controls::find(&slot.control) else {
                return;
            };

            let need_begin = self.active_interaction.as_ref().is_none_or(|i| i.control != slot.control);
            if need_begin {
                self.finish_interaction(app);
                let _ = app.run("develop.beginInteraction", json!({"label": slot.display_label(Some(spec))}));
            }

            let delta = slot.compute_delta(ticks, self.fine_mode, spec);
            let res = apply_projected_ir_wb_delta(app, &slot.control, spec, delta)
                .unwrap_or_else(|| app.run("develop.adjust", json!({"control": slot.control, "delta": delta})));
            if res.is_ok() {
                self.active_interaction = Some(ActiveInteraction { control: slot.control.clone(), last_tick: Instant::now() });
                if let Some(val) = active_control_value(app, &slot.control) {
                    let label = slot.display_label(Some(spec));
                    let suffix = if self.fine_mode { " [Fine]" } else { "" };
                    app.toast_for(ctx, format!("{label}: {}{suffix}", spec.format(val)), 0.9);
                }
            }
        }

        fn apply_mask_encoder_turn(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, index: usize, ticks: i8) {
            let Some(slot) = MASK_BANKS.get(self.active_bank).and_then(|b| b.get(index)).copied() else {
                app.toast_for(ctx, "Masking active — switch to Bank 1 or 2 (or close Masking)", 1.3);
                return;
            };
            let Some(adjust) = active_mask_adjust(app) else {
                app.toast_for(ctx, "Select or create a mask", 1.1);
                return;
            };
            let key = format!("mask.{}", slot.key);
            let need_begin = self.active_interaction.as_ref().is_none_or(|i| i.control != key);
            if need_begin {
                self.finish_interaction(app);
                let _ = app.run("develop.beginInteraction", json!({"label": format!("Mask {}", slot.label)}));
            }
            let next = (slot.read(&adjust) + slot.compute_delta(ticks, self.fine_mode)).clamp(slot.min, slot.max);
            if app.run("mask.adjust", json!({"values": {slot.key: next}})).is_ok() {
                self.active_interaction = Some(ActiveInteraction { control: key, last_tick: Instant::now() });
                let suffix = if self.fine_mode { " [Fine]" } else { "" };
                app.toast_for(ctx, format!("Mask {}: {}{suffix}", slot.label, slot.format(next)), 0.9);
            }
        }

        fn reset_encoder(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, index: usize) {
            if app.session.active().is_none() {
                return;
            }
            if app.ui.right == RightPanel::Masking {
                self.reset_mask_encoder(app, ctx, index);
                return;
            }
            let Some(slot) = self.profile.banks.get(self.active_bank).and_then(|b| b.encoders.get(index)).cloned() else {
                return;
            };
            let Some(spec) = controls::find(&slot.control) else {
                return;
            };
            self.finish_interaction(app);
            let res = reset_projected_ir_wb(app, &slot.control, spec.default)
                .unwrap_or_else(|| app.run("develop.set", json!({"control": slot.control, "value": spec.default})));
            if res.is_ok() {
                let label = slot.display_label(Some(spec));
                app.toast_for(ctx, format!("Reset {label}: {}", spec.format(spec.default)), 1.0);
            }
        }

        fn reset_mask_encoder(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, index: usize) {
            let Some(slot) = MASK_BANKS.get(self.active_bank).and_then(|b| b.get(index)).copied() else {
                app.toast_for(ctx, "Masking active — switch to Bank 1 or 2 (or close Masking)", 1.3);
                return;
            };
            if active_mask_adjust(app).is_none() {
                app.toast_for(ctx, "Select or create a mask", 1.1);
                return;
            }
            self.finish_interaction(app);
            if app.run("mask.adjust", json!({"values": {slot.key: slot.default}})).is_ok() {
                app.toast_for(ctx, format!("Reset Mask {}: {}", slot.label, slot.format(slot.default)), 1.0);
            }
        }

        fn handle_button(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, button: ButtonId) {
            let Some(action) = self.profile.button_action(button).cloned() else {
                return;
            };
            self.finish_interaction(app);

            match action {
                ButtonAction::SelectBank { index } => {
                    if index < self.profile.banks.len() {
                        self.active_bank = index;
                        self.fader_picked_up = false;
                        let msg = if app.ui.right == RightPanel::Masking {
                            match index {
                                0 => "Bank 1 (Mask): Light & WB".into(),
                                1 => "Bank 2 (Mask): Effects & Color".into(),
                                _ => format!("Bank {} (close Masking for global edits)", index + 1),
                            }
                        } else {
                            let name = self.current_bank_name();
                            format!("Bank {}: {name}", index + 1)
                        };
                        app.toast_for(ctx, msg, 1.1);
                    }
                }
                ButtonAction::ToggleFine => {
                    self.fine_mode = !self.fine_mode;
                    let msg = if self.fine_mode { "X-Touch: Fine mode ON" } else { "X-Touch: Normal mode" };
                    app.toast_for(ctx, msg, 1.0);
                }
                ButtonAction::ToggleDetailGrid => {
                    let cmd = if app.ui.view == ViewMode::Detail { "view.gridToggle" } else { "view.detail" };
                    let _ = app.run(cmd, json!({}));
                }
                ButtonAction::Command { id, params } => {
                    if let Err(e) = app.run(&id, params) {
                        log::debug!("ir-controller: command `{id}` refused: {e}");
                    }
                }
                ButtonAction::TogglePick => {
                    let current = active_flag(app);
                    let next = if current == Flag::Pick { "none" } else { "pick" };
                    let _ = app.run("photo.flag", json!({"flag": next}));
                }
                ButtonAction::ToggleReject => {
                    let current = active_flag(app);
                    let next = if current == Flag::Reject { "none" } else { "reject" };
                    let _ = app.run("photo.flag", json!({"flag": next}));
                }
                ButtonAction::CycleRating => {
                    let next = (active_rating(app) + 1) % 6;
                    let _ = app.run("photo.rate", json!({"rating": next}));
                }
                ButtonAction::ToggleWbPicker => {
                    if app.ui.tool == "wbPicker" {
                        if app.run("tool.none", json!({})).is_ok() {
                            app.toast_for(ctx, "WB Picker OFF", 0.9);
                        }
                    } else if app.run("tool.wbPicker", json!({})).is_ok() {
                        app.toast_for(ctx, "WB Picker ON", 0.9);
                    }
                }
            }
        }

        fn handle_fader(&mut self, app: &mut LightcraftApp, normalized: f32) {
            if let Some(prev) = self.last_fader
                && (normalized - prev).abs() < FADER_DEADBAND
            {
                return;
            }
            self.last_fader = Some(normalized);

            match &self.profile.fader {
                FaderAction::Disabled => {}
                FaderAction::Zoom => {
                    if app.session.active().is_none() || app.ui.view != ViewMode::Detail {
                        return;
                    }
                    let zoom = if normalized <= 0.03 {
                        json!("fit")
                    } else {
                        // Exponential curve: 50% at bottom-above-fit up to 400% at top.
                        let t = f64::from(((normalized - 0.03) / 0.97).clamp(0.0, 1.0));
                        let pct = (50.0 * (8.0_f64).powf(t)).round();
                        json!({"percent": pct})
                    };
                    let _ = app.run("view.navigate", json!({"zoom": zoom}));
                }
                FaderAction::Control { control } => {
                    let control = control.clone();
                    let Some(spec) = controls::find(&control) else { return };
                    let Some(current) = active_control_value(app, &control) else { return };
                    let current_pos = spec.position(current) as f32;
                    if !self.fader_picked_up {
                        if (normalized - current_pos).abs() > 0.06 {
                            return;
                        }
                        self.fader_picked_up = true;
                    }
                    let target = spec.min + (spec.max - spec.min) * f64::from(normalized);
                    let _ = app.run("develop.set", json!({"control": control, "value": target}));
                }
            }
        }

        pub(super) fn finish_interaction(&mut self, app: &mut LightcraftApp) {
            if self.active_interaction.take().is_some() {
                let _ = app.run("develop.endInteraction", json!({}));
            }
        }

        fn current_bank_name(&self) -> String {
            self.profile.banks.get(self.active_bank).map_or_else(|| "Bank".into(), |b| b.name.clone())
        }

        pub(super) fn build_led_frame(&self, app: &LightcraftApp) -> XTouchLedFrame {
            let mut frame = XTouchLedFrame::default();
            let active_dev = app.session.active().and_then(|id| app.session.develop_of(id));

            if app.ui.right == RightPanel::Masking {
                if let (Some(adjust), Some(bank)) = (active_mask_adjust(app), MASK_BANKS.get(self.active_bank)) {
                    for (idx, slot) in bank.iter().enumerate() {
                        let val = slot.read(&adjust);
                        frame.set_ring(idx, slot.ring, slot.position(val));
                    }
                }
            } else if let (Some(dev), Some(bank)) = (active_dev.as_deref(), self.profile.banks.get(self.active_bank)) {
                for (idx, slot) in bank.encoders.iter().enumerate() {
                    if let Some(spec) = controls::find(&slot.control) {
                        let val = display_control_value(dev, &slot.control).unwrap_or(spec.default);
                        let (style, pos) = ring_for_control(spec, val);
                        frame.set_ring(idx, style, pos);
                    }
                }
            }

            for &(button, ref action) in &self.profile.buttons {
                let state = match action {
                    ButtonAction::SelectBank { index } => bool_led(*index == self.active_bank),
                    ButtonAction::ToggleFine => bool_led(self.fine_mode),
                    ButtonAction::ToggleDetailGrid => bool_led(app.ui.view == ViewMode::Detail),
                    ButtonAction::TogglePick => bool_led(active_flag(app) == Flag::Pick),
                    ButtonAction::ToggleReject => bool_led(active_flag(app) == Flag::Reject),
                    ButtonAction::CycleRating => bool_led(active_rating(app) > 0),
                    ButtonAction::ToggleWbPicker => bool_led(app.ui.tool == "wbPicker"),
                    ButtonAction::Command { id, .. } => command_led(app, active_dev.as_deref(), id),
                };
                frame.set_button(button, state);
            }

            // Blink bank indicator subtly if no photo is active.
            if active_dev.is_none()
                && let Some((btn, _)) =
                    self.profile.buttons.iter().find(|(_, a)| matches!(a, ButtonAction::SelectBank { index } if *index == self.active_bank))
            {
                frame.set_button(*btn, LedState::Blink);
            }

            // Keep rings off when no active photo exists.
            if active_dev.is_none() {
                for idx in 0..8 {
                    frame.set_ring(idx, RingStyle::Off, 0.0);
                }
            }

            frame
        }
    }

    fn bool_led(on: bool) -> LedState {
        if on { LedState::On } else { LedState::Off }
    }

    fn command_led(app: &LightcraftApp, dev: Option<&lightcraft_engine::develop::DevelopSettings>, id: &str) -> LedState {
        match id {
            "panel.crop" => bool_led(app.ui.right == RightPanel::Crop),
            "panel.masking" => bool_led(app.ui.right == RightPanel::Masking),
            "develop.mixerSwapRBsRGB" => {
                let active = dev.is_some_and(|d| d.ir_mix.as_ref().is_some_and(|m| m.mix == "swapRB"));
                bool_led(active)
            }
            "view.showOriginal" => bool_led(app.ui.before_after == BeforeAfter::Original),
            "view.beforeAfter" => bool_led(app.ui.before_after == BeforeAfter::SideBySide),
            "view.beforeAfterSplit" => bool_led(app.ui.before_after == BeforeAfter::Split),
            "view.clipping" => bool_led(app.ui.show_clipping),
            "view.zoomToggle" => bool_led(!matches!(app.ui.zoom, Zoom::Fit)),
            "tool.wbPicker" => bool_led(app.ui.tool == "wbPicker"),
            _ => LedState::Off,
        }
    }

    fn active_mask_adjust(app: &LightcraftApp) -> Option<LocalAdjustments> {
        let mask_id = app.session.active_mask?;
        let photo_id = app.session.active()?;
        let dev = app.session.develop_of(photo_id)?;
        dev.masks.iter().find(|m| m.id == mask_id).map(|m| m.adjust)
    }

    fn display_control_value(dev: &DevelopSettings, control: &str) -> Option<f64> {
        if control == "wb.irTemp" || control == "wb.irTint" {
            let perm = active_channel_permutation(dev);
            if perm != [0, 1, 2] {
                let (disp_t, disp_ti) = ir_wb_to_display(dev.wb.ir_temp, dev.wb.ir_tint, perm);
                return Some(if control == "wb.irTemp" { disp_t } else { disp_ti });
            }
        }
        controls::get(dev, control)
    }

    fn apply_projected_ir_wb_delta(
        app: &mut LightcraftApp,
        control: &str,
        spec: &controls::ControlSpec,
        delta: f64,
    ) -> Option<Result<serde_json::Value, String>> {
        if control != "wb.irTemp" && control != "wb.irTint" {
            return None;
        }
        let id = app.session.active()?;
        let dev = app.session.develop_of(id)?;
        let perm = active_channel_permutation(&dev);
        if perm == [0, 1, 2] {
            return None;
        }
        let (disp_t, disp_ti) = ir_wb_to_display(dev.wb.ir_temp, dev.wb.ir_tint, perm);
        let (next_t, next_ti) = if control == "wb.irTemp" {
            ((disp_t + delta).clamp(spec.min, spec.max), disp_ti)
        } else {
            (disp_t, (disp_ti + delta).clamp(spec.min, spec.max))
        };
        let (ir_t, ir_ti) = ir_wb_from_display(next_t, next_ti, perm);
        Some(app.run("develop.set", json!({"values": {"wb.irTemp": ir_t, "wb.irTint": ir_ti}})))
    }

    fn reset_projected_ir_wb(app: &mut LightcraftApp, control: &str, default_val: f64) -> Option<Result<serde_json::Value, String>> {
        if control != "wb.irTemp" && control != "wb.irTint" {
            return None;
        }
        let id = app.session.active()?;
        let dev = app.session.develop_of(id)?;
        let perm = active_channel_permutation(&dev);
        if perm == [0, 1, 2] {
            return None;
        }
        let (disp_t, disp_ti) = ir_wb_to_display(dev.wb.ir_temp, dev.wb.ir_tint, perm);
        let (next_t, next_ti) = if control == "wb.irTemp" { (default_val, disp_ti) } else { (disp_t, default_val) };
        let (ir_t, ir_ti) = ir_wb_from_display(next_t, next_ti, perm);
        Some(app.run("develop.set", json!({"values": {"wb.irTemp": ir_t, "wb.irTint": ir_ti}})))
    }

    fn active_control_value(app: &LightcraftApp, control: &str) -> Option<f64> {
        let id = app.session.active()?;
        let dev = app.session.develop_of(id)?;
        display_control_value(&dev, control)
    }

    fn active_flag(app: &LightcraftApp) -> Flag {
        app.session.active().and_then(|id| app.session.catalog.photo(id)).map_or(Flag::None, |p| p.flag)
    }

    fn active_rating(app: &LightcraftApp) -> u8 {
        app.session.active().and_then(|id| app.session.catalog.photo(id)).map_or(0, |p| p.rating)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use lightcraft_engine::Session;
        use lightcraft_ui_egui::Services;

        fn app_with_demo() -> (LightcraftApp, egui::Context) {
            let app = LightcraftApp::new(Session::with_demo(), Services::default());
            (app, egui::Context::default())
        }

        #[test]
        fn encoder_turn_adjusts_exposure_and_press_resets_it() {
            let (mut app, ctx) = app_with_demo();
            let mut state = ControllerState::new(ControllerProfile::default_xtouch_mini());

            let initial = active_control_value(&app, "light.exposure").unwrap_or(0.0);
            state.handle_events(
                &mut app,
                &ctx,
                vec![
                    MidiEvent::Input(XTouchEvent::EncoderTurn { index: 0, delta: 4 }),
                    MidiEvent::Input(XTouchEvent::EncoderTurn { index: 0, delta: 4 }),
                ],
            );
            state.finish_interaction(&mut app);

            let raised = active_control_value(&app, "light.exposure").unwrap_or(0.0);
            assert!(raised > initial + 0.5, "exposure should rise noticeably after clockwise ticks: {initial} -> {raised}");

            let frame = state.build_led_frame(&app);
            assert!(frame.rings[0] > 22, "Trim ring should move right of center (22), got {}", frame.rings[0]);

            // Push encoder 0 resets Exposure back to 0.0.
            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::EncoderPress { index: 0, pressed: true })]);
            let reset = active_control_value(&app, "light.exposure").unwrap_or(99.0);
            assert!(reset.abs() < 1e-6, "encoder push should reset exposure to 0, got {reset}");

            // Two Undos: first undoes reset, second undoes the coalesced turn in one step.
            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Bottom3, pressed: true })]);
            let after_first_undo = active_control_value(&app, "light.exposure").unwrap_or(0.0);
            assert!((after_first_undo - raised).abs() < 1e-6, "first undo restores raised value: {after_first_undo} vs {raised}");
            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Bottom3, pressed: true })]);
            let after_second_undo = active_control_value(&app, "light.exposure").unwrap_or(99.0);
            assert!((after_second_undo - initial).abs() < 1e-6, "second undo restores initial value in one step");
        }

        #[test]
        fn crop_masking_and_wb_picker_buttons_toggle_with_led_sync() {
            let (mut app, ctx) = app_with_demo();
            let mut state = ControllerState::new(ControllerProfile::default_xtouch_mini());

            // Initially Bank 1 is active, Crop / Masking / WB Picker are off.
            let initial_leds = state.build_led_frame(&app);
            assert_eq!(initial_leds.buttons[ButtonId::Top1.index()], LedState::On);
            assert_eq!(initial_leds.buttons[ButtonId::Top2.index()], LedState::Off);
            assert_eq!(initial_leds.buttons[ButtonId::Top5.index()], LedState::Off);
            assert_eq!(initial_leds.buttons[ButtonId::Top7.index()], LedState::Off);
            assert_eq!(initial_leds.buttons[ButtonId::Top8.index()], LedState::Off);

            // Press Top 5 (Crop) and Top 2 (Bank 2).
            state.handle_events(
                &mut app,
                &ctx,
                vec![
                    MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Top5, pressed: true }),
                    MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Top2, pressed: true }),
                ],
            );
            assert_eq!(app.ui.right, RightPanel::Crop);
            let leds = state.build_led_frame(&app);
            assert_eq!(leds.buttons[ButtonId::Top1.index()], LedState::Off);
            assert_eq!(leds.buttons[ButtonId::Top2.index()], LedState::On);
            assert_eq!(leds.buttons[ButtonId::Top5.index()], LedState::On);

            // Press Top 8 (WB Picker) twice: toggles ON then OFF.
            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Top8, pressed: true })]);
            assert_eq!(app.ui.tool, "wbPicker");
            assert_eq!(state.build_led_frame(&app).buttons[ButtonId::Top8.index()], LedState::On);

            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Top8, pressed: true })]);
            assert_eq!(app.ui.tool, "");
            assert_eq!(state.build_led_frame(&app).buttons[ButtonId::Top8.index()], LedState::Off);
        }

        #[test]
        fn masking_panel_routes_bank1_and_bank2_encoders_to_active_mask() {
            let (mut app, ctx) = app_with_demo();
            let mut state = ControllerState::new(ControllerProfile::default_xtouch_mini());

            // Create a mask and open the Masking panel via Top 7.
            let _ = app.run("mask.add", json!({"kind": "linear"}));
            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Top7, pressed: true })]);
            assert_eq!(app.ui.right, RightPanel::Masking);
            assert_eq!(state.build_led_frame(&app).buttons[ButtonId::Top7.index()], LedState::On);

            // Bank 1 encoder 1 edits mask exposure without touching global exposure.
            let global_before = active_control_value(&app, "light.exposure").unwrap_or(0.0);
            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::EncoderTurn { index: 0, delta: 6 })]);
            state.finish_interaction(&mut app);
            assert!((active_control_value(&app, "light.exposure").unwrap_or(0.0) - global_before).abs() < 1e-6);
            let mask_exp = active_mask_adjust(&app).map_or(0.0, |a| a.exposure);
            assert!(mask_exp > 0.4, "mask exposure should increase on Bank 1 knob 1, got {mask_exp}");
            assert!(state.build_led_frame(&app).rings[0] > 22, "mask exposure LED ring should reflect positive shift");

            // Bank 2 encoder 3 edits mask dehaze, and pushing it resets mask dehaze to 0.
            state.handle_events(
                &mut app,
                &ctx,
                vec![
                    MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Top2, pressed: true }),
                    MidiEvent::Input(XTouchEvent::EncoderTurn { index: 2, delta: 6 }),
                ],
            );
            state.finish_interaction(&mut app);
            assert!(active_mask_adjust(&app).map_or(0.0, |a| a.dehaze) > 10.0);

            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::EncoderPress { index: 2, pressed: true })]);
            assert!(active_mask_adjust(&app).map_or(99.0, |a| a.dehaze).abs() < 1e-6);

            // Closing Masking via Top 7 returns encoders to global develop settings.
            state.handle_events(
                &mut app,
                &ctx,
                vec![
                    MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Top7, pressed: true }),
                    MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Top1, pressed: true }),
                    MidiEvent::Input(XTouchEvent::EncoderTurn { index: 0, delta: 4 }),
                ],
            );
            state.finish_interaction(&mut app);
            assert_ne!(app.ui.right, RightPanel::Masking);
            assert!(active_control_value(&app, "light.exposure").unwrap_or(0.0) > global_before + 0.2);
        }

        #[test]
        fn culling_buttons_toggle_pick_and_cycle_rating_with_led_sync() {
            let (mut app, ctx) = app_with_demo();
            let mut state = ControllerState::new(ControllerProfile::default_xtouch_mini());

            state.handle_events(
                &mut app,
                &ctx,
                vec![
                    MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Bottom5, pressed: true }),
                    MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Bottom7, pressed: true }),
                ],
            );
            assert_eq!(active_flag(&app), Flag::Pick);
            assert_eq!(active_rating(&app), 1);
            let leds = state.build_led_frame(&app);
            assert_eq!(leds.buttons[ButtonId::Bottom5.index()], LedState::On);
            assert_eq!(leds.buttons[ButtonId::Bottom7.index()], LedState::On);

            // Pressing Pick again clears the flag.
            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Bottom5, pressed: true })]);
            assert_eq!(active_flag(&app), Flag::None);
            assert_eq!(state.build_led_frame(&app).buttons[ButtonId::Bottom5.index()], LedState::Off);
        }

        #[test]
        fn ir_temp_encoder_stays_perceptually_aligned_after_rb_swap() {
            let (mut app, ctx) = app_with_demo();
            let mut state = ControllerState::new(ControllerProfile::default_xtouch_mini());

            // Enable R<->B swap, then turn Bank 1 encoder 7 (wb.irTemp) clockwise enough
            // to cross an LED-ring step on the -200..+200 range.
            let _ = app.run("develop.mixerSwapRBsRGB", json!({}));
            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::EncoderTurn { index: 6, delta: 8 })]);
            state.finish_interaction(&mut app);

            let disp = active_control_value(&app, "wb.irTemp").unwrap_or(0.0);
            let raw = app.session.active().and_then(|id| app.session.develop_of(id)).map_or(0.0, |d| d.wb.ir_temp);
            assert!(disp > 25.0, "clockwise turn on swapped IR Temp should move display Temp positively, got {disp}");
            assert!(raw < -25.0, "under R<->B swap, positive display Temp should unproject to negative sensor ir_temp, got {raw}");
            let frame = state.build_led_frame(&app);
            assert!(frame.rings[6] > 22, "swapped IR Temp LED ring should move right of center (22), got {}", frame.rings[6]);

            // Pushing encoder 7 resets display IR Temp back to 0.
            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::EncoderPress { index: 6, pressed: true })]);
            let reset = active_control_value(&app, "wb.irTemp").unwrap_or(99.0);
            assert!(reset.abs() < 1e-4, "push-to-reset should return display IR Temp to 0, got {reset}");
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
pub use native::IrControllerHost;

#[cfg(not(any(target_os = "macos", windows)))]
pub struct IrControllerHost;

#[cfg(not(any(target_os = "macos", windows)))]
impl IrControllerHost {
    pub fn start(_ctx: &egui::Context) -> Option<Self> {
        None
    }

    pub fn tick(&mut self, _app: &mut lightcraft_ui_egui::LightcraftApp, _ctx: &egui::Context) {}

    pub fn shutdown(&mut self, _app: &mut lightcraft_ui_egui::LightcraftApp) {}
}
