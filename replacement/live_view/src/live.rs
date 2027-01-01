use crate::{pool, services::{Placement, Plane, Readout, Reducing, Services, Size, Watcher}, state::*};
use xm1_image_messages::LiveViewOperation;

/// Parts of the live view that stock's code still runs.
pub trait Unwritten {
    /// `0x102de7c`.
    fn change_area(&self);
    /// `0x102a12c`.
    fn change_configuration(&self);
    /// `0x10321dc`.
    fn start_contrast(&self);
    /// `0x1036ba4`.
    fn follow_focus_window(&self);
    /// `0x103eb78`.
    fn count_process(&self);
    /// `0x103d23c`.
    fn run_process(&self);
    /// `0x10307d0`.
    fn feed_second_output(&self);
    /// `0x1035aa0`.
    fn start_focus_window(&self);
    /// `0x102e978` with the second field's callback.
    fn start_movie_press_readout(&self);
    /// `0x102eeb4`.
    fn aim_movie_sensor(&self);
    /// `0x1040ee0` and `0x104147c`.
    fn turn_movie_pools(&self);
    /// `0x1041608` and `0x102fe34`.
    fn show_movie_press(&self);
    /// `0x1030008`.
    fn rest_movie_press(&self);
    /// `0x102ffb0`.
    fn stop_movie_press(&self);
    /// `0x1042de0`.
    fn prepare_focus_copies(&self);
    /// `0x10430f8`.
    fn shape_focus_copies(&self);
    /// `0x1042f28` for the frame that `0x1042c9c` finds.
    fn copy_for_focus(&self);
    /// `0x1042e24`.
    fn end_focus_copies(&self);
    /// `0x10301a4`, for the movie's phases.
    fn finish_movie_stop(&self);
    /// `0x10321b0`.
    fn stop_contrast(&self);
    /// `0x1037a60`.
    fn clear_overlay(&self);
    /// `0x10393b4`.
    fn clear_overlay_counts(&self);
    /// `0xf4ebf0`.
    fn stop_scene_search(&self);
    /// `0xf4ec04`.
    fn reset_scene_search_inputs(&self);
    /// `0x105182c`.
    fn stop_scaler_job(&self);
    /// `0x1035e20`.
    fn abandon_scaler(&self);
    /// `0x10369c4`.
    fn resume_scaler(&self);
    /// `0x1036518`.
    fn restart_scaler(&self);
    /// `0x103c618`.
    fn reset_process(&self);
    /// `0x103c91c`.
    fn prepare_process(&self);
    /// `0x1042c38`.
    fn clear_frame_memory(&self);
    /// `0x103743c`.
    fn draw_overlay(&self);
    /// `0x1035f6c`.
    fn step_scaler(&self);
    /// `0x1030ed4`.
    fn search_faces(&self);
    /// `0x102cae4`. Whether the display took the picture.
    fn place_movie_picture(&self) -> bool;
    /// `0x1031664`.
    fn reduce_movie_frame(&self);
    /// `0x740b18`.
    fn tell_movie_zoom(&self);
}

pub struct LiveView<'a, S> {
    pub state: &'a State,
    pub callbacks: &'a Callbacks,
    /// Not 0 while an overlay is held back: stock's word at `0x17037cc`.
    pub overlay_held: &'a crate::Shared<u32>,
    /// The face search's two flags at `0x170332c`.
    pub face_search: &'a FaceSearch,
    pub services: S,
}

/// The head of the face search's request.
#[repr(C)]
pub struct FaceSearch {
    pub running: crate::Shared<u32>,
    _0: [u8; 6],
    pub skip_once: crate::Shared<u8>,
}

pub(crate) const FRAME: Size = Size { height: 480, width: 640 };

