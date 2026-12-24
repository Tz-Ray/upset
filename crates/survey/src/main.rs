//! Which bits matter, and when? Flies landings without radiation, except for one single flipped bit.
//!
//!     survey [--seeds 10] [--shots 2000] [--jobs 4] [--defences none,both] [--pilot formulas|network|weights] [--out survey.json]
//!
//! Shots go to random bits at random times. Most need no simulation: if the program writes the byte before it reads it again, or
//! never touches it again, the flip has no effect, and watching a single flight shows this for every byte and every moment. The
//! others are flown, each in a copy of the machine, until the copy is again in exactly the state of the one that was not hit, or
//! until the flight ends.
//!
//! `--pilot weights`: the neural network flies, and all shots go to its 66 weights.

mod access;
mod report;
mod trial;

use access::{Accesses, Shot};
use flight::{Defences, Flight, Outcome, Pilot, Region, WEIGHTS};
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use trial::{Reference, Trial};

pub struct Options {
    seeds: u32,
    shots: usize,
    jobs: usize,
    defences: Vec<(&'static str, Defences)>,
    pilot: Pilot,
    /// Shots go to these bytes only.
    target: Range<u32>,
    out: Option<String>,
}

fn options() -> Result<Options, String> {
    let everything = 0..flight::regions(Pilot::Formulas).iter().map(|r| r.size).sum();
    let mut options =
        Options { seeds: 10, shots: 2000, jobs: 4, defences: Defences::ALL.to_vec(), pilot: Pilot::Formulas, target: everything.clone(), out: None };
    let mut args = std::env::args().skip(1);
    while let Some(name) = args.next() {
        let value = args.next().ok_or_else(|| format!("{name} needs a value"))?;
        let number = || value.parse::<u32>().map_err(|_| format!("{name} needs a number, not {value}"));
        match name.as_str() {
            "--seeds" => options.seeds = number()?.max(1),
            "--shots" => options.shots = number()?.max(1) as usize,
            "--jobs" => options.jobs = number()?.max(1) as usize,
            "--defences" => {
                let find = |n: &str| Defences::ALL.into_iter().find(|(name, _)| *name == n).ok_or_else(|| format!("there are no defences {n}"));
                options.defences = value.split(',').map(find).collect::<Result<_, _>>()?;
            }
            "--pilot" => {
                (options.pilot, options.target) = match value.as_str() {
                    "formulas" => (Pilot::Formulas, everything.clone()),
                    "network" => (Pilot::Network, everything.clone()),
                    "weights" => (Pilot::Network, WEIGHTS),
                    _ => return Err(format!("there is no pilot {value}")),
                }
            }
            "--out" => options.out = Some(value),
            _ => return Err(format!("unknown option {name}")),
        }
    }
    Ok(options)
}

/// What came out of one landing.
pub struct Landing {
    seed: u32,
    /// How things ended without a flip. This has to be `Landed`, or nothing can be said.
    outcome: Outcome,
    nanoseconds: u64,
    /// For each byte: how many nanoseconds a flip in it would have been read later
    alive: Vec<u64>,
    shots: usize,
    trials: Vec<Trial>,
}

/// A small generator, so that the same seed gives the same shots everywhere.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ z >> 31
    }

    fn below(&mut self, limit: u64) -> u64 {
        ((u128::from(self.next()) * u128::from(limit)) >> 64) as u64
    }
}

fn land(seed: u32, defences: Defences, options: &Options, regions: &[Region]) -> Landing {
    let Options { pilot, shots, ref target, .. } = *options;
    let start = Flight::new(pilot, seed, defences, 0, false);
    let reference = Reference::fly(start.clone());
    // The same shots for all defences, as far as the flights take equally long
    let mut dice = Dice(u64::from(seed) << 32);
    let fired: Vec<Shot> = (0..shots)
        .map(|_| Shot { time: dice.below(reference.end), byte: target.start + dice.below(target.len() as u64) as u32, bit: dice.below(8) as u32 })
        .collect();
    let mut accesses = Accesses::new(regions, fired);
    let mut watched = start.clone();
    watched.machine.run_watched(u64::MAX, &mut accesses);
    let (alive, hits) = accesses.finish();
    let trials = trial::fly_all(start, &reference, hits, regions);
    Landing { seed, outcome: reference.outcome, nanoseconds: reference.end, alive, shots, trials }
}

fn main() {
    let options = options().unwrap_or_else(|why| {
        eprintln!("{why}");
        std::process::exit(2);
    });
    let regions = flight::regions(options.pilot);
    let work: Vec<(usize, u32)> = (0..options.defences.len()).flat_map(|d| (1..=options.seeds).map(move |seed| (d, seed))).collect();
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Vec<Landing>>> = Mutex::new(options.defences.iter().map(|_| Vec::new()).collect());
    std::thread::scope(|scope| {
        for _ in 0..options.jobs {
            scope.spawn(|| {
                while let Some(&(d, seed)) = work.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let landing = land(seed, options.defences[d].1, &options, &regions);
                    eprintln!("{:<9} landing {seed}: {} of {} shots flown", options.defences[d].0, landing.trials.len(), landing.shots);
                    results.lock().expect("no thread has failed")[d].push(landing);
                }
            });
        }
    });
    let mut results = results.into_inner().expect("no thread has failed");
    results.iter_mut().for_each(|landings| landings.sort_by_key(|l| l.seed));
    for ((name, _), landings) in options.defences.iter().zip(&results) {
        report::print(name, landings, &regions);
        if options.target == WEIGHTS {
            report::print_weights(landings);
        }
    }
    if let Some(path) = &options.out {
        std::fs::write(path, report::json(&options, &results, &regions)).unwrap_or_else(|why| {
            eprintln!("{path}: {why}");
            std::process::exit(1);
        });
    }
}
