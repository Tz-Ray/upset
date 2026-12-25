//! A RISC-V machine with one processor: RV32IMAC, machine and user mode, physical memory protection, a clock with an alarm,
//! an interrupt controller, a UART, and a way to switch itself off. It has the addresses of QEMU's `virt` board.
//!
//! Time is counted in instructions, as QEMU does with `-icount`: each takes a fixed number of nanoseconds, and when the
//! processor has nothing to do, the clock jumps to the next alarm. Nothing else decides when something happens, so a run can
//! be repeated exactly. A machine can be cloned at any moment, and both go on in the same way.

mod bus;
mod decode;
pub mod elf;
mod protection;

pub use bus::{Bus, RAM, Uart};
pub use decode::{Instruction, Op, decode};

use decode::{NOWHERE, is_compressed};
use protection::Protection;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// Why [`Machine::run`] returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The time asked for is over.
    Time,
    /// The program has switched the machine off, with this status.
    Exit(u32),
    /// It waits for an interrupt, and there will never be one.
    Idle,
    /// It used an address where nothing is.
    Unmapped(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
enum Cause {
    FetchFault = 1,
    Illegal = 2,
    Breakpoint = 3,
    LoadMisaligned = 4,
    LoadFault = 5,
    StoreMisaligned = 6,
    StoreFault = 7,
    CallFromUser = 8,
    CallFromMachine = 11,
}

/// An exception, with what goes into mtval. `counted`: QEMU counts an instruction that asks for the exception, such as ecall,
/// but not one that could not be carried out.
#[derive(Clone)]
struct Exception {
    cause: Cause,
    value: u32,
    counted: bool,
}

/// Something ended the instruction early.
#[derive(Clone)]
enum Break {
    Exception(Exception),
    Stop(Stop),
}

/// The instruction ended early, and `Machine::trouble` says why. An empty type, because every instruction returns it or not.
struct Trouble;

/// An interrupt or exception, as [`Machine::log`] keeps them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trap {
    /// How many instructions had been counted before it.
    pub instructions: u64,
    /// As in mcause: the top bit is set for interrupts.
    pub cause: u32,
    pub pc: u32,
    pub value: u32,
}

const SOFTWARE: u32 = 1 << 3;
const TIMER: u32 = 1 << 7;
const EXTERNAL: u32 = 1 << 11;

const MIE: u32 = 1 << 3;
const MPIE: u32 = 1 << 7;
const MPP: u32 = 3 << 11;
/// Loads and stores of machine mode go as those of the mode in MPP.
const MPRV: u32 = 1 << 17;
/// What a program can change in mstatus. There is no floating point, but the bits that switch it on and off can be written.
const STATUS_BITS: u32 = 0x007e_79aa;

/// QEMU starts in a ROM. Its six instructions take time and leave the entry in t0, and their own address, plus 0x28, in a2.
/// (Also the address of a device tree in a1, which is 0 here.)
const BOOT_INSTRUCTIONS: u64 = 6;
const BOOT_A2: u32 = 0x1028;

/// RV32 with A, C, I, M, S and U. There is no supervisor mode, but QEMU's processor has one and says so, and programs do more
/// after a look at this. The registers they set then exist here, and do nothing.
const ISA: u32 = 1 << 30 | 1 | 1 << 2 | 1 << 8 | 1 << 12 | 1 << 18 | 1 << 20;

#[derive(Clone, Hash)]
struct Registers {
    /// 32, one that swallows what is written to x0, and a rest that makes every index that is less than 64 a good one.
    x: [u32; 64],
    pc: u32,
    machine_mode: bool,
    /// Address and value of the last lr.w, until the next sc.w
    reserved: Option<(u32, u32)>,
    status: u32,
    enabled: u32, // mie
    vector: u32,
    scratch: u32,
    epc: u32,
    cause: u32,
    value: u32,                  // mtval
    counters_for_user: [u32; 2], // mcounteren, scounteren
    ignored: [u32; 3],           // medeleg, mideleg, satp
}

/// Somebody who wants to know what a program does with its memory. The time is in nanoseconds, after the instruction.
pub trait Watch {
    fn read(&mut self, _time: u64, _address: u32, _size: u32) {}
    fn write(&mut self, _time: u64, _address: u32, _size: u32) {}
}

/// Costs nothing.
pub struct Nobody;

impl Watch for Nobody {}

