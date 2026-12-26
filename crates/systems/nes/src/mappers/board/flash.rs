//! Flash memory with the program, which the program can write to: the
//! SST39SF040 and its smaller versions
//!
//! Every write is a command of a few steps, at addresses that no program writes
//! to by accident. A byte can only lose bits; to get them back, 4 KB are erased.
//!
//! # References
//! - <https://www.nesdev.org/wiki/UNROM_512>
//! - The data sheet of the SST39SF010A/020A/040

const SECTOR: usize = 0x1000;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Step {
    #[default]
    First,
    Second,
    Command,
    Program,
}

// TODO: the command that shows the maker and size of the chip ($90)
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Flash {
    step: Step,
    /// The next command says what to erase
    erase: bool,
    /// The program as it is in the file
    #[serde(skip)]
    original: Vec<u8>,
    /// The sectors that differ from it, and their contents one after the other
    sectors: Vec<usize>,
    #[serde(with = "emu_core::serde_state::blob")]
    data: Vec<u8>,
}

impl Flash {
    pub fn new(program: &[u8]) -> Self {
        Self {
            original: program.to_vec(),
            ..Self::default()
        }
    }

    /// A write to an address of the chip. `program` is what is in it.
    pub fn write(&mut self, address: usize, value: u8, program: &mut [u8]) {
        let step = std::mem::take(&mut self.step);
        if step == Step::Program {
            if let Some(byte) = program.get_mut(address) {
                *byte &= value;
                self.store(address / SECTOR, program);
            }
            return;
        }
        let erase = std::mem::take(&mut self.erase);
        match (step, address & 0x7FFF, value) {
            (Step::First, 0x5555, 0xAA) => (self.step, self.erase) = (Step::Second, erase),
            (Step::Second, 0x2AAA, 0x55) => (self.step, self.erase) = (Step::Command, erase),
            (Step::Command, 0x5555, 0xA0) => self.step = Step::Program,
            (Step::Command, 0x5555, 0x80) => self.erase = true,
            (Step::Command, 0x5555, 0x10) if erase => {
                program.fill(0xFF);
                for sector in 0..program.len() / SECTOR {
                    self.store(sector, program);
                }
            }
            (Step::Command, _, 0x30) if erase => {
                let sector = address / SECTOR;
                if let Some(bytes) = program.chunks_mut(SECTOR).nth(sector) {
                    bytes.fill(0xFF);
                    self.store(sector, program);
                }
            }
            _ => {}
        }
    }

    /// Keep the contents of a sector for a save state.
    fn store(&mut self, sector: usize, program: &[u8]) {
        let contents = &program[sector * SECTOR..][..SECTOR];
        match self.sectors.iter().position(|&s| s == sector) {
            Some(at) => self.data[at * SECTOR..][..SECTOR].copy_from_slice(contents),
            None => {
                self.sectors.push(sector);
                self.data.extend_from_slice(contents);
            }
        }
    }

    /// Continue with the contents from a save file.
    pub fn load(&mut self, contents: &[u8], program: &mut [u8]) {
        program.copy_from_slice(contents);
        self.sectors.clear();
        self.data.clear();
        for sector in 0..program.len() / SECTOR {
            let range = sector * SECTOR..(sector + 1) * SECTOR;
            if program[range.clone()] != self.original[range] {
                self.store(sector, program);
            }
        }
    }

    /// This is from a save state: take the file from the chip that it replaces.
    /// Returns the program with the contents of then.
    pub fn adopt(&mut self, old: &mut Flash) -> Vec<u8> {
        self.original = std::mem::take(&mut old.original);
        let mut program = self.original.clone();
        let (contents, _) = self.data.as_chunks::<SECTOR>();
        for (&sector, contents) in self.sectors.iter().zip(contents) {
            if let Some(bytes) = program.as_chunks_mut::<SECTOR>().0.get_mut(sector) {
                bytes.copy_from_slice(contents);
            }
        }
        program
    }

    /// Whether a save state has all it needs
    pub fn is_valid(&self) -> bool {
        self.data.len() == self.sectors.len() * SECTOR
    }
}
