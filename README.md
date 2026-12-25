# upset

**[Flip a bit yourself, in the browser](https://tz-ray.github.io/upset/)**

Radiation in space flips bits in memory. Engineers call that a *single-event upset*. This is a page on which you do it yourself:
six tasks land a spacecraft on Mars, all 57 344 bits of their memory are on the screen, and you click one.

![The page: on the left a lander has hit the ground at 120 m/s while its untouched twin is still 19 m up. On the right the memory of the tasks, where all that one flipped bit has changed is orange.](docs/images/page.jpg)

- **A twin flies along** that nobody touches. Whatever is different from it turns orange, so you see one flipped bit spread through the
  memory of the tasks, or vanish a few milliseconds later when the program writes something else there.
- **The page tells the end before it happens.** A copy flies ahead as soon as you have clicked.
- **It is the real program:** flight software on the real-time kernel [escapement](https://github.com/Tz-Ray/escapement), compiled for
  RISC-V, not a model of it. The page emulates the processor, its timer, its memory protection and the board.
- **It is one HTML file** without a server, about 570 KB.
- **Or let a neural network fly.** Choose it as the pilot of the next landing, and its eight neurons are drawn as they work. Each of the 66 lines
  is a weight that you can hit.

Turn the two defences off, press *New landing*, and click the top left corner of *Attitude, registers*: that is the program counter.

## How it works

```
 crates/machine   a RISC-V computer (rv32imac, machine and user mode, memory protection, timer, interrupts, serial port)
 crates/flight    a landing on it: what to fly, what the tasks look like in memory, how it went
 crates/survey    flips tens of thousands of bits, one in each landing, and counts what they do
 crates/storm     flips up to 3 000 bits a second
 crates/web       two landings side by side, for the page
 web/             the page, in TypeScript
```

The machine is **exactly repeatable**. Time is counted in instructions, nothing comes from outside, and a whole computer is a value that can
be copied. So "what if" is a copy: the page keeps one from every half second to go back to, and compares all of the memory of two machines
for every picture it draws.

It can also be **the same as QEMU, byte for byte**. That is tested on random streams of instructions under random memory protection, and on
whole landings with flipped bits. For this a switch, `like_qemu`, makes the machine do what QEMU 9.2 does in its own way. The page, `survey`
and `storm` leave it off and follow the manual. Their landings are those of QEMU as long as no bit flips. After a flip they can go another
way, and then only the statistics are the same. The comparison found three mistakes in this machine that seven landings had not shown, and one
in QEMU 9.2 that had been known and is corrected in 10.0. [docs/qemu.md](docs/qemu.md) has the details.

## Which bits matter?

`survey` flies ten landings without radiation, except for one single flipped bit, and does so for 20 000 random bits and moments with each
set of defences (`--seeds 10 --shots 2000`). Most need no flight: 88 % of all flips hit a byte that nobody reads before it is written
again. The others are flown until all of the machine is again as if nothing had happened, or until the landing ends. Of 20 000 flips each:

| Defences of the lander | never read | forgotten | left a trace, but landed | landing failed |
|---|---|---|---|---|
| none | 17 651 | 878 | 1 227 | **244** (1.2 %) |
| restarts: tasks that fail or get stuck start again | 17 621 | 835 | 1 447 | **97** (0.5 %) |
| renewals: every round begins with clean memory and registers | 17 655 | 1 594 | 723 | **28** (0.1 %) |
| both | 17 631 | 1 549 | 820 | **0** |

- **It is the registers.** All 244 failed landings go back to the 768 bytes in which the registers of six sleeping tasks are kept. The program
  counter is not the worst of them. The worst are those in which a loop keeps an address or a constant for the whole flight, such as `s7` and
  `s8` of *guidance*: every one of the 34 flips there that were read ended the landing. The board that the tasks share needs no defence:
  state and commands are there twice, with checksums. The rest are the two words that say which copy is the newest, counters for the
  supervisor and the map of *science*. They are there only once, but no flip in them ended a landing.
- **With both defences, no flip moved the landing by a centimetre.** The other three rows have flights that land up to 2 m further away.
- **What is forgotten is forgotten soon,** half of it within 8 ms.

**Is a neural network a sturdier pilot than formulas?** No, and not a worse one either. The same survey with the network at the controls,
again 20 000 flips for each set of defences (`--pilot network`), and in how many of them the landing failed:

| Pilot | none | restarts | renewals | both |
|---|---|---|---|---|
| formulas | 244 | 97 | 28 | **0** |
| network | 264 | 97 | 30 | **0** |

The two programs come from two versions of the kernel, so they differ in a little more than the pilot. Of the 264
failures, 257 began in the registers again, and the other 7 in the memory of *guidance*, where the 66 bytes of weights are. To see more of
those, `survey --pilot weights --seeds 6 --shots 400` hits nothing else. Of these 2 400 flips in six landings without defences, 142 ended
the landing:

| Bit of the weight | 7 (the sign) | 6 | 5 | 4 | 3 to 0 |
|---|---|---|---|---|---|
| hit | 291 | 299 | 301 | 301 | 1 208 |
| landing failed | 60 | 42 | 33 | 7 | 0 |

None of the 1 208 flips in the lower half of a weight cost the landing. And 95 of the 142 were in the constants, the one number of each
neuron that no input is multiplied with: they are 10 of the 66 weights. With both defences, every round begins with fresh weights. Then only 11
of 2 400 flips were read at all, and all landings succeeded.

**Does one flip at a time tell what many do?** Escapement has [an experiment](https://github.com/Tz-Ray/escapement/tree/main/demo/lander)
with hundreds of flips in each landing, flown in QEMU. If every flip had the chance from the table above to end the landing, and none
knew of the others, then of 50 landings this many would succeed:

| Flips in a landing | Defences | expected from single flips | landed in QEMU, and likely range |
|---|---|---|---|
| 39 | none | 31 | 28 (21 to 34) |
| 39 | restarts | 41 | 42 (36 to 46) |
| 39 | renewals | 47 | 46 (41 to 48) |
| 394 | none | 0 | 0 (0 to 4) |
| 394 | restarts | 7 | 11 (6 to 18) |
| 394 | renewals | 29 | 25 (18 to 32) |
| 3 977 | restarts | 0 | 2 (1 to 7) |
| 39 927 | restarts | 0 | 16 (10 to 23) |

It fits up to about 400 flips. With thousands, flips do know of each other: more of them make tasks fail more often, and a task that starts
again has lost the damage that nobody had noticed. `storm --crash 200` shows it by making each task fail on purpose five times a second.
At 4 000 flips in a landing, restarts alone then save 46 landings of 50 instead of 2.

## Try it

The page needs Rust 1.88 or newer with the target `wasm32-unknown-unknown`, and Node 24:

```sh
cd web
npm ci
npm run machine && npm run build     # writes web/dist/index.html: open it in a browser
```

The rest needs Rust only. The comparison also needs Python 3.10 or newer, and QEMU, which `tools/fetch.sh` gets for Linux on x86-64:

```sh
cargo test --workspace --release
cargo run --release -p survey -- --seeds 1 --shots 200     # some minutes
tools/fetch.sh && cargo build --release --example run && tools/fuzz.py
```

## What this is not

- **Not a model of radiation.** Bits flip one at a time, at random places in 7 KB: the registers and the memory of the tasks and what they
  share. Those of the kernel, of the program itself and of the simulated world are never hit. Real particles also hit those, and often
  flip several neighbours.
- **Not a RISC-V simulator for general use.** It has what this program and the comparison need: no floating point, no virtual memory, no
  supervisor mode.
- **Not a real lander.** The physics is plain: a rigid craft in a vertical plane, gusts of wind, noisy sensors.
  [Its description](https://github.com/Tz-Ray/escapement/tree/main/demo/lander) says more.

## License

[MIT](LICENSE). The page also contains parts of Rust's standard library, with [their notices](web/notices.txt) in the same file.
