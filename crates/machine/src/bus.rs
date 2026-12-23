//! Memory and devices, at the addresses of QEMU's `virt` board.

use std::collections::VecDeque;

pub const RAM: u32 = 0x8000_0000;
/// A page far behind the program, in which whoever starts the machine can leave something for it.
pub const NOTES: u32 = 0x8700_0000;
const NOTES_SIZE: usize = 4096;

const SWITCH: u32 = 0x0010_0000;
const CLINT: u32 = 0x0200_0000;
const PLIC: u32 = 0x0c00_0000;
const UART: u32 = 0x1000_0000;
const UART_SOURCE: usize = 10;

/// The clock counts at 10 MHz.
pub fn clock_at(nanoseconds: u64) -> u64 {
    nanoseconds / 100
}

#[derive(Clone, PartialEq, Eq)]
pub struct Clock {
    compare: u64,
    /// When the alarm rings, in nanoseconds; `None` if it has rung since it was set.
    pub alarm: Option<u64>,
    pub rings: bool,
    /// A software interrupt was asked for.
    pub software: bool,
}

impl Clock {
    pub fn ring(&mut self) {
        self.alarm = None;
        self.rings = true;
    }

    fn set(&mut self, compare: u64, now: u64) {
        self.compare = compare;
        let clock = clock_at(now);
        self.rings = compare <= clock;
        // From this moment on, as QEMU does it, and not from the last tick of the clock.
        self.alarm = if self.rings { None } else { (compare - clock).checked_mul(100).and_then(|wait| wait.checked_add(now)) };
    }
}

/// The interrupt controller, for one processor in machine mode.
#[derive(Clone, PartialEq, Eq)]
pub struct Interrupts {
    priority: [u32; 96],
    enabled: [u32; 3],
    threshold: u32,
    /// Handed to the program, and not yet completed. The controller holds back the next one from the same source.
    claimed: [u32; 3],
}

impl Interrupts {
    fn best(&self, uart: bool) -> usize {
        let open = uart && self.enabled[UART_SOURCE / 32] & !self.claimed[UART_SOURCE / 32] & 1 << UART_SOURCE != 0;
        if open && self.priority[UART_SOURCE] > self.threshold { UART_SOURCE } else { 0 }
    }

    pub fn waiting(&self, uart: bool) -> bool {
        self.best(uart) != 0
    }
}

/// A 16550, as far as programs here use it. What the machine prints is collected in `output`.
#[derive(Clone, Default)]
pub struct Uart {
    pub output: Vec<u8>,
    pub input: VecDeque<u8>,
    enabled: u8,
    line: u8,
    scratch: u8,
}

impl Uart {
    pub fn interrupt(&self) -> bool {
        self.enabled & 1 != 0 && !self.input.is_empty()
    }

    fn read(&mut self, register: u32) -> u8 {
        match register {
            0 => self.input.pop_front().unwrap_or(0),
            1 => self.enabled,
            2 => 0xc0 | if self.interrupt() { 4 } else { 1 },
            3 => self.line,
            5 => 0x60 | u8::from(!self.input.is_empty()), // always ready to send
            6 => 0xb0,
            7 => self.scratch,
            _ => 0,
        }
    }

    fn write(&mut self, register: u32, value: u8) {
        let divisor = self.line & 0x80 != 0;
        match register {
            0 if !divisor => self.output.push(value),
            1 if !divisor => self.enabled = value & 15,
            3 => self.line = value,
            7 => self.scratch = value,
            _ => {}
        }
    }
}

#[derive(Clone)]
pub struct Bus {
    ram: Vec<u8>,
    notes: Box<[u8; NOTES_SIZE]>,
    pub(crate) clock: Clock,
    pub(crate) interrupts: Interrupts,
    pub uart: Uart,
}

impl Bus {
    pub(crate) fn new(memory: usize) -> Self {
        Bus {
            ram: vec![0; memory.max(8)],
            notes: Box::new([0; NOTES_SIZE]),
            clock: Clock { compare: 0, alarm: None, rings: false, software: false },
            interrupts: Interrupts { priority: [0; 96], enabled: [0; 3], threshold: 0, claimed: [0; 3] },
            uart: Uart::default(),
        }
    }

    pub(crate) fn same_state(&self, other: &Bus) -> bool {
        self.clock == other.clock
            && self.interrupts == other.interrupts
            && self.uart.input == other.uart.input
            && (self.uart.enabled, self.uart.line, self.uart.scratch) == (other.uart.enabled, other.uart.line, other.uart.scratch)
            && self.ram == other.ram
            && self.notes == other.notes
    }

    /// The bytes at an address, if they are all in the RAM or on the page for notes.
    pub fn ram(&self, address: u32, size: usize) -> Option<&[u8]> {
        let at = address.wrapping_sub(RAM) as usize;
        if at < self.ram.len() {
            return self.ram.get(at..at.checked_add(size)?);
        }
        let at = address.wrapping_sub(NOTES) as usize;
        self.notes.get(at..at.checked_add(size)?)
    }