#[derive(Clone)]
pub struct Machine {
    registers: Registers,
    protection: Protection,
    pub bus: Bus,
    instructions: u64,
    /// Nanoseconds in which nothing was executed, because the processor waited.
    waited: u64,
    /// An instruction takes 2 to this power nanoseconds.
    shift: u32,
    /// Everything from the start of the RAM to the end of the program's code, decoded, for every even address.
    code: Arc<[Instruction]>,
    /// Interrupts have to be looked at before the next instruction.
    look: bool,
    trouble: Break,
    /// Up to here, in instructions, nothing can come from outside.
    end: u64,
    /// Do what QEMU 9.2 does also where the manual says something else, to compare the two:
    ///
    /// - The lowest bit of mepc is always 0, but QEMU keeps what is written, and then returns to an odd address.
    /// - QEMU counts too many instructions when the processor waits, see [`Machine::rest_of_block`].
    /// - An atomic instruction at an odd address is a misaligned store, but QEMU calls it a misaligned load.
    /// - A misaligned sc.w is an exception, but QEMU just lets it fail.
    /// - An instruction that fails is not counted, but QEMU counts some, see [`Machine::alone`]. If such a one is atomic and may
    ///   not even load, QEMU reports that and not the store.
    ///
    /// docs/qemu.md tells more about these.
    pub like_qemu: bool,
    /// Every trap is added here, if there is a list.
    pub log: Option<Vec<Trap>>,
}

impl Machine {
    /// `memory` bytes of RAM. An instruction takes 2 to the power of `shift` nanoseconds.
    pub fn new(memory: usize, shift: u32) -> Self {
        Machine {
            registers: Registers {
                x: [0; 64],
                pc: RAM,
                machine_mode: true,
                reserved: None,
                status: 0,
                enabled: 0,
                vector: 0,
                scratch: 0,
                epc: 0,
                cause: 0,
                value: 0,
                counters_for_user: [0; 2],
                ignored: [0; 3],
            },
            protection: Protection::default(),
            bus: Bus::new(memory),
            instructions: BOOT_INSTRUCTIONS,
            waited: 0,
            shift,
            code: Arc::new([]),
            look: true,
            trouble: Break::Stop(Stop::Time),
            end: 0,
            like_qemu: false,
            log: None,
        }
    }

    /// Puts a program into the memory and starts at its entry.
    pub fn load(&mut self, program: &elf::Program) -> Result<(), String> {
        let mut end = RAM;
        for segment in &program.segments {
            self.bus
                .ram_mut(segment.address, segment.bytes.len())
                .ok_or_else(|| format!("the program needs memory at {:#x}, which is not there", segment.address))?
                .copy_from_slice(&segment.bytes);
            if segment.executable {
                end = end.max(segment.address + segment.bytes.len() as u32);
            }
        }
        self.registers.pc = program.entry;
        self.registers.x[5] = program.entry;
        self.registers.x[12] = BOOT_A2;
        self.decode_up_to(end);
        Ok(())
    }

    fn decode_up_to(&mut self, end: u32) {
        self.code = (RAM..end).step_by(2).map(|at| decode(self.bus.peek_word(at))).collect();
    }

    pub fn nanoseconds(&self) -> u64 {
        (self.instructions << self.shift) + self.waited
    }

    pub fn instructions(&self) -> u64 {
        self.instructions
    }

    pub fn pc(&self) -> u32 {
        self.registers.pc
    }

    /// Of x0 to x31
    pub fn register(&self, number: usize) -> u32 {
        self.registers.x[number]
    }

    /// Also when the running program may not read it
    pub fn control_register(&self, number: u32) -> Option<u32> {
        self.csr_value(number)
    }

    pub fn in_machine_mode(&self) -> bool {
        self.registers.machine_mode
    }

