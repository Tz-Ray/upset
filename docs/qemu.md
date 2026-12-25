# The same as QEMU, byte for byte

The machine in this repository was written from the RISC-V manuals and compared with QEMU 9.2.4 (`qemu-system-riscv32 -M virt -icount`),
with [tools/fuzz.py](../tools/fuzz.py):

- **Random instructions.** Each run is a stream of up to 1,500 random instructions, or small groups of them, under random memory protection.
  Arithmetic, multiplication and division, loads, stores and atomic instructions, many of them at odd addresses, branches and jumps forward,
  backward and through registers, compressed instructions, and words that are none. It runs in user mode, in machine mode, or in machine mode
  with the rights of a user for loads and stores. Both machines have to report the same traps in the same order, each after the same number of
  instructions, and end with the same registers and memory. When they do not, the tool looks for the one instruction that it takes.
- **Whole landings** of the spacecraft, with flipped bits: hundreds of millions of instructions with interrupts, seven tasks and restarts
  after failures. The reports that both print have to be the same.

For this the machine has a switch, `like_qemu`, because QEMU does some things [in its own way](#what-qemu-does-in-its-own-way). Only the
comparison sets it. The page, `survey` and `storm` do not, so their machine follows the manual:

| | without a flipped bit | with flipped bits |
|---|---|---|
| with `like_qemu`: the comparison | the same, byte for byte | the same, byte for byte |
| without it: the page, `survey` and `storm` | the same, byte for byte | the same only in statistics, see [the storm](#a-thousand-landings-in-a-storm) |

A landing counts as the same if one of three runs in QEMU is, because QEMU does not always repeat itself (see below).

**5 000 of 5 000 random streams are the same in both**, with 1 040 563 traps (`fuzz.py --runs 5000`), and so are 24 of 24 landings
(`fuzz.py --lander --runs 24`), three of them at the second attempt. Both were run by hand, not by a workflow.
[fuzz](../.github/workflows/fuzz.yml) can be started by hand to compare more; 2 000 other streams and 12 landings are compared with every
change.

## What the comparison found here

The machine had flown seven landings exactly like QEMU before the random streams found these:

1. The end of a protected stretch of memory was a border also where an entry with a lower number decides on both sides of it. Accesses
   across it at odd addresses were refused.
2. Machine mode was allowed everything. But an access that is only partly in the entry that decides about it fails in every mode.
3. `sc.w` succeeded although the program itself had changed the value after `lr.w`. The manual allows that, and also what QEMU does: it
   fails. Now this machine does the same.

Two more were found with small programs, because the streams did not reach them at first: an atomic instruction on a register of a device
never ended, or said that it had failed, and `mstatus.MPRV` changed nothing. Now the streams have both.

## What QEMU does in its own way

With `like_qemu` the machine does these as well:

1. **It keeps the lowest bit of `mepc`** when a program writes one. The manual says that it is always 0. After a flipped bit there, QEMU
   goes on at an odd address.
2. **It counts instructions after `wfi` twice.** Instructions are translated in blocks and counted when a block begins. When the processor
   waits in the middle, the rest of the block has been counted but not executed, and is counted again later.
3. **A misaligned atomic instruction is a misaligned load** in `mcause`, not a misaligned store. And a misaligned `sc.w` just fails, unless
   the address is that of the last `lr.w`.
4. **It loses track in pages that memory protection splits.** Code in such a page is translated one instruction at a time. If such an
   instruction fails, QEMU 9.2 does not find the block that it came from, so it cannot restore what belongs to it. That has three effects:
   the instruction stays counted, an atomic instruction that may neither load nor store is reported as a load, and `mtval` holds a word from some earlier trap
   when an instruction for a control register is refused. The comparison found these as three different riddles. The cause is known: the change
   [accel/tcg: Call tcg_tb_insert() for one-insn TBs](https://github.com/qemu/qemu/commit/5313b1aaaccca99b2fe5a03fc6b3bfad65597b22) of January
   2025 is in QEMU 10.0, but not in 9.2.4.

One more thing is not the same between two runs of QEMU itself: about one landing in ten takes an interrupt at another instruction than
the next run of the same landing, and from there on the reports differ, also when no bit was flipped. In a storm of flips it was
[three of ten](#a-thousand-landings-in-a-storm). The reason is not known here. So the comparison flies a landing up to three times before
it says that it is different. The random streams have no interrupts, and each of them has one attempt.

## A thousand landings in a storm

Escapement's [radiation experiment](https://github.com/Tz-Ray/escapement/tree/main/demo/lander) was flown in QEMU, 50 landings for each of
six rates and four sets of defences. [storm](../.github/workflows/storm.yml) flies the same ones here. **1,177 of 1,200 flights had the same
fate in both.** How many landed, first in QEMU and then here:

| Flips a second | No defence | Restarts | Renewals | Both |
|---|---|---|---|---|
| 1 | 28, 28 | 42, 42 | 46, 46 | 50, 50 |
| 10 | 0, 0 | 11, 10 | 25, 25 | 49, 49 |
| 100 | 0, 0 | 2, 1 | 0, 0 | 49, 49 |
| 300 | 0, 0 | 11, 11 | 0, 0 | 48, 48 |
| 1,000 | 0, 0 | 16, 17 | 0, 0 | 45, 43 |
| 3,000 | 0, 0 | 1, 0 | 0, 0 | 4, 5 |

This says less than it seems to: in 9 of the 24 cells nobody lands in either, so there it would be hard to disagree. All 23 differences are in flights
with restarts, 9 of them in one cell (1,000 flips a second, restarts only). There, hundreds of tasks fail and begin again in each flight, and
one instruction more or less is enough for another ending.

Two things make such differences: `storm` flies without `like_qemu`, and QEMU does not repeat itself. The first ten flights of that cell
show both. Two runs of QEMU ended with the same last line in seven of them. With `like_qemu`, this machine had the last line of one of the
two runs in all ten, to the last digit. Without it, it had neither in any of them, and one flight (seed 10) landed that crashed in QEMU.

**One flight never ended, in neither machine:** seed 47 with 3,000 flips a second and restarts. Here one can look inside. After 30.65 seconds the
supervisor stopped a task that hung, `sys_stop(4)`, and was interrupted right after it. While it waited, a bit flipped in its saved program
counter: `80004516` became `80004512`, one instruction back. So it made the same call again, but where the number of the task had been, there
was now the answer to the first call: 0, for success. Task 0 is the world, and it stopped. Escapement now gives the right to stop tasks for a
list of them. The programs and the table here are from before that.

## What is not compared

- Interrupts at random moments: only the landings have those, and only from the timer and by software.
- Control registers beyond those that the kernel and the test programs use. Instructions that read others are refused here.
- Instruction fetches that are refused occur in the landings, but not in the random streams. There, every jump goes to where an instruction
  begins, sometimes with the lowest bit set, which the machine has to ignore.
- Of the devices, the random streams reach one word, and only with atomic instructions. The landings use the timer, the software interrupts
  and the serial port.
- Supervisor mode, virtual memory, floating point and vectors do not exist here.
