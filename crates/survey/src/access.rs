//! Watches a flight, and finds out for each byte when a flip would be noticed.

use flight::{Bytes, Region};
use machine::Watch;

/// A flip of one bit. `byte` counts through all regions, `time` is in nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shot {
    pub time: u64,
    pub byte: u32,
    pub bit: u32,
}

/// A shot at something that is read before it is written again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub shot: Shot,
    /// When the instruction ends that reads it first
    pub read: u64,
}

pub struct Accesses {
    bytes: Bytes,
    last: Vec<u64>,
    alive: Vec<u64>,
    /// For each byte the shots that nobody has noticed yet, the next one last
    waiting: Vec<Vec<Shot>>,
    hits: Vec<Hit>,
}

impl Accesses {
    pub fn new(regions: &[Region], mut shots: Vec<Shot>) -> Self {
        let count = regions.iter().map(|r| r.size as usize).sum();
        let mut waiting = vec![Vec::new(); count];
        shots.sort_by_key(|s| std::cmp::Reverse(s.time));
        for shot in shots {
            waiting[shot.byte as usize].push(shot);
        }
        Accesses { bytes: Bytes::new(regions), last: vec![0; count], alive: vec![0; count], waiting, hits: Vec::new() }
    }

    fn touch(&mut self, time: u64, address: u32, size: u32, read: bool) {
        for address in address..address + size {
            let Some(byte) = self.bytes.number(address) else { continue };
            if read {
                self.alive[byte] += time - self.last[byte];
            }
            self.last[byte] = time;
            while self.waiting[byte].last().is_some_and(|shot| shot.time <= time) {
                let shot = self.waiting[byte].pop().expect("there is one");
                if read {
                    self.hits.push(Hit { shot, read: time });
                }
            }
        }
    }

    /// For each byte, how long a flip would be noticed later; and the shots that were, in the order in which they were read.
    pub fn finish(self) -> (Vec<u64>, Vec<Hit>) {
        (self.alive, self.hits)
    }
}

impl Watch for Accesses {
    #[inline]
    fn read(&mut self, time: u64, address: u32, size: u32) {
        self.touch(time, address, size, true);
    }

    #[inline]
    fn write(&mut self, time: u64, address: u32, size: u32) {
        self.touch(time, address, size, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flight::Kind;
    use machine::RAM;

    #[test]
    fn only_what_is_read_before_it_is_written() {
        let region = |address, size| Region { name: "", kind: Kind::Memory, address, size };
        let shot = |time, byte| Shot { time, byte, bit: 0 };
        let shots = vec![shot(5, 0), shot(10, 0), shot(11, 0), shot(25, 0), shot(15, 5), shot(31, 5), shot(1, 2)];
        let mut a = Accesses::new(&[region(RAM + 100, 4), region(RAM + 200, 4)], shots);
        a.write(10, RAM + 100, 4); // wipes out the first two, and the one in byte 2
        a.read(20, RAM + 100, 1); //  notices the third
        a.write(30, RAM + 100, 4); // wipes out the fourth
        a.read(30, RAM + 198, 4); //  notices the one in byte 5, which is at 201
        a.read(40, RAM + 104, 4); //  nothing to do with this
        let (alive, hits) = a.finish();
        assert_eq!(hits, [Hit { shot: shot(11, 0), read: 20 }, Hit { shot: shot(15, 5), read: 30 }]);
        assert_eq!(alive, [10, 0, 0, 0, 30, 30, 0, 0]);
    }
}
