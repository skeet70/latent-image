use crate::{pool, live::*, services::{FieldCallback, Readout, Services, Size, Watcher}, shared::Record, state::*, Shared};

/// The part that the messages `0x4002` and `0x4004` share.
#[repr(C)]
pub struct Configuration {
    pub output: Output,
    pub view: View,
    at_44c0: Shared<[u32; 4]>,
    pub picture: Picture,
    pub settings: Settings,
    pub channel: Channel,
}
/// `0x4002`.
#[repr(C)]
pub struct StartRequest {
    pub configuration: Configuration,
    at_462c: Shared<u32>,
    at_4634: Shared<u32>,
    at_58: Shared<Callback>,
    started: Shared<Callback>,
    second_output: Shared<u32>,
    scaler_busy: Shared<u32>,
}
/// `0x4004`.
#[repr(C)]
pub struct MeteredRequest {
    pub configuration: Configuration,
    second_output: Shared<u32>,
    at_462c: Shared<u32>,
    at_4634: Shared<u32>,
    at_58: Shared<Callback>,
    scaler_busy: Shared<u32>,
    metered: Shared<Callback>,
}
const _: () = assert!(size_of::<StartRequest>() == 0xd0 && size_of::<MeteredRequest>() == 0xd0);

const NONE: u16 = 0xffff;

/// The scene search's memory at a start: its three pictures with their sizes and two results. The tenth word stays.
const SCENE_SEARCH: [u32; 13] = [0, 0x5fda_dfe0, 320, 240, 0x5fdc_0be0, 0x5fdc_0eb0, 20, 15, 24, 0, 0, 0x5fdc_1234, 0x5fdc_125e];
const SCENE_SEARCH_KEPT: usize = 9;

/// What a start sets besides the configuration.
struct Beginning { at_462c: u32, at_4634: u32, at_58: Callback, started: Callback, second_output: u32, scaler_busy: u32 }

