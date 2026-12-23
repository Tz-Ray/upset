//! From instruction words to something quick to execute. Compressed instructions become the ones they stand for.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[rustfmt::skip]
pub enum Op {
    Illegal,
    Lui, Auipc, Jal, Jalr,
    Beq, Bne, Blt, Bge, Bltu, Bgeu,
    Lb, Lh, Lw, Lbu, Lhu, Sb, Sh, Sw,
    Addi, Slti, Sltiu, Xori, Ori, Andi, Slli, Srli, Srai,
    Add, Sub, Sll, Slt, Sltu, Xor, Srl, Sra, Or, And,
    Mul, Mulh, Mulhsu, Mulhu, Div, Divu, Rem, Remu,
    LrW, ScW, AmoSwap, AmoAdd, AmoXor, AmoAnd, AmoOr, AmoMin, AmoMax, AmoMinu, AmoMaxu,
    Fence, Ecall, Ebreak, Mret, Wfi, SfenceVma,
    Csrrw, Csrrs, Csrrc, Csrrwi, Csrrsi, Csrrci,
}

impl Op {
    /// Whether QEMU ends a block of instructions with this one, because something else than the next one may follow, or
    /// because it changes how the next ones work.
    pub fn ends_block(self) -> bool {
        use Op::*;
        matches!(self, Illegal | Jal | Jalr | Beq | Bne | Blt | Bge | Bltu | Bgeu | Ecall | Ebreak | Mret)
            || matches!(self, Csrrw | Csrrs | Csrrc | Csrrwi | Csrrsi | Csrrci)
    }
}

/// Results for x0 go here, a register nobody reads.
pub const NOWHERE: u8 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub op: Op,
    /// `NOWHERE` instead of 0, but for CSR instructions both are kept apart by [`Instruction::imm`].
    pub rd: u8,
    pub rs1: u8,
    pub rs2: u8,
    /// 2 or 4 bytes
    pub length: u8,
    /// The immediate; for CSR instructions the number of the register; for illegal ones the word itself.
    pub imm: i32,
}

pub fn is_compressed(low: u16) -> bool {
    low & 3 != 3
}

/// `word` holds the next four bytes; for a compressed instruction the upper two do not matter.
pub fn decode(word: u32) -> Instruction {
    if is_compressed(word as u16) { compressed(word & 0xffff) } else { full(word) }
}

fn bits(word: u32, high: u32, low: u32) -> u32 {
    word >> low & ((1 << (high - low + 1)) - 1)
}

/// The value of `n` bits with a sign.
fn signed(value: u32, n: u32) -> i32 {
    (value << (32 - n)) as i32 >> (32 - n)
}

fn target(rd: u32) -> u8 {
    if rd == 0 { NOWHERE } else { rd as u8 }
}

