//! How much radiation can the lander take, and what helps? The same experiment as `demo/lander/radiation.py` of escapement, and
//! the same landings, only not in QEMU.
//!
//!     storm [--flights 50] [--rates 1,10,100,300,1000,3000] [--defences none,restarts,renewals,both] [--crash MS] [--jobs 4]
//!           [--program FILE]
//!
//! `--crash 100` makes one task after the other fail on purpose, so that each of them fails every 100 ms: the place where the
//! task would go on is changed to address 0, where nothing is. Prints which seeds did not land, to compare with QEMU.
//! `--program programs/lander-brain.elf`: another build of the lander, here the one that a neural network guides.

use flight::{Defences, Flight, Kind, LANDER, Outcome, Region, regions_of};
use machine::elf::Program;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

const MICROSECOND: u64 = 1000;
/// The craft gives up after 120 seconds. If it has not by then, nobody moves the world any more.
const LONGEST: u64 = 130_000_000 * MICROSECOND;
/// Where the saved registers of a task have its program counter: in the place of x0, which is always 0
const PC: u32 = 0;

struct Options {
    flights: u32,
    rates: Vec<f64>,
    defences: Vec<(&'static str, Defences)>,
    crash: Option<u64>,
    jobs: usize,
    program: Vec<u8>,
}

fn options() -> Result<Options, String> {
    let rates = vec![1.0, 10.0, 100.0, 300.0, 1000.0, 3000.0];
    let mut options = Options { flights: 50, rates, defences: Defences::ALL.to_vec(), crash: None, jobs: 4, program: LANDER.to_vec() };
    let mut args = std::env::args().skip(1);
    while let Some(name) = args.next() {
        let value = args.next().ok_or_else(|| format!("{name} needs a value"))?;
        let number = |text: &str| text.parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| format!("{name} needs a number above 0, not {text}"));
        match name.as_str() {
            "--flights" => options.flights = number(&value)?,
            "--rates" => options.rates = value.split(',').map(|r| number(r).map(f64::from)).collect::<Result<_, _>>()?,
            "--crash" => options.crash = Some(u64::from(number(&value)?)),
            "--program" => options.program = std::fs::read(&value).map_err(|e| format!("{value}: {e}"))?,
            "--jobs" => options.jobs = number(&value)? as usize,
            "--defences" => {
                let find = |n: &str| Defences::ALL.into_iter().find(|(name, _)| *name == n).ok_or_else(|| format!("there are no defences {n}"));
                options.defences = value.split(',').map(find).collect::<Result<_, _>>()?;
            }
            _ => return Err(format!("unknown option {name}")),
        }
    }
    Ok(options)
}

/// How a flight ended (`Flying` if it did not), and what its last line says about hits, faults, tasks that got stuck, and the watchdog
struct End {
    outcome: Outcome,
    numbers: [u64; 4],
}

fn fly(program: &Program, seed: u32, rate: f64, defences: Defences, crash: Option<u64>, saved: &[Region]) -> End {
    let mut flight = Flight::of(program, seed, defences, (1e6 / rate).round() as u32, false);
    let outcome = match crash {
        None => flight.run_to(LONGEST),
        Some(every) => {
            // One task each time, so that they do not all fail at once
            let step = every * 1000 * MICROSECOND / saved.len() as u64;
            let mut turn = 0;
            loop {
                turn += 1;
                let outcome = flight.run_to(turn * step);
                if outcome != Outcome::Flying || turn * step > LONGEST {
                    break outcome;
                }
                flight.machine.poke(saved[turn as usize % saved.len()].address + PC, &[0; 4]);
            }
        }
    };
    let text = String::from_utf8_lossy(&flight.machine.bus.uart.output).into_owned();
    let last: Vec<i64> =
        text.lines().filter_map(|l| l.strip_prefix("E,")).next_back().unwrap_or("").split(',').filter_map(|n| n.parse().ok()).collect();
    End { outcome, numbers: [6, 7, 8, 10].map(|i| last.get(i).map_or(0, |n| *n as u64)) }
}

/// Between which shares the truth is likely to lie (Wilson's interval, 95 %)
fn interval(successes: u32, n: u32) -> (f64, f64) {
    let (z, n) = (1.96, f64::from(n));
    let share = f64::from(successes) / n;
    let middle = (share + z * z / (2.0 * n)) / (1.0 + z * z / n);
    let half = z / (1.0 + z * z / n) * (share * (1.0 - share) / n + z * z / (4.0 * n * n)).sqrt();
    ((middle - half).max(0.0), (middle + half).min(1.0))
}

fn main() {
    let options = options().unwrap_or_else(|e| {
        eprintln!("storm: {e}");
        std::process::exit(2);
    });
    let program = Program::read(&options.program).unwrap_or_else(|e| {
        eprintln!("storm: this is not a program for the machine: {e}");
        std::process::exit(2);
    });
    let saved: Vec<Region> = regions_of(&program).into_iter().filter(|r| r.kind == Kind::Registers).collect();
    println!("flips a second  defences        landed  likely between     flips  faults  stuck  watchdog   (medians of a flight)");
    for &rate in &options.rates {
        for &(name, defences) in &options.defences {
            let (next, ends) = (AtomicU32::new(1), Mutex::new(Vec::new()));
            std::thread::scope(|scope| {
                for _ in 0..options.jobs {
                    scope.spawn(|| {
                        loop {
                            let seed = next.fetch_add(1, Ordering::Relaxed);
                            if seed > options.flights {
                                break;
                            }
                            let end = fly(&program, seed, rate, defences, options.crash, &saved);
                            ends.lock().expect("no other thread has failed").push((seed, end));
                        }
                    });
                }
            });
            let mut ends = ends.into_inner().expect("no thread has failed");
            ends.sort_by_key(|(seed, _)| *seed);
            let landed = ends.iter().filter(|(_, e)| e.outcome == Outcome::Landed).count() as u32;
            let (low, high) = interval(landed, options.flights);
            let median = |i: usize| {
                let mut all: Vec<u64> = ends.iter().map(|(_, e)| e.numbers[i]).collect();
                all.sort_unstable();
                all[all.len() / 2]
            };
            let share = format!("{landed} of {}", options.flights);
            let likely = format!("{:.0}% and {:.0}%", low * 100.0, high * 100.0);
            println!("{rate:>14}  {name:<10}{share:>12}{likely:>16}{:>10}{:>8}{:>7}{:>10}", median(0), median(1), median(2), median(3));
            for (what, outcome) in
                [("crashed", Outcome::Crashed), ("lost", Outcome::Lost), ("panic", Outcome::Panic), ("stands still", Outcome::Flying)]
            {
                let seeds: Vec<String> = ends.iter().filter(|(_, e)| e.outcome == outcome).map(|(s, _)| s.to_string()).collect();
                if !seeds.is_empty() {
                    println!("{:>16}{what}: {}", "", seeds.join(" "));
                }
            }
        }
    }
}
