//! Invented host receipts for checker admission only; no guest or device input.
use super::*;
use std::fs;

fn fixture(role: Role) -> Observed {
    let front = FrontState { front: 0, image_address: 17, shadow: 17 };
    let checkpoints = [("setup", [69, 52, 12]), ("shooting-menu", [1, 5, 2])].map(|(label, menu)| Checkpoint {
        label: label.into(), waits: 0, menu: Some(menu), frame_sha256: Some(sha256(b"pixels")), front, samples: vec![],
    });
    let receipt = Receipt { schema: RECEIPT_SCHEMA, role, complete: true, error: None, machine_failure: None,
        contract_sha256: sha256(b"contract"), update_sha256: sha256(b"fixture"), run_sha256: sha256(b"run"),
        rom_sha256: sha256(b"rom"), observer_sha256: sha256(b"checker"), phase_shift: None, held_frame: None,
        origin_tick: 0, advances: vec![], inputs: vec![], instructions: 0, points: vec![], checkpoints: checkpoints.into(),
        guard_carrier_fetches: 1, guard_body_fetches: u64::from(role == Role::Owned), guard_installation_writes: 0,
        guard_carriers_match: true, calls: 0, compared_calls: 0, open_calls: 0, entry_counts: BTreeMap::new(),
        calls_sha256: sha256(b"[]"), unattributed_writes: 0, unattributed_sha256: sha256(b"[]") };
    Observed { receipt, calls: vec![], unattributed: vec![] }
}

#[test]
fn role_is_checked_against_each_intended_slot_not_the_directory_or_finding() {
    let stock = fixture(Role::Stock);
    let mut subject = fixture(Role::Stock);
    for intent in [Intent::NominalOwned, Intent::RegisterOrder, Intent::SkippedDrain, Intent::HeldStock] {
        let wrong = check(&stock, &subject, 1, intent);
        assert_eq!(wrong["legacy_verdict"], "equal");
        assert_eq!(wrong["verdict"], "refused");
        assert_eq!(wrong["subject_admission"]["status"], "refused");
    }
    let phase = SHIFT_PHASES[0];
    subject.receipt.phase_shift = Some(PhaseShift::new(phase, VSYNC_TICKS).unwrap());
    assert_eq!(Intent::ShiftedStock(phase).admit(&subject.receipt), Admission::Admitted);
    assert!(matches!(Intent::ShiftedStock(SHIFT_PHASES[1]).admit(&subject.receipt), Admission::Refused(_)));
    subject.receipt.role = Role::Owned;
    assert!(matches!(Intent::ShiftedStock(phase).admit(&subject.receipt), Admission::Refused(_)));
    assert!(matches!(Intent::NominalOwned.admit(&subject.receipt), Admission::Refused(_)));
    subject.receipt.phase_shift = None;
    for intent in [Intent::NominalOwned, Intent::RegisterOrder, Intent::SkippedDrain] {
        let report = check(&stock, &subject, 1, intent);
        assert_eq!(report["subject_admission"]["status"], "not-observable");
        assert_eq!(report["legacy_verdict"], "equal");
        assert_eq!(report["verdict"], "no-verdict");
    }
    let diagnostic = check(&stock, &stock, 1, Intent::Diagnostic);
    assert_eq!(diagnostic["legacy_verdict"], "equal");
    assert_eq!(diagnostic["publication_contract"]["verdict"], "no-verdict");
    assert_eq!(diagnostic["verdict"], "no-verdict");
}

#[test]
fn a_real_tail_difference_and_completed_delay_do_not_identify_a_held_offer() {
    let stock = fixture(Role::Stock);
    let mut subject = fixture(Role::Stock);
    assert_eq!(held_control(&subject.receipt, Some(1))["delay_applied"], false);
    let delayed_due = 300 + 2 * VSYNC_TICKS;
    subject.receipt.held_frame = Some(HeldFrame { vsyncs: 2, input: HOLD_AFTER_INPUT, offered_tick: 100, applied_tick: 200,
        original_due: 300, delayed_due, front: subject.receipt.checkpoints[0].front, slots: vec![1; 12], presented_tick: Some(delayed_due) });
    let control = held_control(&subject.receipt, Some(1));
    assert_eq!(control["applied_beyond_bound"], true);
    assert_eq!(control["detection"]["status"], "not-observable");
    assert_eq!(control["detected"], false);
    assert!(held_control(&subject.receipt, None)["applied_beyond_bound"].is_null());
    // A traced call after the last frame produces an actual legacy tail finding.
    subject.calls.push(Call { entry: Entry::Blank, caller: Caller::Retained, head: false, engine: None, arguments: vec![1, 0],
        result: None, selection: [1, 0], slots: vec![], pending: 0, front: None, saved: vec![], before_drain: 0, bus: vec![],
        callbacks: vec![], changes: vec![], item: None, returned: true, request: None, output: None, stack: 0,
        entry_words: vec![], reads: BTreeSet::new(), writes: BTreeSet::new(), instructions: [10, 11], ticks: [10, 11], core_instructions: [0, 1] });
    let report = check(&stock, &subject, 1, Intent::HeldStock);
    assert!(!report["frame_sequence"]["tail"].is_null());
    assert_eq!(report["legacy_verdict"], "refused");
    assert_eq!(held_control(&subject.receipt, Some(1))["detected"], false);
    subject.receipt.held_frame.as_mut().unwrap().presented_tick = None;
    let incomplete = held_control(&subject.receipt, Some(1));
    assert_eq!(incomplete["delay_applied"], false);
    assert_eq!(incomplete["detection"]["status"], "refused");
}

#[test]
fn comparison_reads_only_the_exact_sidecars_bound_by_the_receipt() {
    let root = std::env::temp_dir().join(format!("scanout-sidecar-admission-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    struct Cleanup<'a>(&'a Path);
    impl Drop for Cleanup<'_> { fn drop(&mut self) { let _ = fs::remove_dir_all(self.0); } }
    let _cleanup = Cleanup(&root);
    let calls = root.join("calls.json");
    let writes = root.join("unattributed.json");
    let mut receipt = fixture(Role::Stock).receipt;
    fs::write(root.join("receipt.json"), serde_json::to_vec(&receipt).unwrap()).unwrap();
    let error = || observed(&root).err().expect("unbound evidence admitted");
    assert!(error().contains("calls.json"));
    fs::write(&calls, b"[]").unwrap();
    assert!(error().contains("unattributed.json"));
    fs::write(&writes, b"[]").unwrap();
    assert_eq!(observed(&root).unwrap().receipt.role, Role::Stock);
    for path in [&calls, &writes] {
        fs::write(path, b"[ ]").unwrap(); // still valid equivalent JSON, no longer the observed bytes
        let reason = error();
        assert!(reason.contains(path.file_name().unwrap().to_str().unwrap()) && reason.contains("digest differs"));
        fs::write(path, b"[]").unwrap();
    }
    receipt.unattributed_writes = 1;
    fs::write(root.join("receipt.json"), serde_json::to_vec(&receipt).unwrap()).unwrap();
    assert!(error().contains("row count differs"));
}
