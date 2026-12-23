//! Reads what is needed of a 32-bit ELF file: what goes into memory, and the names of variables.

pub struct Segment {
    pub address: u32,
    pub bytes: Vec<u8>,
    pub executable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub address: u32,
    pub size: u32,
}

pub struct Program {
    pub entry: u32,
    pub segments: Vec<Segment>,
    /// Variables and functions, also those that are local to a file
    pub symbols: Vec<Symbol>,
}

impl Program {
    pub fn symbol(&self, name: &str) -> Option<&Symbol> {
        self.symbols.iter().find(|s| s.name == name)
    }

    pub fn read(file: &[u8]) -> Result<Program, String> {
        let file = File(file);
        if file.bytes(0, 5)? != b"\x7fELF\x01" || file.half(18)? != 243 {
            return Err("this is not a 32-bit RISC-V program".into());
        }
        let mut segments = Vec::new();
        let (at, size, count) = (file.word(28)?, file.half(42)?, file.half(44)?);
        for i in 0..count {
            let header = at + i * size;
            let (kind, from, length) = (file.word(header)?, file.word(header + 4)?, file.word(header + 16)?);
            if kind == 1 && length > 0 {
                segments.push(Segment {
                    address: file.word(header + 12)?,
                    bytes: file.bytes(from, length)?.to_vec(),
                    executable: file.word(header + 24)? & 1 != 0,
                });
            }
        }
        Ok(Program { entry: file.word(24)?, segments, symbols: symbols(&file)? })
    }
}

fn symbols(file: &File) -> Result<Vec<Symbol>, String> {
    let mut symbols = Vec::new();
    let (sections, size, count) = (file.word(32)?, file.half(46)?, file.half(48)?);
    for i in 0..count {
        let header = sections + i * size;
        if file.word(header + 4)? != 2 {
            continue; // not a table of symbols
        }
        let (table, length, names) = (file.word(header + 16)?, file.word(header + 20)?, file.word(header + 24)?);
        let names = file.word(sections + names * size + 16)?;
        for at in (table..table + length).step_by(16) {
            let kind = file.bytes(at + 12, 1)?[0] & 15;
            let name = file.text(names + file.word(at)?)?;
            // Data, functions, and labels in assembly code, but not those that compilers make up.
            let label = kind == 0 && (1..0xff00).contains(&file.half(at + 14)?) && !name.is_empty() && !name.starts_with(['.', '$']);
            if kind == 1 || kind == 2 || label {
                symbols.push(Symbol { name, address: file.word(at + 4)?, size: file.word(at + 8)? });
            }
        }
    }
    Ok(symbols)
}

struct File<'a>(&'a [u8]);

impl<'a> File<'a> {
    fn bytes(&self, at: u32, length: u32) -> Result<&'a [u8], String> {
        let (at, length) = (at as usize, length as usize);
        self.0.get(at..at.saturating_add(length)).ok_or_else(|| "the program is cut off".into())
    }

    fn word(&self, at: u32) -> Result<u32, String> {
        self.bytes(at, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn half(&self, at: u32) -> Result<u32, String> {
        self.bytes(at, 2).map(|b| u32::from(u16::from_le_bytes([b[0], b[1]])))
    }

    fn text(&self, at: u32) -> Result<String, String> {
        let rest = self.0.get(at as usize..).unwrap_or_default();
        let end = rest.iter().position(|b| *b == 0).ok_or("the program is cut off")?;
        Ok(String::from_utf8_lossy(&rest[..end]).into_owned())
    }
}
