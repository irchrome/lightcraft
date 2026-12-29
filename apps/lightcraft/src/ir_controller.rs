//! Desktop host integration for the Behringer X-Touch Mini v2 mode-centric architecture.
//!
//! - Bottom row (hardware icons): Undo, Redo, Prev, Next, Processing Mode cycle (hold + Top 1..5
//!   = direct jump), Reject, Pick, WB Picker.
//! - Right column: `Layer A` = Fine 0.25x, `Layer B` = View cycle (`Grid → Detail → Fullscreen`),
//!   Fader = Smooth Zoom (`Fit → 50%..400%`).
//! - Top row: `Top 1..7` select parameter groups inside the active mode (`Top 1` re-press toggles
//!   Clipping; `Top 3` re-press cycles HSL Hue/Sat/Lum; `Top 4` re-press toggles Chrome Calibration/
//!   Grading; `Top 7` = Masks); `Top 8` = Before/After Original.

#[cfg(any(target_os = "macos", windows))]
mod native {
    use std::time::{Duration, Instant};

    use lightcraft_engine::catalog::Flag;
    use lightcraft_engine::develop::controls;
    use lightcraft_engine::develop::{DebayerMode, DevelopSettings, EqualizeMethod, MonoGamma, MonoToner};
    use lightcraft_engine::pipeline::ir_chrome::{IrChromeBase, IrChromeFinish, active_chrome_base, active_chrome_look};
    use lightcraft_engine::pipeline::ir_superblue::{SuperBlueBase, SuperBlueFoliage, active_superblue_look};
    use lightcraft_engine::pipeline::ir_swap::active_hub_ir_mix;
    use lightcraft_ir_controller::midi::{MidiEvent, XTouchMidiHandle};
    use lightcraft_ir_controller::{
        ButtonId, ChromeSubGroup, EncoderBinding, EncoderSlot, FcFamily, HslChannel, LedState, MaskExtraKind, ProcessingMode, RingStyle, XTouchEvent,
        XTouchLedFrame, group_for, ring_for_control,
    };
    use lightcraft_ui_egui::LightcraftApp;
    use lightcraft_ui_egui::state::{BeforeAfter, RightPanel, ViewMode};
    use serde_json::json;

    use crate::ir_controller_ops as ops;

    /// End an active knob-turn interaction after this much quiet time so it commits as one Undo step.
    const INTERACTION_IDLE: Duration = Duration::from_millis(600);
    /// Minimum normalized fader delta required to act (suppresses analog potentiometer jitter).
    const FADER_DEADBAND: f32 = 0.008;

    /// Live controller host owned by the desktop `App`.
    pub struct IrControllerHost {
        handle: XTouchMidiHandle,
        state: ControllerState,
    }

    pub(super) struct ControllerState {
        connected: bool,
        mode: ProcessingMode,
        active_group: usize,
        hsl_channel: HslChannel,
        chrome_sub: ChromeSubGroup,
        fc_family: FcFamily,
        mask_extra: MaskExtraKind,
        mono_preset_idx: Option<usize>,
        fine_mode: bool,
        mode_btn_held: bool,
        mode_chord_used: bool,
        active_interaction: Option<ActiveInteraction>,
        last_fader: Option<f32>,
    }

    struct ActiveInteraction {
        key: String,
        last_tick: Instant,
    }

