//! The area around a placed picture: stock's fill at `0x0125acbc` and edge padding at `0x0125a940`.

use crate::Refusal;

/// Two packed pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct PixelPair(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Sides {
    pub left: u32,
    pub right: u32,
    pub top: u32,
    pub bottom: u32,
}

/// A picture with coloured borders, and copies of its edge pixels outside of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub picture_width: u32,
    pub picture_height: u32,
    pub borders: Sides,
    pub padding: Sides,
    pub stride: u32,
    /// Lines in memory, the padding above and below included.
    pub height: u32,
    pub colour: PixelPair,
}

fn padding_pair(pair: u32) -> u32 {
    pair & 0xffff_0000 | (pair & 0xff) << 8 | (pair >> 8) & 0xff
}

fn words(pixels: u32) -> usize {
    (pixels / 2) as usize
}

impl Frame {
    /// `memory` starts `padding.top` lines above the frame's first line.
    pub fn draw(&self, memory: &mut [u32]) -> Result<(), Refusal> {
        let Self { borders, padding, .. } = *self;
        let height = self.height.min(padding.top + self.picture_height + padding.bottom + borders.top + borders.bottom);
        let used = padding.left + self.picture_width + padding.right + borders.left + borders.right;
        let width = used.min(self.stride);
        let inner = height.checked_sub(padding.top + padding.bottom).ok_or(Refusal::Shape)?;
        let middle = inner.checked_sub(borders.top + borders.bottom).ok_or(Refusal::Shape)?;
        let stride = words(self.stride);
        let odd = [self.stride, width, borders.left, borders.right, padding.left, padding.right].iter().any(|side| side % 2 != 0);
        if odd || stride == 0 || padding.left + borders.left + padding.right + borders.right > width {
            return Err(Refusal::Shape);
        }
        let first = padding.top as usize * stride;
        let memory = memory.get_mut(..first + (inner + padding.bottom) as usize * stride).ok_or(Refusal::Target)?;

        let colour = self.colour.0;
        let line = |index: u32| first + index as usize * stride;
        for index in (0..borders.top).chain(inner - borders.bottom..inner) {
            memory[line(index)..][..words(width)].fill(colour);
        }
        for index in borders.top..borders.top + middle {
            let line = &mut memory[line(index)..][..stride];
            line[words(padding.left)..][..words(borders.left)].fill(colour);
            line[words(width - padding.right - borders.right)..][..words(borders.right)].fill(colour);
        }

        for index in 0..inner {
            let line = &mut memory[line(index)..][..stride];
            let (left, right) = (words(padding.left), words(padding.right));
            if left != 0 {
                let edge = padding_pair(line[left]);
                line[..left].fill(edge);
            }
            if right != 0 {
                let edge = padding_pair(line[stride - right - 1]);
                line[stride - right..].fill(edge);
            }
        }
        for index in 0..padding.top as usize {
            memory.copy_within(first..first + stride, index * stride);
        }
        if inner != 0 {
            let last = line(inner - 1);
            for index in inner..inner + padding.bottom {
                memory.copy_within(last..last + stride, line(index));
            }
        }
        Ok(())
    }
}
