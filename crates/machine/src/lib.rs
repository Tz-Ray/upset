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

pub use bus::{RAM, Uart};
pub use decode::{Instruction, Op, decode};

use bus::Bus;
use decode::{NOWHERE, is_compressed};
use protection::Protection;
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
struct Exception {
    cause: Cause,
    value: u32,
    counted: bool,
}

/// Something ended the instruction early.
enum Break {
    Exception(Exception),
    Stop(Stop),
}

impl From<Exception> for Break {
    fn from(e: Exception) -> Self {
        Break::Exception(e)
    }
}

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
/// What a program can change in mstatus. There is no floating point, but the bits that switch it on and off can be written.
const STATUS_BITS: u32 = 0x007e_79aa;

/// QEMU starts in a ROM. Its six instructions take time and leave the entry in t0, and their own address, plus 0x28, in a2.
/// (Also the address of a device tree in a1, which is 0 here.)
const BOOT_INSTRUCTIONS: u64 = 6;
const BOOT_A2: u32 = 0x1028;

/// RV32 with A, C, I, M, S and U. There is no supervisor mode, but QEMU's processor has one and says so, and programs do more
/// after a look at this. The registers they set then exist here, and do nothing.
const ISA: u32 = 1 << 30 | 1 | 1 << 2 | 1 << 8 | 1 << 12 | 1 << 18 | 1 << 20;

#[derive(Clone, PartialEq, Eq)]
struct Registers {
    /// The last one swallows what is written to x0.
    x: [u32; 33],
    pc: u32,
    machine_mode: bool,
    reserved: Option<u32>,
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
    code: Arc<Vec<Instruction>>,
    /// Interrupts have to be looked at before the next instruction.
    look: bool,
    /// Up to here, in instructions, nothing can come from outside.
    end: u64,
    /// Do what QEMU 9.2 does also where the manual says something else, to compare the two:
    ///
    /// - The lowest bit of mepc is always 0, but QEMU keeps what is written, and then returns to an odd address.
    /// - QEMU counts too many instructions when the processor waits, see [`Machine::rest_of_block`].
    pub like_qemu: bool,
    /// Every trap is added here, if there is a list.
    pub log: Option<Vec<Trap>>,
}

