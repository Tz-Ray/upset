//! Physical memory protection: what a program in user mode may touch. Machine mode may touch everything, because locked entries
//! are not supported.
//!
//! The entries are turned into stretches of memory whenever one changes. An access is then compared with the stretch that
//! the last one was in, which is nearly always the right one.

use std::hash::{Hash, Hasher};

const READ: u8 = 1;
const WRITE: u8 = 2;
const EXECUTE: u8 = 4;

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
    /// Sorted, without gaps, from the first to the last address there is. Empty after a change.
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
        let ranges: Vec<_> = (0..16).filter_map(|e| self.range(e).map(|r| (r, self.config[e] & 7))).collect();
        let mut borders: Vec<u64> = ranges.iter().flat_map(|((a, b), _)| [*a, b + 1]).chain([0]).filter(|b| *b <= top).collect();
        borders.sort_unstable();
        borders.dedup();
        for (i, &first) in borders.iter().enumerate() {
            let last = borders.get(i + 1).map_or(top, |next| next - 1);
            // The entry with the lowest number decides. Without one, a user has no rights.
            let rights = ranges.iter().find(|((a, b), _)| (*a..=*b).contains(&first)).map_or(0, |(_, rights)| *rights);
            self.stretches.push(Stretch { first: first as u32, last: last as u32, rights });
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
    fn everything() {
        let mut p = with(&[(0x18 | READ | WRITE | EXECUTE, u32::MAX)]);
        assert!(p.may_read(0, 4) && p.may_write(u32::MAX - 3, 4) && p.may_execute(0x8000_0000, 2));
    }
}
