//! The writer's answers, on its own task. Each becomes a message to the recording task.
use crate::stock::{post_answer, Answer};

macro_rules! answers {
    ($($symbol:ident => $answer:ident,)*) => { $(#[no_mangle] pub extern "C" fn $symbol(status: u32) { post_answer(Answer::$answer, status) })* };
}

answers! {
    xm1_movie_answer_opened => Opened,
    xm1_movie_answer_started => Started,
    xm1_movie_answer_coded => Coded,
    xm1_movie_answer_stopped => Stopped,
    xm1_movie_answer_closed => Closed,
}
