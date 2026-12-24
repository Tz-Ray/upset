//! Tables for people, and the numbers behind them as JSON.

use crate::trial::{End, Trial};
use crate::{Landing, Options};
use flight::{Kind, Outcome, Region, WEIGHTS};
use std::fmt::Write;

/// Between which shares the truth is likely to lie: Wilson's interval, 95 %.
pub fn likely(successes: usize, n: usize) -> (f64, f64) {
    if n == 0 {
        return (0.0, 1.0);
    }
    let (n, z) = (n as f64, 1.96);
    let share = successes as f64 / n;
    let middle = (share + z * z / (2.0 * n)) / (1.0 + z * z / n);
    let half = z / (1.0 + z * z / n) * (share * (1.0 - share) / n + z * z / (4.0 * n * n)).sqrt();
    ((middle - half).max(0.0), (middle + half).min(1.0))
}

/// What a flip can do, from nothing to the worst.
const EFFECTS: [&str; 5] = ["never read", "forgotten", "left a trace", "a task failed", "not landed"];

fn effect(trial: &Trial) -> usize {
    match trial.end {
        End::Forgotten(_) => 1,
        End::Flown(Outcome::Landed, _) if trial.faults + trial.stuck == 0 => 2,
        End::Flown(Outcome::Landed, _) => 3,
        End::Flown(..) => 4,
    }
}

fn region_of(regions: &[Region], mut byte: u32) -> usize {
    for (i, r) in regions.iter().enumerate() {
        if byte < r.size {
            return i;
        }
        byte -= r.size;
    }
    panic!("there is no such byte")
}

pub fn label(region: &Region) -> String {
    match region.kind {
        Kind::Board => "the board".into(),
        Kind::Registers => format!("{}, registers", region.name),
        Kind::Memory => format!("{}, memory", region.name),
    }
}

/// The share of all shots at each region (and, at the end, at everything) that are read at all.
fn alive(landings: &[Landing], regions: &[Region]) -> Vec<f64> {
    let time: u64 = landings.iter().map(|l| l.nanoseconds).sum();
    let mut shares = Vec::new();
    let (mut first, mut all) = (0, 0.0);
    for r in regions {
        let bytes = first..first + r.size as usize;
        let sum: u64 = landings.iter().map(|l| l.alive[bytes.clone()].iter().sum::<u64>()).sum();
        shares.push(sum as f64 / time as f64 / f64::from(r.size));
        all += sum as f64 / time as f64;
        first += r.size as usize;
    }
    shares.push(all / first as f64);
    shares
}

pub fn print(name: &str, landings: &[Landing], regions: &[Region]) {
    let shots: usize = landings.iter().map(|l| l.shots).sum();
    let failed = landings.iter().filter(|l| l.outcome != Outcome::Landed).count();
    println!("\nDefences: {name}. {} landings, {shots} shots with one flipped bit each", landings.len());
    if failed > 0 {
        println!("  {failed} of these do not land even without a flip, so this says nothing");
    }
    let mut counts = vec![[0_usize; EFFECTS.len()]; regions.len()];
    for trial in landings.iter().flat_map(|l| &l.trials) {
        counts[region_of(regions, trial.shot.byte)][effect(trial)] += 1;
    }
    let alive = alive(landings, regions);
    println!("  {:<24}{:>7}{:>9}{:>11}{:>13}{:>15}{:>12}", "", "bytes", "is read", EFFECTS[1], EFFECTS[2], EFFECTS[3], EFFECTS[4]);
    for (i, r) in regions.iter().enumerate() {
        let c = counts[i];
        println!("  {:<24}{:>7}{:>8.1}%{:>11}{:>13}{:>15}{:>12}", label(r), r.size, 100.0 * alive[i], c[1], c[2], c[3], c[4]);
    }
    let sum: [usize; EFFECTS.len()] = std::array::from_fn(|e| counts.iter().map(|c| c[e]).sum());
    let bytes: u32 = regions.iter().map(|r| r.size).sum();
    println!("  {:<24}{:>7}{:>8.1}%{:>11}{:>13}{:>15}{:>12}", "all", bytes, 100.0 * alive[regions.len()], sum[1], sum[2], sum[3], sum[4]);
    let (low, high) = likely(sum[4], shots);
    println!(
        "  One flip ends the landing in {:.2}% of cases (likely between {:.2}% and {:.2}%)",
        100.0 * sum[4] as f64 / shots as f64,
        100.0 * low,
        100.0 * high
    );
    let mut later: Vec<u64> =
        landings.iter().flat_map(|l| &l.trials).filter_map(|t| if let End::Forgotten(ms) = t.end { Some(ms) } else { None }).collect();
    later.sort_unstable();
    if let (Some(half), Some(most)) = (later.get(later.len() / 2), later.last()) {
        println!("  What is forgotten is so after {half} ms (median), {most} ms at most");
    }
}

