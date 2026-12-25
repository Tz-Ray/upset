//! Two landings side by side. Both are the same until one of them is hit. The page calls the functions at the end of this file and
//! reads what they leave in memory.

use flight::{Bytes, Defences, Flight, Kind, Outcome, Pilot, Region, address};
use machine::Watch;
use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex, MutexGuard};

/// States to go back to are kept this often, in nanoseconds.
const KEPT_EVERY: u64 = 500_000_000;
const KEPT: usize = 120;
/// How far ahead [`Pair::next_access`] looks
const AHEAD: u64 = 300_000_000;

/// What the page reads for each of the two: position, speed, tilt, and so on, see `NUMBERS` in web/src/pair.ts.
const NUMBERS: usize = 9 + 2 * 7;

/// Remembers which bytes were read (1) or written (2).
struct Touched<'a> {
    bytes: &'a Bytes,
    how: &'a mut [u8],
}

impl Touched<'_> {
    fn touch(&mut self, address: u32, size: u32, how: u8) {
        for a in address..address + size {
            if let Some(byte) = self.bytes.number(a) {
                self.how[byte] |= how;
            }
        }
    }
}

impl Watch for Touched<'_> {
    fn read(&mut self, _: u64, address: u32, size: u32) {
        self.touch(address, size, 1);
    }

    fn write(&mut self, _: u64, address: u32, size: u32) {
        self.touch(address, size, 2);
    }
}

/// Waits for the first access to a byte.
struct Next {
    address: u32,
    found: Option<(u64, bool)>,
}

impl Watch for Next {
    fn read(&mut self, time: u64, address: u32, size: u32) {
        if self.found.is_none() && self.address.wrapping_sub(address) < size {
            self.found = Some((time, true));
        }
    }

    fn write(&mut self, time: u64, address: u32, size: u32) {
        if self.found.is_none() && self.address.wrapping_sub(address) < size {
            self.found = Some((time, false));
        }
    }
}

/// A state to go back to
struct Kept {
    time: u64,
    twin: Flight,
    hit: Flight,
    flips: u32,
}

pub struct Pair {
    regions: Vec<Region>,
    bytes: Bytes,
    twin: Flight,
    hit: Flight,
    time: u64,
    /// How many bits were flipped on the way here
    flips: u32,
    kept: VecDeque<Kept>,
    /// Copies that fly ahead to see how it ends. That of the twin is good for the whole landing, the other one until the next flip.
    twin_ahead: Flight,
    ahead: Option<Flight>,
    touched: Vec<u8>,
}

impl Pair {
    pub fn new(pilot: Pilot, seed: u32, defences: Defences) -> Pair {
        let flight = Flight::new(pilot, seed, defences, 0, false);
        let regions = flight::regions(pilot);
        let bytes: u32 = regions.iter().map(|r| r.size).sum();
        Pair {
            twin: flight.clone(),
            hit: flight.clone(),
            time: 0,
            flips: 0,
            kept: VecDeque::from([Kept { time: 0, twin: flight.clone(), hit: flight.clone(), flips: 0 }]),
            twin_ahead: flight.clone(),
            ahead: None,
            touched: vec![0; bytes as usize],
            bytes: Bytes::new(&regions),
            regions,
        }
    }

    /// Both fly on by this many nanoseconds.
    pub fn advance(&mut self, nanoseconds: u64) {
        let end = self.time + nanoseconds;
        while self.time < end {
            let next = end.min((self.time / KEPT_EVERY + 1) * KEPT_EVERY);
            self.twin.run_to(next);
            if self.hit.run_to(self.time) == Outcome::Flying {
                let mut touched = Touched { bytes: &self.bytes, how: &mut self.touched };
                let stop = self.hit.machine.run_watched(next, &mut touched);
                self.hit.after(stop);
            }
            self.time = next;
            if next.is_multiple_of(KEPT_EVERY) {
                self.kept.push_back(Kept { time: next, twin: self.twin.clone(), hit: self.hit.clone(), flips: self.flips });
                if self.kept.len() > KEPT {
                    self.kept.pop_front();
                }
            }
        }
    }

    /// Goes back by at least this much, or to the beginning.
    pub fn back(&mut self, nanoseconds: u64) {
        let to = self.time.saturating_sub(nanoseconds);
        while self.kept.len() > 1 && self.kept.back().is_some_and(|k| k.time > to) {
            self.kept.pop_back();
        }
        if let Some(k) = self.kept.back() {
            (self.time, self.twin, self.hit, self.flips) = (k.time, k.twin.clone(), k.hit.clone(), k.flips);
        }
        self.ahead = None;
    }

