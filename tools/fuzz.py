#!/usr/bin/env python3
"""Do this machine and QEMU agree on everything? Runs random instructions in both.

    fuzz.py [--runs 200] [--first 1] [--jobs 4]          random streams, see programs/fuzz.S
    fuzz.py --lander [--runs 20]                         whole landings, with radiation

A stream mixes arithmetic, multiplication and division, loads, stores and atomic instructions, also at odd addresses, branches,
compressed instructions and words that are none, and runs in machine or user mode under random memory protection. Both have to
report the same traps in the same order, and end with the same registers, memory and number of instructions.

QEMU is taken from the directory $QEMU, from where the tools of escapement put it, or from the PATH. This is about version 9.2:
others count instructions in other ways.
"""

import argparse
import os
import random
import shutil
import struct
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUN = ROOT / "target/release/examples/run"
NOTES, DATA = 0x87000000, 0x80008000
KNOWN, UNKNOWN = 0x80001000, 0x80010000  # a stream here is decoded before the start, or on the way
BASES = (2, 8, 31)  # registers that always point into the data, so that no address is outside of the memory
MASK = 0xFFFFFFFF
END = 31 + 1024  # words that a stream reports at its end
# QEMU's processor can do more than rv32imac. This turns off what would otherwise make words legal that are not.
CPU = "rv32," + ",".join(f"{x}=false" for x in ("zba", "zbb", "zbc", "zbs", "zicbom", "zicbop", "zicboz", "zawrs", "zfa", "zihintpause", "zihintntl", "zicond"))


def qemu():
    for place in filter(None, (os.environ.get("QEMU"), Path.home() / ".cache/escapement/qemu/bin")):
        if (Path(place) / "qemu-system-riscv32").exists():
            return str(Path(place) / "qemu-system-riscv32")
    return shutil.which("qemu-system-riscv32") or sys.exit("there is no qemu-system-riscv32")


# ------------------------------------------------------------------------------------------------------------------- instructions


def r_type(funct7, rs2, rs1, funct3, rd, opcode):
    return funct7 << 25 | rs2 << 20 | rs1 << 15 | funct3 << 12 | rd << 7 | opcode


def i_type(imm, rs1, funct3, rd, opcode):
    return (imm & 0xFFF) << 20 | rs1 << 15 | funct3 << 12 | rd << 7 | opcode


def branch(offset, rs2, rs1, funct3):
    o = offset & 0x1FFF
    return (o >> 12) << 31 | (o >> 5 & 63) << 25 | rs2 << 20 | rs1 << 15 | funct3 << 12 | (o >> 1 & 15) << 8 | (o >> 11 & 1) << 7 | 0x63


def jal(offset, rd):
    o = offset & 0x1FFFFF
    return (o >> 20) << 31 | (o >> 1 & 0x3FF) << 21 | (o >> 11 & 1) << 20 | (o >> 12 & 0xFF) << 12 | rd << 7 | 0x6F


def compressed(dice):
    """A random one that neither jumps nor changes a base, and reaches memory only through one. Many are not legal."""
    while True:
        c = dice.getrandbits(16)
        quadrant, funct3, rd, low, high = c & 3, c >> 13, c >> 7 & 31, (c >> 2 & 7) + 8, (c >> 7 & 7) + 8
        if quadrant == 3:
            continue
        if quadrant == 0:
            if funct3 == 0 and low in BASES:
                continue
            if funct3 != 0 and (high not in BASES or (funct3 == 2 and low in BASES)):
                continue
        if quadrant == 1:
            if funct3 in (1, 5, 6, 7) or (funct3 in (0, 2, 3) and rd in BASES) or (funct3 == 4 and high in BASES):
                continue
        if quadrant == 2:
            if funct3 == 4 and (c >> 2 & 31) == 0:  # c.jr, c.jalr and c.ebreak
                continue
            if funct3 in (0, 2, 4) and rd in BASES:
                continue
        return c


