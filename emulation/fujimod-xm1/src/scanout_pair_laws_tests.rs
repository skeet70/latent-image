use super::*;

fn first_difference(stock: &[Call], owned: &[Call]) -> Option<Difference> {
    CallLaw::default().first_difference(&stock.iter().collect::<Vec<_>>(), &owned.iter().collect::<Vec<_>>())
}

/// A returned retained task-context call with zero entry words; a commit-family entry heads its commit on engine one.
fn call(entry: Entry) -> Call {
    let engine = entry.committed_engine(&[1]);
    Call {
        entry, caller: Caller::Retained, head: engine.is_some(), engine, arguments: Vec::new(), result: None, selection: [1, 0], slots: Vec::new(),
        pending: 0, front: None, saved: Vec::new(), before_drain: 0, bus: Vec::new(), callbacks: Vec::new(), changes: Vec::new(), item: None, returned: true,
        request: None, output: None, stack: 0, entry_words: vec![0; region_addresses().count()], reads: BTreeSet::new(), writes: BTreeSet::new(),
        instructions: [0, 0], ticks: [0, 0], core_instructions: [0, 0],
    }
}

fn interrupt(entry: Entry) -> Call { Call { stack: 0x7000_1ffc, ..call(entry) } }

/// `call` with the entry word at `address` set to `value`.
fn entered(call: Call, address: u32, value: u32) -> Call {
    let index = region_addresses().position(|word| word == address).unwrap();
    let mut entry_words = call.entry_words.clone();
    entry_words[index] = value;
    Call { entry_words, ..call }
}

fn saved_image() -> Vec<u32> { (0..0x1a4 / 4).map(|word| 0x5100_0000 | word).collect() }

/// A pending engine-one commit that wrote `registers` with the matching saved words, then drained nothing.
fn commit_writing(registers: &[(u32, u32)]) -> Call {
    let saved = saved_image();
    let bus = registers.iter().map(|(source, register)| Bus { address: 0xfff6e000 + register, write: true, value: saved[*source as usize / 4] }).collect::<Vec<_>>();
    Call { arguments: vec![1], pending: 1, slots: vec![0; 12], saved, before_drain: bus.len(), bus, ..call(Entry::Commit) }
}

fn drained(slots: [u32; 12], callbacks: Vec<Callback>) -> Call {
    Call { arguments: vec![1], slots: slots.to_vec(), callbacks, ..call(Entry::Commit) }
}

fn ran(target: u32, live: [u32; 12], after: [u32; 12]) -> Callback { Callback { target, live: live.to_vec(), after: Some(after.to_vec()) } }

#[test]
fn offset_map_matches_the_contract_shape() {
    let one = register_map(1);
    let zero = register_map(0);
    assert_eq!(one.len(), 105);
    assert_eq!(zero.len(), 104);
    assert!(!zero.iter().any(|(_, register)| *register == 0x18));
    assert_eq!(&one[..8], &[(0, 0), (4, 4), (8, 8), (0xc, 0xc), (0x10, 0x10), (0x14, 0x14), (0x18, 0x18), (0x1c, 0x1c)]);
    let groups: Vec<u32> = one.iter().map(|(_, register)| *register).skip_while(|register| *register != 0x44).take(9).collect();
    assert_eq!(groups, [0x44, 0x54, 0x64, 0x74, 0x94, 0xa4, 0xb4, 0xc4, 0x48]);
    let position = |register: u32| one.iter().position(|(_, value)| *value == register).unwrap();
    assert_eq!(one[position(0x108)].0, 0xe8);
    assert!(position(0x190) < position(0x108) && position(0x108) < position(0xe8));
    let mut registers: Vec<u32> = one.iter().map(|(_, register)| *register).collect();
    registers.sort_unstable();
    registers.dedup();
    assert_eq!(registers.len(), one.len());
}

