use crate::{pool, services::{Placement, Plane, Readout, Reducing, Services, Size}, state::*};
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
    /// `0x102fc44`.
    fn paired_second_field(&self);
    /// `0x10301a4`.
    fn finish_stop(&self);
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

const STOP_ON_REDUCTION: u16 = 0x800;
const FRAME: Size = Size { height: 480, width: 640 };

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
                for buffers in [&state.frame_buffers[..], &state.display_buffers[..]] {
                    self.services.critical(|| pool::turn(buffers, state.keep_fields.get() == 1, state.first_fields.get(), state.second_fields.get()));
                }
                state.rotating.set(0);
            }
            Phase::PAIRED => {}
            _ => return,
        }
        self.services.post_from_interrupt(LiveViewOperation::LiveFrameSecond);
    }

    /// The display began a frame. In an interrupt.
    pub fn display_signal(&self) {
        match self.state.phase.get() {
            Phase::STARTING | Phase::RUNNING => {
                self.turn_display();
                if self.state.process.get() != Process::C || self.state.process_ready.get() != 0 {
                    self.place_picture();
                    self.send_changes();
                }
            }
            Phase::PAIRED => {}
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
            Phase::PAIRED => self.services.paired_second_field(),
            phase @ (Phase::STARTING | Phase::RUNNING) => {
                if state.process.get() == Process::C { self.services.count_process(); }
                if self.process_due() { self.services.run_process(); }
                if phase == Phase::STARTING { state.seconds.set(state.seconds.get().wrapping_add(1)); }
                self.reduce_newest();
                if phase == Phase::STARTING && state.seconds.get() == 1 { self.services.start_display_signals(); }
                if state.second_output.get() == 1 && (state.movie.get() != 1 || state.movie_width.get() == FRAME.width) { self.services.feed_second_output(); }
                if phase == Phase::STARTING && state.focus_window.get() != 0 && state.scaler_busy.get() == 0 { self.services.start_focus_window(); }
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
                if state.process.get() == Process::C { state.placed.set(1); } else if state.placed.get() != 1 && state.blank.get() != 1 { return; }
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
        if requests & STOP_ON_REDUCTION != 0 {
            state.stop_requests.set(requests & !STOP_ON_REDUCTION);
            if requests & !STOP_ON_REDUCTION == 0 { self.services.finish_stop(); }
            return;
        }
        if self.overlay_due() { self.services.draw_overlay(); }
        if self.faces_due() { self.services.search_faces(); }
        state.scaler_step.set(1);
        if matches!(state.scaler.get(), ScalerState::READY | ScalerState::REFILLING) { self.services.step_scaler(); }
    }

    /// Gives the sensor the buffers and settings of the frame that begins.
    fn aim_sensor(&self) {
        let (state, services) = (self.state, &self.services);
        let given = if state.skip_field.get() == 1 { BufferState::FILLED } else { BufferState::FILLING };
        let next = |buffers| services.critical(|| pool::next(buffers, state.first_fields.get() > state.second_fields.get().wrapping_add(1), given));
        let (frame, display) = (next(&state.frame_buffers), next(&state.display_buffers));
        if state.skip_field.get() == 1 { state.skip_field.set(0); }
        let (Some((_, frame)), Some((display_index, display))) = (frame, display) else { return };
        if state.size_change.get() == Progress::WANTED {
            self.change_readout(|readout| {
                (readout.frame, readout.display) = self.picture_sizes();
                readout.source = readout.frame;
            });
            state.size_change.set(Progress::SENT);
        }
        self.change_readout(|readout| {
            readout.mode = state.read_mode.get();
            readout.window = [state.read_window[0].get(), state.read_window[1].get()];
        });
        self.follow_aperture();
        let (read, shown) = self.change_readout(|readout| {
            services.stamp(readout);
            readout.output_flags = state.output_flags.get();
            (readout.frame, readout.display)
        });

        let mut frame_address = frame.address.get();
        if frame_address != 0 && read.width == FRAME.width {
            // A frame of fewer lines lies in the middle of its buffer.
            frame_address = frame_address.wrapping_add((FRAME.height.wrapping_sub(read.height) >> 1).wrapping_mul(2 * FRAME.width));
        }
        services.set_targets(frame_address, display.address.get());
        frame.width.set(FRAME.width);
        frame.height.set(FRAME.height);
        display.width.set(shown.width);
        display.height.set(shown.height);
        let mode = services.sensor_mode();
        state.sensor_mode.set(mode);
        if let (Some(time), Some(slot)) = (services.frame_time(mode), state.frame_times.get(display_index)) { slot.set(time); }

        if state.size_change.get() == Progress::SENT {
            state.size_change.set(Progress::IDLE);
            self.answer_once(&self.callbacks.size_changed);
        }
    }

    fn picture_sizes(&self) -> (Size, Size) {
        const DISPLAY: Size = Size { height: 480, width: 720 };
        const LOW_DISPLAY: Size = Size { height: 405, width: 720 };
        let state = self.state;
        match state.frame_size.get() {
            FrameSize::WIDE_A | FrameSize::WIDE_B => (DISPLAY, DISPLAY),
            size if size != FrameSize::SMALL_SECOND && state.movie.get() == 1 => match state.record_kind.get() {
                4 | 8..=10 => (FRAME, DISPLAY),
                6 => (Size { height: 720, width: 1280 }, LOW_DISPLAY),
                _ => (Size { height: 1080, width: 1920 }, LOW_DISPLAY),
            },
            _ => (Size { height: 426, width: 640 }, DISPLAY),
        }
    }

    /// Not inlined: on the interrupt stack the callers' changes must not each hold their 200 bytes at once.
    #[inline(never)]
    fn change_readout<R>(&self, change: impl FnOnce(&mut Readout) -> R) -> R {
        let mut readout = self.services.readout();
        let result = change(&mut readout);
        self.services.set_readout(&readout);
        result
    }

    /// Not inlined, as `change_readout`.
    #[inline(never)]
    fn follow_aperture(&self) {
        let services = &self.services;
        let mut exposure = services.exposure();
        exposure.aperture_index = services.aperture_index();
        exposure.aperture_position = services.aperture_position();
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
            let placed = if state.movie.get() == 0 { services.place(&self.placement(shown)) } else { services.place_movie_picture() };
            state.placed.set(u32::from(placed));
            if state.placements.get() == 0 { state.placements.set(1); }
            let blank = state.blank.get() == 1;
            if blank { state.placed.set(0); }
            services.set_picture_shown(placed && !blank);
            services.flush_display();
        }
    }

    fn send_changes(&self) {
        let (state, services) = (self.state, &self.services);
        if state.second_change.progress.get() == Progress::WANTED {
            self.change_readout(|readout| readout.output_flags = state.output_flags.get());
            services.set_picture_shown(state.blank.get() == 1);
            services.flush_display();
            state.second_change.progress.set(Progress::SENT);
        }
        if state.first_change.progress.get() == Progress::WANTED { state.first_change.progress.set(Progress::SENT); }
    }

    fn placement(&self, shown: usize) -> Placement {
        let state = self.state;
        // Stock's index runs on from the four small buffers into the display's.
        let skipped = if state.frame_size.get() == FrameSize::SMALL_SECOND { 0 } else { state.small_buffers.len() };
        let (address, height, width) = state.small_buffers.iter().chain(&state.display_buffers).nth(skipped + shown).map_or((0, 0, 0), |buffer| (buffer.address.get(), buffer.height.get(), buffer.width.get()));
        let margins = match state.aspect.get() {
            Aspect::SIXTEEN_BY_NINE => [37, 38, 0, 0],
            Aspect::SQUARE => [0, 0, 120, 120],
            _ => [0; 4],
        };
        Placement { address, height, width, margins, area_height: FRAME.height, area_width: 720, area_left: 0, area_top: 0, fixed: [1; 4], fixed_last: 0 }
    }

    /// Two display signals after a change went out, its asker hears of it.
    fn answer(&self, change: &Delayed, callback: &crate::Shared<Callback>) {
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
        match self.state.process.get() {
            Process::A | Process::B => !self.services.mode_is_extended(self.state.sensor_mode.get()),
            Process::C | Process::D => true,
            _ => false,
        }
    }

    fn process_due(&self) -> bool {
        let state = self.state;
        self.processed() && state.process_running.get() != 1 && state.process_locked.get() != 1 && state.stopping.get() == 0 && state.process_paused.get() == 0
    }

    fn reduce_newest(&self) {
        let (state, services) = (self.state, &self.services);
        if state.movie.get() != 0 { return services.reduce_movie_frame(); }
        if state.reducing.get() == 1 || state.stopping.get() == 1 || matches!(state.record_kind.get(), 8..=10) { return; }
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

    fn overlay_due(&self) -> bool {
        let state = self.state;
        state.overlay_wanted.get() != 0 && state.stopping.get() == 0 && self.overlay_held.get() == 0
            && matches!(state.phase.get(), Phase::STARTING | Phase::RUNNING | Phase::SCALED | Phase::SCALED_RUNNING)
    }

    fn faces_due(&self) -> bool {
        if self.state.movie.get() != 0 { return false; }
        let (wanted, running) = (self.state.faces.get() == 1, self.face_search.running.get());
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
