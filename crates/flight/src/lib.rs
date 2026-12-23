//! The lander of [escapement](https://github.com/Tz-Ray/escapement), a real-time kernel with a Mars landing as a demonstration:
//! how to start it, where its memory is, and what its numbers mean. The program itself is in `programs/lander.elf`.

use machine::{Machine, RAM, Stop, elf::Program};

pub const LANDER: &[u8] = include_bytes!("../../../programs/lander.elf");

/// An instruction takes 64 ns, so there are 15.6 million a second.
const SHIFT: u32 = 6;
const MEMORY: usize = 48 * 1024;
const ORDER: u32 = 0x8700_0000;
const MILLISECOND: u64 = 1_000_000;

pub const TASKS: [&str; 7] = ["world", "supervisor", "attitude", "estimator", "guidance", "science", "telemetry"];

/// What the flight software does against radiation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Defences {
    /// The supervisor starts tasks again that failed or got stuck, and a watchdog does this for the supervisor.
    pub restarts: bool,
    /// Every task begins every round with clean memory and registers.
    pub renewals: bool,
}

impl Defences {
    pub const ALL: [(&str, Defences); 4] = [
        ("none", Defences { restarts: false, renewals: false }),
        ("restarts", Defences { restarts: true, renewals: false }),
        ("renewals", Defences { restarts: false, renewals: true }),
        ("both", Defences { restarts: true, renewals: true }),
    ];
}

/// A piece of memory that radiation can hit.
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub name: &'static str,
    pub kind: Kind,
    pub address: u32,
    pub size: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// What all tasks share and what lasts from one round to the next
    Board,
    /// The registers of a task while it does not run
    Registers,
    /// Variables and stack of a task
    Memory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Outcome {
    Flying,
    Landed,
    Crashed,
    /// Too far away, or too late
    Lost,
    /// The kernel itself has given up
    Panic,
}

/// Numbers in metres, seconds and radians.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Craft {
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub tilt: f64,
    pub thrust: f64,
    pub turn: f64,
    pub milliseconds: u32,
}

#[derive(Clone)]
pub struct Flight {
    pub machine: Machine,
    outside: u32,
    ended: Option<Outcome>,
}

/// The parts of the program that this crate has to find.
struct Places {
    outside: u32,
    regions: Vec<Region>,
}

fn places(program: &Program) -> Places {
    let find = |name: &str| program.symbol(name).unwrap_or_else(|| panic!("the lander has no {name}"));
    let mut regions = vec![Region { name: "board", kind: Kind::Board, address: find("board").address, size: find("board").size }];
    let contexts = find("esc_context").address;
    for (i, name) in TASKS.iter().enumerate().skip(1) {
        regions.push(Region { name, kind: Kind::Registers, address: contexts + 128 * i as u32, size: 128 });
    }
    for name in &TASKS[1..] {
        regions.push(Region { name, kind: Kind::Memory, address: find(name).address, size: find(name).size });
    }
    Places { outside: find("outside").address, regions }
}

/// Everything that radiation can hit, in the order in which the lander numbers it: the board, the registers, the memory.
pub fn regions() -> Vec<Region> {
    regions_of(&Program::read(LANDER).expect("the lander is a program"))
}

pub fn regions_of(program: &Program) -> Vec<Region> {
    places(program).regions
}

/// From addresses to the number of a byte, counted through all regions
#[derive(Clone)]
pub struct Bytes(Vec<u16>);

impl Bytes {
    pub fn new(regions: &[Region]) -> Bytes {
        let mut numbers = vec![u16::MAX; MEMORY];
        for (number, address) in (0..).zip(regions.iter().flat_map(|r| r.address..r.address + r.size)) {
            numbers[(address - RAM) as usize] = number;
        }
        Bytes(numbers)
    }

    #[inline]
    pub fn number(&self, address: u32) -> Option<usize> {
        self.0.get(address.wrapping_sub(RAM) as usize).filter(|n| **n != u16::MAX).map(|n| usize::from(*n))
    }
}

/// The address of a byte that is counted through all regions
pub fn address(regions: &[Region], mut byte: u32) -> Option<u32> {
    for r in regions {
        if byte < r.size {
            return Some(r.address + byte);
        }
        byte -= r.size;
    }
    None
}

impl Flight {
    /// `gap`: mean time between two hits by radiation in microseconds, or 0 for none.
    pub fn new(seed: u32, defences: Defences, gap: u32, reports: bool) -> Flight {
        Flight::of(&Program::read(LANDER).expect("the lander is a program"), seed, defences, gap, reports)
    }

