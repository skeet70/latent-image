//! Zune's strict baseline path can return success and fill the tail after early EOI.
//! Admit one complete 8-bit sequential Huffman scan. Only count entropy symbols and
//! their payload lengths; reconstruction, resampling and colour conversion belong to zune.
use super::Error;
type Result<T, E = Error> = core::result::Result<T, E>;
fn take<'a>(s: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (head, rest) = s.split_at_checked(n).ok_or(Error::Malformed)?;
    *s = rest; Ok(head)
}
fn byte(s: &mut &[u8]) -> Result<u8> { Ok(take(s, 1)?[0]) }
fn word(s: &mut &[u8]) -> Result<u16> { Ok(u16::from_be_bytes(take(s, 2)?.try_into().unwrap())) }
fn marker(s: &mut &[u8]) -> Result<u8> {
    if byte(s)? != 0xff { return Err(Error::Malformed); }
    loop { let m = byte(s)?; if m != 0xff { return Ok(m); } }
}

#[derive(Clone, Copy)]
struct Table<'a> { counts: &'a [u8], symbols: &'a [u8] }
struct Bits<'a> { data: &'a [u8], buf: u8, left: u8 }
impl Bits<'_> {
    fn bit(&mut self) -> Result<u8> {
        if self.left == 0 {
            self.buf = byte(&mut self.data)?;
            if self.buf == 255 && byte(&mut self.data)? != 0 { return Err(Error::Malformed); }
            self.left = 8;
        }
        self.left -= 1;
        Ok((self.buf >> self.left) & 1)
    }
    fn symbol(&mut self, t: Table) -> Result<u8> {
        let (mut code, mut base) = (0usize, 0usize);
        for &count in t.counts {
            code = code * 2 + usize::from(self.bit()?);
            if code < usize::from(count) { return Ok(t.symbols[base + code]); }
            code -= usize::from(count); base += usize::from(count);
        }
        Err(Error::Malformed)
    }
    fn skip(&mut self, n: u8) -> Result<()> {
        for _ in 0..n { self.bit()?; }
        Ok(())
    }
    fn block(&mut self, dc: Table, ac: Table) -> Result<()> {
        let n = self.symbol(dc)?;
        if n > 11 { return Err(Error::Malformed); }
        self.skip(n)?;
        let mut pos = 1;
        while pos < 64 {
            let s = self.symbol(ac)?;
            if s == 0 { break; }
            let n = s & 15;
            if n > 10 || (n == 0 && s != 0xf0) { return Err(Error::Malformed); }
            pos += 1 + usize::from(s >> 4);
            if pos > 64 { return Err(Error::Malformed); }
            self.skip(n)?;
        }
        Ok(())
    }
    fn end(&mut self, expected: u8) -> Result<()> {
        let mask = (1u16 << self.left) - 1;
        if u16::from(self.buf) & mask != mask || marker(&mut self.data)? != expected { return Err(Error::Malformed); }
        self.left = 0; Ok(())
    }
}

