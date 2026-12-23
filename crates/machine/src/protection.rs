//! Physical memory protection: what a program in user mode may touch. Locked entries are not supported, so that they do not limit
//! machine mode, except in one way: the entry that decides has to be about all bytes of an access. One that is only partly in it
//! fails in every mode.
//!
//! The entries are turned into stretches of memory whenever one changes. An access is then compared with the stretch that
//! the last one was in, which is nearly always the right one.

use std::hash::{Hash, Hasher};

pub const READ: u8 = 1;
pub const WRITE: u8 = 2;
const EXECUTE: u8 = 4;
const PAGE: u32 = 4096;

#[derive(Clone, Copy, Debug, Default)]
struct Stretch {
    first: u32,
    last: u32,
    rights: u8,
}

#[derive(Clone, Debug, Default)]
pub struct Protection {
    config: [u8; 16],
    address: [u32; 16],
    /// Sorted, without gaps, from the first to the last address there is. The same entry decides, or none, about all of a stretch,
    /// and another one about the next. Empty after a change.
    stretches: Vec<Stretch>,
    code: Stretch,
    data: Stretch,
}

impl Hash for Protection {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        (self.config, self.address).hash(hasher);
    }
}

impl Protection {
    pub fn config(&self, register: usize) -> u32 {
        u32::from_le_bytes(std::array::from_fn(|i| self.config[4 * register + i]))
    }

    pub fn set_config(&mut self, register: usize, value: u32) {
        for (i, byte) in value.to_le_bytes().into_iter().enumerate() {
            self.config[4 * register + i] = byte & 0x1f;
        }
        self.forget();
    }

    pub fn address(&self, entry: usize) -> u32 {
        self.address[entry]
    }

    pub fn set_address(&mut self, entry: usize, value: u32) {
        self.address[entry] = value;
        self.forget();
    }

    fn forget(&mut self) {
        self.stretches.clear();
        self.code = Stretch { first: 1, last: 0, rights: 0 };
        self.data = self.code;
    }

    /// First and last byte an entry is about; as u64 because the end can lie beyond 32 bits.
    fn range(&self, entry: usize) -> Option<(u64, u64)> {
        let start = u64::from(self.address[entry]) << 2;
        match self.config[entry] >> 3 & 3 {
            0 => None,
            1 => {
                let from = if entry == 0 { 0 } else { u64::from(self.address[entry - 1]) << 2 };
                (from < start).then(|| (from, start - 1))
            }
            2 => Some((start, start + 3)),
            _ => {
                let ones = self.address[entry].trailing_ones();
                let size = 8_u64 << ones;
                let base = start & !(size - 1);
                Some((base, base + size - 1))
            }
        }
    }

    fn rebuild(&mut self) {
        let top = u64::from(u32::MAX);
        let ranges: Vec<_> = (0..16).filter_map(|e| self.range(e).map(|r| (r, e))).collect();
        let mut borders: Vec<u64> = ranges.iter().flat_map(|((a, b), _)| [*a, b + 1]).chain([0]).filter(|b| *b <= top).collect();
        let mut before = None;
        borders.sort_unstable();
        borders.dedup();
        for (i, &first) in borders.iter().enumerate() {
            let last = borders.get(i + 1).map_or(top, |next| next - 1);
            // The entry with the lowest number decides. Without one, a user has no rights.
            let entry = ranges.iter().find(|((a, b), _)| (*a..=*b).contains(&first)).map(|(_, entry)| *entry);
            match self.stretches.last_mut() {
                Some(stretch) if entry == before => stretch.last = last as u32,
                _ => self.stretches.push(Stretch { first: first as u32, last: last as u32, rights: entry.map_or(0, |e| self.config[e] & 7) }),
            }
            before = entry;
        }
    }

    #[cold]
    fn find(&mut self, address: u32) -> Stretch {
        if self.stretches.is_empty() {
            self.rebuild();
        }
        let after = self.stretches.partition_point(|s| s.first <= address);
        self.stretches[after - 1]
    }

    /// Whether all `size` bytes are in this stretch.
    fn holds(stretch: Stretch, address: u32, size: u32) -> bool {
        address >= stretch.first && address <= stretch.last && stretch.last - address >= size - 1
    }

    #[inline(always)]
    fn may(&mut self, address: u32, size: u32, right: u8) -> bool {
        if !Self::holds(self.data, address, size) {
            self.data = self.find(address);
            // An access that reaches over the end of a stretch is refused, also if the next one would allow it.
            if !Self::holds(self.data, address, size) {
                return false;
            }
        }
        self.data.rights & right != 0
    }

    /// A closer look at an access that `may_read` or `may_write` does not allow, or that machine mode makes at an odd address. Over
    /// the end of a page it counts as two. Where it is refused, if it is.
    #[cold]
    pub fn refuses(&mut self, address: u32, size: u32, right: u8, machine: bool) -> Option<u32> {
        let here = size.min(PAGE - address % PAGE);
        let parts = [(address, here), (address.wrapping_add(here), size - here)];
        parts.into_iter().filter(|(_, size)| *size > 0).map(|(at, size)| (at, size, self.find(at))).find_map(|(at, size, stretch)| {
            let fine = Self::holds(stretch, at, size) && (machine || stretch.rights & right != 0);
            (!fine).then_some(at)
        })
    }

