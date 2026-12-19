//! Read-only ISO 9660 (ECMA-119) file system.
//!
//! Works on anything that can read 2048-byte logical blocks, normally a
//! [`Disc`]. Only what emulators need is implemented: the primary volume
//! descriptor, directory records and file extents. Names are matched
//! case-insensitively and the `;1` version suffix is optional, so
//! `cdrom:\SYSTEM.CNF;1` and `system.cnf` find the same file.

use super::disc::Disc;

/// Size of a logical block.
pub const BLOCK_SIZE: usize = 2048;
/// LBA of the first volume descriptor.
pub const VOLUME_DESCRIPTOR_START: u32 = 16;

/// Source of 2048-byte logical blocks.
pub trait BlockReader {
    fn read_block(&self, lba: u32) -> std::io::Result<Vec<u8>>;
}

impl BlockReader for Disc {
    fn read_block(&self, lba: u32) -> std::io::Result<Vec<u8>> {
        self.read_data(lba)
    }
}

impl BlockReader for [u8] {
    fn read_block(&self, lba: u32) -> std::io::Result<Vec<u8>> {
        let start = lba as usize * BLOCK_SIZE;
        let mut block = vec![0u8; BLOCK_SIZE];
        if start < self.len() {
            let end = (start + BLOCK_SIZE).min(self.len());
            block[..end - start].copy_from_slice(&self[start..end]);
        }
        Ok(block)
    }
}

#[derive(Debug)]
pub enum IsoError {
    Io(std::io::Error),
    /// No primary volume descriptor found.
    NotIso,
    NotFound(String),
    NotADirectory(String),
}

impl std::fmt::Display for IsoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IsoError::Io(e) => write!(f, "I/O error: {e}"),
            IsoError::NotIso => write!(f, "no ISO 9660 primary volume descriptor"),
            IsoError::NotFound(p) => write!(f, "file not found: {p}"),
            IsoError::NotADirectory(p) => write!(f, "not a directory: {p}"),
        }
    }
}

impl std::error::Error for IsoError {}

impl From<std::io::Error> for IsoError {
    fn from(e: std::io::Error) -> Self {
        IsoError::Io(e)
    }
}

/// One directory record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    /// Name without the `;N` version suffix (and without a trailing `.`).
    pub name: String,
    /// First block of the extent.
    pub lba: u32,
    /// Size in bytes.
    pub size: u32,
    pub is_dir: bool,
}

impl DirEntry {
    fn parse(rec: &[u8]) -> Option<Self> {
        let len = *rec.first()? as usize;
        if len < 34 || rec.len() < len {
            return None;
        }
        let lba = u32::from_le_bytes(rec[2..6].try_into().ok()?);
        let size = u32::from_le_bytes(rec[10..14].try_into().ok()?);
        let flags = rec[25];
        let name_len = rec[32] as usize;
        let raw = rec.get(33..33 + name_len)?;
        let name = match raw {
            [0] => ".".to_string(),
            [1] => "..".to_string(),
            _ => {
                let s: String = raw.iter().map(|&b| b as char).collect();
                let s = s.split(';').next().unwrap_or("").to_string();
                s.strip_suffix('.').map(str::to_string).unwrap_or(s)
            }
        };
        Some(DirEntry {
            name,
            lba,
            size,
            is_dir: flags & 0x02 != 0,
        })
    }
}

/// An ISO 9660 file system on a block device.
pub struct Iso9660<'a, R: BlockReader + ?Sized> {
    reader: &'a R,
    root: DirEntry,
    /// Volume identifier from the PVD (trimmed).
    pub volume_id: String,
}

impl<'a, R: BlockReader + ?Sized> Iso9660<'a, R> {
    /// Find the primary volume descriptor and open the file system.
    pub fn open(reader: &'a R) -> Result<Self, IsoError> {
        // Volume descriptor set: type 1 = primary, 255 = terminator.
        for lba in VOLUME_DESCRIPTOR_START..VOLUME_DESCRIPTOR_START + 32 {
            let block = reader.read_block(lba)?;
            if &block[1..6] != b"CD001" {
                return Err(IsoError::NotIso);
            }
            match block[0] {
                1 => {
                    let root = DirEntry::parse(&block[156..190]).ok_or(IsoError::NotIso)?;
                    let volume_id = String::from_utf8_lossy(&block[40..72]).trim().to_string();
                    return Ok(Self {
                        reader,
                        root,
                        volume_id,
                    });
                }
                255 => break,
                _ => {}
            }
        }
        Err(IsoError::NotIso)
    }

    /// The root directory record.
    pub fn root(&self) -> &DirEntry {
        &self.root
    }

    /// List a directory's records (excluding `.` and `..`).
    pub fn read_dir(&self, dir: &DirEntry) -> Result<Vec<DirEntry>, IsoError> {
        if !dir.is_dir {
            return Err(IsoError::NotADirectory(dir.name.clone()));
        }
        let mut out = Vec::new();
        let blocks = (dir.size as usize).div_ceil(BLOCK_SIZE) as u32;
        for i in 0..blocks {
            let block = self.reader.read_block(dir.lba + i)?;
            let mut pos = 0;
            // Records never cross a block boundary; a zero length byte
            // means the rest of the block is padding.
            while pos < BLOCK_SIZE && block[pos] != 0 {
                let len = block[pos] as usize;
                match DirEntry::parse(&block[pos..]) {
                    Some(e) if e.name != "." && e.name != ".." => out.push(e),
                    Some(_) => {}
                    None => break,
                }
                pos += len;
            }
        }
        Ok(out)
    }

