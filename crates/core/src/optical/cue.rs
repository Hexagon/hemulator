//! CUE sheet parser.
//!
//! Supports the commands used by disc images: `FILE`, `TRACK`, `INDEX`,
//! `PREGAP`, `POSTGAP`. Other commands (`CATALOG`, `TITLE`, `REM`, `FLAGS`,
//! `ISRC`, ...) are ignored. Times are relative to the start of their file.

use super::msf::Msf;

/// Track data format declared in a CUE sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CueTrackMode {
    /// Red Book audio, 2352 bytes per sector.
    Audio,
    /// Mode 1 data, `size` bytes per sector (2048 or 2352).
    Mode1(usize),
    /// Mode 2 data, `size` bytes per sector (2336 or 2352).
    Mode2(usize),
}

impl CueTrackMode {
    /// Bytes per sector in the track file.
    pub fn sector_size(self) -> usize {
        match self {
            CueTrackMode::Audio => 2352,
            CueTrackMode::Mode1(n) | CueTrackMode::Mode2(n) => n,
        }
    }

    fn parse(s: &str) -> Option<Self> {
        let s = s.to_ascii_uppercase();
        Some(match s.as_str() {
            "AUDIO" => CueTrackMode::Audio,
            "MODE1/2048" => CueTrackMode::Mode1(2048),
            "MODE1/2352" => CueTrackMode::Mode1(2352),
            "MODE2/2336" => CueTrackMode::Mode2(2336),
            "MODE2/2352" => CueTrackMode::Mode2(2352),
            // CD-i and other variants use the raw layout
            "CDI/2352" => CueTrackMode::Mode2(2352),
            _ => return None,
        })
    }
}

/// A track entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CueTrack {
    pub number: u8,
    pub mode: CueTrackMode,
    /// INDEX entries: (index number, position within the file).
    pub indexes: Vec<(u8, Msf)>,
    /// PREGAP length (silence not stored in the file).
    pub pregap: Option<Msf>,
    /// POSTGAP length (not stored in the file).
    pub postgap: Option<Msf>,
}

impl CueTrack {
    /// Position of INDEX `n` within the file.
    pub fn index(&self, n: u8) -> Option<Msf> {
        self.indexes.iter().find(|(i, _)| *i == n).map(|(_, m)| *m)
    }
}

/// A FILE entry with its tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CueFile {
    pub name: String,
    /// File type (`BINARY`, `MOTOROLA`, `WAVE`, ...).
    pub file_type: String,
    pub tracks: Vec<CueTrack>,
}

/// A parsed CUE sheet.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CueSheet {
    pub files: Vec<CueFile>,
}

/// Error with the 1-based line number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CueError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for CueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CUE line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for CueError {}

/// Split a line into words, keeping "quoted strings" together.
fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

impl CueSheet {
    /// Parse CUE sheet text.
    pub fn parse(text: &str) -> Result<Self, CueError> {
        let mut sheet = CueSheet::default();
        for (n, raw) in text.lines().enumerate() {
            let line = n + 1;
            let err = |message: &str| CueError {
                line,
                message: message.to_string(),
            };
            let w = words(raw.trim_start_matches('\u{feff}'));
            let Some(cmd) = w.first() else { continue };
            match cmd.to_ascii_uppercase().as_str() {
                "FILE" => {
                    let name = w.get(1).ok_or_else(|| err("FILE without a name"))?;
                    sheet.files.push(CueFile {
                        name: name.clone(),
                        file_type: w.get(2).cloned().unwrap_or_else(|| "BINARY".into()),
                        tracks: Vec::new(),
                    });
                }
                "TRACK" => {
                    let file = sheet
                        .files
                        .last_mut()
                        .ok_or_else(|| err("TRACK before FILE"))?;
                    let number = w
                        .get(1)
                        .and_then(|s| s.parse::<u8>().ok())
                        .ok_or_else(|| err("bad track number"))?;
                    let mode = w
                        .get(2)
                        .and_then(|s| CueTrackMode::parse(s))
                        .ok_or_else(|| err("unsupported track mode"))?;
                    file.tracks.push(CueTrack {
                        number,
                        mode,
                        indexes: Vec::new(),
                        pregap: None,
                        postgap: None,
                    });
                }
                "INDEX" | "PREGAP" | "POSTGAP" => {
                    let track = sheet
                        .files
                        .last_mut()
                        .and_then(|f| f.tracks.last_mut())
                        .ok_or_else(|| err("index or gap outside a TRACK"))?;
                    match cmd.to_ascii_uppercase().as_str() {
                        "INDEX" => {
                            let idx = w
                                .get(1)
                                .and_then(|s| s.parse::<u8>().ok())
                                .ok_or_else(|| err("bad index number"))?;
                            let msf = w
                                .get(2)
                                .and_then(|s| Msf::parse(s))
                                .ok_or_else(|| err("bad index time"))?;
                            track.indexes.push((idx, msf));
                        }
                        c => {
                            let msf = w
                                .get(1)
                                .and_then(|s| Msf::parse(s))
                                .ok_or_else(|| err("bad gap time"))?;
                            if c == "PREGAP" {
                                track.pregap = Some(msf);
                            } else {
                                track.postgap = Some(msf);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if sheet.files.iter().all(|f| f.tracks.is_empty()) {
            return Err(CueError {
                line: 0,
                message: "no tracks".into(),
            });
        }
        for f in &sheet.files {
            for t in &f.tracks {
                if t.index(1).is_none() {
                    return Err(CueError {
                        line: 0,
                        message: format!("track {} has no INDEX 01", t.number),
                    });
                }
            }
        }
        Ok(sheet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_single_file_with_audio() {
        let cue = r#"
FILE "Game (USA).bin" BINARY
  TRACK 01 MODE2/2352
    INDEX 01 00:00:00
  TRACK 02 AUDIO
    INDEX 00 40:10:00
    INDEX 01 40:12:00
"#;
        let s = CueSheet::parse(cue).unwrap();
        assert_eq!(s.files.len(), 1);
        assert_eq!(s.files[0].name, "Game (USA).bin");
        let t = &s.files[0].tracks;
        assert_eq!(t[0].mode, CueTrackMode::Mode2(2352));
        assert_eq!(t[1].mode, CueTrackMode::Audio);
        assert_eq!(t[1].index(0), Some(Msf::new(40, 10, 0)));
        assert_eq!(t[1].index(1), Some(Msf::new(40, 12, 0)));
    }

    #[test]
    fn parse_multi_file_and_pregap() {
        let cue = "REM test\nFILE \"a.bin\" BINARY\nTRACK 1 MODE1/2048\nINDEX 1 00:00:00\nFILE b.bin BINARY\nTRACK 2 AUDIO\nPREGAP 00:02:00\nINDEX 1 00:00:00\n";
        let s = CueSheet::parse(cue).unwrap();
        assert_eq!(s.files.len(), 2);
        assert_eq!(s.files[1].name, "b.bin");
        assert_eq!(s.files[1].tracks[0].pregap, Some(Msf::new(0, 2, 0)));
        assert_eq!(s.files[0].tracks[0].mode.sector_size(), 2048);
    }

    #[test]
    fn errors() {
        assert!(CueSheet::parse("TRACK 01 AUDIO").is_err());
        assert!(CueSheet::parse("FILE a BINARY\nTRACK 01 MODE9/1\n").is_err());
        assert!(CueSheet::parse("FILE a BINARY\nTRACK 01 AUDIO\n").is_err());
    }
}
