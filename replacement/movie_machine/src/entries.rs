use crate::{ending, frames, setup, Outcome};

macro_rules! entries {
    ($($symbol:ident => $handler:path,)*) => { $(#[no_mangle] extern "C" fn $symbol() -> Outcome { $handler() })* };
}

entries! {
    xm1_movie_machine_requested => setup::requested,
    xm1_movie_machine_status_then_pictures => ending::status_then_pictures,
    xm1_movie_machine_status_then_stop => ending::status_then_stop,
    xm1_movie_machine_ended => ending::ended,
    xm1_movie_machine_view_runs => setup::view_runs,
    xm1_movie_machine_view_runs_at_the_end => setup::view_runs_at_the_end,
    xm1_movie_machine_arrived => frames::arrived,
    xm1_movie_machine_arrived_at_the_end => frames::arrived_at_the_end,
    xm1_movie_machine_started => frames::started,
    xm1_movie_machine_started_at_the_end => frames::started_at_the_end,
    xm1_movie_machine_coded => frames::coded,
    xm1_movie_machine_coded_at_the_end => frames::coded_at_the_end,
    xm1_movie_machine_rest_then_empty => ending::rest_then_empty,
    xm1_movie_machine_stopped => ending::stopped,
    xm1_movie_machine_closed => ending::closed,
    xm1_movie_machine_emptied => ending::emptied,
    xm1_movie_machine_view_has_stopped => ending::view_has_stopped,
    xm1_movie_machine_view_is_asked_to_end => setup::view_is_asked_to_end,
    xm1_movie_machine_last_view => ending::last_view,
    xm1_movie_machine_numbered => frames::numbered,
    xm1_movie_machine_status_then_rest => ending::status_then_rest,
}
