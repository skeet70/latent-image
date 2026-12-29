use xm1_kernel::{fake::{Call, Fake}, Form, TaskId};
use xm1_saclac_interface::stock::StockCallbackWord;
use xm1_saclac_peers::{EmulatorOnly, PeerPorts};
use crate::peer_context::Poster;

#[test]
fn interrupt_sender_does_not_inherit_the_interrupted_task() {
    static SAFETY: u32 = 1;
    for (backend, form, sender) in [
        (Fake::with_task(TaskId::new(43).unwrap()), Form::Task, 43),
        (Fake::with_task(TaskId::new(43).unwrap()).in_handler(), Form::Handler, 0xff),
    ] {
        let poster = Poster::new(backend);
        let mut peers = PeerPorts::new(&poster, EmulatorOnly::new(&SAFETY).unwrap());
        xm1_saclac_config::face::submit_triplet(&mut peers, [4, 5, 6], StockCallbackWord(0)).unwrap();
        let posts: Vec<_> = poster.kernel().backend().calls().into_iter().filter_map(|call| {
            if let Call::Post { form, header, .. } = call { Some((form, header.sender)) } else { None }
        }).collect();
        assert_eq!(posts, [(form, sender)]);
    }
}

#[test]
fn a_calculation_request_the_kernel_refuses_does_not_fail_and_a_lens_request_does() {
    use xm1_saclac_interface::{Calc, CalcOperation, CalcRequest, LensDc, LensDcOperation, LensDcRequest, stock::parameters};
    static SAFETY: u32 = 1;
    let poster = Poster::new(Fake::with_task(TaskId::new(43).unwrap()).post_result(Err(xm1_kernel::PostError::NoBlock)));
    let mut slot = core::mem::MaybeUninit::uninit();
    let callback = StockCallbackWord(0);
    crate::peer_services::Peers::initialize(&mut slot, &poster, (), EmulatorOnly::new(&SAFETY).unwrap(), callback, callback, callback);
    #[allow(unsafe_code)]
    let peers = unsafe { slot.assume_init_mut() };
    assert_eq!(Calc::request(peers, CalcRequest { operation: CalcOperation::Request09, parameters: parameters(&[]), completions: &[] }), Ok(()));
    assert!(LensDc::request(peers, LensDcRequest { operation: LensDcOperation::Request12, parameters: parameters(&[]), completions: &[] }).is_err());
}

#[test]
fn an_open_progress_gate_posts_calcs_release_and_a_closed_one_posts_nothing() {
    for (open, expected) in [(true, vec![(44, 0x3c12, 48, 0)]), (false, vec![])] {
        let poster = Poster::new(Fake::with_task(TaskId::new(48).unwrap()));
        let gate = crate::statistics_results::ReportingGate::new(open);
        crate::completion_callbacks::pipeline_statistics_progress(&poster, &gate);
        let posts: Vec<_> = poster.kernel().backend().calls().into_iter().filter_map(|call| {
            if let Call::Post { header, payload, .. } = call { Some((header.destination, header.operation, header.sender, payload.len())) } else { None }
        }).collect();
        assert_eq!(posts, expected);
    }
}