fn full(word: u32) -> Instruction {
    let (rd, rs1, rs2) = (bits(word, 11, 7), bits(word, 19, 15), bits(word, 24, 20));
    let (three, seven) = (bits(word, 14, 12), bits(word, 31, 25));
    let upper = signed(bits(word, 31, 20), 12);
    let make = |op, imm| Instruction { op, rd: target(rd), rs1: rs1 as u8, rs2: rs2 as u8, length: 4, imm };
    let illegal = make(Op::Illegal, word as i32);
    let choose = |op: Option<Op>, imm| op.map_or(illegal, |op| make(op, imm));
    match word & 0x7f {
        0x37 => make(Op::Lui, (word & 0xffff_f000) as i32),
        0x17 => make(Op::Auipc, (word & 0xffff_f000) as i32),
        0x6f => {
            let offset = bits(word, 31, 31) << 20 | bits(word, 19, 12) << 12 | bits(word, 20, 20) << 11 | bits(word, 30, 21) << 1;
            make(Op::Jal, signed(offset, 21))
        }
        0x67 if three == 0 => make(Op::Jalr, upper),
        0x63 => {
            let offset = bits(word, 31, 31) << 12 | bits(word, 7, 7) << 11 | bits(word, 30, 25) << 5 | bits(word, 11, 8) << 1;
            let op = [Some(Op::Beq), Some(Op::Bne), None, None, Some(Op::Blt), Some(Op::Bge), Some(Op::Bltu), Some(Op::Bgeu)];
            choose(op[three as usize], signed(offset, 13))
        }
        0x03 => {
            let op = [Some(Op::Lb), Some(Op::Lh), Some(Op::Lw), None, Some(Op::Lbu), Some(Op::Lhu), None, None];
            choose(op[three as usize], upper)
        }
        0x23 => {
            let op = [Some(Op::Sb), Some(Op::Sh), Some(Op::Sw), None, None, None, None, None];
            choose(op[three as usize], signed(seven << 5 | rd, 12))
        }
        0x13 => match (three, seven) {
            (0, _) => make(Op::Addi, upper),
            (1, 0) => make(Op::Slli, rs2 as i32),
            (2, _) => make(Op::Slti, upper),
            (3, _) => make(Op::Sltiu, upper),
            (4, _) => make(Op::Xori, upper),
            (5, 0) => make(Op::Srli, rs2 as i32),
            (5, 0x20) => make(Op::Srai, rs2 as i32),
            (6, _) => make(Op::Ori, upper),
            (7, _) => make(Op::Andi, upper),
            _ => illegal,
        },
        0x33 => {
            let plain = [Op::Add, Op::Sll, Op::Slt, Op::Sltu, Op::Xor, Op::Srl, Op::Or, Op::And];
            let multiply = [Op::Mul, Op::Mulh, Op::Mulhsu, Op::Mulhu, Op::Div, Op::Divu, Op::Rem, Op::Remu];
            match (seven, three) {
                (0, _) => make(plain[three as usize], 0),
                (1, _) => make(multiply[three as usize], 0),
                (0x20, 0) => make(Op::Sub, 0),
                (0x20, 5) => make(Op::Sra, 0),
                _ => illegal,
            }
        }
        0x0f if three <= 1 => make(Op::Fence, 0),
        0x2f if three == 2 => match seven >> 2 {
            0x02 if rs2 == 0 => make(Op::LrW, 0),
            0x03 => make(Op::ScW, 0),
            0x01 => make(Op::AmoSwap, 0),
            0x00 => make(Op::AmoAdd, 0),
            0x04 => make(Op::AmoXor, 0),
            0x0c => make(Op::AmoAnd, 0),
            0x08 => make(Op::AmoOr, 0),
            0x10 => make(Op::AmoMin, 0),
            0x14 => make(Op::AmoMax, 0),
            0x18 => make(Op::AmoMinu, 0),
            0x1c => make(Op::AmoMaxu, 0),
            _ => illegal,
        },
        0x73 => match three {
            0 => match word {
                0x0000_0073 => make(Op::Ecall, 0),
                0x0010_0073 => make(Op::Ebreak, 0),
                0x3020_0073 => make(Op::Mret, 0),
                0x1050_0073 => make(Op::Wfi, 0),
                _ if seven == 9 && rd == 0 => make(Op::SfenceVma, 0),
                _ => illegal,
            },
            4 => illegal,
            _ => {
                let op = [Op::Csrrw, Op::Csrrs, Op::Csrrc, Op::Illegal, Op::Csrrwi, Op::Csrrsi, Op::Csrrci];
                make(op[three as usize - 1], bits(word, 31, 20) as i32)
            }
        },
        _ => illegal,
    }
}

