use crate::{pool, live::*, services::{FieldCallback, Services, ShotPicture, ShotReadout}, shared::Record, state::*, stop::NO_BUFFER, Shared};
use xm1_image_messages::LiveViewOperation;

/// `0x4005`: one exposure on the display while the shutter works.
#[repr(C)]
pub struct ShotRequest {
    mode: Shared<u32>,
    window: [Shared<u32>; 2],
    at_44a0: [Shared<u32>; 2],
    aspect: Shared<Aspect>,
    time: Shared<u32>,
    _0: Shared<u32>,
    copy: Shared<Option<&'static ShotCopy>>,
    extra: Shared<u32>,
    extra_target: [Shared<u32>; 3],
    extra_area: Shared<Option<&'static Shared<[u32; 4]>>>,
    at_44c0: Shared<[u32; 4]>,
    picture: Picture,
    settings: Settings,
    shot: Shared<Callback>,
}
#[cfg(target_pointer_width = "32")]
const _: () = assert!(size_of::<ShotRequest>() == 0x94);

impl<S: Services + Unwritten> LiveView<'_, S> {
    pub fn start_shot(&self, request: &ShotRequest) {
        let (state, services) = (self.state, &self.services);
        state.output.mode.set(request.mode.get());
        for (to, from) in state.output.window.iter().zip(&request.window).chain(state.view.at_44a0.iter().zip(&request.at_44a0)).chain(state.shot_targets.extra_target.iter().zip(&request.extra_target)) { to.set(from.get()); }
        state.view.aspect.set(request.aspect.get());
        state.shot_time.set(request.time.get());
        let extra = request.extra.get();
        state.shot_targets.extra.set(extra);
        if let Some(area) = request.extra_area.get().filter(|_| extra != 0) { state.shot_targets.extra_area.set(area.get()); }
        match request.copy.get() {
            Some(copy) => state.shot_copy.assign(copy),
            None => state.shot_copy.clear(),
        }
        state.view.frame_size.set(FrameSize::SMALL_SECOND);
        state.at_44c0.set(request.at_44c0.get());
        state.picture.assign(&request.picture);
        state.settings.assign(&request.settings);
        self.callbacks.shot.set(request.shot.get());
        self.reset_read_modes();
        for count in [&state.fields, &state.seconds, &state.placements, &state.rotating] { count.set(0); }
        if state.shot_pools.get() == 0 {
            if state.ending.get() == Ending::HOLD { self.keep_shown_picture(); } else {
                self.clear_pools();
                state.shot_buffer.set(NO_BUFFER);
                state.shot_pools.set(1);
            }
        }
        self.start_shot_readout();
        state.phase.set(Phase::SHOT);
        if extra != 0 {
            state.keep_fields.set(1);
            services.stop_shot_readout_after_frame();
        } else {
            services.attach(FieldCallback::ShotFirst, &state.field_handle);
        }
    }

    fn start_shot_readout(&self) {
        let (state, services) = (self.state, &self.services);
        state.skip_field.set(1);
        let previous = Some(state.shot_buffer.get()).filter(|buffer| *buffer != NO_BUFFER).map(usize::from);
        let next = |buffers| services.critical(|| pool::next_for_shot(buffers, previous, self.given()));
        let (first, second) = (next(&state.small_buffers), next(&state.capture_buffers));
        self.end_skip();
        state.shot_buffer.set(first.map_or(NO_BUFFER, |index| index as u16));
        let (Some(first), Some(second)) = (first.and_then(|index| state.small_buffers.get(index)), second.and_then(|index| state.capture_buffers.get(index))) else { return };
        let (frame, display) = self.change_readout(|readout| {
            self.fill_readout(readout);
            readout.mode = state.output.mode.get();
            readout.triplet = self.triplet();
            readout.at_74 = state.shot_time.get();
            services.stamp(readout);
            services.set_selection(state.settings.selection.get());
            (readout.frame, readout.display)
        });
        let (targets, copy) = (&state.shot_targets, &state.shot_copy);
        if copy.address.get() != 0 {
            copy.height.set(display.height);
            copy.width.set(display.width);
            copy.stride.set(display.width << 1);
        }
        let [x, y, z] = &targets.extra_target;
        let readout = ShotReadout {
            frame: first.address.get(), copy: copy.address.get(), record_kind: 1, extra: targets.extra.get(), extra_target: [x.get(), y.get(), z.get()], extra_area: targets.extra_area.get(),
        };
        if readout.extra != 0 { services.switch_extra_target(true); }
        state.controller_answer.set(services.start_shot_readout(&readout));
        first.width.set(frame.width);
        first.height.set(frame.height);
        second.width.set(display.width);
        second.height.set(display.height);
    }

    /// The exposure has begun: its frame is the last one. In an interrupt.
    pub fn shot_first_field(&self) { self.services.post_from_interrupt(LiveViewOperation::CaptureFrameFirst); }

    /// In an interrupt. `failed` is the controller's result.
    pub fn shot_second_field(&self, failed: u32) {
        let state = self.state;
        if failed == 0 {
            state.seconds.set(state.seconds.get().wrapping_add(1));
            if state.fields.get() >= 2 { return; }
            if state.shot_pools.get() == 1 {
                let pools = [&state.small_buffers, &state.capture_buffers];
                let keep = state.keep_fields.get() == 1;
                for buffers in pools { self.services.critical(|| pool::turn(buffers, keep, state.first_fields.get(), state.second_fields.get())); }
                for buffers in pools { self.services.critical(|| pool::show_shot(buffers, state.rotating.get() == 1, keep)); }
            }
            if let Some(shown) = self.shown_for_shot() { state.shown.set(shown as u16); }
            self.answer(&state.second_change, &self.callbacks.second_changed);
        }
        self.services.post_from_interrupt(LiveViewOperation::CaptureFrameSecond);
    }

    pub fn on_shot_first_field(&self) {
        let state = self.state;
        state.fields.set(state.fields.get().wrapping_add(1));
        if state.fields.get() != 1 { return; }
        state.keep_fields.set(1);
        self.services.stop_shot_readout_after_frame();
        self.services.detach_field(state.field_handle.get());
    }

    pub fn on_shot_second_field(&self) {
        let (state, services) = (self.state, &self.services);
        let picture = match self.shown_for_shot() {
            Some(shown) => {
                let picture = state.small_buffers.get(shown).map_or(ShotPicture::default(), |buffer| ShotPicture {
                    height: buffer.height.get(), width: buffer.width.get(), stride: buffer.width.get() << 1, address: buffer.address.get(),
                });
                let (kept, other) = if self.shows_second() { (&state.capture_buffers, &state.small_buffers) } else { (&state.small_buffers, &state.capture_buffers) };
                services.critical(|| {
                    pool::keep_shown(kept, shown);
                    pool::clear(other);
                });
                for buffers in [&state.small_buffers, &state.capture_buffers] { services.critical(|| pool::leave_shown(buffers, shown)); }
                state.phase.set(Phase::HOLDING);
                picture
            }
            None => {
                state.phase.set(Phase::IDLE);
                ShotPicture::default()
            }
        };
        if state.shot_targets.extra.get() != 0 { services.switch_extra_target(false); }
        let shot = self.callbacks.shot.get();
        if shot != Callback(0) { services.call_shot(shot, &picture); }
    }

    fn shows_second(&self) -> bool { self.state.picture.output_flags.get() == 2 }

    fn shown_for_shot(&self) -> Option<usize> {
        let state = self.state;
        let buffers = if self.shows_second() { &state.capture_buffers } else { &state.small_buffers };
        self.services.critical(|| buffers.iter().position(|buffer| buffer.state.get() == BufferState::SHOWN))
    }
}
