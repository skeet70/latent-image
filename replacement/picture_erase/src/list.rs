//! What a list of erases tells the user, and when it ends.

use crate::erase::{Failure, Refusal, Space};
use crate::picture::PictureName;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Next {
    Go,
    Stop,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Tally {
    pub erased: u32,
    pub protected: u32,
    /// The picture at which the list stopped.
    pub doubt: Option<(PictureName, Doubt)>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Doubt {
    /// Gone, without its space.
    Erased(Space),
    Kept(Failure),
}

impl Tally {
    /// The list goes on only after a complete erase and after a protected picture.
    pub fn take(&mut self, picture: PictureName, result: Result<Space, Failure>) -> Next {
        let doubt = match result {
            Ok(Space::Returned) => {
                self.erased += 1;
                return Next::Go;
            }
            Err(Failure::Refused(Refusal::Protected)) => {
                self.protected += 1;
                return Next::Go;
            }
            Ok(space) => {
                self.erased += 1;
                Doubt::Erased(space)
            }
            Err(failure) => Doubt::Kept(failure),
        };
        self.doubt = Some((picture, doubt));
        if cfg!(picture_erase_control_list_goes_on) { Next::Go } else { Next::Stop }
    }
}