    /// The same with another build of the lander
    pub fn of(program: &Program, seed: u32, defences: Defences, gap: u32, reports: bool) -> Flight {
        let mut machine = Machine::new(MEMORY, SHIFT);
        machine.load(program).expect("the lander fits");
        let options = u32::from(!reports) | u32::from(defences.restarts) << 1 | u32::from(defences.renewals) << 2;
        for (i, word) in [seed, gap, options].into_iter().enumerate() {
            assert!(machine.poke(ORDER + 4 * i as u32, &word.to_le_bytes()), "there is a page for notes");
        }
        Flight { machine, outside: places(program).outside, ended: None }
    }

    /// Goes on up to this time and says how things are then.
    pub fn run(&mut self, milliseconds: u64) -> Outcome {
        self.run_to(milliseconds * MILLISECOND)
    }

    /// The same, in nanoseconds
    pub fn run_to(&mut self, nanoseconds: u64) -> Outcome {
        let stop = if self.ended.is_none() { self.machine.run(nanoseconds) } else { Stop::Time };
        self.after(stop)
    }

    /// What a stop of the machine means for the flight.
    pub fn after(&mut self, stop: Stop) -> Outcome {
        if stop != Stop::Time && self.ended.is_none() {
            self.ended = Some(match (stop, self.word(320 + 4)) {
                (Stop::Exit(0), 1) => Outcome::Landed,
                (Stop::Exit(0), 2) => Outcome::Crashed,
                (Stop::Exit(0), 3) => Outcome::Lost,
                _ => Outcome::Panic,
            });
        }
        self.ended.unwrap_or(Outcome::Flying)
    }

    fn word(&self, offset: u32) -> u32 {
        self.machine.bus.peek_word(self.outside + offset)
    }

    pub fn craft(&self) -> Craft {
        // struct craft in demo/lander/craft.h: six numbers with 32 bits after the point, then some with 16
        let long = |i: u32| ((u64::from(self.word(256 + 8 * i + 4)) << 32 | u64::from(self.word(256 + 8 * i))) as i64) as f64 / 4_294_967_296.0;
        let short = |offset: u32| f64::from(self.word(256 + offset) as i32) / 65536.0;
        Craft {
            x: long(0),
            y: long(1),
            vx: long(2),
            vy: long(3),
            tilt: long(4),
            thrust: short(48),
            turn: short(52),
            milliseconds: self.word(256 + 64),
        }
    }

    /// How often each task was stopped by the kernel, as the supervisor has seen it, and how often it got stuck.
    pub fn failures(&self) -> [(u32, u32); 7] {
        std::array::from_fn(|t| (self.word(128 + 20 + 4 * t as u32), self.word(128 + 48 + 4 * t as u32)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_are_7_kb() {
        let regions = regions();
        assert_eq!(regions.len(), 13);
        assert_eq!(regions.iter().map(|r| r.size).sum::<u32>(), 7168);
        let bytes = Bytes::new(&regions);
        for byte in 0..7168 {
            assert_eq!(bytes.number(address(&regions, byte).unwrap()), Some(byte as usize));
        }
        assert_eq!((address(&regions, 7168), bytes.number(RAM), bytes.number(0), bytes.number(u32::MAX)), (None, None, None, None));
    }

    #[test]
    fn lands_and_the_report_says_the_same() {
        let mut flight = Flight::new(1, Defences::ALL[3].1, 0, false);
        assert_eq!(flight.run(5_000), Outcome::Flying);
        let craft = flight.craft();
        assert!(craft.y > 100.0 && craft.vy < 0.0, "{craft:?}");
        assert_eq!(flight.run(u64::MAX / MILLISECOND), Outcome::Landed);
        let text = String::from_utf8(flight.machine.bus.uart.output.clone()).unwrap();
        let end: Vec<f64> = text.lines().find_map(|l| l.strip_prefix("E,")).expect("a report").split(',').map(|n| n.parse().unwrap()).collect();
        let craft = flight.craft();
        assert_eq!(end[0], 1.0);
        assert_eq!(end[1], f64::from(craft.milliseconds));
        for (reported, seen) in [(end[2], craft.x), (end[3], craft.vx), (end[4], craft.vy), (end[5], craft.tilt)] {
            assert!((reported / 65536.0 - seen).abs() < 1.0 / 32768.0, "{reported} and {seen}");
        }
    }
}
