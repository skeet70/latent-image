use crate::{live::*, Shared, services::{Services, Watcher}, state::*};
use xm1_image_messages::LiveViewOperation;

/// `0x4015`.
#[repr(C)]
pub struct RateRequest {
    at_78: Shared<i16>,
    rate: Shared<u16>,
}

/// Live view while the shutter button is half pressed: the same frames, with callbacks and messages of their own.
impl<S: Services + Unwritten> LiveView<'_, S> {
    /// In an interrupt.
    pub fn metered_first_field(&self) {
        let state = self.state;
        if state.fields.get() > 1 { state.first_fields.set(state.first_fields.get().wrapping_add(1)); }
        match state.phase.get() {
            Phase::METERED_RUNNING => {
                self.change_area();
                self.aim_sensor();
            }
            Phase::METERED_STARTING => {
                state.fields.set(state.fields.get().wrapping_add(1));
                if state.fields.get() == 1 { self.start_readout(Watcher::Metered); } else { self.aim_sensor(); }
            }
            _ => return,
        }
        self.services.post_from_interrupt(LiveViewOperation::MeteredFrameFirst);
    }

    /// In an interrupt.
    pub fn metered_second_field(&self) {
        let state = self.state;
        state.second_fields.set(state.second_fields.get().wrapping_add(1));
        match state.phase.get() {
            Phase::METERED_RUNNING => self.turn_pools(),
            Phase::METERED_STARTING => {
                state.seconds.set(state.seconds.get().wrapping_add(1));
                self.turn_pools();
                if state.seconds.get() == 1 { self.services.start_display_signals(Watcher::Metered); }
            }
            Phase::STOPPING => return self.come_to_rest(),
            _ => return,
        }
        self.services.post_from_interrupt(LiveViewOperation::MeteredFrameSecond);
    }

    /// In an interrupt.
    pub fn metered_display_signal(&self) {
        let state = self.state;
        state.placements.set(state.placements.get().wrapping_add(1));
        match state.phase.get() {
            Phase::METERED_STARTING | Phase::METERED_RUNNING => self.follow_display(),
            Phase::STOPPING => {}
            _ => return,
        }
        self.services.post_from_interrupt(LiveViewOperation::MeteredDisplaySignal);
    }

    pub fn on_metered_first_field(&self) {
        if !matches!(self.state.phase.get(), Phase::METERED_STARTING | Phase::METERED_RUNNING) { return; }
        if self.state.configuration_change.get() == 1 { self.services.change_configuration(); }
        if self.state.focus_window.get() != 0 { self.services.follow_focus_window(); }
    }

    pub fn on_metered_second_field(&self) {
        let phase = self.state.phase.get();
        if !matches!(phase, Phase::METERED_STARTING | Phase::METERED_RUNNING) { return; }
        self.advance_process();
        self.reduce_newest();
        self.fill_second_output();
        if phase == Phase::METERED_STARTING { self.open_focus_window(); }
    }

    pub fn on_metered_display_signal(&self) {
        let state = self.state;
        match state.phase.get() {
            Phase::METERED_STARTING if state.seconds.get() != 0 => {
                state.phase.set(Phase::METERED_RUNNING);
                self.services.call(self.callbacks.metered.get(), 0);
            }
            Phase::METERED_RUNNING => {
                self.answer(&state.first_change, &self.callbacks.first_changed);
                self.answer(&state.second_change, &self.callbacks.second_changed);
            }
            _ => {}
        }
    }

    /// Message `0x4016`: the exposure asks for a doubled white balance or takes it back.
    pub fn double_balance(&self, doubled: u32) {
        let state = self.state;
        state.balance_doubled.set(doubled);
        let resting = matches!(state.phase.get(), Phase::IDLE | Phase::HOLDING);
        if resting && state.contrast.get() == Contrast::NONE { return; }
        self.change_readout(|readout| readout.triplet = self.balance(false));
        if !resting && state.settings.process.get() == Process::C { state.at_4ecc.set(2); }
    }

    /// Message `0x4015`: the exposure's gain and frame rate for the next frames.
    pub fn change_rate(&self, request: &RateRequest) {
        let settings = &self.state.settings;
        let (at_78, rate) = (request.at_78.get(), request.rate.get());
        settings.at_78.set(at_78);
        settings.rate.set(rate);
        if settings.process.get() == Process::C { self.queue_rate(rate); }
        self.change_readout(|readout| {
            readout.at_78 = at_78;
            readout.rate = rate;
        });
    }

    fn queue_rate(&self, rate: u16) {
        let state = self.state;
        let (first, count) = (usize::from(state.first_rate.get()), state.rate_count.get());
        if usize::from(count) >= state.rates.len() { return; }
        let next = first + usize::from(count);
        if let Some(slot) = state.rates.get(if next < state.rates.len() { next } else { next - state.rates.len() }) {
            slot.rate.set(rate);
            slot.at_2.set(2);
        }
        state.rate_count.set(count + 1);
    }

    pub(crate) fn change_area(&self) { if self.state.area_change.get() == 1 { self.services.change_area(); } }
}