    impl IrControllerHost {
        /// Start the MIDI auto-connect worker unless `LIGHTCRAFT_NO_CONTROLLER=1` is set.
        pub fn start(ctx: &egui::Context) -> Option<Self> {
            if std::env::var_os("LIGHTCRAFT_NO_CONTROLLER").is_some_and(|v| v == "1") {
                return None;
            }
            let ctx_wake = ctx.clone();
            let handle = XTouchMidiHandle::spawn(move || ctx_wake.request_repaint())?;
            Some(Self { handle, state: ControllerState::new() })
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
        pub(super) fn allowed_modes() -> Vec<ProcessingMode> {
            use lightcraft_engine::ir_edition::{IrEdition, IrWorkspace};
            let ed = IrEdition::current();
            ProcessingMode::ALL
                .into_iter()
                .filter(|m| {
                    let ws = match m {
                        ProcessingMode::IrFalseColor => IrWorkspace::IrFalseColor,
                        ProcessingMode::IrMono => IrWorkspace::IrMono,
                        ProcessingMode::MonoDebayer => IrWorkspace::MonoDebayer,
                        ProcessingMode::IrChrome => IrWorkspace::IrChrome,
                        ProcessingMode::IrSuperBlue => IrWorkspace::IrSuperBlue,
                    };
                    ed.allows(ws)
                })
                .collect()
        }

        pub(super) fn next_allowed_mode(current: ProcessingMode) -> ProcessingMode {
            let allowed = Self::allowed_modes();
            let Some(pos) = allowed.iter().position(|&m| m == current) else {
                return allowed.first().copied().unwrap_or(current);
            };
            allowed[(pos + 1) % allowed.len()]
        }

        pub(super) fn new() -> Self {
            let mode = Self::allowed_modes().first().copied().unwrap_or(ProcessingMode::IrFalseColor);
            Self {
                connected: false,
                mode,
                active_group: 0,
                hsl_channel: HslChannel::Hue,
                chrome_sub: ChromeSubGroup::Calibration,
                fc_family: FcFamily::All,
                mask_extra: MaskExtraKind::Brush,
                mono_preset_idx: None,
                fine_mode: false,
                mode_btn_held: false,
                mode_chord_used: false,
                active_interaction: None,
                last_fader: None,
            }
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
            let mut encoder_deltas = [0i16; 8];
            let mut pending_fader: Option<f32> = None;

            for ev in events {
                match ev {
                    MidiEvent::Connected { port_name } => {
                        self.connected = true;
                        self.last_fader = None;
                        app.toast(ctx, format!("{port_name} connected — {}", self.mode.label()));
                    }
                    MidiEvent::Disconnected => {
                        self.connected = false;
                        self.mode_btn_held = false;
                        self.finish_interaction(app);
                        app.toast(ctx, "X-Touch Mini disconnected");
                    }
                    MidiEvent::StandardModeDetected => {
                        app.toast_error(ctx, "X-Touch Mini is in Standard mode — hold MC while plugging in USB to enable MC mode");
                    }
                    MidiEvent::Input(XTouchEvent::EncoderTurn { index, delta }) => {
                        if let Some(acc) = encoder_deltas.get_mut(usize::from(index)) {
                            *acc = acc.saturating_add(i16::from(delta));
                        }
                    }
                    MidiEvent::Input(XTouchEvent::EncoderPress { index, pressed: true }) => {
                        self.flush_encoder_deltas(app, ctx, &mut encoder_deltas);
                        self.handle_encoder_press(app, ctx, usize::from(index));
                    }
                    MidiEvent::Input(XTouchEvent::EncoderPress { pressed: false, .. }) => {}
                    MidiEvent::Input(XTouchEvent::Button { button, pressed }) => {
                        self.flush_encoder_deltas(app, ctx, &mut encoder_deltas);
                        self.handle_button(app, ctx, button, pressed);
                    }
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
                    self.handle_encoder_turn(app, ctx, idx, clamped);
                }
            }
        }

        fn current_binding(&self, index: usize) -> Option<EncoderBinding> {
            let spec = group_for(self.mode, self.active_group, self.hsl_channel, self.chrome_sub);
            spec.encoders.get(index).copied()
        }

        fn handle_encoder_turn(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, index: usize, ticks: i8) {
            let Some(binding) = self.current_binding(index) else { return };
            match binding {
                EncoderBinding::Control(slot) => self.adjust_control(app, ctx, slot, ticks),
                EncoderBinding::SmartWbTemp => self.adjust_smart_wb(app, ctx, true, ticks),
                EncoderBinding::SmartWbTint => self.adjust_smart_wb(app, ctx, false, ticks),
                EncoderBinding::Empty | EncoderBinding::Action(_) => {}
                EncoderBinding::IrFcSwapOrCycle => {
                    self.finish_interaction(app);
                    ops::cycle_mix_list(app, ctx, &ops::swap_mixes(), ticks, "IR Swap");
                }
                EncoderBinding::IrFcMixCycle => {
                    self.finish_interaction(app);
                    ops::cycle_mix_list(app, ctx, &ops::false_color_mixes(self.fc_family), ticks, "IR Mix");
                }
                EncoderBinding::IrFcFamilyCycle => {
                    self.fc_family = self.fc_family.step(ticks);
                    app.toast_for(ctx, format!("Mix Family: {}", self.fc_family.label()), 1.0);
                }
                EncoderBinding::IrMonoMixCycle => {
                    self.finish_interaction(app);
                    ops::cycle_mix_list(app, ctx, &ops::ir_mono_mixes(), ticks, "IR Mono");
                }
                EncoderBinding::MonoPresetCycle => {
                    self.finish_interaction(app);
                    ops::cycle_mono_preset(app, ctx, &mut self.mono_preset_idx, ticks);
                }
                EncoderBinding::MonoTonerCycle => {
                    self.finish_interaction(app);
                    ops::cycle_mono_toner(app, ctx, ticks);
                }
                EncoderBinding::MonoGammaCycle => {
                    self.finish_interaction(app);
                    ops::cycle_mono_gamma(app, ctx, ticks);
                }
                EncoderBinding::DebayerModeCycle => {
                    self.finish_interaction(app);
                    ops::cycle_debayer_mode(app, ctx, ticks);
                }
                EncoderBinding::DebayerEqCycle => {
                    self.finish_interaction(app);
                    ops::cycle_debayer_eq(app, ctx, ticks);
                }
                EncoderBinding::IrChromeBaseCycle => {
                    self.finish_interaction(app);
                    ops::cycle_chrome_base(app, ctx, ticks);
                }
                EncoderBinding::IrChromeFinishCycle => {
                    self.finish_interaction(app);
                    ops::cycle_chrome_finish(app, ctx, ticks);
                }
                EncoderBinding::SuperBlueBaseCycle => {
                    self.finish_interaction(app);
                    ops::cycle_superblue_base(app, ctx, ticks);
                }
                EncoderBinding::SuperBlueFoliageCycle => {
                    self.finish_interaction(app);
                    ops::cycle_superblue_foliage(app, ctx, ticks);
                }
                EncoderBinding::SuperBlueMonoCycle => {
                    self.finish_interaction(app);
                    ops::cycle_mix_list(app, ctx, &ops::superblue_mono_mixes(), ticks, "SB Mono");
                }
                EncoderBinding::Mask(knob) => {
                    self.finish_interaction(app);
                    ops::handle_mask_turn(app, ctx, knob, &mut self.mask_extra, ticks, self.fine_mode);
                }
            }
        }

        fn handle_encoder_press(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, index: usize) {
            let Some(binding) = self.current_binding(index) else { return };
            self.finish_interaction(app);
            match binding {
                EncoderBinding::Control(slot) => reset_control(app, ctx, slot),
                EncoderBinding::SmartWbTemp => ops::reset_smart_wb(app, ctx, true),
                EncoderBinding::SmartWbTint => ops::reset_smart_wb(app, ctx, false),
                EncoderBinding::Empty => {}
                EncoderBinding::IrFcSwapOrCycle => {
                    let _ = app.run("develop.mixerSwapRBsRGB", json!({}));
                }
                EncoderBinding::IrFcMixCycle | EncoderBinding::SuperBlueMonoCycle => {
                    if app.run("develop.resetSection", json!({"section": "channelMixer"})).is_ok() {
                        app.toast_for(ctx, "Reset IR Mix", 1.0);
                    }
                }
                EncoderBinding::IrFcFamilyCycle => {
                    self.fc_family = FcFamily::All;
                    app.toast_for(ctx, "Mix Family: All", 1.0);
                }
                EncoderBinding::IrMonoMixCycle => {
                    if app.run("develop.mixerIrMix", json!({"mix": "monoRed"})).is_ok() {
                        app.toast_for(ctx, "IR Mono: Mono from Red", 1.0);
                    }
                }
                EncoderBinding::MonoPresetCycle => {
                    self.mono_preset_idx = None;
                    let _ = app.run("develop.irClearStyle", json!({"scope": "monoLook"}));
                    app.toast_for(ctx, "Clear Mono Look", 1.0);
                }
                EncoderBinding::MonoTonerCycle => ops::toggle_mono_toner(app, ctx),
                EncoderBinding::MonoGammaCycle => {
                    if app.run("mono.setFilm", json!({"gamma": MonoGamma::Default.as_str()})).is_ok() {
                        app.toast_for(ctx, "Gamma: Default", 1.0);
                    }
                }
                EncoderBinding::DebayerModeCycle => {
                    if app.run("debayer.set", json!({"mode": DebayerMode::Auto.as_str()})).is_ok() {
                        app.toast_for(ctx, "Debayer: Auto", 1.0);
                    }
                }
                EncoderBinding::DebayerEqCycle => {
                    let cur = app.session.active().and_then(|id| app.session.develop_of(id)).map(|d| d.debayer.equalize);
                    let next = if cur == Some(EqualizeMethod::Adaptive) { EqualizeMethod::Off } else { EqualizeMethod::Adaptive };
                    if app.run("debayer.set", json!({"equalize": next.as_str()})).is_ok() {
                        app.toast_for(ctx, format!("Equalize: {}", next.label()), 1.0);
                    }
                }
                EncoderBinding::IrChromeBaseCycle => {
                    if app.run("develop.resetSection", json!({"section": "channelMixer"})).is_ok() {
                        app.toast_for(ctx, "Reset IRChrome Base", 1.0);
                    }
                }
                EncoderBinding::IrChromeFinishCycle => ops::toggle_chrome_finish(app, ctx),
                EncoderBinding::SuperBlueBaseCycle => {
                    let active_sb = app.session.active().and_then(|id| app.session.develop_of(id)).and_then(|d| active_superblue_look(&d));
                    if active_sb.is_some() {
                        if app.run("develop.resetSection", json!({"section": "channelMixer"})).is_ok() {
                            app.toast_for(ctx, "Reset SuperBlue", 1.0);
                        }
                    } else if app
                        .run("develop.superBlueLook", json!({"base": SuperBlueBase::SnowCobalt.id(), "foliage": SuperBlueFoliage::Base.id()}))
                        .is_ok()
                    {
                        app.toast_for(ctx, "SuperBlue: SB Snow Cobalt", 1.0);
                    }
                }
                EncoderBinding::SuperBlueFoliageCycle => {
                    let base = app
                        .session
                        .active()
                        .and_then(|id| app.session.develop_of(id))
                        .and_then(|d| active_superblue_look(&d))
                        .map_or(SuperBlueBase::SnowCobalt, |(b, _)| b);
                    if app.run("develop.superBlueLook", json!({"base": base.id(), "foliage": SuperBlueFoliage::Base.id()})).is_ok() {
                        app.toast_for(ctx, "Foliage: Base", 1.0);
                    }
                }
                EncoderBinding::Action(action) => ops::run_toggle_action(app, ctx, action),
                EncoderBinding::Mask(knob) => ops::handle_mask_press(app, ctx, knob, self.mask_extra),
            }
        }

        fn adjust_control(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, slot: EncoderSlot, ticks: i8) {
            let Some(spec) = controls::find(slot.control) else { return };
            if app.session.active().is_none() {
                return;
            }
            self.begin_interaction_for(app, slot.control, spec.label);
            let delta = slot.compute_delta(ticks, self.fine_mode);
            if app.run("develop.adjust", json!({"control": slot.control, "delta": delta})).is_ok() {
                self.touch_interaction(slot.control);
                if let Some(val) = active_control_value(app, slot.control) {
                    let suffix = if self.fine_mode { " [Fine]" } else { "" };
                    app.toast_for(ctx, format!("{}: {}{suffix}", spec.label, spec.format(val)), 0.9);
                }
            }
        }

        fn adjust_smart_wb(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, is_temp: bool, ticks: i8) {
            if app.session.active().is_none() {
                return;
            }
            let key = if is_temp { "smartWb.temp" } else { "smartWb.tint" };
            let label = if is_temp { "Temp" } else { "Tint" };
            self.begin_interaction_for(app, key, label);
            if ops::adjust_smart_wb(app, ctx, self.mode, is_temp, ticks, self.fine_mode) {
                self.touch_interaction(key);
            }
        }

        fn begin_interaction_for(&mut self, app: &mut LightcraftApp, key: &str, label: &str) {
            let need_begin = self.active_interaction.as_ref().is_none_or(|i| i.key != key);
            if need_begin {
                self.finish_interaction(app);
                let _ = app.run("develop.beginInteraction", json!({"label": label}));
            }
        }

        fn touch_interaction(&mut self, key: &str) {
            self.active_interaction = Some(ActiveInteraction { key: key.to_string(), last_tick: Instant::now() });
        }

        fn handle_button(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, button: ButtonId, pressed: bool) {
            if button == ButtonId::Bottom5 {
                if pressed {
                    self.mode_btn_held = true;
                    self.mode_chord_used = false;
                } else {
                    let was_chord = self.mode_chord_used;
                    self.mode_btn_held = false;
                    self.mode_chord_used = false;
                    if !was_chord {
                        self.switch_mode(app, ctx, Self::next_allowed_mode(self.mode));
                    }
                }
                return;
            }
            if !pressed {
                return;
            }
            self.finish_interaction(app);

            // Direct mode jump: hold Bottom5 (↻) + press Top1..Top5.
            if self.mode_btn_held
                && let Some(idx) = top_group_index(button)
                && let Some(target) = ProcessingMode::from_index(idx)
            {
                self.mode_chord_used = true;
                self.switch_mode(app, ctx, target);
                return;
            }

            if let Some(group_idx) = top_group_index(button) {
                self.select_group(app, ctx, group_idx);
                return;
            }

            match button {
                ButtonId::Top8 => {
                    let _ = app.run("view.showOriginal", json!({}));
                }
                ButtonId::Bottom1 => {
                    let _ = app.run("edit.undo", json!({}));
                }
                ButtonId::Bottom2 => {
                    let _ = app.run("edit.redo", json!({}));
                }
                ButtonId::Bottom3 => {
                    let _ = app.run("library.previous", json!({}));
                }
                ButtonId::Bottom4 => {
                    let _ = app.run("library.next", json!({}));
                }
                ButtonId::Bottom6 => {
                    let next = if active_flag(app) == Flag::Reject { "none" } else { "reject" };
                    let _ = app.run("photo.flag", json!({"flag": next}));
                }
                ButtonId::Bottom7 => {
                    let next = if active_flag(app) == Flag::Pick { "none" } else { "pick" };
                    let _ = app.run("photo.flag", json!({"flag": next}));
                }
                ButtonId::Bottom8 => {
                    if app.ui.tool == "wbPicker" {
                        app.ui.tool.clear();
                    } else {
                        let _ = app.run("tool.wbPicker", json!({}));
                    }
                }
                ButtonId::LayerA => {
                    self.fine_mode = !self.fine_mode;
                    app.toast_for(ctx, if self.fine_mode { "Fine 0.25x: ON" } else { "Fine 0.25x: OFF" }, 1.0);
                }
                ButtonId::LayerB => cycle_view_mode(app),
                _ => {}
            }
        }

        fn switch_mode(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, next: ProcessingMode) {
            self.finish_interaction(app);
            if !Self::allowed_modes().contains(&next) {
                app.toast_for(ctx, "Mode not available in this edition", 1.2);
                return;
            }
            self.mode = next;
            // Open the matching IR Edit section ONLY when NOT in fullscreen and right panel is visible.
            if !app.ui.fullscreen && app.ui.view == ViewMode::Detail && app.ui.right != RightPanel::None {
                let _ = app.run(next.section_command(), json!({"solo": true}));
            }
            let spec = group_for(self.mode, self.active_group, self.hsl_channel, self.chrome_sub);
            app.toast_for(ctx, format!("{} · {}", self.mode.label(), spec.name), 1.3);
        }

        fn select_group(&mut self, app: &mut LightcraftApp, ctx: &egui::Context, group_idx: usize) {
            let same = self.active_group == group_idx;
            if same {
                // Re-press Group 1 toggles Clipping without leaving Light!
                if group_idx == 0 {
                    let _ = app.run("view.clipping", json!({}));
                    app.toast_for(ctx, if app.ui.show_clipping { "Clipping: ON" } else { "Clipping: OFF" }, 0.9);
                    return;
                }
                // Re-press Group 3 cycles HSL Hue -> Sat -> Lum in color modes.
                if group_idx == 2 && matches!(self.mode, ProcessingMode::IrFalseColor | ProcessingMode::IrChrome | ProcessingMode::IrSuperBlue) {
                    self.hsl_channel = self.hsl_channel.next();
                    app.toast_for(ctx, self.hsl_channel.label(), 1.0);
                    return;
                }
                // Re-press Group 4 toggles Calibration <-> Grading in IRChrome.
                if group_idx == 3 && self.mode == ProcessingMode::IrChrome {
                    self.chrome_sub = self.chrome_sub.toggle();
                    app.toast_for(ctx, self.chrome_sub.label(), 1.0);
                    return;
                }
            }

            let was_masks = self.active_group == 6;
            self.active_group = group_idx;

            // Open Masking panel when entering Group 7 (unless fullscreen / panels hidden).
            if group_idx == 6 {
                if !app.ui.fullscreen && app.ui.view == ViewMode::Detail && app.ui.right != RightPanel::None && app.ui.right != RightPanel::Masking {
                    let _ = app.run("panel.masking", json!({}));
                }
            } else if was_masks && !app.ui.fullscreen && app.ui.view == ViewMode::Detail && app.ui.right == RightPanel::Masking {
                let _ = app.run(self.mode.section_command(), json!({"solo": true}));
            }

            let spec = group_for(self.mode, self.active_group, self.hsl_channel, self.chrome_sub);
            app.toast_for(ctx, format!("{}: {}", group_idx + 1, spec.name), 1.0);
        }

        fn handle_fader(&mut self, app: &mut LightcraftApp, normalized: f32) {
            if let Some(prev) = self.last_fader
                && (normalized - prev).abs() < FADER_DEADBAND
            {
                return;
            }
            self.last_fader = Some(normalized);
            if app.session.active().is_none() || app.ui.view != ViewMode::Detail {
                return;
            }
            let zoom = if normalized <= 0.03 {
                json!("fit")
            } else {
                let t = f64::from(((normalized - 0.03) / 0.97).clamp(0.0, 1.0));
                let pct = (50.0 * (8.0_f64).powf(t)).round();
                json!({"percent": pct})
            };
            let _ = app.run("view.navigate", json!({"zoom": zoom}));
        }

        pub(super) fn finish_interaction(&mut self, app: &mut LightcraftApp) {
            if self.active_interaction.take().is_some() {
                let _ = app.run("develop.endInteraction", json!({}));
            }
        }

        pub(super) fn build_led_frame(&self, app: &LightcraftApp) -> XTouchLedFrame {
            let mut frame = XTouchLedFrame::default();
            let active_dev = app.session.active().and_then(|id| app.session.develop_of(id));

            if let Some(dev) = active_dev.as_deref() {
                let spec = group_for(self.mode, self.active_group, self.hsl_channel, self.chrome_sub);
                for (idx, binding) in spec.encoders.into_iter().enumerate() {
                    let (style, pos) = self.ring_for_binding(app, dev, binding);
                    frame.set_ring(idx, style, pos);
                }
            }

            // Top row LEDs: while holding Mode button (Bottom5), show active mode on Top1..5.
            if self.mode_btn_held {
                if let Some(btn) = group_top_button(self.mode.index()) {
                    frame.set_button(btn, LedState::Blink);
                }
            } else if let Some(btn) = group_top_button(self.active_group) {
                let state = if active_dev.is_none() || (self.active_group == 0 && app.ui.show_clipping) { LedState::Blink } else { LedState::On };
                frame.set_button(btn, state);
            }

            frame.set_button(ButtonId::Top8, bool_led(app.ui.before_after == BeforeAfter::Original));
            frame.set_button(ButtonId::Bottom5, bool_led(self.mode_btn_held));
            frame.set_button(ButtonId::Bottom6, bool_led(active_flag(app) == Flag::Reject));
            frame.set_button(ButtonId::Bottom7, bool_led(active_flag(app) == Flag::Pick));
            frame.set_button(ButtonId::Bottom8, bool_led(app.ui.tool == "wbPicker"));
            frame.set_button(ButtonId::LayerA, bool_led(self.fine_mode));
            frame.set_button(
                ButtonId::LayerB,
                if app.ui.fullscreen {
                    LedState::Blink
                } else if app.ui.view == ViewMode::Detail {
                    LedState::On
                } else {
                    LedState::Off
                },
            );
            frame
        }

        fn ring_for_binding(&self, app: &LightcraftApp, dev: &DevelopSettings, binding: EncoderBinding) -> (RingStyle, f64) {
            match binding {
                EncoderBinding::Control(slot) => controls::find(slot.control).map_or((RingStyle::Off, 0.0), |spec| {
                    let val = controls::get(dev, slot.control).unwrap_or(spec.default);
                    ring_for_control(spec, val)
                }),
                EncoderBinding::SmartWbTemp => ops::ring_smart_wb(app, dev, true),
                EncoderBinding::SmartWbTint => ops::ring_smart_wb(app, dev, false),
                EncoderBinding::Empty => (RingStyle::Off, 0.0),
                EncoderBinding::IrFcSwapOrCycle => bool_ring(ops::has_ir_swap_or_mix(dev)),
                EncoderBinding::IrFcMixCycle => bool_ring(active_hub_ir_mix(dev).is_some()),
                EncoderBinding::IrFcFamilyCycle => {
                    let idx = FcFamily::ALL.iter().position(|&f| f == self.fc_family).unwrap_or(0);
                    (RingStyle::Single, idx as f64 / (FcFamily::ALL.len() - 1) as f64)
                }
                EncoderBinding::IrMonoMixCycle => bool_ring(active_hub_ir_mix(dev).is_some()),
                EncoderBinding::MonoPresetCycle => bool_ring(self.mono_preset_idx.is_some()),
                EncoderBinding::MonoTonerCycle => bool_ring(dev.mono.toner != MonoToner::None),
                EncoderBinding::MonoGammaCycle => bool_ring(dev.mono.gamma != MonoGamma::Default),
                EncoderBinding::DebayerModeCycle => bool_ring(dev.debayer.mode != DebayerMode::Auto),
                EncoderBinding::DebayerEqCycle => bool_ring(dev.debayer.equalize != EqualizeMethod::Off),
                EncoderBinding::IrChromeBaseCycle => {
                    if let Some(b) = active_chrome_base(dev) {
                        let idx = IrChromeBase::ALL.iter().position(|&x| x == b).unwrap_or(0);
                        (RingStyle::Fan, (idx + 1) as f64 / IrChromeBase::ALL.len() as f64)
                    } else {
                        (RingStyle::Off, 0.0)
                    }
                }
                EncoderBinding::IrChromeFinishCycle => bool_ring(active_chrome_look(dev).is_some_and(|(_, f, _)| f != IrChromeFinish::MatrixOnly)),
                EncoderBinding::SuperBlueBaseCycle => {
                    if let Some((b, _)) = active_superblue_look(dev) {
                        let idx = SuperBlueBase::ALL.iter().position(|&x| x == b).unwrap_or(0);
                        (RingStyle::Fan, (idx + 1) as f64 / SuperBlueBase::ALL.len() as f64)
                    } else {
                        (RingStyle::Off, 0.0)
                    }
                }
                EncoderBinding::SuperBlueFoliageCycle => bool_ring(active_superblue_look(dev).is_some_and(|(_, f)| f != SuperBlueFoliage::Base)),
                EncoderBinding::SuperBlueMonoCycle => {
                    bool_ring(active_hub_ir_mix(dev).is_some_and(|s| s.family == "mono" && s.filters.contains(&"superblue")))
                }
                EncoderBinding::Action(action) => ops::toggle_action_ring(app, dev, action),
                EncoderBinding::Mask(knob) => ops::mask_knob_ring(app, dev, knob, self.mask_extra),
            }
        }
    }

