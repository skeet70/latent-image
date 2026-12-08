use crate::shutdown::{CompletionSource, KernelStatus, ShutdownRtos};
use crate::shutdown_requests::{self, OwnedCompletionAddress, Task8Readiness};

pub struct CompletionRequests<'a> {
    pub task8_readiness: Task8Readiness,
    pub task8_completion: OwnedCompletionAddress,
    pub calendar_completion: OwnedCompletionAddress,
    pub task8_payload: &'a mut [u8; 16],
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FollowOnObservation {
    pub optional: Option<Result<(), KernelStatus>>,
    pub task8: Option<Result<(), KernelStatus>>,
    pub calendar: Option<Result<(), KernelStatus>>,
}
impl FollowOnObservation {
    pub const NONE: Self = Self { optional: None, task8: None, calendar: None };
}
/// Logical follow-on requests. The owned application and the retained
/// callback-address adapter use the same source decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FollowOnRequest { Optional, Task8, Calendar }
impl FollowOnRequest {
    pub const fn source(self) -> CompletionSource {
        match self {
            Self::Optional => CompletionSource::Optional,
            Self::Task8 => CompletionSource::Task8,
            Self::Calendar => CompletionSource::Calendar,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompletionEffect { FollowOn(FollowOnRequest), Late }

pub(crate) fn follow_on(source: CompletionSource, mut submit: impl FnMut(FollowOnRequest) -> Result<(), KernelStatus>) -> FollowOnObservation {
    match source {
        CompletionSource::Settings => FollowOnObservation {
            optional: Some(submit(FollowOnRequest::Optional)),
            task8: Some(submit(FollowOnRequest::Task8)),
            calendar: None,
        },
        CompletionSource::Optional => FollowOnObservation {
            optional: None,
            task8: None,
            calendar: Some(submit(FollowOnRequest::Calendar)),
        },
        _ => FollowOnObservation::NONE,
    }
}

impl CompletionRequests<'_> {
    pub(crate) fn submit_request(&mut self, request: FollowOnRequest, rtos: &mut impl ShutdownRtos) -> Result<(), KernelStatus> {
        match request {
            FollowOnRequest::Optional => shutdown_requests::optional_shutdown(rtos),
            FollowOnRequest::Task8 => shutdown_requests::task8_shutdown(rtos, self.task8_readiness, self.task8_completion, self.task8_payload),
            FollowOnRequest::Calendar => shutdown_requests::calendar_shutdown(rtos, self.calendar_completion),
        }
    }
}