impl<S: Services + Unwritten> LiveView<'_, S> {
    /// The sensor began a frame's first field. In an interrupt.
    pub fn first_field(&self) {
        let state = self.state;
        state.first_fields.set(state.first_fields.get().wrapping_add(1));
        let phase = state.phase.get();
        if phase != Phase::STARTING && phase != Phase::RUNNING { return; }
        if state.reconfiguration.get() == Reconfiguration::IDLE { self.aim_sensor(); }
        self.services.post_from_interrupt(LiveViewOperation::LiveFrameFirst);
        if phase == Phase::STARTING { state.fields.set(state.fields.get().wrapping_add(1)); }
    }

    /// The sensor began a frame's second field. In an interrupt.
    pub fn second_field(&self) {
        let state = self.state;
        if state.fields.get() < 2 { return; }
        state.second_fields.set(state.second_fields.get().wrapping_add(1));
        match state.phase.get() {
            Phase::STARTING | Phase::RUNNING => {
                state.rotating.set(1);
                self.turn_pools();
            }
            Phase::STOPPING => {}
            _ => return,
        }
        self.services.post_from_interrupt(LiveViewOperation::LiveFrameSecond);
    }

    /// The display began a frame. In an interrupt.
    pub fn display_signal(&self) {
        match self.state.phase.get() {
            Phase::STARTING | Phase::RUNNING => {
                self.follow_display();
            }
            Phase::STOPPING => {}
            _ => return,
        }
        self.services.post_from_interrupt(LiveViewOperation::LiveDisplaySignal);
    }

    /// The copies that [`Services::reduce`] started are there.
    pub fn reduced(&self) {
        let state = self.state;
        self.services.critical(|| pool::release_reductions(&state.reductions, Users::REDUCTION_TARGET));
        self.services.critical(|| pool::end_reduction(&state.reductions));
        self.services.critical(|| pool::release(&state.frame_buffers, Users::REDUCTION_SOURCE));
        self.services.post(LiveViewOperation::FrameShown);
    }

    pub fn on_first_field(&self) {
        let state = self.state;
        let phase = state.phase.get();
        if phase != Phase::STARTING && phase != Phase::RUNNING { return; }
        if phase == Phase::RUNNING && state.area_change.get() == 1 { self.services.change_area(); }
        if state.configuration_change.get() == 1 { self.services.change_configuration(); }
        match state.reconfiguration.get() {
            Reconfiguration::FIRST_FIELD => state.reconfiguration.set(Reconfiguration::SECOND_FIELD),
            Reconfiguration::SECOND_FIELD => state.reconfiguration.set(Reconfiguration::THIRD_FIELD),
            _ => {}
        }
        if state.contrast.get() == Contrast::WANTED {
            self.services.start_contrast();
            state.contrast.set(Contrast::STARTED);
        }
        if state.focus_window.get() != 0 { self.services.follow_focus_window(); }
    }

    pub fn on_second_field(&self) {
        let state = self.state;
        if state.fields.get() == 0 { return; }
        match state.phase.get() {
            Phase::STOPPING => self.come_to_rest(),
            phase @ (Phase::STARTING | Phase::RUNNING) => {
                self.advance_process();
                if phase == Phase::STARTING { state.seconds.set(state.seconds.get().wrapping_add(1)); }
                self.reduce_newest();
                if phase == Phase::STARTING && state.seconds.get() == 1 { self.services.start_display_signals(Watcher::Live); }
                self.fill_second_output();
                if phase == Phase::STARTING { self.open_focus_window(); }
            }
            _ => {}
        }
        if state.reconfiguration.get() == Reconfiguration::THIRD_FIELD { state.reconfiguration.set(Reconfiguration::DONE); }
    }

    pub fn on_display_signal(&self) {
        let state = self.state;
        if state.seconds.get() == 0 { return; }
        match state.phase.get() {
            Phase::RUNNING => {
                self.answer(&state.first_change, &self.callbacks.first_changed);
                self.answer(&state.second_change, &self.callbacks.second_changed);
            }
            Phase::STARTING => {
                if state.settings.process.get() == Process::C { state.placed.set(1); } else if state.placed.get() != 1 && state.picture.blank.get() != 1 { return; }
                if state.contrast.get() == Contrast::STARTED || state.display_ready.get() != 1 { return; }
                state.phase.set(Phase::RUNNING);
                self.services.call(self.callbacks.started.get(), 0);
            }
            _ => {}
        }
    }

    pub fn on_reduced(&self) {
        let state = self.state;
        state.reducing.set(0);
        let requests = state.stop_requests.get();
        if requests.has(StopRequests::REDUCTION) {
            state.stop_requests.set(requests.without(StopRequests::REDUCTION));
            if state.stop_requests.get() == StopRequests::NONE { self.finish_stop(); }
            return;
        }
        if self.overlay_due() { self.services.draw_overlay(); }
        if self.faces_due() { self.services.search_faces(); }
        state.scaler_step.set(1);
        if matches!(state.scaler.get(), ScalerState::READY | ScalerState::REFILLING) { self.services.step_scaler(); }
    }

    /// Gives the sensor the buffers and settings of the frame that begins.
    pub(crate) fn aim_sensor(&self) {
        let (state, services) = (self.state, &self.services);
        let Some((frame_index, frame, display_index, display)) = self.next_buffers() else { return };
        if state.size_change.get() == Progress::WANTED {
            self.change_readout(|readout| {
                (readout.frame, readout.display) = self.picture_sizes();
                readout.source = readout.frame;
            });
            state.size_change.set(Progress::SENT);
        }
        self.change_readout(|readout| {
            readout.mode = state.read_mode.get();
            readout.window = [state.output.window[0].get(), state.output.window[1].get()];
        });
        self.settle_exposure();
        let (read, shown) = self.change_readout(|readout| {
            services.stamp(readout);
            readout.output_flags = state.picture.output_flags.get();
            (readout.frame, readout.display)
        });

        services.set_targets(first_line(frame, read), display.address.get());
        self.note_sizes(frame_index, display, shown);
        let mode = services.sensor_mode();
        state.sensor_mode.set(mode);
        self.note_frame_time(display_index, mode);

        if state.size_change.get() == Progress::SENT {
            state.size_change.set(Progress::IDLE);
            self.answer_once(&self.callbacks.size_changed);
        }
    }

    /// The buffers for the exposure that comes next, each with its index.
    pub(crate) fn next_buffers(&self) -> Option<(usize, &Buffer, usize, &Buffer)> {
        let (state, services) = (self.state, &self.services);
        let given = self.given();
        let next = |buffers| services.critical(|| pool::next(buffers, state.first_fields.get() > state.second_fields.get().wrapping_add(1), given));
        let (frame, display) = (next(self.frames()), next(&state.display_buffers));
        self.end_skip();
        let ((frame_index, frame), (index, display)) = (frame?, display?);
        Some((frame_index, frame, index, display))
    }

    fn frames(&self) -> &[Buffer] {
        let state = self.state;
        if matches!(state.phase.get(), Phase::PRESS_STARTING | Phase::PRESS_RUNNING) { &state.press_buffers } else { &state.frame_buffers }
    }

    pub(crate) fn given(&self) -> BufferState { if self.state.skip_field.get() == 1 { BufferState::FILLED } else { BufferState::FILLING } }

    pub(crate) fn end_skip(&self) { if self.state.skip_field.get() == 1 { self.state.skip_field.set(0); } }

    pub(crate) fn note_frame_time(&self, display: usize, mode: SensorMode) {
        if let (Some(time), Some(slot)) = (self.services.frame_time(mode), self.state.frame_times.get(display)) { slot.set(time); }
    }

    /// As stock, which notes the size of a frame in `press_buffers` at its index in `frame_buffers`.
    pub(crate) fn note_sizes(&self, frame: usize, display: &Buffer, shown: Size) {
        if let Some(frame) = self.state.frame_buffers.get(frame) {
            frame.width.set(FRAME.width);
            frame.height.set(FRAME.height);
        }
        display.width.set(shown.width);
        display.height.set(shown.height);
    }

    /// The pools after a second field.
    pub(crate) fn turn_pools(&self) {
        let state = self.state;
        for buffers in [self.frames(), &state.display_buffers] {
            self.services.critical(|| pool::turn(buffers, state.keep_fields.get() == 1, state.first_fields.get(), state.second_fields.get()));
        }
        state.rotating.set(0);
    }

    /// What the display's signal changes in both views.
    #[inline(always)]
    pub(crate) fn follow_display(&self) {
        self.turn_display();
        if self.state.settings.process.get() != Process::C || self.state.process_ready.get() != 0 {
            self.place_picture();
            self.send_changes();
        }
    }

    /// Not inlined: on the interrupt stack the callers' changes must not each hold their 200 bytes at once.
    #[inline(never)]
    pub(crate) fn change_readout<R>(&self, change: impl FnOnce(&mut Readout) -> R) -> R {
        let mut readout = self.services.readout();
        let result = change(&mut readout);
        self.services.set_readout(&readout);
        result
    }

    /// Not inlined, as `change_readout`.
    #[inline(never)]
    /// The controller's exposure with the lens as it stands. A sensor mode with overlapping frames becomes the ordinary one: this unit
    /// has no pools for the second frame.
    pub(crate) fn settle_exposure(&self) {
        let services = &self.services;
        let mut exposure = services.exposure();
        if services.mode_overlaps(exposure.mode) { exposure.mode = SensorMode::METERED; }
        exposure.zoom_index = services.zoom_index();
        exposure.focus_position = services.focus_position();
        services.set_exposure(&exposure);
    }

    /// Not inlined, as `change_readout`.
    #[inline(never)]
    fn turn_display(&self) {
        let state = self.state;
        self.services.critical(|| {
            if self.processed() { pool::show_processed(&state.display_buffers); } else {
                pool::show(&state.display_buffers, if state.rotating.get() == 1 { BufferState::FILLED } else { BufferState::NEWEST });
            }
        });
    }

    /// Not inlined, as `change_readout`.
    #[inline(never)]
    fn place_picture(&self) {
        let (state, services) = (self.state, &self.services);
        if let Some(shown) = services.critical(|| state.display_buffers.iter().position(|buffer| buffer.state.get() == BufferState::SHOWN)) {
            state.shown.set(shown as u16);
            let placed = if state.channel.movie.get() == 0 { services.place(&self.placement(shown)) } else { services.place_movie_picture() };
            state.placed.set(u32::from(placed));
            if state.placements.get() == 0 { state.placements.set(1); }
            let blank = state.picture.blank.get() == 1;
            if blank { state.placed.set(0); }
            services.set_picture_shown(placed && !blank);
            services.flush_display();
        }
    }

    fn send_changes(&self) {
        let (state, services) = (self.state, &self.services);
        if state.second_change.progress.get() == Progress::WANTED {
            self.change_readout(|readout| readout.output_flags = state.picture.output_flags.get());
            services.set_picture_shown(state.picture.blank.get() == 1);
            services.flush_display();
            state.second_change.progress.set(Progress::SENT);
        }
        if state.first_change.progress.get() == Progress::WANTED { state.first_change.progress.set(Progress::SENT); }
    }

    fn placement(&self, shown: usize) -> Placement {
        let state = self.state;
        // Stock's index runs on from the four small buffers into the display's.
        let skipped = if state.view.frame_size.get() == FrameSize::SMALL_SECOND { 0 } else { state.small_buffers.len() };
        let (address, height, width) = state.small_buffers.iter().chain(&state.display_buffers).nth(skipped + shown).map_or((0, 0, 0), |buffer| (buffer.address.get(), buffer.height.get(), buffer.width.get()));
        let margins = match state.view.aspect.get() {
            Aspect::SIXTEEN_BY_NINE => [37, 38, 0, 0],
            Aspect::SQUARE => [0, 0, 120, 120],
            _ => [0; 4],
        };
        Placement { address, height, width, margins, area_height: FRAME.height, area_width: 720, area_left: 0, area_top: 0, fixed: [1; 4], fixed_last: 0 }
    }

    /// Two display signals after a change went out, its asker hears of it.
    pub(crate) fn answer(&self, change: &Delayed, callback: &crate::Shared<Callback>) {
        if change.progress.get() != Progress::SENT { return; }
        if change.signals.get() == 2 {
            change.progress.set(Progress::IDLE);
            self.answer_once(callback);
            change.signals.set(0);
        } else {
            change.signals.set(change.signals.get().wrapping_add(1));
        }
    }

    fn answer_once(&self, callback: &crate::Shared<Callback>) {
        let asker = callback.get();
        if asker == Callback(0) { return; }
        self.services.call(asker, 0);
        callback.set(Callback(0));
    }

    /// Whether an extra stage fills the display's buffers.
    fn processed(&self) -> bool {
        match self.state.settings.process.get() {
            Process::A | Process::B => !self.services.mode_is_extended(self.state.sensor_mode.get()),
            Process::C | Process::D => true,
            _ => false,
        }
    }

    pub(crate) fn advance_process(&self) {
        if self.state.settings.process.get() == Process::C { self.services.count_process(); }
        if self.process_due() { self.services.run_process(); }
    }

    pub(crate) fn open_focus_window(&self) {
        if self.state.focus_window.get() != 0 && self.state.scaler_busy.get() == 0 { self.services.start_focus_window(); }
    }

    fn process_due(&self) -> bool {
        let state = self.state;
        self.processed() && state.process_running.get() != 1 && state.process_locked.get() != 1 && state.stopping.get() == 0 && state.process_paused.get() == 0
    }

    pub(crate) fn reduce_newest(&self) {
        let (state, services) = (self.state, &self.services);
        if state.channel.movie.get() != 0 { return services.reduce_movie_frame(); }
        if state.reducing.get() == 1 || state.stopping.get() == 1 || matches!(state.view.record_kind.get(), 8..=10) { return; }
        let Some(source) = services.critical(|| pool::first(&state.frame_buffers, BufferState::NEWEST)) else { return };
        let Some(target) = services.critical(|| pool::begin_reduction(&state.reductions)) else { return };
        let [half, quarter, eighth, sixteenth, small] = &target.addresses;
        let reducing = Reducing {
            source: Plane::new(source.address.get(), 640),
            targets: [Plane::new(half.get(), 320), Plane::new(quarter.get(), 160), Plane::new(eighth.get(), 80), Plane::new(sixteenth.get(), 40), Plane::new(small.get(), 64)],
        };
        services.critical(|| target.users.set(target.users.get().with(Users::REDUCTION_TARGET)));
        services.critical(|| source.users.set(source.users.get().with(Users::REDUCTION_SOURCE)));
        state.reducing.set(1);
        services.reduce(&reducing);
    }

    pub(crate) fn fill_second_output(&self) {
        let state = self.state;
        let wanted = state.second_output.get() == 1 || matches!(state.phase.get(), Phase::METERED_STARTING | Phase::METERED_RUNNING);
        if wanted && (state.channel.movie.get() != 1 || state.movie_width.get() == FRAME.width) { self.services.feed_second_output(); }
    }

    fn overlay_due(&self) -> bool {
        let state = self.state;
        state.overlay_wanted.get() != 0 && state.stopping.get() == 0 && self.overlay_held.get() == 0
            && matches!(state.phase.get(), Phase::STARTING | Phase::RUNNING | Phase::METERED_STARTING | Phase::METERED_RUNNING)
    }

    fn faces_due(&self) -> bool {
        if self.state.channel.movie.get() != 0 { return false; }
        let (wanted, running) = (self.state.channel.faces.get() == 1, self.face_search.running.get());
        if !wanted {
            if running == 1 { self.face_search.skip_once.set(1); }
            return false;
        }
        if running != 0 { return false; }
        if self.face_search.skip_once.get() == 1 {
            self.face_search.skip_once.set(0);
            return false;
        }
        true
    }
}

/// Where the first line of a picture of `read`'s size goes: a picture of fewer lines lies in the middle of its buffer.
pub(crate) fn first_line(frame: &Buffer, read: Size) -> u32 {
    let address = frame.address.get();
    if address == 0 || read.width != FRAME.width { return address; }
    address.wrapping_add((FRAME.height.wrapping_sub(read.height) >> 1).wrapping_mul(2 * FRAME.width))
}