    fn reset_control(app: &mut LightcraftApp, ctx: &egui::Context, slot: EncoderSlot) {
        let Some(spec) = controls::find(slot.control) else { return };
        if app.session.active().is_none() {
            return;
        }
        if app.run("develop.set", json!({"control": slot.control, "value": spec.default})).is_ok() {
            app.toast_for(ctx, format!("Reset {}: {}", spec.label, spec.format(spec.default)), 1.0);
        }
    }

    fn cycle_view_mode(app: &mut LightcraftApp) {
        if app.ui.fullscreen {
            let _ = app.run("view.fullScreenPreview", json!({}));
            let _ = app.run("view.gridToggle", json!({}));
        } else if app.ui.view != ViewMode::Detail {
            let _ = app.run("view.detail", json!({}));
        } else {
            let _ = app.run("view.fullScreenPreview", json!({}));
        }
    }

    const fn top_group_index(button: ButtonId) -> Option<usize> {
        match button {
            ButtonId::Top1 => Some(0),
            ButtonId::Top2 => Some(1),
            ButtonId::Top3 => Some(2),
            ButtonId::Top4 => Some(3),
            ButtonId::Top5 => Some(4),
            ButtonId::Top6 => Some(5),
            ButtonId::Top7 => Some(6),
            _ => None,
        }
    }