#[test]
fn a_commit_writing_the_saved_image_in_map_order_is_lawful() {
    assert_eq!(laws(&[commit_writing(&register_map(1))]), []);
}

#[test]
fn reordered_registers_are_refused_at_their_position() {
    let mut map = register_map(1);
    map.swap(0, 1);
    assert!(matches!(laws(&[commit_writing(&map)]).as_slice(), [Finding::RegisterSequence { position: 0, .. }]));
}

#[test]
fn independent_group_runs_are_refused() {
    let mut map = register_map(1);
    let start = map.iter().position(|(_, register)| *register == 0x44).unwrap();
    map[start..start + 32].sort_by_key(|(_, register)| *register);
    assert!(matches!(laws(&[commit_writing(&map)]).as_slice(), [Finding::RegisterSequence { .. }]));
}

#[test]
fn a_missing_or_wrong_value_is_refused() {
    let mut short = commit_writing(&register_map(1));
    short.bus.pop();
    short.before_drain -= 1;
    assert!(matches!(laws(&[short]).as_slice(), [Finding::RegisterSequence { position: 104, observed: None, .. }]));
    let mut stale = commit_writing(&register_map(1));
    stale.bus[3].value ^= 1;
    assert!(matches!(laws(&[stale]).as_slice(), [Finding::RegisterSequence { position: 3, .. }]));
}

#[test]
fn writes_after_the_drain_starts_are_not_commit_writes() {
    let mut late = commit_writing(&register_map(1));
    late.bus.push(Bus { address: 0xfff6e000, write: true, value: 7 });
    assert_eq!(laws(&[late]), []);
}

#[test]
fn an_unpending_commit_must_not_write_registers() {
    let quiet = Call { arguments: vec![1], slots: vec![0; 12], bus: vec![Bus { address: 0xfff6e0b4, write: true, value: 1 }], before_drain: 1, ..call(Entry::Commit) };
    assert_eq!(laws(&[quiet]), [Finding::UnpendingWrite { call: 0 }]);
}

#[test]
fn both_lists_drain_in_slot_order_with_each_slot_cleared_first() {
    let entry = [0xa, 0, 0xb, 0, 0, 0, 0xc, 0, 0, 0, 0, 0];
    let callbacks = vec![
        ran(0xa, [0, 0, 0xb, 0, 0, 0, 0xc, 0, 0, 0, 0, 0], [0, 0, 0xb, 0, 0, 0, 0xc, 0, 0, 0, 0, 0]),
        ran(0xb, [0, 0, 0, 0, 0, 0, 0xc, 0, 0, 0, 0, 0], [0, 0, 0, 0, 0, 0, 0xc, 0, 0, 0, 0, 0]),
        ran(0xc, [0; 12], [0; 12]),
    ];
    assert_eq!(laws(&[drained(entry, callbacks)]), []);
}

#[test]
fn a_skipped_second_list_is_refused() {
    let entry = [0xa, 0, 0, 0, 0, 0, 0xc, 0, 0, 0, 0, 0];
    let callbacks = vec![ran(0xa, [0, 0, 0, 0, 0, 0, 0xc, 0, 0, 0, 0, 0], [0, 0, 0, 0, 0, 0, 0xc, 0, 0, 0, 0, 0])];
    assert!(matches!(laws(&[drained(entry, callbacks)]).as_slice(), [Finding::Drain { callback: None, .. }]));
}