    pub fn ram_mut(&mut self, address: u32, size: usize) -> Option<&mut [u8]> {
        let at = address.wrapping_sub(RAM) as usize;
        if at < self.ram.len() {
            return self.ram.get_mut(at..at.checked_add(size)?);
        }
        let at = address.wrapping_sub(NOTES) as usize;
        self.notes.get_mut(at..at.checked_add(size)?)
    }

    pub(crate) fn is_ram(&self, address: u32) -> bool {
        self.ram(address, 2).is_some()
    }

    /// Four bytes for the decoder. Zeros where nothing is, which is no instruction.
    pub fn peek_word(&self, address: u32) -> u32 {
        u32::from_le_bytes(std::array::from_fn(|i| self.ram(address.wrapping_add(i as u32), 1).map_or(0, |b| b[0])))
    }

    #[inline(always)]
    pub(crate) fn ram_read<const SIZE: u32>(&self, address: u32) -> Option<u32> {
        let at = address.wrapping_sub(RAM) as usize;
        let bytes = match self.ram.get(at..at.wrapping_add(SIZE as usize)) {
            Some(bytes) => bytes,
            None => self.far(address, SIZE as usize)?,
        };
        Some(match SIZE {
            1 => u32::from(bytes[0]),
            2 => u32::from(u16::from_le_bytes([bytes[0], bytes[1]])),
            _ => u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        })
    }

    #[cold]
    fn far(&self, address: u32, size: usize) -> Option<&[u8]> {
        let at = address.wrapping_sub(NOTES) as usize;
        self.notes.get(at..at.checked_add(size)?)
    }

    #[inline(always)]
    pub(crate) fn ram_write<const SIZE: u32>(&mut self, address: u32, value: u32) -> bool {
        let at = address.wrapping_sub(RAM) as usize;
        let value = value.to_le_bytes();
        if let Some(bytes) = self.ram.get_mut(at..at.wrapping_add(SIZE as usize)) {
            bytes.copy_from_slice(&value[..SIZE as usize]);
            return true;
        }
        let at = address.wrapping_sub(NOTES) as usize;
        if let Some(bytes) = self.notes.get_mut(at..at.wrapping_add(SIZE as usize)) {
            bytes.copy_from_slice(&value[..SIZE as usize]);
            return true;
        }
        false
    }

    #[cold]
    pub(crate) fn device_read(&mut self, address: u32, now: u64) -> Option<u32> {
        let clock = clock_at(now);
        Some(match address {
            SWITCH => 0,
            CLINT => u32::from(self.clock.software),
            0x0200_4000 => self.clock.compare as u32,
            0x0200_4004 => (self.clock.compare >> 32) as u32,
            0x0200_bff8 => clock as u32,
            0x0200_bffc => (clock >> 32) as u32,
            _ if (PLIC..PLIC + 4 * 96).contains(&address) => self.interrupts.priority[(address - PLIC) as usize / 4],
            _ if (PLIC + 0x2000..PLIC + 0x200c).contains(&address) => self.interrupts.enabled[(address - PLIC - 0x2000) as usize / 4],
            0x0c20_0000 => self.interrupts.threshold,
            0x0c20_0004 => {
                let source = self.interrupts.best(self.uart.interrupt());
                self.interrupts.claimed[source / 32] |= u32::from(source != 0) << (source % 32);
                source as u32
            }
            _ if (UART..UART + 8).contains(&address) => u32::from(self.uart.read(address - UART)),
            _ => return None,
        })
    }

    /// `None`: there is no such device. Otherwise the status if this switched the machine off.
    #[cold]
    pub(crate) fn device_write(&mut self, address: u32, value: u32, now: u64) -> Option<Option<u32>> {
        match address {
            SWITCH => match value & 0xffff {
                0x5555 => return Some(Some(0)),
                0x3333 => return Some(Some(value >> 16)),
                _ => {}
            },
            CLINT => self.clock.software = value & 1 != 0,
            0x0200_4000 => self.clock.set(self.clock.compare & !0xffff_ffff | u64::from(value), now),
            0x0200_4004 => self.clock.set(self.clock.compare & 0xffff_ffff | u64::from(value) << 32, now),
            _ if (PLIC..PLIC + 4 * 96).contains(&address) => self.interrupts.priority[(address - PLIC) as usize / 4] = value & 7,
            _ if (PLIC + 0x2000..PLIC + 0x200c).contains(&address) => self.interrupts.enabled[(address - PLIC - 0x2000) as usize / 4] = value,
            0x0c20_0000 => self.interrupts.threshold = value & 7,
            0x0c20_0004 => {
                let source = value as usize;
                if source < 96 && self.interrupts.enabled[source / 32] >> (source % 32) & 1 != 0 {
                    self.interrupts.claimed[source / 32] &= !(1 << (source % 32));
                }
            }
            _ if (UART..UART + 8).contains(&address) => self.uart.write(address - UART, value as u8),
            _ => return None,
        }
        Some(None)
    }
}
