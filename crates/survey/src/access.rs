//! Watches a flight, and finds out for each byte when a flip would be noticed.

use flight::Region;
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
    /// The number of the first byte of each region, and where it is
    regions: Vec<(u32, u32, u32)>,
    lowest: u32,
    highest: u32,
    last: Vec<u64>,
    alive: Vec<u64>,
    /// For each byte the shots that nobody has noticed yet, the next one last
    waiting: Vec<Vec<Shot>>,
    hits: Vec<Hit>,
}

impl Accesses {
    pub fn new(regions: &[Region], mut shots: Vec<Shot>) -> Self {
        let mut first = 0;
        let mut numbered = Vec::new();
        for r in regions {
            numbered.push((first, r.address, r.size));
            first += r.size;
        }
        let mut waiting = vec![Vec::new(); first as usize];
        shots.sort_by_key(|s| std::cmp::Reverse(s.time));
        for shot in shots {
            waiting[shot.byte as usize].push(shot);
        }
        Accesses {
            lowest: regions.iter().map(|r| r.address).min().unwrap_or(0),
            highest: regions.iter().map(|r| r.address + r.size).max().unwrap_or(0),
            regions: numbered,
            last: vec![0; first as usize],
            alive: vec![0; first as usize],
            waiting,
            hits: Vec::new(),
        }
    }

    fn touch(&mut self, time: u64, address: u32, size: u32, read: bool) {
        for address in address..address + size {
            let Some(&(first, start, _)) = self.regions.iter().find(|(_, start, size)| address.wrapping_sub(*start) < *size) else { continue };
            let byte = (first + (address - start)) as usize;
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
        if address < self.highest && address + size > self.lowest {
            self.touch(time, address, size, true);
        }
    }

    #[inline]
    fn write(&mut self, time: u64, address: u32, size: u32) {
        if address < self.highest && address + size > self.lowest {
            self.touch(time, address, size, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flight::Kind;

    #[test]
    fn only_what_is_read_before_it_is_written() {
        let region = |address, size| Region { name: "", kind: Kind::Memory, address, size };
        let shot = |time, byte| Shot { time, byte, bit: 0 };
        let shots = vec![shot(5, 0), shot(10, 0), shot(11, 0), shot(25, 0), shot(15, 5), shot(31, 5), shot(1, 2)];
        let mut a = Accesses::new(&[region(100, 4), region(200, 4)], shots);
        a.write(10, 100, 4); // wipes out the first two, and the one in byte 2
        a.read(20, 100, 1); //  notices the third
        a.write(30, 100, 4); // wipes out the fourth
        a.read(30, 198, 4); //  notices the one in byte 5, which is at 201
        a.read(40, 104, 4); //  nothing to do with this
        let (alive, hits) = a.finish();
        assert_eq!(hits, [Hit { shot: shot(11, 0), read: 20 }, Hit { shot: shot(15, 5), read: 30 }]);
        assert_eq!(alive, [10, 0, 0, 0, 30, 30, 0, 0]);
    }
}