#[test]
fn a_callback_entered_before_its_slot_was_cleared_is_refused() {
    let entry = [0xa, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    assert!(matches!(laws(&[drained(entry, vec![ran(0xa, entry, [0; 12])])]).as_slice(), [Finding::Drain { callback: Some(0), .. }]));
}

#[test]
fn second_list_before_first_is_refused() {
    let entry = [0xa, 0, 0, 0, 0, 0, 0xc, 0, 0, 0, 0, 0];
    let callbacks = vec![ran(0xc, [0xa, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], [0xa, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), ran(0xa, [0; 12], [0; 12])];
    assert!(matches!(laws(&[drained(entry, callbacks)]).as_slice(), [Finding::Drain { callback: Some(0), .. }]));
}

#[test]
fn a_slot_set_by_an_earlier_callback_is_drained_when_reached() {
    let entry = [0xa, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let requeued = [0, 0, 0, 0xd, 0, 0, 0, 0, 0, 0, 0, 0];
    let lawful = vec![ran(0xa, [0; 12], requeued), ran(0xd, [0; 12], [0; 12])];
    assert_eq!(laws(&[drained(entry, lawful)]), []);
    let missed = vec![ran(0xa, [0; 12], requeued)];
    assert!(matches!(laws(&[drained(entry, missed)]).as_slice(), [Finding::Drain { callback: None, .. }]));
}

fn publication(engine: u32, value: u32, before: u32, after: u32) -> Call {
    Call { caller: Caller::Vglib, arguments: vec![engine, 1, 0, value], result: Some(0), item: Some([before, after]), ..call(Entry::ItemConfiguration) }
}

#[test]
fn vglib_publication_targets_the_selected_engine() {
    assert_eq!(laws(&[publication(1, 0x4228c800, 0xc000_0000, 0xc228c800)]), []);
    assert_eq!(laws(&[Call { selection: [0, 0], ..publication(1, 0x4228c800, 0xc000_0000, 0xc228c800) }]),
        [Finding::Selection { call: 0, engine: 1, selected: 0 }]);
}

#[test]
fn the_item_setter_keeps_the_top_bits_and_refuses_large_items() {
    assert_eq!(laws(&[publication(1, 0x4228c800, 0x8000_0001, 0x8228c800)]), []);
    assert_eq!(laws(&[publication(1, 0x4228c800, 0x8000_0001, 0x4228c800)]), [Finding::ItemWord { call: 0 }]);
    let large = Call { arguments: vec![1, 1, 4, 0], result: Some((-30i32) as u32), ..call(Entry::ItemConfiguration) };
    assert_eq!(laws(&[large.clone()]), []);
    assert_eq!(laws(&[Call { result: Some(0), ..large }]), [Finding::ItemWord { call: 0 }]);
}

#[test]
fn shadow_must_follow_the_front_byte_or_the_last_publication() {
    let at = |shadow: u32| Call { arguments: vec![1], slots: vec![0; 12], front: Some(FrontState { front: 1, image_address: 0x423de000, shadow }), ..call(Entry::Commit) };
    assert_eq!(laws(&[at(0x023de000)]), []);
    assert!(matches!(laws(&[at(0x0228c800)]).as_slice(), [Finding::FrontStep { .. }]));
    assert_eq!(laws(&[publication(1, 0x4228c800, 0, 0x0228c800), at(0x0228c800)]), []);
}

#[test]
fn an_unpublished_shadow_is_zero_until_vglib_publishes() {
    let at = |shadow: u32| Call { arguments: vec![1], slots: vec![0; 12], front: Some(FrontState { front: 0, image_address: 0x4228c800, shadow }), ..call(Entry::Commit) };
    assert_eq!(laws(&[at(0)]), []);
    assert!(matches!(laws(&[publication(1, 0x423de000, 0, 0x023de000), at(0)]).as_slice(), [Finding::FrontStep { .. }]));
}

#[test]
fn a_status_poll_compares_its_reads_once_but_every_write() {
    let read = |value: u32| Bus { address: 0xfff6e000, write: false, value };
    let write = |value: u32| Bus { address: 0xfff6e000, write: true, value };
    let stock = Call { bus: vec![write(0), read(0), read(0), read(0x10000), write(0x10000)], ..call(Entry::Capture) };
    let owned = Call { bus: vec![write(0), read(0), read(0), read(0), read(0), read(0x10000), write(0x10000)], ..call(Entry::Capture) };
    assert_eq!(first_difference(&[stock.clone()], &[owned]), None);
    let doubled = Call { bus: vec![write(0), write(0), read(0), read(0x10000), write(0x10000)], ..call(Entry::Capture) };
    assert!(first_difference(&[stock.clone()], &[doubled]).is_some());
    let skipped = Call { bus: vec![write(0), read(0x10000), write(0x10000)], ..call(Entry::Capture) };
    assert!(first_difference(&[stock], &[skipped]).is_some());
}

#[test]
fn registration_compares_its_request_and_output_not_the_caller_stack() {
    let at = |stack: u32, request: [u32; 4], output: u32| Call {
        arguments: vec![stack + 4, stack], request: Some(request), output: Some(output), result: Some(0), stack, ..call(Entry::SchedulerRegister)
    };
    let stock = at(0x7000_1f48, [0x6d7f30, 0, 2, 0], 3);
    assert_eq!(first_difference(&[stock.clone()], &[at(0x7000_1850, [0x6d7f30, 0, 2, 0], 3)]), None);
    assert_eq!(stack_excess(&[stock.clone()], &[at(0x7000_1850, [0x6d7f30, 0, 2, 0], 3)]), 0x6f8);
    assert!(first_difference(&[stock.clone()], &[at(0x7000_1f48, [0x6d7f30, 0, 2, 1], 3)]).is_some());
    assert!(first_difference(&[stock], &[at(0x7000_1f48, [0x6d7f30, 0, 2, 0], 4)]).is_some());
}

#[test]
fn retained_interrupt_handles_compare_up_to_one_consistent_renaming() {
    let isr = |before: u32, after: u32| Call { changes: vec![[SCHEDULER, before, after]], writes: [SCHEDULER].into_iter().collect(), ..call(Entry::IsrOne) };
    let stock = [isr(0, 9073), isr(9073, 9138), isr(9138, 9073)];
    assert_eq!(first_difference(&stock, &[isr(0, 9076), isr(9076, 9141), isr(9141, 9076)]), None);
    assert!(first_difference(&stock, &[isr(0, 9076), isr(9076, 9141), isr(9141, 9200)]).is_some());
    assert!(first_difference(&stock, &[isr(0, 9076), isr(9076, 9076), isr(9076, 9076)]).is_some());
    let other = |value: u32| Call { changes: vec![[SCHEDULER + 8, 0, value]], writes: [SCHEDULER + 8].into_iter().collect(), ..call(Entry::IsrOne) };
    assert!(first_difference(&[other(1)], &[other(2)]).is_some());
}

#[test]
fn the_comparison_ignores_calls_the_unit_makes_into_itself() {
    let inner = Call { caller: Caller::Unit, head: false, ..call(Entry::Commit) };
    let outer = call(Entry::CommitOne);
    assert_eq!(first_difference(&[outer.clone(), inner], &[outer.clone()]), None);
    let changed = Call { bus: vec![Bus { address: 0xfff6e0b4, write: true, value: 2 }], ..outer.clone() };
    assert_eq!(first_difference(&[outer.clone()], &[changed]).map(|difference| difference.boundary_call), Some(0));
}

#[test]
fn a_commit_the_unit_heads_is_compared() {
    let persistent = Call { caller: Caller::Unit, ..call(Entry::CommitZero) };
    let changed = Call { pending: 1, ..persistent.clone() };
    assert!(first_difference(&[persistent], &[changed]).is_some());
}

#[test]
fn unit_detection_covers_the_retired_bodies_and_the_owned_range() {
    let body = (0xba0020, 0xba4000);
    assert_eq!(Caller::of(0x6ca500, body), Caller::Unit);
    assert_eq!(Caller::of(0xba1000, body), Caller::Unit);
    assert_eq!(Caller::of(0x6d0408, body), Caller::Vglib);
    assert_eq!(Caller::of(0x6d7818, body), Caller::Retained);
    assert_eq!(Caller::of(0x72b680, body), Caller::Retained);
}

#[test]
fn void_results_are_not_compared() {
    let stock = Call { result: Some(7), ..call(Entry::CommitOne) };
    let owned = Call { result: Some(0), ..call(Entry::CommitOne) };
    assert_eq!(first_difference(&[stock], &[owned]), None);
    let stock = Call { result: Some(0), ..call(Entry::Capture) };
    let owned = Call { result: Some(1), ..call(Entry::Capture) };
    assert!(first_difference(&[stock], &[owned]).is_some());
}

#[test]
fn an_interrupt_arriving_on_the_other_side_of_task_calls_compares_equal() {
    let word = runtime(1) + 0x0c;
    let pend = Call { changes: vec![[word, 0, 1]], writes: [word].into_iter().collect(), ..interrupt(Entry::IsrOne) };
    let publish = Call { caller: Caller::Vglib, arguments: vec![1, 1, 0, 0x4243_0000], result: Some(0), ..call(Entry::ItemConfiguration) };
    let stock = [pend.clone(), publish.clone(), interrupt(Entry::CommitOne)];
    let owned = [publish.clone(), pend.clone(), interrupt(Entry::CommitOne)];
    assert_eq!(first_difference(&stock, &owned), None);
    assert_eq!(cross_context_order(&stock, &owned), Some(0));
    let other = Call { arguments: vec![1, 1, 1, 0x4243_0000], ..publish };
    let difference = first_difference(&stock, &[other, pend, interrupt(Entry::CommitOne)]).unwrap();
    assert_eq!((difference.context, difference.boundary_call), (Context::Task, 0));
}

#[test]
fn task_calls_keep_their_order() {
    let (first, second) = (call(Entry::RangePacket), call(Entry::RangeEnabled));
    assert!(first_difference(&[first.clone(), second.clone()], &[second, first]).is_some());
}

#[test]
fn an_interrupt_must_see_the_words_it_reads_as_stock_did() {
    let word = saved(1) + 0xb0;
    let read = |call: Call| Call { reads: [word].into_iter().collect(), ..call };
    let stock = entered(interrupt(Entry::IsrOne), word, 1);
    let owned = entered(interrupt(Entry::IsrOne), word, 2);
    assert_eq!(first_difference(&[stock.clone()], &[owned.clone()]), None);
    let difference = first_difference(&[read(stock.clone())], &[owned.clone()]).unwrap();
    assert_eq!(difference.words, Some(WordMismatch::Differ { inputs: vec![[word, 1, 2]], outputs: Vec::new(), unwritten: Vec::new() }));
    assert!(first_difference(&[stock.clone()], &[read(owned)]).is_some());
    assert_eq!(first_difference(&[read(stock.clone())], &[read(stock)]), None);
}

#[test]
fn a_written_word_compares_at_return_whatever_another_context_left_there() {
    let word = runtime(1) + 0x0c;
    let wrote = |call: Call| Call { writes: [word].into_iter().collect(), ..call };
    let stock = wrote(Call { changes: vec![[word, 0, 1]], ..interrupt(Entry::IsrOne) });
    let already = entered(interrupt(Entry::IsrOne), word, 1);
    assert_eq!(first_difference(&[stock.clone()], &[wrote(already.clone())]), None);
    let difference = first_difference(&[stock.clone()], &[already]).unwrap();
    assert_eq!(difference.words, Some(WordMismatch::Differ { inputs: Vec::new(), outputs: Vec::new(), unwritten: vec![word] }));
    let other = wrote(Call { changes: vec![[word, 0, 2]], ..interrupt(Entry::IsrOne) });
    let difference = first_difference(&[stock], &[other]).unwrap();
    assert_eq!(difference.words, Some(WordMismatch::Differ { inputs: Vec::new(), outputs: vec![[word, 1, 2]], unwritten: Vec::new() }));
}

#[test]
fn a_change_another_context_made_during_a_call_is_not_its_output() {
    let word = runtime(1) + 0x0c;
    let preempted = Call { changes: vec![[word, 0, 1]], ..call(Entry::RangeEnabled) };
    assert_eq!(first_difference(&[preempted], &[call(Entry::RangeEnabled)]), None);
}

#[test]
fn read_handle_cells_compare_as_names() {
    let read = |value: u32| Call { reads: [SCHEDULER].into_iter().collect(), ..entered(interrupt(Entry::IsrOne), SCHEDULER, value) };
    assert_eq!(first_difference(&[read(9073), read(9073)], &[read(9076), read(9076)]), None);
    assert!(first_difference(&[read(9073), read(9073)], &[read(9076), read(9141)]).is_some());
}

#[test]
fn a_call_without_entry_words_is_refused() {
    let unsampled = Call { entry_words: Vec::new(), ..interrupt(Entry::IsrOne) };
    assert_eq!(first_difference(&[interrupt(Entry::IsrOne)], &[unsampled]).and_then(|difference| difference.words), Some(WordMismatch::Unsampled));
}

#[test]
fn a_publication_consumed_one_frame_later_is_refused() {
    let slot = runtime(1) + 0x3c;
    let drain = |queued: bool| {
        let call = Call { reads: [slot].into_iter().collect(), ..interrupt(Entry::CommitOne) };
        if queued { Call { slots: vec![0, 0, 0, 0, 0, 0, 0x6d80f0, 0, 0, 0, 0, 0], ..entered(call, slot, 0x6d80f0) } } else { call }
    };
    let difference = first_difference(&[drain(true), drain(false)], &[drain(false), drain(true)]).unwrap();
    assert_eq!((difference.context, difference.boundary_call), (Context::Interrupt, 0));
}

/// A display interrupt commit presenting image `image`.
fn frame(image: u32) -> Call { Call { pending: 1, front: Some(FrontState { front: 1, image_address: image, shadow: 0 }), ..interrupt(Entry::CommitOne) } }

fn vsync() -> Call { Call { slots: vec![0; DRAIN_SLOTS], ..interrupt(Entry::CommitOne) } }

fn sequence(reference: &[Call], subject: &[Call], bound: u64) -> FrameSequence { frame_sequence(reference, subject, &[], &[], bound) }

fn content_differs(compared: &FrameSequence) -> bool {
    compared.frames.findings.iter().any(|finding| matches!(finding, SequenceFinding::Content { .. })) || compared.tail.is_some()
}

#[test]
fn the_same_frames_landing_within_the_bound_compare_equal() {
    let reference = [frame(1), vsync(), frame(2), vsync(), vsync(), frame(3)];
    let subject = [vsync(), frame(1), frame(2), vsync(), vsync(), frame(3)];
    let compared = sequence(&reference, &subject, 1);
    assert!(compared.equal());
    assert_eq!(compared.frames.slips, [1, 0, 0]);
}

#[test]
fn an_unobserved_or_unreturned_commit_is_not_an_idle_vsync() {
    let unreturned = Call { returned: false, ..vsync() };
    let unsampled = Call { slots: Vec::new(), ..vsync() };
    assert!(idle_vsync(&vsync()));
    for call in [unreturned, unsampled] {
        assert!(!idle_vsync(&call));
        let compared = sequence(&[frame(1)], &[frame(1), call], 1);
        assert!(compared.tail.is_some());
        assert!(!compared.equal());
    }
}

#[test]
fn identical_presenting_commits_are_still_distinct_events() {
    let same = frame(1);
    let compared = sequence(&[same.clone()], &[same.clone(), same], 4);
    assert!(compared.frames.findings.contains(&SequenceFinding::Count { reference: 1, subject: 2 }));
    assert!(!compared.equal());
}

#[test]
fn input_epoch_requires_a_presenting_commit_wholly_before_or_after_the_input() {
    let at = |instructions, call: Call| Call { instructions, ..call };
    let reference = [at([90, 99], frame(1)), at([101, 110], frame(2))];
    let after = [at([80, 98], frame(1)), at([102, 111], frame(2))];
    assert!(frame_sequence(&reference, &after, &[100], &[100], 1).equal());
    for span in [[90, 101], [90, 100], [100, 101]] {
        let subject = [at(span, frame(1)), at([101, 110], frame(2))];
        let compared = frame_sequence(&reference, &subject, &[100], &[100], 1);
        assert!(compared.reference_input_overlaps.is_empty());
        assert_eq!(compared.subject_input_overlaps, [InputOverlap { frame: 0, input: 0, input_instructions: 100, commit: span }]);
        assert!(!compared.equal());
        // Even matching ambiguous receipts cannot prove a common epoch.
        let both = frame_sequence(&subject, &subject, &[100], &[100], 1);
        assert_eq!(both.reference_input_overlaps, both.subject_input_overlaps);
        assert!(!both.equal());
    }
}

#[test]
fn a_constant_offset_compares_equal() {
    assert!(sequence(&[frame(1), frame(2), frame(3)], &[vsync(), frame(1), frame(2), frame(3)], 1).equal());
}

#[test]
fn a_different_frame_is_refused() {
    assert!(content_differs(&sequence(&[frame(1), vsync(), frame(2)], &[frame(1), vsync(), frame(9)], 1)));
}

#[test]
fn a_dropped_frame_is_refused() {
    let compared = sequence(&[frame(1), vsync(), frame(2), frame(3)], &[frame(1), vsync(), vsync(), frame(3)], 1);
    assert!(content_differs(&compared));
    assert!(compared.frames.findings.contains(&SequenceFinding::Count { reference: 3, subject: 2 }));
}

#[test]
fn a_call_handled_in_another_frame_is_refused() {
    let compared = sequence(&[call(Entry::Capture), frame(1), frame(2)], &[frame(1), call(Entry::Capture), frame(2)], 1);
    assert!(content_differs(&compared));
}

#[test]
fn a_different_call_after_the_last_frame_is_refused() {
    let compared = sequence(&[frame(1), call(Entry::Capture)], &[frame(1), call(Entry::Blank)], 1);
    assert!(compared.tail.is_some());
    assert!(!compared.equal());
}

#[test]
fn a_frame_held_past_the_bound_is_refused() {
    let at = |instructions: u64, call: Call| Call { instructions: [instructions, instructions], ..call };
    let reference = [at(5, vsync()), at(20, frame(1)), at(30, vsync()), at(40, frame(2)), at(50, frame(3))];
    let held = held_frame(&reference, 1, 2).unwrap();
    let compared = frame_sequence(&reference, &held, &[10], &[10], 1);
    assert!(!content_differs(&compared));
    assert_eq!(compared.frames.slips, [0, 2, 2]);
    assert!(compared.frames.findings.contains(&SequenceFinding::BeyondBound { index: 1, slip: 2, bound: 1 }));
}

#[test]
fn a_growing_slip_is_refused_within_the_bound() {
    let compared = sequence(&[frame(1), frame(2), frame(3)], &[frame(1), vsync(), frame(2), vsync(), vsync(), frame(3)], 3);
    assert_eq!(compared.frames.slips, [0, 1, 3]);
    assert_eq!(compared.frames.findings, [SequenceFinding::Growing { index: 2, slips: [0, 1, 3] }]);
}

#[test]
fn a_frame_after_a_different_route_input_is_refused() {
    let at = |instructions: u64, call: Call| Call { instructions: [instructions, instructions], ..call };
    let reference = [at(10, frame(1)), at(30, frame(2))];
    let subject = [at(10, frame(1)), at(15, frame(2))];
    let compared = frame_sequence(&reference, &subject, &[20], &[20], 1);
    assert!(compared.frames.findings.contains(&SequenceFinding::Stimulus { index: 1, reference: 1, subject: 0 }));
}