    const fn group_top_button(idx: usize) -> Option<ButtonId> {
        match idx {
            0 => Some(ButtonId::Top1),
            1 => Some(ButtonId::Top2),
            2 => Some(ButtonId::Top3),
            3 => Some(ButtonId::Top4),
            4 => Some(ButtonId::Top5),
            5 => Some(ButtonId::Top6),
            6 => Some(ButtonId::Top7),
            _ => None,
        }
    }

    const fn bool_led(on: bool) -> LedState {
        if on { LedState::On } else { LedState::Off }
    }

    const fn bool_ring(on: bool) -> (RingStyle, f64) {
        if on { (RingStyle::Fan, 1.0) } else { (RingStyle::Off, 0.0) }
    }

    fn active_control_value(app: &LightcraftApp, control: &str) -> Option<f64> {
        let id = app.session.active()?;
        let dev = app.session.develop_of(id)?;
        controls::get(&dev, control)
    }

    fn active_flag(app: &LightcraftApp) -> Flag {
        app.session.active().and_then(|id| app.session.catalog.photo(id)).map_or(Flag::None, |p| p.flag)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use lightcraft_engine::Session;
        use lightcraft_ui_egui::Services;

        fn app_with_demo() -> (LightcraftApp, egui::Context) {
            let mut app = LightcraftApp::new(Session::with_demo(), Services::default());
            app.ui.view = ViewMode::Detail;
            app.ui.right = RightPanel::Edit;
            (app, egui::Context::default())
        }

        fn tap(button: ButtonId) -> Vec<MidiEvent> {
            vec![MidiEvent::Input(XTouchEvent::Button { button, pressed: true }), MidiEvent::Input(XTouchEvent::Button { button, pressed: false })]
        }

        #[test]
        fn encoder_turn_adjusts_exposure_and_repress_top1_toggles_clipping() {
            let (mut app, ctx) = app_with_demo();
            let mut state = ControllerState::new();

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
            assert!(raised > initial + 0.5, "exposure should rise: {initial} -> {raised}");
            assert!(state.build_led_frame(&app).rings[0] > 22);

            // Re-pressing Top1 while in Group 1 toggles Clipping and blinks Top1 LED.
            assert!(!app.ui.show_clipping);
            state.handle_events(&mut app, &ctx, tap(ButtonId::Top1));
            assert!(app.ui.show_clipping);
            assert_eq!(state.build_led_frame(&app).buttons[ButtonId::Top1.index()], LedState::Blink);

            // Undo (Bottom1) undoes the entire coalesced exposure turn in one step.
            state.handle_events(&mut app, &ctx, tap(ButtonId::Bottom1));
            let after_undo = active_control_value(&app, "light.exposure").unwrap_or(99.0);
            assert!((after_undo - initial).abs() < 1e-6);
        }

        #[test]
        fn mode_cycle_respects_fullscreen_and_supports_direct_chord_jump() {
            let (mut app, ctx) = app_with_demo();
            let mut state = ControllerState::new();

            // Normal Detail mode: cycling to IR-MONO opens section.irMono.
            state.handle_events(&mut app, &ctx, tap(ButtonId::Bottom5));
            assert_eq!(state.mode, ProcessingMode::IrMono);
            assert!(app.ui.section_open("irMono"));

            // Enter Fullscreen via LayerB; switching mode must NOT exit fullscreen or open panels.
            state.handle_events(&mut app, &ctx, tap(ButtonId::LayerB));
            assert!(app.ui.fullscreen);
            assert_eq!(state.build_led_frame(&app).buttons[ButtonId::LayerB.index()], LedState::Blink);

            // Hold Bottom5 + tap Top5 -> direct jump to IR-SUPERBLUE without disturbing fullscreen.
            state.handle_events(
                &mut app,
                &ctx,
                vec![
                    MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Bottom5, pressed: true }),
                    MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Top5, pressed: true }),
                    MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Top5, pressed: false }),
                    MidiEvent::Input(XTouchEvent::Button { button: ButtonId::Bottom5, pressed: false }),
                ],
            );
            assert_eq!(state.mode, ProcessingMode::IrSuperBlue);
            assert!(app.ui.fullscreen, "fullscreen must stay active when switching modes");

            // LayerB again returns from Fullscreen to Grid.
            state.handle_events(&mut app, &ctx, tap(ButtonId::LayerB));
            assert!(!app.ui.fullscreen);
            assert_ne!(app.ui.view, ViewMode::Detail);
        }

        #[test]
        fn top2_swap_knob_and_top3_hsl_cycle_and_bottom_culling_work() {
            let (mut app, ctx) = app_with_demo();
            let mut state = ControllerState::new();

            // Enter Group 2 (IR-FALSE-COLOR Mixes) and push Knob 1 -> Swap R<->B.
            state.handle_events(&mut app, &ctx, tap(ButtonId::Top2));
            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::EncoderPress { index: 0, pressed: true })]);
            let swapped = app.session.active().and_then(|id| app.session.develop_of(id)).is_some_and(|d| ops::has_ir_swap_or_mix(&d));
            assert!(swapped);
            assert_eq!(state.build_led_frame(&app).rings[0], 43, "Swap active should light full Fan ring");

            // Enter Group 3 (HSL) and re-press to cycle Hue -> Sat -> Lum.
            state.handle_events(&mut app, &ctx, tap(ButtonId::Top3));
            assert_eq!(state.hsl_channel, HslChannel::Hue);
            state.handle_events(&mut app, &ctx, tap(ButtonId::Top3));
            assert_eq!(state.hsl_channel, HslChannel::Sat);

            // Bottom7 = Pick, Bottom6 = Reject.
            state.handle_events(&mut app, &ctx, tap(ButtonId::Bottom7));
            assert_eq!(active_flag(&app), Flag::Pick);
            assert_eq!(state.build_led_frame(&app).buttons[ButtonId::Bottom7.index()], LedState::On);
            state.handle_events(&mut app, &ctx, tap(ButtonId::Bottom6));
            assert_eq!(active_flag(&app), Flag::Reject);
            assert_eq!(state.build_led_frame(&app).buttons[ButtonId::Bottom6.index()], LedState::On);
        }

        #[test]
        fn top7_masks_group_creates_linear_mask_and_adjusts_local_exposure() {
            let (mut app, ctx) = app_with_demo();
            let mut state = ControllerState::new();

            state.handle_events(&mut app, &ctx, tap(ButtonId::Top7));
            assert_eq!(app.ui.right, RightPanel::Masking);

            // Scroll Knob 5 to Linear Gradient and press Knob 5 to create it.
            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::EncoderTurn { index: 4, delta: 1 })]);
            assert_eq!(state.mask_extra, MaskExtraKind::Linear);
            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::EncoderPress { index: 4, pressed: true })]);
            assert!(app.session.active_mask.is_some(), "creating Linear mask should select it");

            // Turn Knob 1 to adjust local Mask Exposure.
            state.handle_events(&mut app, &ctx, vec![MidiEvent::Input(XTouchEvent::EncoderTurn { index: 0, delta: 4 })]);
            let mask_exp = app
                .session
                .active()
                .and_then(|id| app.session.develop_of(id))
                .and_then(|d| d.masks.first().map(|m| m.adjust.exposure))
                .unwrap_or(0.0);
            assert!(mask_exp > 0.1, "local mask exposure should increase, got {mask_exp}");

            // Returning to Group 1 switches back to Edit panel.
            state.handle_events(&mut app, &ctx, tap(ButtonId::Top1));
            assert_eq!(app.ui.right, RightPanel::Edit);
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
