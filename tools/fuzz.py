#!/usr/bin/env python3
"""Do this machine and QEMU agree on everything? Runs random instructions in both.

    fuzz.py [--runs 200] [--first 1] [--jobs 4]          random streams, see programs/fuzz.S
    fuzz.py --lander [--runs 20]                         whole landings, with radiation

A stream mixes arithmetic, multiplication and division, loads, stores and atomic instructions, also at odd addresses, branches and
jumps forward, backward and through registers, compressed instructions and words that are none. It runs in user mode, in machine
mode, or in machine mode with the rights of a user for its data, under random memory protection. Both have to report the same
traps in the same order, and end with the same registers, memory and number of instructions.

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
COUNTER = 27  # how often the stream may still jump backward, so that it ends
KEPT = (*BASES, COUNTER)  # what a random instruction must not change
CLINT = 0x02000000  # a device: its first word holds one bit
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
    """A random one that neither jumps nor changes what is kept, and reaches memory only through a base. Many are not legal."""
    while True:
        c = dice.getrandbits(16)
        quadrant, funct3, rd, low, high = c & 3, c >> 13, c >> 7 & 31, (c >> 2 & 7) + 8, (c >> 7 & 7) + 8
        if quadrant == 3:
            continue
        if quadrant == 0:
            if funct3 == 0 and low in KEPT:
                continue
            if funct3 != 0 and (high not in BASES or (funct3 == 2 and low in KEPT)):
                continue
        if quadrant == 1:
            if funct3 in (1, 5, 6, 7) or (funct3 in (0, 2, 3) and rd in KEPT) or (funct3 == 4 and high in KEPT):
                continue
        if quadrant == 2:
            if funct3 == 4 and (c >> 2 & 31) == 0:  # c.jr, c.jalr and c.ebreak
                continue
            if funct3 in (0, 2, 4) and rd in KEPT:
                continue
        return c


def instruction(dice):
    """One that does not jump, as (size, word)"""
    reg = lambda: dice.randrange(32)  # noqa: E731
    base = lambda: dice.choice(BASES)  # noqa: E731
    rd = free(dice)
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


def free(dice, first=0):
    """A register that may change"""
    return dice.choice([r for r in range(first, 32) if r not in KEPT])


def words(*parts):
    """(size, word) one after the other, as bytes"""
    return b"".join(word.to_bytes(size, "little") for size, word in parts)


def group(dice):
    """A few instructions that belong together, because one of them alone would spoil a base or have no address"""
    if dice.random() < 0.3:  # c.addi16sp, a look at what it did, and back again
        steps = dice.choice([n for n in range(-31, 32) if n != 0])
        add = lambda n: 0x6101 | (n >> 5 & 1) << 12 | (n & 1) << 6 | (n >> 2 & 1) << 5 | (n >> 3 & 3) << 3 | (n >> 1 & 1) << 2  # noqa: E731
        return words((2, add(steps)), (4, i_type(0, 2, 0, free(dice), 0x13)), (2, add(-steps)))
    at, registers = free(dice, 1), lambda: (dice.randrange(32), at, 2, free(dice), 0x2F)
    device = 4, CLINT | at << 7 | 0x37
    if dice.random() < 0.5:
        return words(device, (4, r_type(dice.choice((0, 1, 4, 8, 12, 16, 20, 24, 28)) << 2, *registers())))
    held = dice.choice([r for r in range(32) if r not in (*KEPT, at)])
    return words(device, (4, r_type(2 << 2, 0, at, 2, held, 0x2F)), (4, r_type(3 << 2, *registers())))


JUMPS = {"far": 4, "short": 2, "register": 12, "short register": 10}  # how many bytes each kind has


def jump(dice, kind, offset):
    """By `offset` from its first instruction, always or if some registers say so"""
    if kind == "far":
        if dice.random() < 0.3:
            return words((4, jal(offset, dice.choice((0, 1, 5)))))
        return words((4, branch(offset, dice.randrange(32), dice.randrange(32), dice.choice((0, 1, 4, 5, 6, 7)))))
    if kind == "short":
        o = offset
        if dice.random() < 0.3:  # c.j or c.jal
            bits = (o >> 11 & 1) << 12 | (o >> 4 & 1) << 11 | (o >> 8 & 3) << 9 | (o >> 10 & 1) << 8 | (o >> 6 & 1) << 7 | (o >> 7 & 1) << 6
            return words((2, dice.choice((0xA001, 0x2001)) | bits | (o >> 1 & 7) << 3 | (o >> 5 & 1) << 2))
        bits = (o >> 8 & 1) << 12 | (o >> 3 & 3) << 10 | dice.randrange(8) << 7 | (o >> 6 & 3) << 5  # c.beqz or c.bnez
        return words((2, dice.choice((0xC001, 0xE001)) | bits | (o >> 1 & 3) << 3 | (o >> 5 & 1) << 2))
    # auipc and addi make the address, and sometimes one that is odd. The lowest bit has to be ignored.
    at, more = free(dice, 1), dice.getrandbits(12) - 2048 if kind == "register" else 0
    offset += dice.randrange(2) - more
    address = (4, (offset + 0x800 & 0xFFFFF000) | at << 7 | 0x17), (4, i_type(offset, at, 0, at, 0x13))
    if kind == "register":
        return words(*address, (4, i_type(more, at, 0, free(dice), 0x67)))
    return words(*address, (2, dice.choice((0x8002, 0x9002)) | at << 7))  # c.jr or c.jalr


def stream(dice, count):
    """With branches and jumps to where an instruction or a group of them begins"""
    parts = []  # bytes, or what kind of jump and whether it goes backward
    for _ in range(count):
        kind = dice.random()
        if kind < 0.08:
            parts.append((dice.choice(tuple(JUMPS)), dice.random() < 0.3))
        else:
            parts.append(group(dice) if kind < 0.10 else words(instruction(dice)))
    sizes = [len(p) if isinstance(p, bytes) else JUMPS[p[0]] + (6 if p[1] else 0) for p in parts]
    code = b""
    for i, part in enumerate(parts):
        if isinstance(part, bytes):
            code += part
        elif part[1]:  # backward: bge x0, x27, over the jump; c.addi x27, -1; and the jump
            code += words((4, branch(sizes[i], COUNTER, 0, 5)), (2, 0x107D | COUNTER << 7))
            code += jump(dice, part[0], -6 - sum(sizes[max(0, i - dice.randint(1, 12)) : i]))
        else:
            code += jump(dice, part[0], sum(sizes[i : i + dice.randint(1, 12)]))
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
    instructions = stream(dice, dice.choice((40, 400, 1500)))
    addresses, configs = protection(dice, code, len(instructions))
    mode = dice.choice((0, 0, 0, 3 << 11, 3 << 11 | 1 << 17))  # user, machine, and machine with MPRV: the data as a user
    interesting = (0, 1, 2, MASK, 0x80000000, 0x7FFFFFFF)
    registers = [dice.choice(interesting) if dice.random() < 0.2 else dice.getrandbits(32) for _ in range(31)]
    for b in BASES:
        registers[b - 1] = DATA + 2048 + dice.choice((0, 0, 0, 0, 4, -4, 1, 2, 3))
    registers[COUNTER - 1] = dice.randrange(100)
    notes = struct.pack("<16I4I2I", *addresses, *configs, mode, code)
    notes = notes.ljust(128, b"\0") + struct.pack("<31I", *registers)
    data = dice.randbytes(4096)
    return ROOT / "programs/fuzz.elf", 0, [(NOTES, notes), (code, instructions), (DATA, data)]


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
    patience = 60 if program.name == "fuzz.elf" else 600  # seconds; one that goes astray may never end
    for line in (command, mine):
        try:
            done = subprocess.run(line, stdin=subprocess.DEVNULL, capture_output=True, timeout=patience, check=False)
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