pub(super) fn complete(mut src: &[u8], max_rgb: usize) -> Result<(u16, u16, usize)> {
    if take(&mut src, 2)? != [255,216] { return Err(Error::Malformed); }
    let mut frame = None;
    let mut tables = [[None; 4]; 2];
    let mut quant = [false; 4];
    let mut restart = 0;
    loop {
        let kind = marker(&mut src)?;
        let size = word(&mut src)?.checked_sub(2).ok_or(Error::Malformed)?;
        let mut seg = take(&mut src, usize::from(size))?;
        match kind {
            0xe0..=0xef | 0xfe => (),
            0xdb => while !seg.is_empty() {
                let id = byte(&mut seg)?;
                *quant.get_mut(usize::from(id)).ok_or(Error::Unsupported)? = true;
                if take(&mut seg, 64)?.contains(&0) { return Err(Error::Malformed); }
            },
            0xc4 => while !seg.is_empty() {
                let id = byte(&mut seg)?;
                let counts = take(&mut seg, 16)?;
                // A canonical JPEG table cannot use the all-ones code (padding).
                let mut free = 1i32;
                for &count in counts { free = free * 2 - i32::from(count); if free < 1 { return Err(Error::Malformed); } }
                let n = counts.iter().map(|&v| usize::from(v)).sum();
                if !(1..=256).contains(&n) { return Err(Error::Malformed); }
                let slot = tables.get_mut((id >> 4) as usize).and_then(|t| t.get_mut((id & 15) as usize)).ok_or(Error::Malformed)?;
                *slot = Some(Table { counts, symbols: take(&mut seg, n)? });
            },
            0xdd => { restart = usize::from(word(&mut seg)?); if !seg.is_empty() { return Err(Error::Malformed); } }
            0xc0 => {
                if frame.is_some() { return Err(Error::Malformed); }
                if byte(&mut seg)? != 8 { return Err(Error::Unsupported); }
                let height = word(&mut seg)?;
                let width = word(&mut seg)?;
                let n = usize::from(byte(&mut seg)?);
                if !matches!(n, 1 | 3) { return Err(Error::Unsupported); }
                if seg.len() != 3*n || width == 0 || height == 0 { return Err(Error::Malformed); }
                let rgb = usize::from(width).checked_mul(height.into()).and_then(|p| p.checked_mul(3)).ok_or(Error::Limit)?;
                if width > 8192 || height > 8192 || rgb > max_rgb { return Err(Error::Limit); }
                frame = Some((width, height, rgb, seg));
            }
            0xda => {
                let (w, h, rgb, components) = frame.ok_or(Error::Malformed)?;
                let n = usize::from(byte(&mut seg)?);
                if n != components.len()/3 { return Err(Error::Unsupported); }
                let mut order = [None; 3];
                let (mut max_h, mut max_v, mut seen, mut blocks) = (1usize, 1usize, 0u8, 0);
                for slot in &mut order[..n] {
                    let id = byte(&mut seg)?;
                    let (i,c) = components.chunks_exact(3).enumerate().find(|(_,c)| c[0] == id).ok_or(Error::Malformed)?;
                    if seen & (1<<i) != 0 || quant.get(c[2] as usize) != Some(&true) { return Err(Error::Malformed); }
                    seen |= 1<<i;
                    let (x,y) = ((c[1] >> 4) as usize, (c[1] & 15) as usize);
                    if !(1..=4).contains(&x) || !(1..=4).contains(&y) { return Err(Error::Malformed); }
                    max_h = max_h.max(x); max_v = max_v.max(y);
                    let t = byte(&mut seg)?;
                    let dc = tables[0].get((t >> 4) as usize).copied().flatten().ok_or(Error::Malformed)?;
                    let ac = tables[1].get((t & 15) as usize).copied().flatten().ok_or(Error::Malformed)?;
                    let count = if n == 1 { 1 } else { x*y };
                    *slot = Some((count, dc, ac)); blocks += count;
                }
                if seg != [0,63,0] || blocks > 10 { return Err(Error::Unsupported); }
                if n == 1 { max_h = 1; max_v = 1; }
                let mcus = usize::from(w).div_ceil(8*max_h) * usize::from(h).div_ceil(8*max_v);
                let mut bits = Bits { data: src, buf: 0, left: 0 };
                for i in 0..mcus {
                    if i > 0 && restart != 0 && i % restart == 0 { bits.end(0xd0 + ((i/restart-1)%8) as u8)?; }
                    for &(count, dc, ac) in order.iter().flatten() { for _ in 0..count { bits.block(dc, ac)?; } }
                }
                bits.end(0xd9)?;
                if !bits.data.is_empty() { return Err(Error::Unsupported); }
                return Ok((w, h, rgb));
            }
            _ => return Err(Error::Unsupported),
        }
    }
}