    /// Two machines with the same fingerprint will do the same from now on, at the same time. (Unless the program reads how
    /// many instructions were executed, or 64 bits are the same by accident.) What was printed so far does not count.
    pub fn fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        (&self.registers, &self.protection, self.nanoseconds(), self.shift).hash(&mut hasher);
        self.bus.hash_state(&mut hasher);
        hasher.finish()
    }

    /// Takes an interrupt if one is due, as [`Machine::run`] would do before the next instruction. For those who want to see
    /// the moment between the two.
    pub fn take_interrupt(&mut self) {
        if self.bus.clock.alarm.is_some_and(|alarm| self.nanoseconds() >= alarm) {
            self.bus.clock.ring();
            self.look = true;
        }
        if self.look {
            self.look = false;
            self.interrupt();
        }
    }

    /// Runs until the clock shows this many nanoseconds or the machine stops. It can end up to one instruction later, or
    /// much later if it waited for an alarm.
    pub fn run(&mut self, until: u64) -> Stop {
        self.run_watched(until, &mut Nobody)
    }

    /// The same, and tells `watch` about everything the program reads and writes in memory.
    pub fn run_watched<W: Watch>(&mut self, until: u64, watch: &mut W) -> Stop {
        loop {
            let now = self.nanoseconds();
            if self.bus.clock.alarm.is_some_and(|alarm| now >= alarm) {
                self.bus.clock.ring();
                self.look = true;
            }
            if now >= until {
                return Stop::Time;
            }
            // Up to here nothing can come from outside.
            let next = self.bus.clock.alarm.map_or(until, |alarm| alarm.min(until));
            let count = (next - now).div_ceil(1 << self.shift);
            if let Err(stop) = self.some(count, watch) {
                return stop;
            }
        }
    }

    /// At most `count` instructions, fewer if the alarm was changed or the processor had to wait.
    fn some<W: Watch>(&mut self, count: u64, watch: &mut W) -> Result<(), Stop> {
        self.end = self.instructions + count;
        while self.instructions < self.end {
            if self.look {
                self.look = false;
                self.interrupt();
            }
            self.instructions += 1;
            if let Err(Trouble) = self.step(watch)
                && let Some(stop) = self.trouble()
            {
                return if stop == Stop::Time { Ok(()) } else { Err(stop) }; // Time: something changed about it
            }
        }
        Ok(())
    }

    /// Goes to the handler after an exception, or says why the machine stops.
    fn trouble(&mut self) -> Option<Stop> {
        match self.trouble.clone() {
            Break::Exception(e) => {
                if !e.counted && !(self.like_qemu && e.cause != Cause::FetchFault && self.alone(self.registers.pc)) {
                    self.instructions -= 1;
                }
                self.trap(e.cause as u32, e.value);
                None
            }
            Break::Stop(stop) => Some(stop),
        }
    }

    /// Executes one instruction, without a look at interrupts. If it fails, the next one is the first of the handler. In contrast,
    /// [`Machine::run`] goes on after that, because an instruction that fails takes no time.
    pub fn one(&mut self) -> Stop {
        self.end = self.instructions + 1;
        self.instructions += 1;
        match self.step(&mut Nobody) {
            Ok(()) => Stop::Time,
            Err(Trouble) => self.trouble().unwrap_or(Stop::Time),
        }
    }

    fn pending(&self) -> u32 {
        let bus = &self.bus;
        let mut pending = 0;
        if bus.clock.software {
            pending |= SOFTWARE;
        }
        if bus.clock.rings {
            pending |= TIMER;
        }
        if bus.interrupts.waiting(bus.uart.interrupt()) {
            pending |= EXTERNAL;
        }
        pending
    }

    fn interrupt(&mut self) {
        let ready = self.pending() & self.registers.enabled;
        if ready == 0 || (self.registers.machine_mode && self.registers.status & MIE == 0) {
            return;
        }
        let first = [EXTERNAL, SOFTWARE, TIMER].into_iter().find(|bit| ready & bit != 0).unwrap_or(ready);
        self.trap(1 << 31 | first.trailing_zeros(), 0);
    }

    fn trap(&mut self, cause: u32, value: u32) {
        if let Some(log) = &mut self.log {
            log.push(Trap { instructions: self.instructions, cause, pc: self.registers.pc, value });
        }
        let r = &mut self.registers;
        r.epc = r.pc;
        r.cause = cause;
        r.value = value;
        let (before, mode) = (r.status & MIE != 0, if r.machine_mode { MPP } else { 0 });
        r.status = r.status & !(MIE | MPIE | MPP) | mode | if before { MPIE } else { 0 };
        r.machine_mode = true;
        r.reserved = None;
        let vectored = r.vector & 1 != 0 && cause >> 31 != 0;
        r.pc = (r.vector & !3) + if vectored { 4 * (cause & 0xff) } else { 0 };
    }

    // ------------------------------------------------------------------------------------------------------------ one step

    #[inline(always)]
    fn fetch(&mut self) -> Result<Instruction, Trouble> {
        let pc = self.registers.pc;
        let known = self.code.get((pc.wrapping_sub(RAM) / 2) as usize);
        match known {
            // An odd address is only possible if this is like QEMU.
            Some(&i) if (self.registers.machine_mode || self.protection.may_execute_at(pc)) && pc & 1 == 0 => Ok(i),
            _ => self.fetch_slowly(),
        }
    }

    /// Near the border of what may be executed, outside of the program, or at an odd address.
    #[cold]
    #[inline(never)]
    fn fetch_slowly(&mut self) -> Result<Instruction, Trouble> {
        let pc = self.registers.pc;
        let word = self.bus.peek_word(pc);
        if !self.registers.machine_mode {
            if !self.protection.may_execute(pc, 2) {
                return Err(self.raise(Cause::FetchFault, pc, false));
            }
            if !is_compressed(word as u16) && !self.protection.may_execute(pc + 2, 2) {
                return Err(self.raise(Cause::FetchFault, pc + 2, false));
            }
        }
        if self.bus.is_ram(pc) { Ok(decode(word)) } else { Err(self.raise(Cause::FetchFault, pc, false)) }
    }

    #[inline(always)]
    fn step<W: Watch>(&mut self, watch: &mut W) -> Result<(), Trouble> {
        let i = self.fetch()?;
        let pc = self.registers.pc;
        let after = pc.wrapping_add(u32::from(i.length));
        let x = &mut self.registers.x;
        let (a, b, imm) = (x[i.rs1 as usize & 63], x[i.rs2 as usize & 63], i.imm as u32);
        let mut next = after;
        macro_rules! set {
            ($value:expr) => {
                x[i.rd as usize & 63] = $value
            };
        }
        macro_rules! branch {
            ($taken:expr) => {
                if $taken {
                    next = pc.wrapping_add(imm)
                }
            };
        }
        match i.op {
            Op::Lui => set!(imm),
            Op::Auipc => set!(pc.wrapping_add(imm)),
            Op::Jal => {
                set!(after);
                next = pc.wrapping_add(imm);
            }
            Op::Jalr => {
                set!(after);
                next = a.wrapping_add(imm) & !1;
            }
            Op::Beq => branch!(a == b),
            Op::Bne => branch!(a != b),
            Op::Blt => branch!((a as i32) < b as i32),
            Op::Bge => branch!(a as i32 >= b as i32),
            Op::Bltu => branch!(a < b),
            Op::Bgeu => branch!(a >= b),
            Op::Lb => {
                let value = self.read::<1, W>(a.wrapping_add(imm), watch)?;
                self.registers.x[i.rd as usize & 63] = value as i8 as u32;
            }
            Op::Lbu => {
                let value = self.read::<1, W>(a.wrapping_add(imm), watch)?;
                self.registers.x[i.rd as usize & 63] = value;
            }
            Op::Lh => {
                let value = self.read::<2, W>(a.wrapping_add(imm), watch)?;
                self.registers.x[i.rd as usize & 63] = value as i16 as u32;
            }
            Op::Lhu => {
                let value = self.read::<2, W>(a.wrapping_add(imm), watch)?;
                self.registers.x[i.rd as usize & 63] = value;
            }
            Op::Lw => {
                let value = self.read::<4, W>(a.wrapping_add(imm), watch)?;
                self.registers.x[i.rd as usize & 63] = value;
            }
            Op::Sb | Op::Sh | Op::Sw => {
                self.registers.pc = after;
                let at = a.wrapping_add(imm);
                let done = match i.op {
                    Op::Sb => self.write::<1, W>(at, b, watch),
                    Op::Sh => self.write::<2, W>(at, b, watch),
                    _ => self.write::<4, W>(at, b, watch),
                };
                if done.is_err() && matches!(self.trouble, Break::Exception(_)) {
                    self.registers.pc = pc;
                }
                return done;
            }
            Op::Addi => set!(a.wrapping_add(imm)),
            Op::Slti => set!(u32::from((a as i32) < i.imm)),
            Op::Sltiu => set!(u32::from(a < imm)),
            Op::Xori => set!(a ^ imm),
            Op::Ori => set!(a | imm),
            Op::Andi => set!(a & imm),
            Op::Slli => set!(a << imm),
            Op::Srli => set!(a >> imm),
            Op::Srai => set!((a as i32 >> imm) as u32),
            Op::Add => set!(a.wrapping_add(b)),
            Op::Sub => set!(a.wrapping_sub(b)),
            Op::Sll => set!(a << (b & 31)),
            Op::Slt => set!(u32::from((a as i32) < b as i32)),
            Op::Sltu => set!(u32::from(a < b)),
            Op::Xor => set!(a ^ b),
            Op::Srl => set!(a >> (b & 31)),
            Op::Sra => set!((a as i32 >> (b & 31)) as u32),
            Op::Or => set!(a | b),
            Op::And => set!(a & b),
            Op::Mul => set!(a.wrapping_mul(b)),
            Op::Mulh => set!(((i64::from(a as i32) * i64::from(b as i32)) >> 32) as u32),
            Op::Mulhsu => set!(((i64::from(a as i32) * i64::from(b)) >> 32) as u32),
            Op::Mulhu => set!(((u64::from(a) * u64::from(b)) >> 32) as u32),
            Op::Div => set!(if b == 0 { u32::MAX } else { (a as i32).wrapping_div(b as i32) as u32 }),
            Op::Divu => set!(a.checked_div(b).unwrap_or(u32::MAX)),
            Op::Rem => set!(if b == 0 { a } else { (a as i32).wrapping_rem(b as i32) as u32 }),
            Op::Remu => set!(a.checked_rem(b).unwrap_or(a)),
            Op::Fence => {}
            Op::Illegal => return Err(self.raise(Cause::Illegal, imm, true)),
            _ => return self.special(i, after, watch),
        }
        self.registers.pc = next;
        Ok(())
    }

    /// The rare ones, kept out of the way.
    #[cold]
    #[inline(never)]
    fn special<W: Watch>(&mut self, i: Instruction, after: u32, watch: &mut W) -> Result<(), Trouble> {
        let (pc, machine) = (self.registers.pc, self.registers.machine_mode);
        let (a, b) = (self.registers.x[i.rs1 as usize], self.registers.x[i.rs2 as usize]);
        let word = self.bus.peek_word(pc);
        match i.op {
            Op::Ecall => {
                let cause = if machine { Cause::CallFromMachine } else { Cause::CallFromUser };
                return Err(self.raise(cause, 0, true));
            }
            Op::Ebreak => return Err(self.raise(Cause::Breakpoint, pc, true)),
            Op::Mret => {
                if !machine {
                    return Err(self.raise(Cause::Illegal, word, false));
                }
                let r = &mut self.registers;
                r.machine_mode = r.status & MPP != 0;
                r.status = r.status & !(MIE | MPP) | MPIE | if r.status & MPIE != 0 { MIE } else { 0 };
                if !r.machine_mode {
                    r.status &= !MPRV;
                }
                r.pc = r.epc;
                self.look = true;
                return Ok(());
            }
            Op::Wfi => {
                if !machine {
                    return Err(self.raise(Cause::Illegal, word, false));
                }
                self.registers.pc = after;
                if self.like_qemu {
                    self.instructions += self.rest_of_block(after);
                }
                if self.pending() & self.registers.enabled != 0 {
                    self.look = true;
                    return Ok(());
                }
                // The clock jumps to the next alarm.
                let Some(alarm) = self.bus.clock.alarm else { return Err(self.stop(Stop::Idle)) };
                self.waited += alarm.saturating_sub(self.nanoseconds());
                return Err(self.stop(Stop::Time));
            }
            Op::SfenceVma => {
                if !machine {
                    return Err(self.raise(Cause::Illegal, word, false));
                }
            }
            Op::LrW => {
                self.aligned(a, Cause::LoadMisaligned)?;
                let value = self.read::<4, W>(a, watch)?;
                self.registers.reserved = Some((a, value));
                self.registers.x[i.rd as usize & 63] = value;
            }
            Op::ScW => {
                if !self.like_qemu {
                    self.aligned(a, Cause::StoreMisaligned)?;
                }
                // It may also fail for other reasons than a store from outside. Here it does when the value is another one.
                let held = match self.registers.reserved.take() {
                    Some((address, value)) if address == a => {
                        self.may_change(pc, a)?;
                        self.read::<4, W>(a, watch)? == value
                    }
                    _ => false,
                };
                let stored = if held { self.write::<4, W>(a, b, watch) } else { Ok(()) };
                return self.finish(i, after, u32::from(!held), stored);
            }
            Op::Csrrw | Op::Csrrs | Op::Csrrc | Op::Csrrwi | Op::Csrrsi | Op::Csrrci => {
                let operand = if matches!(i.op, Op::Csrrw | Op::Csrrs | Op::Csrrc) { a } else { u32::from(i.rs1) };
                let number = i.imm as u32;
                let replaces = matches!(i.op, Op::Csrrw | Op::Csrrwi);
                let writes = replaces || i.rs1 != 0;
                let old = if i.rd == NOWHERE && replaces { Some(0) } else { self.csr_read(number) };
                let Some(old) = old else { return Err(self.raise(Cause::Illegal, word, false)) };
                if writes {
                    let new = match i.op {
                        Op::Csrrw | Op::Csrrwi => operand,
                        Op::Csrrs | Op::Csrrsi => old | operand,
                        _ => old & !operand,
                    };
                    if !self.csr_write(number, new) {
                        return Err(self.raise(Cause::Illegal, word, false));
                    }
                }
                self.registers.x[i.rd as usize & 63] = old;
            }
            _ => {
                self.aligned(a, if self.like_qemu { Cause::LoadMisaligned } else { Cause::StoreMisaligned })?;
                self.may_change(pc, a)?;
                let old = self.read::<4, W>(a, watch)?;
                let new = match i.op {
                    Op::AmoSwap => b,
                    Op::AmoAdd => old.wrapping_add(b),
                    Op::AmoXor => old ^ b,
                    Op::AmoAnd => old & b,
                    Op::AmoOr => old | b,
                    Op::AmoMin => (old as i32).min(b as i32) as u32,
                    Op::AmoMax => (old as i32).max(b as i32) as u32,
                    Op::AmoMinu => old.min(b),
                    _ => old.max(b),
                };
                let stored = self.write::<4, W>(a, new, watch);
                return self.finish(i, after, old, stored);
            }
        }
        self.registers.pc = after;
        Ok(())
    }

    /// The end of an atomic instruction. As after a plain store, it is over also when a device was written and the machine stops to
    /// look at its alarm. Only an exception leaves everything as it was.
    fn finish(&mut self, i: Instruction, after: u32, result: u32, stored: Result<(), Trouble>) -> Result<(), Trouble> {
        if stored.is_ok() || !matches!(self.trouble, Break::Exception(_)) {
            self.registers.x[i.rd as usize & 63] = result;
            self.registers.pc = after;
        }
        stored
    }

    /// QEMU translates instructions in blocks and counts a block when it enters it. Waiting leaves the block in the middle, so
    /// what comes after it is counted although it was not executed, and once more when it is. This is how many those are.
    fn rest_of_block(&self, after: u32) -> u64 {
        let mut pc = after;
        let mut count = 0;
        // A block stays on a page of memory, and does not go further than up to the next alarm.
        while self.instructions + count < self.end && pc >> 12 == after.wrapping_sub(4) >> 12 {
            let next = decode(self.bus.peek_word(pc));
            count += 1;
            if next.op.ends_block() {
                break;
            }
            pc = pc.wrapping_add(u32::from(next.length));
        }
        count
    }

    /// Whether QEMU translates the instruction there alone, because memory protection splits a page that it is on. It cannot tell
    /// later where in the program such a block is from. So if it fails, it stays counted, and see `like_qemu`.
    #[cold]
    fn alone(&mut self, pc: u32) -> bool {
        let last = if is_compressed(self.bus.peek_word(pc) as u16) { pc + 1 } else { pc + 3 };
        self.protection.splits_page(pc) || self.protection.splits_page(last)
    }

    /// An atomic instruction that may not do what it wants is a matter of storing.
    fn may_change(&mut self, pc: u32, address: u32) -> Result<(), Trouble> {
        if self.data_of_machine_mode() || self.protection.may_write(address, 4) {
            return Ok(());
        }
        let blames_load = self.like_qemu && !self.protection.may_read(address, 4) && self.alone(pc);
        Err(self.raise(if blames_load { Cause::LoadFault } else { Cause::StoreFault }, address, false))
    }

    fn aligned(&mut self, address: u32, cause: Cause) -> Result<(), Trouble> {
        if address.is_multiple_of(4) { Ok(()) } else { Err(self.raise(cause, address, false)) }
    }

    #[cold]
    fn raise(&mut self, cause: Cause, value: u32, counted: bool) -> Trouble {
        self.trouble = Break::Exception(Exception { cause, value, counted });
        Trouble
    }

    #[cold]
    fn stop(&mut self, stop: Stop) -> Trouble {
        self.trouble = Break::Stop(stop);
        Trouble
    }

    // -------------------------------------------------------------------------------------------------------------- memory

    /// Whether loads and stores have the rights of machine mode now
    #[inline(always)]
    fn data_of_machine_mode(&self) -> bool {
        let r = &self.registers;
        r.machine_mode && (r.status & MPRV == 0 || r.status & MPP != 0)
    }

    #[inline(always)]
    fn read<const SIZE: u32, W: Watch>(&mut self, address: u32, watch: &mut W) -> Result<u32, Trouble> {
        let machine = self.data_of_machine_mode();
        let doubt = if machine { !address.is_multiple_of(SIZE) } else { !self.protection.may_read(address, SIZE) };
        if doubt && let Some(at) = self.protection.refuses(address, SIZE, protection::READ, machine) {
            return Err(self.raise(Cause::LoadFault, at, false));
        }
        if let Some(value) = self.bus.ram_read::<SIZE>(address) {
            watch.read(self.nanoseconds(), address, SIZE);
            return Ok(value);
        }
        let now = self.nanoseconds();
        self.bus.device_read(address, now).ok_or_else(|| self.stop(Stop::Unmapped(address)))
    }

    #[inline(always)]
    fn write<const SIZE: u32, W: Watch>(&mut self, address: u32, value: u32, watch: &mut W) -> Result<(), Trouble> {
        let machine = self.data_of_machine_mode();
        let doubt = if machine { !address.is_multiple_of(SIZE) } else { !self.protection.may_write(address, SIZE) };
        if doubt && let Some(at) = self.protection.refuses(address, SIZE, protection::WRITE, machine) {
            return Err(self.raise(Cause::StoreFault, at, false));
        }
        if self.bus.ram_write::<SIZE>(address, value) {
            watch.write(self.nanoseconds(), address, SIZE);
            if (address.wrapping_sub(RAM) / 2) < self.code.len() as u32 {
                self.code_changed(address);
            }
            return Ok(());
        }
        let now = self.nanoseconds();
        match self.bus.device_write(address, value, now) {
            None => Err(self.stop(Stop::Unmapped(address))),
            Some(Some(status)) => Err(self.stop(Stop::Exit(status))),
            Some(None) => {
                self.look = true;
                Err(self.stop(Stop::Time)) // perhaps there is another alarm
            }
        }
    }

    /// Changes the memory from outside. False if there is not that much.
    pub fn poke(&mut self, address: u32, bytes: &[u8]) -> bool {
        let Some(place) = self.bus.ram_mut(address, bytes.len()) else { return false };
        place.copy_from_slice(bytes);
        for at in (address..).take(bytes.len()).step_by(4) {
            if (at.wrapping_sub(RAM) / 2) < self.code.len() as u32 {
                self.code_changed(at);
            }
        }
        true
    }

    /// Changes a bit from outside, as radiation does.
    pub fn flip(&mut self, address: u32, bit: u32) -> bool {
        let Some(byte) = self.bus.ram_mut(address, 1) else { return false };
        byte[0] ^= 1 << (bit & 7);
        if (address.wrapping_sub(RAM) / 2) < self.code.len() as u32 {
            self.code_changed(address);
        }
        true
    }

    #[cold]
    fn code_changed(&mut self, address: u32) {
        // Four bytes can belong to an instruction that begins two bytes before them.
        let first = (address.saturating_sub(2)).max(RAM) & !1;
        for at in (first..address + 4).step_by(2) {
            let word = self.bus.peek_word(at);
            if let Some(slot) = Arc::make_mut(&mut self.code).get_mut(((at - RAM) / 2) as usize) {
                *slot = decode(word);
            }
        }
    }

    // ------------------------------------------------------------------------------------------ control and status registers

    fn csr_read(&self, number: u32) -> Option<u32> {
        let r = &self.registers;
        if !r.machine_mode {
            // Only counters, and only those that are allowed
            let counter = number & 0x1f;
            let open = matches!(number, 0xc00..=0xc02 | 0xc80..=0xc82) && r.counters_for_user.iter().all(|c| c >> counter & 1 != 0);
            if !open {
                return None;
            }
        }
        self.csr_value(number)
    }

    fn csr_value(&self, number: u32) -> Option<u32> {
        let r = &self.registers;
        let now = self.nanoseconds();
        Some(match number {
            0x300 => r.status,
            0x301 => ISA,
            0x302 => r.ignored[0],
            0x303 => r.ignored[1],
            0x180 => r.ignored[2],
            0x304 => r.enabled,
            0x305 => r.vector,
            0x306 => r.counters_for_user[0],
            0x106 => r.counters_for_user[1],
            0x340 => r.scratch,
            0x341 => r.epc,
            0x342 => r.cause,
            0x343 => r.value,
            0x344 => self.pending(),
            0x3a0..=0x3a3 => self.protection.config(number as usize - 0x3a0),
            0x3b0..=0x3bf => self.protection.address(number as usize - 0x3b0),
            0xb00 | 0xc00 => now as u32,
            0xb80 | 0xc80 => (now >> 32) as u32,
            0xc01 => bus::clock_at(now) as u32,
            0xc81 => (bus::clock_at(now) >> 32) as u32,
            0xb02 | 0xc02 => self.instructions as u32,
            0xb82 | 0xc82 => (self.instructions >> 32) as u32,
            0xf11..=0xf14 | 0x310 => 0,
            _ => return None,
        })
    }

    /// Whether there is such a register and it can be written now.
    fn csr_write(&mut self, number: u32, value: u32) -> bool {
        if !self.registers.machine_mode {
            return false;
        }
        let r = &mut self.registers;
        match number {
            0x300 => {
                r.status = r.status & !STATUS_BITS | value & STATUS_BITS;
                if r.status & MPP != MPP {
                    r.status &= !MPP; // supervisor mode, which is not there, becomes user mode
                }
            }
            0x301 => {}
            0x302 => r.ignored[0] = value,
            0x303 => r.ignored[1] = value,
            0x180 => r.ignored[2] = value,
            0x304 => r.enabled = value & (SOFTWARE | TIMER | EXTERNAL),
            0x305 => r.vector = value & !2,
            0x306 => r.counters_for_user[0] = value,
            0x106 => r.counters_for_user[1] = value,
            0x340 => r.scratch = value,
            0x341 => r.epc = if self.like_qemu { value } else { value & !1 },
            0x342 => r.cause = value,
            0x343 => r.value = value,
            0x344 => {}
            0x3a0..=0x3a3 => self.protection.set_config(number as usize - 0x3a0, value),
            0x3b0..=0x3bf => self.protection.set_address(number as usize - 0x3b0, value),
            _ => return false,
        }
        self.look = true;
        true
    }
}

