//! The permission for the frame module's next development.
use crate::record::{Ask, RequestId, Word};
use crate::stock;

/// `picture` is read again before each step.
pub fn machine_3_permits(picture: impl Fn() -> RequestId) -> bool {
    if stock::ask(Ask::IsAtRest) == 1 {
        stock::ask(Ask::Step21(picture()));
        stock::choose_step(picture());
        return matches!(Word::Machine3Answer.get(), 1 | 2);
    }
    match Word::Machine3Step.get() {
        4..=6 => {
            stock::ask(Ask::Step21(picture()));
            true
        }
        7 | 11 => {
            stock::choose_step(picture());
            Word::Machine3Answer.get() == 2
        }
        8..=10 => {
            stock::ask(Ask::Step14(picture()));
            Word::Machine3Answer.get() == 2
        }
        _ => {
            stock::repeat_notice();
            false
        }
    }
}

pub fn open(picture: impl Fn() -> RequestId) {
    Word::Permitted.set(1);
    Word::PermitNumber.set(picture().0);
    Word::PermitOpen.set(1);
}

pub fn give(picture: RequestId) {
    stock::permit_development(picture);
    Word::PermitOpen.set(0);
}