fn compressed(word: u32) -> Instruction {
    let make = |op, rd: u32, rs1: u32, rs2: u32, imm: i32| Instruction { op, rd: target(rd), rs1: rs1 as u8, rs2: rs2 as u8, length: 2, imm };
    let illegal = make(Op::Illegal, 0, 0, 0, word as i32);
    let (rd, rs2) = (bits(word, 11, 7), bits(word, 6, 2));
    let (short1, short2) = (bits(word, 9, 7) + 8, bits(word, 4, 2) + 8); // x8 to x15
    let immediate = signed(bits(word, 12, 12) << 5 | rs2, 6);
    let shift = bits(word, 12, 12) << 5 | rs2;
    let of_word = (bits(word, 12, 10) << 3 | bits(word, 6, 6) << 2 | bits(word, 5, 5) << 6) as i32;
    let jump = || {
        let offset = bits(word, 12, 12) << 11
            | bits(word, 11, 11) << 4
            | bits(word, 10, 9) << 8
            | bits(word, 8, 8) << 10
            | bits(word, 7, 7) << 6
            | bits(word, 6, 6) << 7
            | bits(word, 5, 3) << 1
            | bits(word, 2, 2) << 5;
        signed(offset, 12)
    };
    let branch = || {
        let offset = bits(word, 12, 12) << 8 | bits(word, 11, 10) << 3 | bits(word, 6, 5) << 6 | bits(word, 4, 3) << 1 | bits(word, 2, 2) << 5;
        signed(offset, 9)
    };
    match (word & 3, word >> 13) {
        (0, 0) => {
            let n = bits(word, 12, 11) << 4 | bits(word, 10, 7) << 6 | bits(word, 6, 6) << 2 | bits(word, 5, 5) << 3;
            if n == 0 { illegal } else { make(Op::Addi, short2, 2, 0, n as i32) }
        }
        (0, 2) => make(Op::Lw, short2, short1, 0, of_word),
        (0, 6) => make(Op::Sw, 0, short1, short2, of_word),
        (1, 0) => make(Op::Addi, rd, rd, 0, immediate),
        (1, 1) => make(Op::Jal, 1, 0, 0, jump()),
        (1, 2) => make(Op::Addi, rd, 0, 0, immediate),
        (1, 3) if rd == 2 => {
            let n = bits(word, 12, 12) << 9 | bits(word, 6, 6) << 4 | bits(word, 5, 5) << 6 | bits(word, 4, 3) << 7 | bits(word, 2, 2) << 5;
            if n == 0 { illegal } else { make(Op::Addi, 2, 2, 0, signed(n, 10)) }
        }
        (1, 3) if immediate != 0 => make(Op::Lui, rd, 0, 0, immediate << 12),
        (1, 4) => match bits(word, 11, 10) {
            0 if shift < 32 => make(Op::Srli, short1, short1, 0, shift as i32),
            1 if shift < 32 => make(Op::Srai, short1, short1, 0, shift as i32),
            2 => make(Op::Andi, short1, short1, 0, immediate),
            3 if bits(word, 12, 12) == 0 => make([Op::Sub, Op::Xor, Op::Or, Op::And][bits(word, 6, 5) as usize], short1, short1, short2, 0),
            _ => illegal,
        },
        (1, 5) => make(Op::Jal, 0, 0, 0, jump()),
        (1, 6) => make(Op::Beq, 0, short1, 0, branch()),
        (1, 7) => make(Op::Bne, 0, short1, 0, branch()),
        (2, 0) if shift < 32 => make(Op::Slli, rd, rd, 0, shift as i32),
        (2, 2) if rd != 0 => make(Op::Lw, rd, 2, 0, (bits(word, 12, 12) << 5 | bits(word, 6, 4) << 2 | bits(word, 3, 2) << 6) as i32),
        (2, 4) => match (bits(word, 12, 12), rd, rs2) {
            (0, 0, 0) => illegal,
            (0, _, 0) => make(Op::Jalr, 0, rd, 0, 0),
            (0, _, _) => make(Op::Add, rd, 0, rs2, 0),
            (_, 0, 0) => make(Op::Ebreak, 0, 0, 0, 0),
            (_, _, 0) => make(Op::Jalr, 1, rd, 0, 0),
            _ => make(Op::Add, rd, rd, rs2, 0),
        },
        (2, 6) => make(Op::Sw, 0, 2, rs2, (bits(word, 12, 9) << 2 | bits(word, 8, 7) << 6) as i32),
        _ => illegal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words as clang's assembler makes them.
    #[test]
    fn some_words() {
        let is = |word, op, rd, rs1, rs2, imm| {
            let i = decode(word);
            assert_eq!((i.op, i.rd, i.rs1, i.imm), (op, rd, rs1, imm), "{word:08x}");
            if matches!(op, Op::Add | Op::Sw | Op::Beq | Op::Bne | Op::Mul) {
                assert_eq!(i.rs2, rs2, "{word:08x}");
            }
        };
        is(0xff01_0113, Op::Addi, 2, 2, 0, -16); // addi sp, sp, -16
        is(0x0000_1141, Op::Addi, 2, 2, 0, -16); // c.addi sp, -16
        is(0x0000_717d, Op::Addi, 2, 2, 0, -16); // c.addi16sp sp, -16
        is(0x0000_c606, Op::Sw, NOWHERE, 2, 1, 12); // c.swsp ra, 12(sp)
        is(0x0000_40b2, Op::Lw, 1, 2, 0, 12); // c.lwsp ra, 12(sp)
        is(0x0000_8082, Op::Jalr, NOWHERE, 1, 0, 0); // c.jr ra
        is(0x02b5_0533, Op::Mul, 10, 10, 11, 0); // mul a0, a0, a1
        is(0x8000_0537, Op::Lui, 10, 0, 0, i32::MIN); // lui a0, 0x80000
        is(0x0000_0800, Op::Addi, 8, 2, 0, 16); // c.addi4spn s0, sp, 16
        is(0xfe05_0ee3, Op::Beq, 29, 10, 0, -4); // beq a0, zero, -4
        is(0x0000_dd75, Op::Beq, NOWHERE, 10, 0, -4); // c.beqz a0, -4
        is(0x3400_1573, Op::Csrrw, 10, 0, 0, 0x340); // csrrw a0, mscratch, zero
    }

    #[test]
    fn nothing_of_the_64_bit_kind() {
        for word in [0x0000_0003_u32 | 3 << 12, 0x0000_001b, 0x0000_003b] {
            assert_eq!(decode(word).op, Op::Illegal, "{word:08x}");
        }
        assert_eq!(decode(0).op, Op::Illegal);
        assert_eq!(decode(u32::MAX).op, Op::Illegal);
    }
}