#[cfg(test)]
mod tests {
    //! The same programs do the same in QEMU 9.2.4, except for the one at an odd address, see docs/qemu.md.

    use super::*;

    const CLINT: u32 = 0x0200_0000;
    const WORD: u32 = RAM + 0x100;
    /// Where the programs here have their handler
    const HANDLER: u32 = RAM + 0x80;

    /// A machine with a program at its start, words as clang's assembler makes them. An ebreak ends it, in the handler.
    fn after(program: &[u32], registers: &[(usize, u32)]) -> Machine {
        let mut machine = Machine::new(4096, 0);
        let bytes: Vec<u8> = program.iter().flat_map(|word| word.to_le_bytes()).collect();
        assert!(machine.poke(RAM, &bytes) && machine.poke(HANDLER, &0x1050_0073_u32.to_le_bytes()) && machine.poke(WORD, &7_u32.to_le_bytes()));
        machine.registers.vector = HANDLER;
        for &(number, value) in registers {
            machine.registers.x[number] = value;
        }
        assert_eq!(machine.run(1000), Stop::Idle, "it has to get to the wfi in the handler, not to run on and on");
        machine
    }

    #[test]
    fn atomic_instructions_on_a_device_are_over_after_one_time() {
        let machine = after(&[0x40b5_262f, 0x0005_2683, 0x0010_0073], &[(10, CLINT), (11, 1)]); // amoor.w a2, a1, (a0); lw a3, 0(a0); ebreak
        assert_eq!((machine.register(12), machine.register(13)), (0, 1), "what was there before, and what is there now");
        let machine = after(&[0x1005_26af, 0x18b5_262f, 0x0005_2683, 0x0010_0073], &[(10, CLINT), (11, 1)]); // lr.w a3, (a0); sc.w a2, a1, (a0); ...
        assert_eq!((machine.register(12), machine.register(13)), (0, 1), "it has stored, and says so");
        // One that may not store has done nothing, and is where the handler finds it.
        let machine = after(&[0x40b5_262f], &[(10, WORD + 1), (12, 5)]);
        assert_eq!((machine.register(12), machine.registers.epc, machine.registers.cause), (5, RAM, Cause::StoreMisaligned as u32));
    }

