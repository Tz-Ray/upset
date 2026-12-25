//! The lander of [escapement](https://github.com/Tz-Ray/escapement), a real-time kernel with a Mars landing as a demonstration:
//! how to start it, where its memory is, and what its numbers mean. The programs are in `programs/`, one for each [`Pilot`].

use machine::{Machine, RAM, Stop, elf::Program};

pub const LANDER: &[u8] = include_bytes!("../../../programs/lander.elf");
const BRAIN: &[u8] = include_bytes!("../../../programs/lander-brain.elf");

/// Who decides when to brake and which way to lean
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pilot {
    #[default]
    Formulas,
    /// A neural network of eight neurons, which learned it in [greenhorn](https://github.com/Tz-Ray/greenhorn). Its [`WEIGHTS`] are in the
    /// memory of *guidance*.
    Network,
}

/// Where the weights of the network are, counted through all regions: 8 rows of 6 and 2 rows of 9, one byte each. The stack of
/// *guidance* is below them.
pub const WEIGHTS: std::ops::Range<u32> = 5040..5040 + 8 * 6 + 2 * 9;

impl Pilot {
    pub fn program(self) -> Program {
        let image = match self {
            Pilot::Formulas => LANDER,
            Pilot::Network => BRAIN,
        };
        Program::read(image).expect("the lander is a program")
    }
}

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
pub fn regions(pilot: Pilot) -> Vec<Region> {
    regions_of(&pilot.program())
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
    pub fn new(pilot: Pilot, seed: u32, defences: Defences, gap: u32, reports: bool) -> Flight {
        Flight::of(&pilot.program(), seed, defences, gap, reports)
    }

    /// The same with any build of the lander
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

    /// How often each task was stopped by the kernel, and how often it got stuck, both as the supervisor counts. Its counters and
    /// registers can be hit too, so after a flip there this may say what never happened.
    pub fn failures(&self) -> [(u32, u32); 7] {
        std::array::from_fn(|t| (self.word(128 + 20 + 4 * t as u32), self.word(128 + 48 + 4 * t as u32)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_are_7_kb() {
        let regions = regions(Pilot::Formulas);
        assert_eq!(regions.len(), 13);
        // The page describes them only once.
        assert!(regions.iter().zip(self::regions(Pilot::Network)).all(|(a, b)| (a.name, a.kind, a.size) == (b.name, b.kind, b.size)));
        assert_eq!(regions.iter().map(|r| r.size).sum::<u32>(), 7168);
        let bytes = Bytes::new(&regions);
        for byte in 0..7168 {
            assert_eq!(bytes.number(address(&regions, byte).unwrap()), Some(byte as usize));
        }
        assert_eq!((address(&regions, 7168), bytes.number(RAM), bytes.number(0), bytes.number(u32::MAX)), (None, None, None, None));
    }

    #[test]
    fn the_weights_are_where_guidance_has_its_memory() {
        let regions = regions(Pilot::Network);
        let first = address(&regions, WEIGHTS.start).unwrap();
        assert!(regions.iter().any(|r| (r.name, r.kind, r.address) == ("guidance", Kind::Memory, first - 944)));
        let mut flight = Flight::new(Pilot::Network, 1, Defences::default(), 0, false);
        flight.run(1000);
        let weights: Vec<i8> = flight.machine.bus.ram(first, WEIGHTS.len()).unwrap().iter().map(|w| *w as i8).collect();
        // From pilot.c of the lander
        assert_eq!(weights[..6], [93, 91, -38, -46, -3, 2]);
        assert_eq!(weights[48..57], [32, -55, 41, 15, -70, -30, 45, -5, 0]);
        assert_eq!(weights[57..], [-19, 6, -13, 8, 9, -5, -15, -12, 0]);
        assert_eq!(flight.run(u64::MAX / MILLISECOND), Outcome::Landed);
    }

    /// Flights here follow the manual, and only the comparison with QEMU sets `like_qemu`. docs/qemu.md says when that matters.
    #[test]
    fn without_radiation_the_ways_of_qemu_change_nothing() {
        let report = |seed, defences, gap, like_qemu| {
            let mut flight = Flight::new(Pilot::Formulas, seed, defences, gap, true);
            assert!(!flight.machine.like_qemu);
            flight.machine.like_qemu = like_qemu;
            assert_eq!(flight.run(10_000), Outcome::Flying);
            flight.machine.bus.uart.output // the reports of ten seconds, a quarter of a landing
        };
        for (seed, (_, defences)) in (1..).zip(Defences::ALL) {
            assert!(report(seed, defences, 0, false) == report(seed, defences, 0, true), "landing {seed}");
        }
        let stormy = Defences { restarts: true, renewals: false };
        assert!(report(2, stormy, 1000, false) != report(2, stormy, 1000, true), "with 1,000 flips a second it is another flight");
    }

    #[test]
    fn lands_and_the_report_says_the_same() {
        let mut flight = Flight::new(Pilot::Formulas, 1, Defences::ALL[3].1, 0, false);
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
