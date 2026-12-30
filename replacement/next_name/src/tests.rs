use super::*;

/// Numbers from `next`; stock has no name past 9999.
struct Fake {
    next: u32,
    taken: Vec<u32>,
    unreadable: bool,
    counting: bool,
}

impl Card for Fake {
    fn counting_prefix(&self) -> bool {
        self.counting
    }
    fn next_name(&mut self, path: &mut Path) -> Option<()> {
        if self.next > 9999 {
            return None;
        }
        path[..STEM_END].copy_from_slice(format!("B:\\DCIM\\109_FUJI\\DSCF{:04}", self.next).as_bytes());
        Some(())
    }
    fn ask(&mut self, path: &Path) -> Answer {
        assert_eq!(&path[STEM_END..], b".JPG\0\0\0");
        let number = std::str::from_utf8(&path[21..STEM_END]).unwrap().parse().unwrap();
        match (self.unreadable, self.taken.contains(&number)) {
            (true, _) => Answer::Unreadable,
            (false, true) => Answer::Taken,
            (false, false) => Answer::Free,
        }
    }
    fn number_taken(&mut self, _: &Path) {
        self.next += 1;
    }
}

fn settled(card: Fake) -> (NextName, u32) {
    let mut card = card;
    (settle(&mut card), card.next)
}

#[test]
fn the_next_name_is_the_first_free_one() {
    let card = |next, taken: &[u32]| Fake { next, taken: taken.to_vec(), unreadable: false, counting: false };
    assert_eq!(settled(card(9010, &[])), (NextName::Free, 9010));
    assert_eq!(settled(card(9010, &[9010, 9011, 9013])), (NextName::Free, 9012));
    assert_eq!(settled(card(9998, &[9998, 9999])), (NextName::NoneLeft, 10000));
}

#[test]
fn a_long_run_of_taken_names_gives_no_answer() {
    let taken = (9010..9310).collect();
    assert_eq!(settled(Fake { next: 9010, taken, unreadable: false, counting: false }).0, NextName::Unknown);
}

#[test]
fn a_folder_that_cannot_be_read_moves_no_number() {
    assert_eq!(settled(Fake { next: 9010, taken: vec![9010], unreadable: true, counting: false }), (NextName::Unknown, 9010));
}

#[test]
fn a_counting_name_is_left_alone() {
    assert_eq!(settled(Fake { next: 9010, taken: vec![9010], unreadable: false, counting: true }), (NextName::Free, 9010));
}