    #[test]
    fn machine_mode_can_load_and_store_with_the_rights_of_a_user() {
        let user = 1 << 17; // mstatus.MPRV, with user mode as the mode before
        // csrw mstatus, t0; then one access to a word that no entry allows; ebreak
        for (access, cause) in [(0x0005_2583, Cause::LoadFault), (0x00b5_2023, Cause::StoreFault), (0x40b5_262f, Cause::StoreFault)] {
            let machine = after(&[0x3002_9073, access, 0x0010_0073], &[(5, user), (10, WORD)]);
            assert_eq!((machine.registers.cause, machine.registers.epc, machine.registers.value), (cause as u32, RAM + 4, WORD), "{access:08x}");
            let machine = after(&[0x3002_9073, access, 0x0010_0073], &[(5, user | MPP), (10, WORD)]);
            assert_eq!(machine.registers.cause, Cause::Breakpoint as u32, "{access:08x} with machine mode as the mode before");
        }
    }

    #[test]
    fn the_rights_of_a_user_end_when_a_user_goes_on() {
        // csrw pmpaddr0, t2; csrw pmpcfg0, t3: a user may do everything; csrw mstatus, t0; csrw mepc, t1; mret, and there an ecall
        let program = [0x3b03_9073, 0x3a0e_1073, 0x3002_9073, 0x3413_1073, 0x3020_0073, 0x0000_0073];
        for (before, cause, left) in [(0, Cause::CallFromUser, 0), (MPP, Cause::CallFromMachine, 1 << 17)] {
            let machine = after(&program, &[(7, u32::MAX), (28, 0x1f), (5, 1 << 17 | before), (6, RAM + 20)]);
            assert_eq!((machine.registers.cause, machine.registers.status & 1 << 17), (cause as u32, left));
        }
    }
}
