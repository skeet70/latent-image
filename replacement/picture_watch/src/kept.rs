use crate::message::Message;

const MESSAGES: usize = 4;
/// The full press has the longest payload of the interface's requests.
const WORDS: usize = 7;

#[derive(Clone, Copy, Debug)]
pub struct Kept { pub code: u16, words: u8, payload: [u32; WORDS] }

impl Kept {
    pub fn payload(&self) -> &[u32] { self.payload.get(..self.words as usize).unwrap_or(&[]) }
}

/// Messages held back, in the order of their arrival.
#[derive(Debug)]
pub struct Queue([Option<Kept>; MESSAGES]);

impl Queue {
    pub const fn new() -> Self { Self([None; MESSAGES]) }

    /// Before every push there has to be room.
    pub fn push(&mut self, message: Message<'_>) {
        let Some(place) = self.0.iter_mut().find(|place| place.is_none()) else { return };
        let mut payload = [0; WORDS];
        payload.iter_mut().zip(message.payload).for_each(|(word, value)| *word = *value);
        *place = Some(Kept { code: message.code, words: message.payload.len().min(WORDS) as u8, payload });
    }

    pub fn is_full(&self) -> bool { self.0[MESSAGES - 1].is_some() }
    pub fn is_empty(&self) -> bool { self.0[0].is_none() }

    pub fn pop(&mut self) -> Option<Kept> {
        let first = self.0[0].take();
        self.0.rotate_left(1);
        first
    }
}