impl<S: Services + Unwritten> LiveView<'_, S> {
    /// Message `0x4002`: live view starts.
    pub fn start(&self, request: &StartRequest) {
        self.take(&request.configuration);
        self.begin(&Beginning {
            at_462c: request.at_462c.get(), at_4634: request.at_4634.get(), at_58: request.at_58.get(), started: request.started.get(),
            second_output: request.second_output.get(), scaler_busy: request.scaler_busy.get(),
        });
    }

    fn begin(&self, beginning: &Beginning) {
        let (state, services) = (self.state, &self.services);
        state.shot_pools.set(0);
        state.at_4f0c.iter().for_each(|word| word.set(0));
        state.at_462c.set(beginning.at_462c);
        state.at_4634.set(beginning.at_4634);
        self.callbacks.at_58.set(beginning.at_58);
        state.second_output.set(beginning.second_output);
        self.reset_requests(beginning.scaler_busy);
        state.at_4ba8.set(0);
        state.at_4c64.set(0);
        if state.scaler.get() == ScalerState::REFILLING { services.resume_scaler(); }
        if state.at_4694.get() != 0 { services.restart_scaler(); }
        state.at_4686.set(NONE);
        state.at_46a0.set(0);
        state.at_46a4.set(0);
        self.reset_focus_window();
        let overlay = state.channel.overlay.get() == 1;
        if overlay {
            services.clear_overlay();
            services.clear_overlay_counts();
            state.at_4ba0.set(1);
        }
        state.overlay_off.set(u32::from(!overlay));
        self.reset_scene_search();
        state.display_ready.set(1);
        self.reset_read_modes();
        self.callbacks.started.set(beginning.started);
        self.place_reductions();
        if state.cleared.get() == 0 {
            services.clear_frame_memory();
            state.cleared.set(1);
        }
        self.reset_counts();
        state.at_443c.set(1);
        state.placed.set(0);
        state.phase.set(Phase::STARTING);
        self.start_readout(Watcher::Live);
        self.reset_process();
        if state.settings.process.get() != Process::NONE { services.prepare_process(); }
        if state.reconfiguration.get() == Reconfiguration::FIRST_FIELD { state.reconfiguration.set(Reconfiguration::SECOND_FIELD); }
        if state.contrast.get() == Contrast::WANTED {
            services.start_contrast();
            state.contrast.set(Contrast::STARTED);
        }
        state.fields.set(state.fields.get().wrapping_add(1));
        services.attach(FieldCallback::First, &state.field_handle);
        services.attach(FieldCallback::Stage, &state.stage_handle);
    }

    /// Message `0x4004`: the view while the shutter button is half pressed. Its readout starts with the first field.
    ///
    /// Refused for the dial position Sport, whose frames may overlap in sensor mode 21: live view runs on, and `metered` is told so. The
    /// sender waits for that before it takes a release.
    pub fn start_metered(&self, request: &MeteredRequest) {
        let (state, services) = (self.state, &self.services);
        if request.configuration.channel.overlapped.get() != 0 {
            self.count_refusal();
            return self.resume(request.metered.get());
        }
        self.take(&request.configuration);
        state.at_4f0c.iter().for_each(|word| word.set(0));
        state.second_output.set(request.second_output.get());
        state.at_462c.set(request.at_462c.get());
        state.at_4634.set(request.at_4634.get());
        self.callbacks.at_58.set(request.at_58.get());
        self.reset_requests(request.scaler_busy.get());
        self.reset_focus_window();
        self.reset_read_modes();
        if state.channel.overlay.get() == 1 {
            services.clear_overlay();
            if state.at_4ba0.get() == 0 { services.clear_overlay_counts(); }
            state.at_4ba0.set(0);
            state.overlay_off.set(0);
        } else {
            state.overlay_off.set(1);
        }
        self.reset_process();
        self.callbacks.metered.set(request.metered.get());
        self.place_reductions();
        self.reset_counts();
        state.at_14.set(0);
        state.phase.set(Phase::METERED_STARTING);
        services.attach(FieldCallback::MeteredFirst, &state.field_handle);
        services.attach(FieldCallback::MeteredStage, &state.stage_handle);
    }

    /// At `0x17030f1`, up to 255.
    fn count_refusal(&self) {
        let count = self.state.first_change.unused();
        count.set(count.get().saturating_add(1));
    }

    /// Live view again as it was before the last stop, with what the controller was told meanwhile.
    fn resume(&self, started: Callback) {
        let state = self.state;
        let mut exposure = self.services.exposure();
        if self.services.mode_overlaps(exposure.mode) {
            exposure.mode = SensorMode::METERED;
            self.services.set_exposure(&exposure);
        }
        let readout = self.services.readout();
        state.channel.processing_option.set(readout.processing_option);
        state.channel.scan_limit.set(readout.scan_limit);
        state.settings.geometry_enabled.set(readout.geometry_enabled);
        state.settings.format.set(readout.format);
        state.settings.query_mode.set(readout.query_mode);
        for (kind, told) in state.settings.record_kinds.iter().zip(readout.record_kinds) { kind.set(told); }
        state.view.record_kind.set(readout.record_kind);
        self.begin(&Beginning {
            at_462c: state.saved_462c.get(), at_4634: state.saved_4634.get(), at_58: state.saved_callback_58.get(), started,
            second_output: state.second_output.get(), scaler_busy: state.scaler_busy.get(),
        });
    }

    fn take(&self, new: &Configuration) {
        let state = self.state;
        state.output.assign(&new.output);
        state.view.assign(&new.view);
        state.at_44c0.set(new.at_44c0.get());
        state.picture.assign(&new.picture);
        state.settings.assign(&new.settings);
        let kept = state.channel.kept.get();
        state.channel.assign(&new.channel);
        state.channel.kept.set(kept);
    }

    fn reset_requests(&self, scaler_busy: u32) {
        let state = self.state;
        state.at_464c.set(0);
        state.at_4658.set(0);
        state.faces_running.set(0);
        state.faces_stop.set(0);
        state.at_4664.set(NONE);
        state.at_4436.set(NONE);
        state.at_4bac.set(0);
        state.stopping.set(0);
        state.at_468c.set(0);
        state.scaler_busy.set(scaler_busy);
    }

    fn reset_focus_window(&self) {
        let state = self.state;
        state.focus_window.set(u32::from(state.scaler_busy.get() != 1 && state.second_output.get() != 0));
        let second: [u16; 3] = match state.channel.processing_option.get() {
            0x33 => [0x51e7, 0x51ea, 0x51ed],
            0x34 => [0x51e8, 0x51eb, 0x51ee],
            _ => [0x51e6, 0x51e9, 0x51ec],
        };
        for (limit, offset) in state.focus_limits.iter().zip([0x51d7, 0x51d8, 0x51d9].into_iter().chain(second)) { limit.set(self.services.configuration(offset)); }
        state.last_aperture.set(self.services.aperture_index());
        state.scaler_job.set(0);
        state.at_4ce0.set(0);
    }

    fn reset_scene_search(&self) {
        let state = self.state;
        state.scene_search.set(0);
        state.process_paused.set(0);
        state.scene_search_stop.set(0);
        for (index, word) in state.scene_search_memory.iter().enumerate() {
            if index != SCENE_SEARCH_KEPT { word.set(SCENE_SEARCH.get(index).copied().unwrap_or(0)); }
        }
        self.services.reset_scene_search_inputs();
    }

    pub(crate) fn reset_read_modes(&self) {
        const AT_4488: u16 = 0x6420;
        let (state, mode) = (self.state, self.state.output.mode.get());
        state.at_4478.set(mode);
        state.at_447c.set(mode);
        state.read_mode.set(mode);
        state.at_4484.set(0);
        state.at_4488.set(u32::from(self.services.configuration(AT_4488)));
        state.at_4498.set(0);
        self.keep_fields();
    }

    pub(crate) fn keep_fields(&self) { if self.state.keep_fields.get() == 0 { self.state.keep_fields.set(1); } }

    fn place_reductions(&self) {
        let state = self.state;
        let [pictures, movie] = &state.reduction_memory;
        let memory = if state.channel.movie.get() == 0 { pictures } else { movie };
        self.services.critical(|| pool::place_reductions(&state.reductions, memory.get()));
        state.at_4ef4.set(0);
    }

    fn reset_counts(&self) {
        let state = self.state;
        for count in [&state.fields, &state.seconds, &state.placements, &state.rotating] { count.set(0); }
        state.skip_field.set(1);
        for count in [&state.reducing, &state.first_fields, &state.second_fields] { count.set(0); }
    }

    fn reset_process(&self) {
        if self.state.settings.process.get() == Process::NONE { self.state.process_stop.set(0); } else { self.services.reset_process(); }
    }

    /// Gives the controller the first two buffers and every setting, and starts the readout.
    pub(crate) fn start_readout(&self, watcher: Watcher) {
        let (state, services) = (self.state, &self.services);
        self.follow_aperture();
        let Some((frame, display_index, display)) = self.next_buffers() else { return };
        services.set_selection(state.settings.selection.get());
        let (read, shown) = self.change_readout(|readout| {
            self.fill_readout(readout);
            readout.mode = state.read_mode.get();
            readout.processing_option = state.channel.processing_option.get();
            readout.scan_limit = state.channel.scan_limit.get();
            readout.triplet = self.balance(state.view.frame_size.get() == FrameSize::WIDE_A);
            readout.at_74 = 0;
            readout.record_kind = state.view.record_kind.get();
            readout.rate_companion = u32::from(state.channel.faces.get());
            readout.split = u32::from(state.channel.split.get());
            services.stamp(readout);
            (readout.frame, readout.display)
        });
        let (frame_line, display_address) = (first_line(frame, read), display.address.get());
        state.controller_answer.set(if state.view.frame_size.get() == FrameSize::WIDE_A {
            services.start_wide_readout(frame_line, display_address, watcher)
        } else {
            services.start_readout(frame_line, display_address, watcher)
        });
        self.note_frame_time(display_index, state.sensor_mode.get());
        state.sensor_mode.set(services.sensor_mode());
        note_sizes(frame, display, shown);
        state.shown_width.set(shown.width);
        state.shown_height.set(shown.height);
    }

    /// The white balance of the live picture, doubled when the exposure asks for it.
    pub(crate) fn balance(&self, wide: bool) -> [u16; 3] {
        let state = self.state;
        let mut triplet = self.triplet();
        if state.balance_doubled.get() == 1 && !wide { triplet = triplet.map(|value| value << 1); }
        self.services.balance(state.settings.record_code.get(), triplet, state.settings.at_78.get())
    }

    pub(crate) fn triplet(&self) -> [u16; 3] {
        let [first, second, third] = &self.state.settings.triplet;
        [first.get(), second.get(), third.get()]
    }

    /// What a view and a shot have in common.
    pub(crate) fn fill_readout(&self, readout: &mut Readout) {
        let (state, settings) = (self.state, &self.state.settings);
        (readout.frame, readout.display) = self.picture_sizes();
        if state.channel.movie.get() == 1 && !matches!(state.view.frame_size.get(), FrameSize::WIDE_A | FrameSize::WIDE_B | FrameSize::SMALL_SECOND) { readout.source = readout.frame; }
        readout.window = [state.output.window[0].get(), state.output.window[1].get()];
        readout.geometry_enabled = settings.geometry_enabled.get();
        readout.geometry_kind = settings.geometry_kind.get();
        readout.at_44 = settings.at_44.get();
        readout.record_code = settings.record_code.get();
        readout.at_4c = state.channel.at_4c.get();
        readout.tracking = state.picture.tracking.get();
        readout.output_flags = state.picture.output_flags.get();
        readout.format = settings.format.get();
        readout.scan_selection = settings.scan_selection.get();
        readout.query_mode = settings.query_mode.get();
        readout.record_kinds = [settings.record_kinds[0].get(), settings.record_kinds[1].get()];
        readout.at_70 = settings.at_70.get();
        readout.at_78 = settings.at_78.get();
        readout.processing_level = u32::from(settings.process.get().0);
        readout.at_ac = 0;
        readout.rate = settings.rate.get();
        readout.split_second = u32::from(settings.split_second.get());
    }

    pub(crate) fn picture_sizes(&self) -> (Size, Size) {
        const DISPLAY: Size = Size { height: 480, width: 720 };
        const LOW_DISPLAY: Size = Size { height: 405, width: 720 };
        let view = &self.state.view;
        match view.frame_size.get() {
            FrameSize::WIDE_A | FrameSize::WIDE_B => (DISPLAY, DISPLAY),
            size if size != FrameSize::SMALL_SECOND && self.state.channel.movie.get() == 1 => match view.record_kind.get() {
                4 | 8..=10 => (FRAME, DISPLAY),
                6 => (Size { height: 720, width: 1280 }, LOW_DISPLAY),
                _ => (Size { height: 1080, width: 1920 }, LOW_DISPLAY),
            },
            _ => (Size { height: 426, width: 640 }, DISPLAY),
        }
    }
}