    pub fn flip(&mut self, byte: u32, bit: u32) -> bool {
        self.ahead = None;
        let address = address(&self.regions, byte);
        let flipped = self.hit.run_to(self.time) == Outcome::Flying && address.is_some_and(|a| self.hit.machine.flip(a, bit));
        self.flips += u32::from(flipped);
        flipped
    }

    /// When the hit one reads or writes this byte next, in nanoseconds from now, and whether it reads it.
    pub fn next_access(&self, byte: u32) -> Option<(u64, bool)> {
        let mut next = Next { address: address(&self.regions, byte)?, found: None };
        let mut flight = self.hit.clone();
        let mut until = self.time;
        while next.found.is_none() && until < self.time + AHEAD && flight.run_to(until) == Outcome::Flying {
            until += AHEAD / 30;
            let stop = flight.machine.run_watched(until, &mut next);
            flight.after(stop);
        }
        next.found.map(|(time, read)| (time.saturating_sub(self.time), read))
    }

    /// Whether nothing is left that could make the two different.
    pub fn same(&self) -> bool {
        self.twin.machine.fingerprint() == self.hit.machine.fingerprint()
    }

    /// Flies a copy on for some milliseconds, further with each call. How it ends and where, as soon as that is known.
    pub fn look_ahead(&mut self, twin: bool, milliseconds: u64) -> (Outcome, f64) {
        let flight = if twin { &mut self.twin_ahead } else { self.ahead.get_or_insert_with(|| self.hit.clone()) };
        let outcome = flight.run_to(flight.machine.nanoseconds() + milliseconds * 1_000_000);
        (outcome, flight.craft().x)
    }

    fn numbers(flight: &mut Flight, time: u64) -> [f64; NUMBERS] {
        let outcome = flight.run_to(time);
        let c = flight.craft();
        let mut all = [0.0; NUMBERS];
        all[..9].copy_from_slice(&[c.x, c.y, c.vx, c.vy, c.tilt, c.thrust, c.turn, f64::from(c.milliseconds), f64::from(outcome as u8)]);
        for (t, (faults, stuck)) in flight.failures().into_iter().enumerate() {
            all[9 + t] = f64::from(faults);
            all[16 + t] = f64::from(stuck);
        }
        all
    }

    fn memory(&self, flight: &Flight, into: &mut Vec<u8>) {
        into.clear();
        for r in &self.regions {
            into.extend_from_slice(flight.machine.bus.ram(r.address, r.size as usize).expect("regions are in the memory"));
        }
    }
}

/// What the page needs to know about the regions, as JSON.
fn describe(regions: &[Region]) -> String {
    let each = regions.iter().map(|r| {
        let kind = match r.kind {
            Kind::Board => "board",
            Kind::Registers => "registers",
            Kind::Memory => "memory",
        };
        format!("{{\"task\":\"{}\",\"kind\":\"{kind}\",\"size\":{}}}", r.name, r.size)
    });
    format!("[{}]", each.collect::<Vec<_>>().join(","))
}

// ------------------------------------------------------------------------------------------------------------- for the page

struct Page {
    pair: Pair,
    /// Where the page reads: the memory of the twin, of the hit one, and what was touched
    memory: [Vec<u8>; 3],
    numbers: [[f64; NUMBERS]; 2],
    regions: String,
    ahead_x: f64,
}

static PAGE: LazyLock<Mutex<Page>> = LazyLock::new(|| {
    let pair = Pair::new(Pilot::Formulas, 1, Defences::ALL[3].1);
    let regions = describe(&pair.regions);
    Mutex::new(Page { pair, memory: [const { Vec::new() }; 3], numbers: [[0.0; NUMBERS]; 2], regions, ahead_x: 0.0 })
});

fn page() -> MutexGuard<'static, Page> {
    PAGE.lock().expect("a page has only one thread")
}

#[unsafe(no_mangle)]
pub extern "C" fn start(seed: u32, network: bool, restarts: bool, renewals: bool) {
    let pilot = if network { Pilot::Network } else { Pilot::Formulas };
    page().pair = Pair::new(pilot, seed, Defences { restarts, renewals });
}

#[unsafe(no_mangle)]
pub extern "C" fn advance(nanoseconds: f64) {
    page().pair.advance(nanoseconds as u64);
}

#[unsafe(no_mangle)]
pub extern "C" fn back(nanoseconds: f64) {
    page().pair.back(nanoseconds as u64);
}

#[unsafe(no_mangle)]
pub extern "C" fn time() -> f64 {
    page().pair.time as f64
}

#[unsafe(no_mangle)]
pub extern "C" fn flip(byte: u32, bit: u32) -> bool {
    page().pair.flip(byte, bit)
}

/// How many bits were flipped so far. Going back takes back those that came later.
#[unsafe(no_mangle)]
pub extern "C" fn flips() -> u32 {
    page().pair.flips
}

