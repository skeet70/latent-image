use crate::{closing, taking};

macro_rules! entries {
    ($($symbol:ident => $handler:path,)*) => { $(#[no_mangle] extern "C" fn $symbol() -> u32 { $handler() })* };
}

entries! {
    xm1_picture_machine_requested => taking::requested,
    xm1_picture_machine_requested_while_saving => taking::requested_while_saving,
    xm1_picture_machine_requested_before_the_end => taking::requested_before_the_end,
    xm1_picture_machine_accepted => taking::accepted,
    xm1_picture_machine_exposure_began => taking::exposure_began,
    xm1_picture_machine_while_exposing => taking::while_exposing,
    xm1_picture_machine_raw_frame => taking::raw_frame,
    xm1_picture_machine_raw_ended => taking::raw_ended,
    xm1_picture_machine_nothing => closing::nothing,
    xm1_picture_machine_next_development => closing::next_development,
    xm1_picture_machine_can_be_shown => closing::can_be_shown,
    xm1_picture_machine_developed => closing::developed,
    xm1_picture_machine_step_19 => closing::step_19,
    xm1_picture_machine_saved => closing::saved,
    xm1_picture_machine_saved_while_exposing => closing::saved_while_exposing,
    xm1_picture_machine_saved_after_the_raw_frame => closing::saved_after_the_raw_frame,
    xm1_picture_machine_earlier_ended => closing::earlier_ended,
    xm1_picture_machine_earlier_ended_with_live_view => closing::earlier_ended_with_live_view,
    xm1_picture_machine_free_space => closing::free_space,
    xm1_picture_machine_live_view => closing::live_view,
    xm1_picture_machine_end => closing::end,
    xm1_picture_machine_waiting => closing::waiting,
    xm1_picture_machine_next_development_with_live_view => closing::next_development_with_live_view,
    xm1_picture_machine_can_be_shown_with_live_view => closing::can_be_shown_with_live_view,
    xm1_picture_machine_developed_with_live_view => closing::developed_with_live_view,
    xm1_picture_machine_saved_with_live_view => closing::saved_with_live_view,
    xm1_picture_machine_end_after_free_space => closing::end_after_free_space,
    xm1_picture_machine_machine_3_with_live_view => closing::machine_3_with_live_view,
    xm1_picture_machine_end_after_machine_3 => closing::end_after_machine_3,
}
