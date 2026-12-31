use xm1_saclac_peers::shot::{ShotRefusal, CALLBACKS};

/// Runs on the table of this build; without one there is nothing to admit.
#[test]
fn the_table_admits_its_own_shot_and_names_every_other_byte() {
    let Some(limits) = super::limits() else { return };
    let measured = limits.payload();
    assert_eq!(limits.check(&measured), Ok(()));
    for at in 0..measured.len() - 4 * CALLBACKS {
        let mut other = measured;
        other[4 * CALLBACKS + at] ^= 0x10;
        assert_eq!(limits.check(&other), if limits.varies(at) { Ok(()) } else { Err(ShotRefusal::Request(at)) }, "{at:#x}");
    }
}