/// For the network: which bits of its weights, and which weights.
pub fn print_weights(landings: &[Landing]) {
    let trials = || landings.iter().flat_map(|l| &l.trials);
    let ended = |t: &&Trial| effect(t) == 4;
    println!("  Bit of a weight        7      6      5      4      3      2      1      0");
    for (what, ended_only) in [("read", false), ("not landed", true)] {
        let counts = (0..8).rev().map(|bit| trials().filter(|t| t.shot.bit == bit && (!ended_only || ended(t))).count());
        println!("  {what:<16}{}", counts.map(|c| format!("{c:>7}")).collect::<String>());
    }
    println!("  How often a flip in each weight ended the landing");
    for row in 0..10 {
        // 8 neurons with 5 senses and 1 number of their own each, then 2 outputs with 8 neurons and 1
        let (first, length) = if row < 8 { (6 * row, 6) } else { (48 + 9 * (row - 8), 9) };
        let counts = (first..first + length).map(|w| trials().filter(|t| t.shot.byte == WEIGHTS.start + w && ended(t)).count());
        println!(
            "  {:<16}{}",
            if row < 8 { format!("neuron {row}") } else { format!("output {}", row - 8) },
            counts.map(|c| format!("{c:>5}")).collect::<String>()
        );
    }
}

pub fn json(options: &Options, results: &[Vec<Landing>], regions: &[Region]) -> String {
    let mut out = String::from("{\n\"regions\": [");
    let list = |out: &mut String, items: Vec<String>, end: &str| write!(out, "{}{end}", items.join(",\n")).expect("a string takes everything");
    list(&mut out, regions.iter().map(|r| format!("{{\"name\": \"{}\", \"size\": {}}}", label(r), r.size)).collect(), "],\n\"defences\": [\n");
    let each = options.defences.iter().zip(results).map(|((name, _), landings)| {
        let time: u64 = landings.iter().map(|l| l.nanoseconds).sum();
        let bytes = landings.first().map_or(0, |l| l.alive.len());
        let alive: Vec<String> =
            (0..bytes).map(|b| format!("{:.4}", landings.iter().map(|l| l.alive[b]).sum::<u64>() as f64 / time as f64)).collect();
        let trials: Vec<String> = landings
            .iter()
            .flat_map(|l| l.trials.iter().map(move |t| (l.seed, t)))
            .map(|(seed, t)| {
                let (after, outcome, aside) = match t.end {
                    End::Forgotten(ms) => (ms as i64, "forgotten".to_owned(), 0.0),
                    End::Flown(outcome, aside) => (-1, format!("{outcome:?}").to_lowercase(), aside),
                };
                let ms = t.shot.time as f64 / 1e6;
                format!("[{seed}, {ms:.3}, {}, {}, \"{outcome}\", {after}, {aside:.2}, {}, {}]", t.shot.byte, t.shot.bit, t.faults, t.stuck)
            })
            .collect();
        let shots: usize = landings.iter().map(|l| l.shots).sum();
        format!(
            "{{\"name\": \"{name}\", \"landings\": {}, \"shots\": {shots},\n\"alive\": [{}],\n\"trials\": [\n{}]}}",
            landings.len(),
            alive.join(", "),
            trials.join(",\n")
        )
    });
    let each: Vec<String> = each.collect();
    list(
        &mut out,
        each,
        "\n],\n\"trial\": [\"seed\", \"ms\", \"byte\", \"bit\", \"end\", \"forgotten after ms\", \"metres aside\", \"faults\", \"stuck\"]\n}\n",
    );
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn intervals() {
        let (low, high) = super::likely(28, 50);
        assert!((low - 0.423).abs() < 0.001 && (high - 0.688).abs() < 0.001, "{low} {high}");
        assert_eq!(super::likely(0, 0), (0.0, 1.0));
    }
}