def instruction(dice):
    """One that does not jump, as (size, word)"""
    reg = lambda: dice.randrange(32)  # noqa: E731
    base = lambda: dice.choice(BASES)  # noqa: E731
    rd = dice.choice([r for r in range(32) if r not in BASES])
    kind = dice.random()
    if kind < 0.25:
        return 2, compressed(dice)
    if kind < 0.40:
        funct7, funct3 = dice.choice([(0, dice.randrange(8)), (0x20, 0), (0x20, 5)])
        return 4, r_type(funct7, reg(), reg(), funct3, rd, 0x33)
    if kind < 0.52:
        return 4, r_type(1, reg(), reg(), dice.randrange(8), rd, 0x33)
    if kind < 0.62:
        funct3 = dice.randrange(8)
        imm = dice.getrandbits(12) if funct3 not in (1, 5) else dice.randrange(32) | (0x400 if funct3 == 5 and dice.random() < 0.5 else 0)
        return 4, i_type(imm, reg(), funct3, rd, 0x13)
    if kind < 0.66:
        return 4, dice.getrandbits(20) << 12 | rd << 7 | dice.choice((0x37, 0x17))
    if kind < 0.78:
        return 4, i_type(dice.getrandbits(12), base(), dice.choice((0, 1, 2, 4, 5, 2, 3, 6)), rd, 0x03)
    if kind < 0.88:
        imm = dice.getrandbits(12)
        return 4, (imm >> 5) << 25 | reg() << 20 | base() << 15 | dice.choice((0, 1, 2, 2, 3)) << 12 | (imm & 31) << 7 | 0x23
    if kind < 0.95:
        funct5 = dice.choice((0, 1, 2, 3, 2, 3, 4, 8, 12, 16, 20, 24, 28, 5))
        return 4, r_type(funct5 << 2 | dice.randrange(4), 0 if funct5 == 2 else reg(), base(), 2, rd, 0x2F)
    if kind < 0.97:  # the registers that both have and that do not change how the stream goes on
        return 4, dice.choice((0x340, 0xC02, 0xF14, 0x342)) << 20 | 0 << 15 | 2 << 12 | rd << 7 | 0x73
    if kind < 0.98:
        return 4, dice.choice((0x100073, 0x0FF0000F, 0x12000073))  # ebreak, fence, sfence.vma
    return 4, dice.choice((0x0000707F, 0xFFFFFFFF, 0x02007033 | 0x7F << 25, 0x00003003, 0x0000301B, 0x00000043, 0x00000057, 0x80000033))


def stream(dice, count):
    """With branches and jumps forward, to where an instruction begins"""
    parts = [None if dice.random() < 0.08 else instruction(dice) for _ in range(count)]
    sizes = [4 if p is None else p[0] for p in parts]
    code = b""
    for i, part in enumerate(parts):
        if part is None:
            offset = sum(sizes[i : i + dice.randint(1, 12)])
            registers = dice.randrange(32), dice.randrange(32)
            link = dice.choice((0, 1, 5))
            part = 4, jal(offset, link) if dice.random() < 0.3 else branch(offset, *registers, dice.choice((0, 1, 4, 5, 6, 7)))
        code += part[1].to_bytes(part[0], "little")
    return code + struct.pack("<I", 0x73) * 16  # wherever the last jump goes, there is an ecall


def protection(dice, code, size):
    """Sixteen entries. The first two allow the stream, the others something in and around the data."""
    addresses, configs = [code >> 2, (code + size + 3) >> 2], [0, 0x0D]
    for _ in range(14):
        kind = dice.choice((0, 1, 2, 3, 3, 3))
        at = DATA + dice.randrange(-256, 4352)
        if kind == 3:
            ones = dice.randrange(0, 10)
            address = at >> 2 & ~((2 << ones) - 1) | (1 << ones) - 1
        else:
            address = at >> 2
        addresses.append(address)
        configs.append(kind << 3 | dice.choice((0, 1, 1, 3, 3, 3, 4, 5, 7, 7)))
    if dice.random() < 0.5:  # often the rest is open
        addresses[15], configs[15] = DATA >> 2 | 0x1FF, 0x1F
    return addresses, [int.from_bytes(bytes(configs[i : i + 4]), "little") for i in range(0, 16, 4)]


def random_run(seed):
    dice = random.Random(seed)
    code = dice.choice((KNOWN, UNKNOWN))
    words = stream(dice, dice.choice((40, 400, 1500)))
    addresses, configs = protection(dice, code, len(words))
    user = dice.random() < 0.7
    interesting = (0, 1, 2, MASK, 0x80000000, 0x7FFFFFFF)
    registers = [dice.choice(interesting) if dice.random() < 0.2 else dice.getrandbits(32) for _ in range(31)]
    for b in BASES:
        registers[b - 1] = DATA + 2048 + dice.choice((0, 0, 0, 0, 4, -4, 1, 2, 3))
    notes = struct.pack("<16I4I2I", *addresses, *configs, 0 if user else 3 << 11, code)
    notes = notes.ljust(128, b"\0") + struct.pack("<31I", *registers)
    data = dice.randbytes(4096)
    return ROOT / "programs/fuzz.elf", 0, [(NOTES, notes), (code, words), (DATA, data)]


