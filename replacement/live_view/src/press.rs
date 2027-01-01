use crate::{live::*, shared::Record, Shared, services::{FieldCallback, Services, Watcher}, state::*};
use xm1_image_messages::LiveViewOperation;

/// `0x4003`.
#[repr(C)]
pub struct PressRequest {
    output: Output,
    frame_size: Shared<FrameSize>,
    at_44c0: Shared<[u32; 4]>,
    picture: Picture,
    settings: Settings,
    channel: Channel,
    focus: Shared<PressFocus>,
    pressed: Shared<Callback>,
    picture_copied: Shared<Callback>,
}
const _: () = assert!(size_of::<PressRequest>() == 0xb0);

/// Live view while the shutter button is half pressed and the lens focuses. Its frames lie in a pool of their own.
impl<S: Services + Unwritten> LiveView<'_, S> {
    /// Message `0x4003`.
    pub fn start_press(&self, request: &PressRequest) {
        let (state, services) = (self.state, &self.services);
        state.output.assign(&request.output);
        state.at_44c0.set(request.at_44c0.get());
        state.picture.assign(&request.picture);
        state.settings.assign(&request.settings);
        self.take_press_channel(&request.channel);
        state.view.frame_size.set(request.frame_size.get());
        let focus = request.focus.get();
        state.press_focus.set(focus);
        state.at_4bac.set(0);
        state.stopping.set(0);
        state.overlay_off.set(if state.channel.overlay.get() == 1 { 2 } else { 1 });
        self.reset_read_modes();
        self.callbacks.pressed.set(request.pressed.get());
        self.callbacks.picture_copied.set(request.picture_copied.get());
        self.place_reductions();
        self.reset_counts();
        state.cleared.set(0);
        state.phase.set(Phase::PRESS_STARTING);
        if focus == PressFocus::ON_COPIES { services.prepare_focus_copies(); }
        if state.channel.movie.get() == 0 { self.start_readout(Watcher::Press); } else { services.start_movie_press_readout(); }
        match focus {
            PressFocus::AT_ONCE => {
                services.begin_press_transfers();
                state.fields.set(state.fields.get().wrapping_add(1));
            }
            PressFocus::ON_COPIES => services.shape_focus_copies(),
            _ => {}
        }
        services.attach(FieldCallback::PressFirst, &state.field_handle);
        services.attach(FieldCallback::PressStage, &state.stage_handle);
    }

    fn take_press_channel(&self, new: &Channel) {
        let channel = &self.state.channel;
        let (kept, kept_movie) = (channel.kept.get(), channel.kept_movie.get());
        channel.assign(new);
        channel.kept.set(kept);
        channel.kept_movie.set(if channel.keeps_movie.get() == 1 { kept_movie } else { [0; 9] });
    }

    /// In an interrupt.
    pub fn press_first_field(&self) {
        let state = self.state;
        state.fields.set(state.fields.get().wrapping_add(1));
        match state.phase.get() {
            Phase::PRESS_STARTING => if state.fields.get() == 1 { self.services.begin_press_transfers(); },
            Phase::PRESS_RUNNING => {}
            _ => return,
        }
        self.services.post_from_interrupt(LiveViewOperation::PressFrameFirst);
    }

    /// In an interrupt.
    pub fn press_second_field(&self) {
        let state = self.state;
        let runs = match state.phase.get() {
            Phase::PRESS_STARTING | Phase::PRESS_RUNNING => true,
            Phase::STOPPING => false,
            _ => return,
        };
        if runs { state.rotating.set(1); }
        self.services.post_from_interrupt(LiveViewOperation::PressFrameSecond);
        if runs && state.press_focus.get() == PressFocus::ON_COPIES { self.services.copy_for_focus(); }
    }

    /// In an interrupt.
    pub fn press_display_signal(&self) {
        let state = self.state;
        let movie = state.channel.movie.get() != 0;
        match state.phase.get() {
            Phase::PRESS_STARTING | Phase::PRESS_RUNNING => if movie { self.services.show_movie_press(); } else { self.follow_display(); },
            Phase::STOPPING if movie => return self.services.post_from_interrupt(LiveViewOperation::PressFrameSecond),
            Phase::STOPPING => {}
            _ => return,
        }
        self.services.post_from_interrupt(LiveViewOperation::PressDisplaySignal);
    }

    pub fn on_press_first_field(&self) {
        let state = self.state;
        if state.fields.get() > 1 { state.first_fields.set(state.first_fields.get().wrapping_add(1)); }
        match state.phase.get() {
            Phase::PRESS_STARTING => if state.fields.get() == 1 { return; },
            Phase::PRESS_RUNNING => self.change_area(),
            _ => return,
        }
        if state.channel.movie.get() == 0 { self.aim_sensor(); } else { self.services.aim_movie_sensor(); }
    }

    pub fn on_press_second_field(&self) {
        let state = self.state;
        if state.fields.get() == 0 { return; }
        state.second_fields.set(state.second_fields.get().wrapping_add(1));
        let movie = state.channel.movie.get() != 0;
        let turn = || {
            if movie { self.services.turn_movie_pools(); } else { self.turn_pools(); }
            state.rotating.set(0);
        };
        match state.phase.get() {
            Phase::PRESS_RUNNING => turn(),
            Phase::PRESS_STARTING => {
                state.seconds.set(state.seconds.get().wrapping_add(1));
                turn();
                if state.seconds.get() == 1 { self.services.start_display_signals(Watcher::Press); }
            }
            Phase::STOPPING => if movie { self.services.rest_movie_press(); } else { self.come_to_rest(); },
            _ => {}
        }
    }

    pub fn on_press_display_signal(&self) {
        let state = self.state;
        if state.seconds.get() == 0 { return; }
        match state.phase.get() {
            Phase::PRESS_STARTING => {
                state.phase.set(Phase::PRESS_RUNNING);
                self.services.call(self.callbacks.pressed.get(), 0);
            }
            Phase::PRESS_RUNNING => {
                self.answer(&state.first_change, &self.callbacks.first_changed);
                self.answer(&state.second_change, &self.callbacks.second_changed);
            }
            _ => {}
        }
    }

    pub(crate) fn finish_press_stop(&self) {
        if self.state.channel.movie.get() == 0 { self.end_frames(); } else { self.services.stop_movie_press(); }
        if self.state.press_focus.get() == PressFocus::ON_COPIES { self.services.end_focus_copies(); }
    }
}
