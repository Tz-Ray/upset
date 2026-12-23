//! Runs a program as `qemu-system-riscv32 -M virt -icount shift=N,sleep=off` would, with its quirks, and prints what it prints.
//!
//!     run PROGRAM.elf [SHIFT [ADDRESS=WORD or ADDRESS=@FILE ...]]
//!
//! With `TRAPS=FILE` in the environment, writes every interrupt and exception to that file.

use machine::{Machine, Stop, elf::Program};
use std::io::Write;

fn number(text: &str) -> u32 {
    let parsed = text.strip_prefix("0x").map_or_else(|| text.parse(), |hex| u32::from_str_radix(hex, 16));
    parsed.unwrap_or_else(|_| panic!("{text} is not a number"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let file = std::fs::read(&args[0]).expect("the program can be read");
    let mut machine = Machine::new(1 << 20, args.get(1).map_or(0, |s| number(s)));
    machine.like_qemu = true;
    machine.load(&Program::read(&file).expect("a program")).expect("it fits");
    for note in args.iter().skip(2) {
        let (address, what) = note.split_once('=').expect("ADDRESS=WORD or ADDRESS=@FILE");
        let bytes = match what.strip_prefix('@') {
            Some(path) => std::fs::read(path).expect("the file can be read"),
            None => number(what).to_le_bytes().to_vec(),
        };
        assert!(machine.poke(number(address), &bytes), "there is no memory at {address}");
    }
    let traps = std::env::var_os("TRAPS");
    machine.log = traps.as_ref().map(|_| Vec::new());
    let start = std::time::Instant::now();
    let stop = machine.run(u64::MAX);
    std::io::stdout().write_all(&machine.bus.uart.output).expect("somewhere to print");
    let seconds = start.elapsed().as_secs_f64();
    eprintln!("{stop:?} after {} instructions, {:.0} million a second", machine.instructions(), machine.instructions() as f64 / seconds / 1e6);
    if let Some(path) = traps {
        let lines = machine.log.iter().flatten().map(|t| format!("{:x} {:x} {:x} {}\n", t.cause, t.pc, t.value, t.instructions));
        std::fs::write(path, lines.collect::<String>()).expect("the list of traps can be written");
    }
    std::process::exit(match stop {
        Stop::Exit(status) => status as i32,
        _ => 111,
    });
}
