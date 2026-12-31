use super::*;

/// Numbers from `next`. After 9999 the next folder starts at 1, as long as there is one.
#[derive(Default)]
struct Fake {
    folder: u32,
    last_folder: u32,
    full: Vec<u32>,
    needs_check: bool,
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
            if self.folder == self.last_folder {
                return None;
            }
            (self.folder, self.next) = (self.folder + 1, 1);
        }
        path[..STEM_END].copy_from_slice(format!("B:\\DCIM\\{:03}_FUJI\\DSCF{:04}", 109 + self.folder, self.next).as_bytes());
        Some(())
    }
    fn ask(&mut self, path: &Path) -> Answer {
        assert_eq!(&path[STEM_END..], b".JPG\0\0\0");
        let number = std::str::from_utf8(&path[21..STEM_END]).unwrap().parse().unwrap();
        if self.needs_check {
            return Answer::NeedsCheck;
        }
        if self.full.contains(&self.folder) {
            return Answer::FolderFull;
        }
        match (self.unreadable, self.taken.contains(&number)) {
            (true, _) => Answer::Unreadable,
            (false, true) => Answer::Taken,
            (false, false) => Answer::Free,
        }
    }
    fn number_taken(&mut self, path: &Path) {
        self.next = std::str::from_utf8(&path[21..STEM_END]).unwrap().parse::<u32>().unwrap() + 1;
    }
}

fn settled(card: Fake) -> (NextName, u32) {
    let mut card = card;
    (settle(&mut card), card.next)
}

#[test]
fn the_next_name_is_the_first_free_one() {
    let card = |next, taken: &[u32]| Fake { next, taken: taken.to_vec(), ..Fake::default() };
    assert_eq!(settled(card(9010, &[])), (NextName::Free, 9010));
    assert_eq!(settled(card(9010, &[9010, 9011, 9013])), (NextName::Free, 9012));
    assert_eq!(settled(card(9998, &[9998, 9999])), (NextName::NoneLeft, 10000));
}

#[test]
fn a_long_run_of_taken_names_gives_no_answer() {
    let taken = (9010..9310).collect();
    assert_eq!(settled(Fake { next: 9010, taken, ..Fake::default() }).0, NextName::Unknown);
}

#[test]
fn a_folder_that_cannot_be_read_moves_no_number() {
    assert_eq!(settled(Fake { next: 9010, taken: vec![9010], unreadable: true, ..Fake::default() }), (NextName::Unknown, 9010));
}

#[test]
fn a_counting_name_is_left_alone() {
    assert_eq!(settled(Fake { next: 9010, taken: vec![9010], counting: true, ..Fake::default() }), (NextName::Free, 9010));
}

#[test]
fn a_full_folder_is_left_for_the_next_one() {
    let card = |last_folder| Fake { next: 412, full: vec![0], last_folder, ..Fake::default() };
    assert_eq!(settled(card(1)), (NextName::Free, 1));
    assert_eq!(settled(card(0)), (NextName::NoneLeft, 10000));
}

#[test]
fn a_card_that_needs_a_check_moves_no_number() {
    assert_eq!(settled(Fake { next: 412, needs_check: true, ..Fake::default() }), (NextName::NeedsCheck, 412));
}