    /// Look up a path. Accepts `/` or `\` separators, an optional
    /// `cdrom:` prefix and optional `;N` version suffixes.
    pub fn find(&self, path: &str) -> Result<DirEntry, IsoError> {
        let p = path.trim();
        let p = p
            .get(..6)
            .filter(|s| s.eq_ignore_ascii_case("cdrom:"))
            .map(|_| &p[6..])
            .unwrap_or(p);
        let mut cur = self.root.clone();
        for part in p.split(['/', '\\']).filter(|s| !s.is_empty()) {
            let want = part.split(';').next().unwrap_or("");
            let want = want.strip_suffix('.').unwrap_or(want);
            let entries = self
                .read_dir(&cur)
                .map_err(|_| IsoError::NotFound(path.to_string()))?;
            cur = entries
                .into_iter()
                .find(|e| e.name.eq_ignore_ascii_case(want))
                .ok_or_else(|| IsoError::NotFound(path.to_string()))?;
        }
        Ok(cur)
    }

    /// Read a whole file.
    pub fn read(&self, entry: &DirEntry) -> Result<Vec<u8>, IsoError> {
        let size = entry.size as usize;
        let mut out = Vec::with_capacity(size);
        let blocks = size.div_ceil(BLOCK_SIZE) as u32;
        for i in 0..blocks {
            out.extend_from_slice(&self.reader.read_block(entry.lba + i)?);
        }
        out.truncate(size);
        Ok(out)
    }

    /// Look up and read a file by path.
    pub fn read_file(&self, path: &str) -> Result<Vec<u8>, IsoError> {
        let e = self.find(path)?;
        if e.is_dir {
            return Err(IsoError::NotFound(path.to_string()));
        }
        self.read(&e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(name: &[u8], lba: u32, size: u32, dir: bool) -> Vec<u8> {
        let mut len = 33 + name.len();
        if len % 2 == 1 {
            len += 1;
        }
        let mut r = vec![0u8; len];
        r[0] = len as u8;
        r[2..6].copy_from_slice(&lba.to_le_bytes());
        r[6..10].copy_from_slice(&lba.to_be_bytes());
        r[10..14].copy_from_slice(&size.to_le_bytes());
        r[14..18].copy_from_slice(&size.to_be_bytes());
        r[25] = if dir { 2 } else { 0 };
        r[32] = name.len() as u8;
        r[33..33 + name.len()].copy_from_slice(name);
        r
    }

    /// Image: root at 20 with SYSTEM.CNF;1 (21) and DATA/ (22) holding
    /// FILE.BIN;1 (23, 3000 bytes spanning two blocks).
    fn image() -> Vec<u8> {
        let mut img = vec![0u8; BLOCK_SIZE * 26];
        let pvd = 16 * BLOCK_SIZE;
        img[pvd] = 1;
        img[pvd + 1..pvd + 6].copy_from_slice(b"CD001");
        img[pvd + 40..pvd + 72].copy_from_slice(b"TESTVOL                         ");
        let root = record(&[0], 20, 2048, true);
        img[pvd + 156..pvd + 156 + 34].copy_from_slice(&root[..34]);
        let term = 17 * BLOCK_SIZE;
        img[term] = 255;
        img[term + 1..term + 6].copy_from_slice(b"CD001");

        let mut dir = Vec::new();
        dir.extend(record(&[0], 20, 2048, true));
        dir.extend(record(&[1], 20, 2048, true));
        dir.extend(record(b"SYSTEM.CNF;1", 21, 5, false));
        dir.extend(record(b"DATA", 22, 2048, true));
        img[20 * BLOCK_SIZE..20 * BLOCK_SIZE + dir.len()].copy_from_slice(&dir);
        img[21 * BLOCK_SIZE..21 * BLOCK_SIZE + 5].copy_from_slice(b"BOOT=");

        let mut sub = Vec::new();
        sub.extend(record(&[0], 22, 2048, true));
        sub.extend(record(&[1], 20, 2048, true));
        sub.extend(record(b"FILE.BIN;1", 23, 3000, false));
        img[22 * BLOCK_SIZE..22 * BLOCK_SIZE + sub.len()].copy_from_slice(&sub);
        for i in 0..3000 {
            img[23 * BLOCK_SIZE + i] = (i % 251) as u8;
        }
        img
    }

    #[test]
    fn reads_pvd_and_files() {
        let img = image();
        let fs = Iso9660::open(img.as_slice()).unwrap();
        assert_eq!(fs.volume_id, "TESTVOL");
        let names: Vec<_> = fs
            .read_dir(fs.root())
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(names, ["SYSTEM.CNF", "DATA"]);
        assert_eq!(fs.read_file("cdrom:\\SYSTEM.CNF;1").unwrap(), b"BOOT=");
        assert_eq!(fs.read_file("system.cnf").unwrap(), b"BOOT=");
        let f = fs.read_file("/data/file.bin").unwrap();
        assert_eq!(f.len(), 3000);
        assert!(f.iter().enumerate().all(|(i, &b)| b == (i % 251) as u8));
        assert!(matches!(fs.read_file("NOPE"), Err(IsoError::NotFound(_))));
    }

    #[test]
    fn works_on_disc() {
        let disc = Disc::from_image(Box::new(image())).unwrap();
        let fs = Iso9660::open(&disc).unwrap();
        assert_eq!(fs.read_file("SYSTEM.CNF").unwrap(), b"BOOT=");
    }

    #[test]
    fn rejects_non_iso() {
        let img = vec![0u8; BLOCK_SIZE * 20];
        assert!(matches!(
            Iso9660::open(img.as_slice()),
            Err(IsoError::NotIso)
        ));
    }
}