impl Machine {
    /// `memory` bytes of RAM. An instruction takes 2 to the power of `shift` nanoseconds.
    pub fn new(memory: usize, shift: u32) -> Self {
        Machine {
            registers: Registers {
                x: [0; 33],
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
            code: Arc::new(Vec::new()),
            look: true,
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
        self.code = Arc::new((RAM..end).step_by(2).map(|at| decode(self.bus.peek_word(at))).collect());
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

    /// Whether both will do the same from now on. The clock counts, but not what the program has printed so far.
    pub fn same_state(&self, other: &Machine) -> bool {
        self.registers == other.registers
            && self.protection == other.protection
            && self.instructions == other.instructions
            && self.waited == other.waited
            && self.shift == other.shift
            && self.bus.same_state(&other.bus)
    }

    /// Runs until the clock shows this many nanoseconds or the machine stops. It can end up to one instruction later, or
    /// much later if it waited for an alarm.
    pub fn run(&mut self, until: u64) -> Stop {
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
            if let Err(stop) = self.some(count) {
                return stop;
            }
        }
    }

    /// At most `count` instructions, fewer if the alarm was changed or the processor had to wait.
    fn some(&mut self, count: u64) -> Result<(), Stop> {
        self.end = self.instructions + count;
        while self.instructions < self.end {
            if self.look {
                self.look = false;
                self.interrupt();
            }
            self.instructions += 1;
            match self.step() {
                Ok(()) => {}
                Err(Break::Exception(e)) => {
                    if !e.counted {
                        self.instructions -= 1;
                    }
                    self.trap(e.cause as u32, e.value);
                }
                Err(Break::Stop(Stop::Time)) => return Ok(()), // something changed about time
                Err(Break::Stop(stop)) => return Err(stop),
            }
        }
        Ok(())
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

    fn fetch(&mut self) -> Result<Instruction, Exception> {
        let pc = self.registers.pc;
        let fault = |value| Exception { cause: Cause::FetchFault, value, counted: false };
        let at = if pc & 1 == 0 { pc.wrapping_sub(RAM) / 2 } else { u32::MAX }; // odd only if like QEMU
        let decoded = self.code.get(at as usize).copied();
        if !self.registers.machine_mode {
            if !self.protection.may_execute(pc, 2) {
                return Err(fault(pc));
            }
            let length = decoded.map_or_else(|| if is_compressed(self.bus.peek_word(pc) as u16) { 2 } else { 4 }, |i| u32::from(i.length));
            if length == 4 && !self.protection.may_execute(pc + 2, 2) {
                return Err(fault(pc + 2));
            }
        }
        match decoded {
            Some(instruction) => Ok(instruction),
            None if self.bus.is_ram(pc) => Ok(decode(self.bus.peek_word(pc))),
            None => Err(fault(pc)),
        }
    }

    #[inline(always)]
    fn step(&mut self) -> Result<(), Break> {
        let i = self.fetch()?;
        let pc = self.registers.pc;
        let after = pc.wrapping_add(u32::from(i.length));
        let x = &mut self.registers.x;
        let (a, b, imm) = (x[i.rs1 as usize], x[i.rs2 as usize], i.imm as u32);
        let mut next = after;
        macro_rules! set {
            ($value:expr) => {
                x[i.rd as usize] = $value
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
                let value = self.read::<1>(a.wrapping_add(imm))?;
                self.registers.x[i.rd as usize] = value as i8 as u32;
            }
            Op::Lbu => {
                let value = self.read::<1>(a.wrapping_add(imm))?;
                self.registers.x[i.rd as usize] = value;
            }
            Op::Lh => {
                let value = self.read::<2>(a.wrapping_add(imm))?;
                self.registers.x[i.rd as usize] = value as i16 as u32;
            }
            Op::Lhu => {
                let value = self.read::<2>(a.wrapping_add(imm))?;
                self.registers.x[i.rd as usize] = value;
            }
            Op::Lw => {
                let value = self.read::<4>(a.wrapping_add(imm))?;
                self.registers.x[i.rd as usize] = value;
            }
            Op::Sb | Op::Sh | Op::Sw => {
                self.registers.pc = after;
                let at = a.wrapping_add(imm);
                let done = match i.op {
                    Op::Sb => self.write::<1>(at, b),
                    Op::Sh => self.write::<2>(at, b),
                    _ => self.write::<4>(at, b),
                };
                if let Err(Break::Exception(_)) = done {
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
            Op::Mulh => set!((i64::from(a as i32) * i64::from(b as i32) >> 32) as u32),
            Op::Mulhsu => set!((i64::from(a as i32) * i64::from(b) >> 32) as u32),
            Op::Mulhu => set!((u64::from(a) * u64::from(b) >> 32) as u32),
            Op::Div => set!(if b == 0 { u32::MAX } else { (a as i32).wrapping_div(b as i32) as u32 }),
            Op::Divu => set!(a.checked_div(b).unwrap_or(u32::MAX)),
            Op::Rem => set!(if b == 0 { a } else { (a as i32).wrapping_rem(b as i32) as u32 }),
            Op::Remu => set!(a.checked_rem(b).unwrap_or(a)),
            Op::Fence => {}
            Op::Illegal => return Err(Exception { cause: Cause::Illegal, value: imm, counted: true }.into()),
            _ => return self.special(i, after),
        }
        self.registers.pc = next;
        Ok(())
    }

    /// The rare ones, kept out of the way.
    #[cold]
    #[inline(never)]
    fn special(&mut self, i: Instruction, after: u32) -> Result<(), Break> {
        let (pc, machine) = (self.registers.pc, self.registers.machine_mode);
        let (a, b) = (self.registers.x[i.rs1 as usize], self.registers.x[i.rs2 as usize]);
        let word = self.bus.peek_word(pc);
        let illegal = |counted| Exception { cause: Cause::Illegal, value: word, counted };
        match i.op {
            Op::Ecall => {
                let cause = if machine { Cause::CallFromMachine } else { Cause::CallFromUser };
                return Err(Exception { cause, value: 0, counted: true }.into());
            }
            Op::Ebreak => return Err(Exception { cause: Cause::Breakpoint, value: pc, counted: true }.into()),
            Op::Mret => {
                if !machine {
                    return Err(illegal(false).into());
                }
                let r = &mut self.registers;
                r.machine_mode = r.status & MPP != 0;
                r.status = r.status & !(MIE | MPP) | MPIE | if r.status & MPIE != 0 { MIE } else { 0 };
                r.pc = r.epc;
                self.look = true;
                return Ok(());
            }
            Op::Wfi => {
                if !machine {
                    return Err(illegal(false).into());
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
                let Some(alarm) = self.bus.clock.alarm else { return Err(Break::Stop(Stop::Idle)) };
                self.waited += alarm.saturating_sub(self.nanoseconds());
                return Err(Break::Stop(Stop::Time));
            }
            Op::SfenceVma => {
                if !machine {
                    return Err(illegal(false).into());
                }
            }
            Op::LrW => {
                self.aligned(a, Cause::LoadMisaligned)?;
                let value = self.read::<4>(a)?;
                self.registers.reserved = Some(a);
                self.registers.x[i.rd as usize] = value;
            }
            Op::ScW => {
                self.aligned(a, Cause::StoreMisaligned)?;
                let held = self.registers.reserved.take() == Some(a);
                if held {
                    self.write::<4>(a, b)?;
                }
                self.registers.x[i.rd as usize] = u32::from(!held);
            }
            Op::Csrrw | Op::Csrrs | Op::Csrrc | Op::Csrrwi | Op::Csrrsi | Op::Csrrci => {
                let operand = if matches!(i.op, Op::Csrrw | Op::Csrrs | Op::Csrrc) { a } else { u32::from(i.rs1) };
                let number = i.imm as u32;
                let replaces = matches!(i.op, Op::Csrrw | Op::Csrrwi);
                let writes = replaces || i.rs1 != 0;
                let old = if i.rd == NOWHERE && replaces { Some(0) } else { self.csr_read(number) };
                let Some(old) = old else { return Err(illegal(false).into()) };
                if writes {
                    let new = match i.op {
                        Op::Csrrw | Op::Csrrwi => operand,
                        Op::Csrrs | Op::Csrrsi => old | operand,
                        _ => old & !operand,
                    };
                    if !self.csr_write(number, new) {
                        return Err(illegal(false).into());
                    }
                }
                self.registers.x[i.rd as usize] = old;
            }
            _ => {
                self.aligned(a, Cause::StoreMisaligned)?;
                if !machine && !self.protection.may_write(a, 4) {
                    return Err(Exception { cause: Cause::StoreFault, value: a, counted: false }.into());
                }
                let old = self.read::<4>(a)?;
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
                self.write::<4>(a, new)?;
                self.registers.x[i.rd as usize] = old;
            }
        }
        self.registers.pc = after;
        Ok(())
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

    fn aligned(&self, address: u32, cause: Cause) -> Result<(), Exception> {
        if address.is_multiple_of(4) { Ok(()) } else { Err(Exception { cause, value: address, counted: false }) }
    }

    // -------------------------------------------------------------------------------------------------------------- memory

    #[inline(always)]
    fn read<const SIZE: u32>(&mut self, address: u32) -> Result<u32, Break> {
        if !self.registers.machine_mode && !self.protection.may_read(address, SIZE) {
            return Err(Exception { cause: Cause::LoadFault, value: address, counted: false }.into());
        }
        if let Some(value) = self.bus.ram_read::<SIZE>(address) {
            return Ok(value);
        }
        let now = self.nanoseconds();
        self.bus.device_read(address, now).ok_or(Break::Stop(Stop::Unmapped(address)))
    }

    #[inline(always)]
    fn write<const SIZE: u32>(&mut self, address: u32, value: u32) -> Result<(), Break> {
        if !self.registers.machine_mode && !self.protection.may_write(address, SIZE) {
            return Err(Exception { cause: Cause::StoreFault, value: address, counted: false }.into());
        }
        if self.bus.ram_write::<SIZE>(address, value) {
            if (address.wrapping_sub(RAM) / 2) < self.code.len() as u32 {
                self.code_changed(address);
            }
            return Ok(());
        }
        let now = self.nanoseconds();
        match self.bus.device_write(address, value, now) {
            None => Err(Break::Stop(Stop::Unmapped(address))),
            Some(Some(status)) => Err(Break::Stop(Stop::Exit(status))),
            Some(None) => {
                self.look = true;
                Err(Break::Stop(Stop::Time)) // perhaps there is another alarm
            }
        }
    }

    /// Changes a byte from outside, as radiation does.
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
