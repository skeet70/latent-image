use crate::{pool, live::*, services::Services, Shared, state::*};

/// `0x4007`.
#[repr(C)]
pub struct StopRequest {
    ending: Shared<Ending>,
    pending: Shared<u32>,
    stopped: Shared<Callback>,
}

/// The result of a start that a stop cut off.
const CUT_OFF: i32 = -94;

impl<S: Services + Unwritten> LiveView<'_, S> {
    /// Message `0x4007`. Whatever still runs ends first; the last of it calls `finish_stop`.
    pub fn stop(&self, request: &StopRequest) {
        let (state, services) = (self.state, &self.services);
        state.ending.set(request.ending.get());
        state.stop_pending.set(request.pending.get());
        self.callbacks.stopped.set(request.stopped.get());
        state.stopping.set(1);
        state.at_4c64.set(1);
        state.scene_search_stop.set(1);

        let phase = state.phase.get();
        let at_once = request.pending.get() == 0 || phase == Phase::METERED_RUNNING;
        let picture = state.channel.movie.get() == 0 && !matches!(phase, Phase::PRESS_STARTING | Phase::PRESS_RUNNING);
        let mut waits = state.stop_requests.get().with_if(StopRequests::PAUSED_PROCESS, state.process_paused.get() != 0 && picture);
        if state.scene_search.get() != 0 && request.pending.get() != 0 {
            waits = waits.with(StopRequests::SCENE_SEARCH);
            services.stop_scene_search();
        }
        waits = waits.with_if(StopRequests::OVERLAY, state.overlay_drawing.get() != 0 && picture).with_if(StopRequests::AT_4B84, state.at_4b84.get() != 0);
        if state.overlay_off.get() == 0 {
            state.overlay_off.set(2);
            if state.at_4b88.get() != 0 { waits = waits.with_if(StopRequests::AT_4B88, !at_once); } else if at_once { state.overlay_flush.set(1); }
        }
        if state.process_running.get() == 1 {
            state.process_stop.set(1);
            waits = waits.with(StopRequests::PROCESS);
        } else if at_once {
            state.at_4ea8.set(1);
        }
        waits = waits.with_if(StopRequests::AT_4BA4, state.at_4ba4.get() == 1).with_if(StopRequests::REDUCTION, state.reducing.get() == 1).with_if(StopRequests::AT_4EF8, state.at_4ef8.get() == 1);
        if self.stop_scaler() { waits = waits.with(StopRequests::SCALER); }
        if state.faces_running.get() == 1 {
            state.faces_stop.set(1);
            waits = waits.with(StopRequests::FACES);
        }
        if state.at_4ba8.get() == 1 {
            state.at_4bac.set(1);
            waits = waits.with(StopRequests::AT_4BA8);
        }
        state.stop_requests.set(waits);
        if waits == StopRequests::NONE { self.finish_stop(); }
        if state.channel.movie.get() == 1 && request.ending.get() == Ending::HIDE { services.release_movie_aperture(); }
    }

    /// Whether the scaler still works on a frame.
    fn stop_scaler(&self) -> bool {
        let (state, services) = (self.state, &self.services);
        let (scaler, focus) = (state.scaler.get().0, state.focus_window.get() != 0);
        if focus && state.scaler_job.get() != 0 {
            services.stop_scaler_job();
            state.scaler_job.set(0);
        }
        let busy = if focus { matches!(scaler, 2..=9) } else { matches!(scaler, 2 | 4..=9) };
        if busy { state.scaler_stop.set(1); }
        if focus && matches!(scaler, 2..=5) { services.abandon_scaler(); }
        busy
    }

    /// Nothing runs any more that reads live view's frames.
    pub(crate) fn finish_stop(&self) {
        let services = &self.services;
        match self.state.phase.get() {
            Phase::HOLDING => {
                if self.state.ending.get() == Ending::HIDE { self.hide_held_picture(); }
                self.report_stopped();
            }
            Phase::STARTING => {
                self.report_started(CUT_OFF);
                self.end_view();
            }
            Phase::RUNNING | Phase::METERED_RUNNING => self.end_view(),
            Phase::PRESS_RUNNING => services.finish_press_stop(),
            Phase::MOVIE_RUNNING | Phase::MOVIE_RECORDING => services.finish_movie_stop(),
            _ => self.report_stopped(),
        }
    }

    /// Ends the interrupts and the readout. The second field that still comes ends the stop.
    fn end_view(&self) {
        let (state, services) = (self.state, &self.services);
        state.phase.set(Phase::STOPPING);
        state.stopping.set(0);
        if state.contrast.get() == Contrast::MEASURING {
            services.stop_contrast();
            state.contrast.set(Contrast::WANTED);
        }
        if state.reconfiguration.get() != Reconfiguration::IDLE { state.reconfiguration.set(Reconfiguration::FIRST_FIELD); }
        services.detach_field(state.field_handle.get());
        services.detach_stage(state.stage_handle.get());
        services.stop_display_signals();
        services.stop_readout();
        if state.ending.get() == Ending::HIDE {
            services.set_picture_shown(false);
            services.flush_display();
        }
        if state.scene_search.get() != 0 {
            state.scene_search_stop.set(1);
            services.stop_scene_search();
        }
        state.overlay_flush.set(0);
        state.at_4ea8.set(0);
    }

    /// The last field after a stop: the picture stays or goes, and the stop is answered.
    pub(crate) fn come_to_rest(&self) {
        let state = self.state;
        self.keep_fields();
        self.save_requests();
        if state.ending.get() == Ending::HIDE {
            self.clear_pools();
            state.shown.set(NO_BUFFER);
            state.phase.set(Phase::IDLE);
        } else {
            self.keep_shown_picture();
            state.phase.set(Phase::HOLDING);
        }
        self.report_stopped();
    }

    fn hide_held_picture(&self) {
        let state = self.state;
        self.services.set_picture_shown(false);
        self.services.flush_display();
        self.clear_pools();
        self.services.critical(|| {
            pool::clear(&state.movie_buffers);
            pool::clear(&state.movie_small_buffers);
            pool::clear_side(&state.movie_side_buffers);
        });
        state.shown.set(NO_BUFFER);
        state.phase.set(Phase::IDLE);
    }

    pub(crate) fn report_started(&self, result: i32) {
        let started = self.callbacks.started.get();
        if started != Callback(0) { self.services.call(started, result); }
    }

    fn report_stopped(&self) {
        let stopped = self.callbacks.stopped.get();
        if stopped != Callback(0) { self.services.call(stopped, 0); }
    }

    /// What a restart takes up again.
    fn save_requests(&self) {
        let (state, callbacks) = (self.state, self.callbacks);
        for (saved, request) in [(&state.saved_462c, &state.at_462c), (&state.saved_4634, &state.at_4634)] {
            saved.set(request.get());
            request.set(0);
        }
        for (saved, callback) in [(&state.saved_callback_54, &callbacks.at_54), (&state.saved_callback_58, &callbacks.at_58)] {
            saved.set(callback.get());
            callback.set(Callback(0));
        }
    }

    pub(crate) fn clear_pools(&self) {
        let state = self.state;
        self.services.critical(|| {
            for buffers in [&state.small_buffers[..], &state.capture_buffers, &state.frame_buffers, &state.display_buffers] { pool::clear(buffers); }
            pool::clear_reductions(&state.reductions);
            pool::clear_side(&state.side_buffers);
        });
    }

    pub(crate) fn keep_shown_picture(&self) {
        let state = self.state;
        self.services.critical(|| {
            pool::keep_shown(&state.display_buffers, usize::from(state.shown.get()));
            pool::clear(&state.frame_buffers);
            pool::clear_reductions(&state.reductions);
            pool::clear_side(&state.side_buffers);
        });
    }
}

/// `State::shown` when the display shows none of the buffers.
pub(crate) const NO_BUFFER: u16 = 0xffff;
