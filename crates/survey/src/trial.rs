//! Flies on with a flipped bit, next to the flight without it.

use crate::access::{Hit, Shot};
use flight::{Flight, Outcome, Region};
use machine::Stop;

/// The states of the two flights are compared this often.
const STEP: u64 = 10_000_000;
/// How long an instruction takes, in nanoseconds
const INSTRUCTION: u64 = 64;

/// The flight without a flip
pub struct Reference {
    /// A fingerprint of the machine after every `STEP`
    prints: Vec<u64>,
    pub outcome: Outcome,
    pub end: u64,
}

impl Reference {
    pub fn fly(mut flight: Flight) -> Reference {
        let mut prints = Vec::new();
        loop {
            let outcome = flight.run_to((prints.len() as u64 + 1) * STEP);
            if outcome != Outcome::Flying {
                return Reference { prints, outcome, end: flight.machine.nanoseconds() };
            }
            prints.push(flight.machine.fingerprint());
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trial {
    pub shot: Shot,
    pub end: End,
    /// How often tasks were stopped by the kernel, and how often they got stuck; 0 if the flip was forgotten
    pub faults: u32,
    pub stuck: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum End {
    /// So many milliseconds later nothing is left of it.
    Forgotten(u64),
    /// The flight went another way, and ended so many metres further to the side.
    Flown(Outcome, f64),
}

/// `hits` have to be in the order in which they are read.
pub fn fly_all(mut flight: Flight, reference: &Reference, hits: Vec<Hit>, regions: &[Region]) -> Vec<Trial> {
    let undisturbed = {
        let mut flight = flight.clone();
        flight.run_to(u64::MAX);
        flight.craft().x
    };
    let mut trials = Vec::with_capacity(hits.len());
    for hit in hits {
        // Until just before the instruction that reads it. In between nobody looks, so it does not matter when it was flipped.
        let stop = flight.machine.run(hit.read - INSTRUCTION);
        assert_eq!((stop, flight.machine.nanoseconds()), (Stop::Time, hit.read - INSTRUCTION), "the same flight goes another way");
        let mut copy = flight.clone();
        assert!(copy.machine.flip(address(regions, hit.shot.byte), hit.shot.bit), "there is no such byte");
        trials.push(fly(copy, reference, hit, undisturbed));
    }
    trials
}

fn fly(mut flight: Flight, reference: &Reference, hit: Hit, undisturbed: f64) -> Trial {
    let first = hit.read.div_ceil(STEP);
    for step in first.. {
        let outcome = flight.run_to(step * STEP);
        if outcome != Outcome::Flying {
            let (faults, stuck) = flight.failures().iter().fold((0, 0), |sum, f| (sum.0 + f.0, sum.1 + f.1));
            let aside = (flight.craft().x - undisturbed).abs();
            return Trial { shot: hit.shot, end: End::Flown(outcome, aside), faults, stuck };
        }
        if reference.prints.get(step as usize - 1) == Some(&flight.machine.fingerprint()) {
            return Trial { shot: hit.shot, end: End::Forgotten((step * STEP - hit.read) / 1_000_000), faults: 0, stuck: 0 };
        }
    }
    unreachable!("every flight ends")
}

pub fn address(regions: &[Region], mut byte: u32) -> u32 {
    for r in regions {
        if byte < r.size {
            return r.address + byte;
        }
        byte -= r.size;
    }
    panic!("there is no such byte")
}