    /// Whether different entries decide about the page that this address is on.
    pub fn splits_page(&mut self, address: u32) -> bool {
        !Self::holds(self.find(address), address & !(PAGE - 1), PAGE)
    }

    #[inline(always)]
    pub fn may_read(&mut self, address: u32, size: u32) -> bool {
        self.may(address, size, READ)
    }

    #[inline(always)]
    pub fn may_write(&mut self, address: u32, size: u32) -> bool {
        self.may(address, size, WRITE)
    }

    /// A quick look that sometimes says no although it is allowed.
    #[inline(always)]
    pub fn may_execute_at(&self, address: u32) -> bool {
        self.code.rights & EXECUTE != 0 && Self::holds(self.code, address, 4)
    }

    pub fn may_execute(&mut self, address: u32, size: u32) -> bool {
        if !Self::holds(self.code, address, size) {
            self.code = self.find(address);
            if !Self::holds(self.code, address, size) {
                return false;
            }
        }
        self.code.rights & EXECUTE != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(entries: &[(u8, u32)]) -> Protection {
        let mut p = Protection::default();
        let mut config = [0_u8; 16];
        for (i, (c, a)) in entries.iter().enumerate() {
            config[i] = *c;
            p.set_address(i, *a);
        }
        for i in 0..4 {
            p.set_config(i, u32::from_le_bytes(std::array::from_fn(|k| config[4 * i + k])));
        }
        p
    }

    #[test]
    fn nothing_is_allowed_at_first() {
        let mut p = with(&[]);
        assert!(!p.may_read(0, 4) && !p.may_write(0x8000_0000, 1) && !p.may_execute(u32::MAX - 1, 2));
    }

    #[test]
    fn from_the_entry_before_up_to_this_one() {
        let mut p = with(&[(0, 0x8000_4000 >> 2), (8 | READ | EXECUTE, 0x8000_6000 >> 2), (8 | READ, 0x8000_7000 >> 2)]);
        assert!(p.may_execute(0x8000_4000, 2) && p.may_execute(0x8000_5ffe, 2) && !p.may_execute(0x8000_6000, 2));
        assert!(p.may_read(0x8000_6ffc, 4) && !p.may_read(0x8000_6ffd, 4) && !p.may_read(0x8000_3fff, 1));
        assert!(!p.may_write(0x8000_5000, 1));
    }

    #[test]
    fn powers_of_two() {
        let napot = |base: u32, size: u32| base >> 2 | ((size >> 3) - 1);
        let mut p = with(&[(0x18 | READ | WRITE, napot(0x8000_9000, 1024)), (0x18 | READ, napot(0x8000_8000, 8192)), (0x10 | READ, 0x100 >> 2)]);
        assert!(p.may_write(0x8000_9000, 4) && p.may_write(0x8000_93fc, 4) && !p.may_write(0x8000_9400, 4));
        assert!(p.may_read(0x8000_8ffc, 4) && !p.may_write(0x8000_8ffc, 4));
        assert!(!p.may_read(0x8000_8ffe, 4), "over the border of two entries");
        assert!(p.may_read(0x100, 4) && !p.may_read(0x104, 1) && !p.may_read(0x0ff, 1));
    }

    #[test]
    fn a_border_counts_only_where_another_entry_decides() {
        let napot = |base: u32, size: u32| base >> 2 | ((size >> 3) - 1);
        let all = READ | WRITE;
        let mut p = with(&[(0x10 | READ, 0x8000_8100 >> 2), (0x18 | all, napot(0x8000_8000, 4096)), (0x10, 0x8000_8200 >> 2)]);
        assert!(p.may_write(0x8000_81ff, 4), "the third entry begins here, but the second one decides");
        assert!(!p.may_read(0x8000_80ff, 4), "from the second into the first, although both allow it");
        assert_eq!(p.refuses(0x8000_81ff, 4, READ, true), None);
        assert_eq!(p.refuses(0x8000_80ff, 4, READ, true), Some(0x8000_80ff), "machine mode, too");
        assert_eq!(p.refuses(0x8000_8fff, 2, READ, true), None, "one byte on each page");
        assert_eq!(p.refuses(0x8000_8fff, 2, READ, false), Some(0x8000_9000), "and the second one is refused");
        assert!(p.splits_page(0x8000_8800) && !p.splits_page(0x8000_9000));
    }

    #[test]
    fn everything() {
        let mut p = with(&[(0x18 | READ | WRITE | EXECUTE, u32::MAX)]);
        assert!(p.may_read(0, 4) && p.may_write(u32::MAX - 3, 4) && p.may_execute(0x8000_0000, 2));
    }
}