/// Nanoseconds until the byte is read; the same but negative until it is written; 0 if neither happens soon.
#[unsafe(no_mangle)]
pub extern "C" fn next_access(byte: u32) -> f64 {
    page().pair.next_access(byte).map_or(0.0, |(after, read)| if read { after.max(1) as f64 } else { -(after.max(1) as f64) })
}

#[unsafe(no_mangle)]
pub extern "C" fn same() -> bool {
    page().pair.same()
}

#[unsafe(no_mangle)]
pub extern "C" fn look_ahead(twin: bool, milliseconds: u32) -> u32 {
    let mut page = page();
    let (outcome, x) = page.pair.look_ahead(twin, u64::from(milliseconds));
    page.ahead_x = x;
    outcome as u32
}

/// Where the copy is that looked ahead last, in metres to the side
#[unsafe(no_mangle)]
pub extern "C" fn ahead_x() -> f64 {
    page().ahead_x
}

/// Fills in what `contents` and `numbers` point at. What was touched starts anew.
#[unsafe(no_mangle)]
pub extern "C" fn update() {
    let Page { pair, memory, numbers, .. } = &mut *page();
    let [twin, hit, touched] = memory;
    pair.memory(&pair.twin, twin);
    pair.memory(&pair.hit, hit);
    touched.clone_from(&pair.touched);
    pair.touched.fill(0);
    let time = pair.time;
    *numbers = [Pair::numbers(&mut pair.twin, time), Pair::numbers(&mut pair.hit, time)];
}

/// 0: the twin, 1: the one that is hit, 2: what was touched (1: read, 2: written)
#[unsafe(no_mangle)]
pub extern "C" fn contents(which: usize) -> *const u8 {
    page().memory[which].as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn numbers(which: usize) -> *const f64 {
    page().numbers[which].as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn regions() -> *const u8 {
    page().regions.as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn regions_length() -> usize {
    page().regions.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    #[test]
    fn a_flip_makes_a_difference_until_it_is_forgotten() {
        let mut pair = Pair::new(Pilot::Network, 3, Defences::ALL[3].1);
        pair.advance(2_000 * MS + 300);
        assert!(pair.same());
        // Something that will be written before it is read
        let byte = (0..7168).find(|b| matches!(pair.next_access(*b), Some((_, false)))).expect("there is always one");
        assert!(pair.flip(byte, 3) && !pair.same());
        let (after, _) = pair.next_access(byte).unwrap();
        pair.advance(after + 100);
        assert!(pair.same(), "it was written {after} ns later");
    }

    #[test]
    fn going_back_and_on_again_is_the_same() {
        let mut pair = Pair::new(Pilot::Network, 3, Defences::ALL[3].1);
        pair.advance(1_700 * MS);
        let print = pair.hit.machine.fingerprint();
        pair.advance(900 * MS);
        pair.back(900 * MS);
        assert_eq!(pair.time, 1_500 * MS);
        pair.advance(200 * MS);
        assert_eq!(pair.hit.machine.fingerprint(), print);
        pair.back(u64::MAX);
        assert_eq!(pair.time, 0);
    }

    #[test]
    fn going_back_takes_back_the_flips() {
        let mut pair = Pair::new(Pilot::Formulas, 3, Defences::ALL[3].1);
        assert!(!pair.flip(7168, 0) && pair.flips == 0, "there is no such byte");
        for time in [400, 200, 300] {
            pair.advance(time * MS);
            assert!(pair.flip(5000, 1));
        }
        assert_eq!(pair.flips, 3); // at 0.4, 0.6 and 0.9 s
        pair.back(100 * MS);
        assert_eq!((pair.time, pair.flips), (500 * MS, 1));
        pair.back(u64::MAX);
        assert_eq!((pair.flips, pair.same()), (0, true));
    }

    #[test]
    fn what_was_seen_ahead_comes_true() {
        let mut pair = Pair::new(Pilot::Formulas, 2, Defences::default());
        pair.advance(1_000 * MS);
        // The pc of the task for the attitude: it will go on somewhere where it may not
        assert!(pair.flip(256 + 128 + 3, 6));
        let mut end = |twin| loop {
            let (outcome, x) = pair.look_ahead(twin, 500);
            if outcome != Outcome::Flying {
                break (outcome, x);
            }
        };
        let ((fate, x), twin) = (end(false), end(true));
        assert_eq!(fate, Outcome::Crashed);
        pair.advance(120_000 * MS);
        assert_eq!((pair.hit.run_to(0), pair.hit.craft().x), (fate, x));
        assert_eq!((pair.twin.run_to(0), pair.twin.craft().x), (Outcome::Landed, twin.1));
    }
}