def shorter(run, count):
    """The same with calls to the machine mode instead of everything after `count` bytes"""
    program, shift, (notes, (start, code), data) = run
    return program, shift, [notes, (start, code[:count] + b"\x73\0\0\0" * ((len(code) - count) // 4 + 1)), data]


def narrow(run, directory, seed):
    """Finds an instruction without which both do the same."""
    code = run[2][1][1]
    ends = [0]
    while ends[-1] < len(code) - 64:
        ends.append(ends[-1] + (4 if code[ends[-1]] & 3 == 3 else 2))
    same, different = 0, len(ends) - 1
    while different - same > 1:
        middle = (same + different) // 2
        less = shorter(run, ends[middle])
        theirs, ours = both(less, directory, seed)
        if forgive(theirs, less[2]) == ours:
            same = middle
        else:
            different = middle
    at = run[2][1][0] + ends[same]
    word = code[ends[same] : ends[different]][::-1].hex()
    print(f"    it takes the instruction {word} at {at:#x}")


def landing(seed):
    dice = random.Random(seed)
    order = struct.pack("<3I", seed, dice.choice((0, 100_000, 10_000, 3_333, 1_000)), dice.randrange(4) << 1)
    return ROOT / "programs/lander.elf", 6, [(NOTES, order)]


# --------------------------------------------------------------------------------------------------------------------------- both


def both(run, directory, seed):
    program, shift, pieces = run
    command = [qemu(), "-M", "virt", "-cpu", CPU, "-m", "128M", "-bios", "none", "-kernel", program, "-display", "none", "-monitor", "none"]
    command += ["-serial", "stdio", "-icount", f"shift={shift},sleep=off"]
    mine = [RUN, program, str(shift)]
    for i, (address, content) in enumerate(pieces):
        path = Path(directory) / f"{seed}-{i}.bin"
        path.write_bytes(content)
        command += ["-device", f"loader,addr={address:#x},file={path},force-raw=on"]
        mine.append(f"{address:#x}=@{path}")
    results = []
    for line in (command, mine):
        try:
            done = subprocess.run(line, stdin=subprocess.DEVNULL, capture_output=True, timeout=600, check=False)
            results.append((done.returncode, done.stdout))
        except subprocess.TimeoutExpired as late:
            results.append((None, late.stdout or b""))
    return results


def forgive(result, pieces):
    """What QEMU leaves in mtval when it refuses an instruction for a control register is sometimes from an earlier one, see
    docs/qemu.md. So this puts the right word there. That of the other side is compared with it."""
    status, out = result
    (_, _), (start, code), _ = pieces
    words = [int.from_bytes(out[i : i + 4], "little") for i in range(0, len(out), 4)]
    for i in range(0, len(words) - END, 4):
        at = words[i + 2] - start
        if words[i + 1] == 2 and 0 <= at < len(code) and code[at] & 0x7F == 0x73:
            words[i + 3] = int.from_bytes(code[at : at + 4], "little")
    return status, b"".join(w.to_bytes(4, "little") for w in words)


def explain(theirs, ours):
    """The first difference in what fuzz.S has written"""
    if theirs[0] != ours[0]:
        print(f"    QEMU ends with {theirs[0]}, this with {ours[0]}")
    a, b = ([int.from_bytes(out[i : i + 4], "little") for i in range(0, len(out), 4)] for out in (theirs[1], ours[1]))
    first = next((i for i, (x, y) in enumerate(zip(a, b, strict=False)) if x != y), min(len(a), len(b)))
    end = len(a) - END
    where = f"trap {first // 4 + 1}" if first < end else f"x{first - end + 1}" if first < end + 31 else "the memory"
    print(f"    first difference in {where}; {len(a)} and {len(b)} words")
    for name, words in (("QEMU", a), ("this", b)):
        print(f"    {name}: " + " ".join(f"{w:x}" for w in words[max(0, first - first % 4 - 4) : first - first % 4 + 8]))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--runs", type=int, default=200)
    parser.add_argument("--first", type=int, default=1, help="number of the first run, which decides everything in it")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--lander", action="store_true")
    args = parser.parse_args()
    make, tries = (landing, 3) if args.lander else (random_run, 1)
    different = again = traps = 0
    with tempfile.TemporaryDirectory() as directory, ThreadPoolExecutor(args.jobs) as pool:

        def one(seed):
            run = make(seed)
            # QEMU itself sometimes takes an interrupt at another instruction, so a landing may be repeated.
            for attempt in range(tries):
                theirs, ours = both(run, directory, seed)
                if not args.lander:
                    theirs = forgive(theirs, run[2])
                if theirs == ours and ours[0] == 0:
                    break
            return seed, attempt, theirs, ours

        for seed, attempt, theirs, ours in pool.map(one, range(args.first, args.first + args.runs)):
            if attempt:
                again += 1
                print(f"run {seed} took {attempt + 1} tries")
            if theirs == ours and ours[0] == 0:
                traps += 0 if args.lander else (len(ours[1]) // 4 - END) // 4
                continue
            different += 1
            print(f"run {seed} is different")
            if not args.lander:
                explain(theirs, ours)
                narrow(make(seed), directory, seed)
    what = "landings" if args.lander else "streams"
    more = f", {again} after more than one try" if again else f", with {traps} traps" if traps else ""
    print(f"{args.runs - different} of {args.runs} {what} are the same in QEMU and here{more}")
    sys.exit(bool(different))


if __name__ == "__main__":
    main()
