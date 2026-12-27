//! A printer for the parallel port that keeps what it gets as documents
//!
//! The printer takes every byte, and ends a document when nothing has come for
//! a few seconds. [`Document::text`] turns the bytes into the text on the paper:
//! code page 437, with the line feeds, tabs and backspaces carried out and the
//! control codes of Epson printers (ESC/P) left out. [`Document::file`] keeps
//! PostScript as it is.
//!
//! # Not implemented
//! - Graphics and fonts: pictures are left out of the text
//!
//! # References
//! - Epson ESC/P Reference Manual (1997)
//! - IEEE 1284-1994, compatibility mode timing

use crate::parallel_port::{DeviceLines, HostLines, ParallelDevice};
use serde::{Deserialize, Serialize};

/// The printer is busy for this long after each byte
const BUSY_NS: u64 = 5_000;
/// Length of the ACK pulse after it
const ACK_NS: u64 = 5_000;
/// A document ends after this time without a byte
const QUIET_NS: u64 = 5_000_000_000;
/// A document is cut here, so a program cannot fill the memory
const MAX_BYTES: usize = 32 * 1024 * 1024;

/// The characters of code page 437 from 80h
const CODE_PAGE_437: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒ\
    áíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐\
    └┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀\
    αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{A0}";

/// What was printed in one go
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Document {
    pub bytes: Vec<u8>,
}

impl Document {
    /// The document as a file: its extension and its content
    pub fn file(&self) -> (&'static str, Vec<u8>) {
        // A Ctrl+D or a line of a printer language can come before it
        let start = &self.bytes[..self.bytes.len().min(1024)];
        match start.windows(4).position(|bytes| bytes == b"%!PS") {
            Some(at) => ("ps", self.bytes[at..].to_vec()),
            None => ("txt", self.text().into_bytes()),
        }
    }

    /// The text on the paper. A form feed stays between two pages.
    pub fn text(&self) -> String {
        let upper: Vec<char> = CODE_PAGE_437.chars().collect();
        let mut paper = Paper::default();
        let mut bytes = self.bytes.iter().copied();
        while let Some(byte) = bytes.next() {
            match byte {
                0x08 => paper.column = paper.column.saturating_sub(1),
                b'\t' => paper.column = (paper.column / 8 + 1) * 8,
                b'\n' | 0x0B => paper.end_line(),
                0x0C => paper.end_page(),
                b'\r' => paper.column = 0,
                0x18 => paper.clear_line(),
                0x1B => skip_escape(&mut bytes),
                0x00..=0x1F | 0x7F => {}
                0x20..=0x7E => paper.put(byte as char),
                0x80..=0xFF => paper.put(upper[byte as usize - 0x80]),
            }
        }
        if !paper.line.is_empty() {
            paper.end_line();
        }
        // The page feed after the last page
        let length = paper.text.trim_end_matches('\u{C}').len();
        paper.text.truncate(length);
        paper.text
    }
}

/// Leave out the rest of an ESC/P code
fn skip_escape(bytes: &mut impl Iterator<Item = u8>) {
    let Some(code) = bytes.next() else { return };
    let word = |bytes: &mut dyn Iterator<Item = u8>| {
        let low = bytes.next().unwrap_or(0) as usize;
        low | (bytes.next().unwrap_or(0) as usize) << 8
    };
    let parameters = match code {
        // Pictures, with their number of columns
        b'K' | b'L' | b'Y' | b'Z' => word(bytes),
        b'*' => {
            let bytes_per_column = if bytes.next() >= Some(32) { 3 } else { 1 };
            word(bytes) * bytes_per_column
        }
        // Newer codes: ESC ( and a letter, with their length
        b'(' => {
            bytes.next();
            word(bytes)
        }
        // Lists of tab stops end with a zero
        b'B' | b'D' => {
            bytes.find(|&stop| stop == 0);
            0
        }
        b'C' => usize::from(bytes.next() == Some(0)),
        b'$' | b'\\' | b'e' => 2,
        b'X' => 3,
        b'!' | b'-' | b'+' | b'/' | b'3' | b'A' | b'I' | b'J' | b'N' | b'Q' | b'R' | b'S'
        | b'U' | b'W' | b'a' | b'c' | b'j' | b'k' | b'l' | b'p' | b'q' | b'r' | b's' | b't'
        | b'w' | b'x' => 1,
        _ => 0,
    };
    if parameters > 0 {
        bytes.nth(parameters - 1);
    }
}

#[derive(Default)]
struct Paper {
    text: String,
    line: Vec<char>,
    column: usize,
}

impl Paper {
    /// Wider than any paper. What comes after it is left out.
    const MAX_COLUMNS: usize = 1024;

    fn put(&mut self, c: char) {
        let at = self.column;
        self.column += 1;
        if at >= Self::MAX_COLUMNS {
            return;
        }
        // Spaces print nothing, and underlining must not hide a letter
        let blank = self.line.get(at).is_none_or(|&old| old == ' ');
        if c == ' ' || (c == '_' && !blank) {
            return;
        }
        if self.line.len() <= at {
            self.line.resize(at + 1, ' ');
        }
        self.line[at] = c;
    }

    fn clear_line(&mut self) {
        self.line.clear();
        self.column = 0;
    }

    fn end_line(&mut self) {
        self.text.extend(self.line.drain(..));
        self.text.push('\n');
        self.column = 0;
    }

    fn end_page(&mut self) {
        if !self.line.is_empty() {
            self.end_line();
        }
        self.column = 0;
        self.text.push('\u{C}');
    }
}

/// The printer, always on and with endless paper
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Printer {
    strobe: bool,
    /// Time until the printer is ready, with the ACK pulse at its end
    busy_ns: u64,
    acknowledged: bool,
    quiet_ns: u64,
    current: Document,
    /// Not in a save state: they are on paper already
    #[serde(skip)]
    done: Vec<Document>,
}

impl Printer {
    pub fn new() -> Self {
        Self::default()
    }

    /// The documents that are finished. They are given once.
    pub fn take_documents(&mut self) -> Vec<Document> {
        std::mem::take(&mut self.done)
    }

    /// Take over the finished documents of a printer that this one replaces
    pub fn add_documents(&mut self, documents: Vec<Document>) {
        self.done.extend(documents);
    }

    /// End the document that is being printed, if there is one
    pub fn finish_document(&mut self) {
        if !self.current.bytes.is_empty() {
            self.done.push(std::mem::take(&mut self.current));
        }
        self.quiet_ns = 0;
    }

    fn receive(&mut self, byte: u8) {
        self.current.bytes.push(byte);
        self.quiet_ns = 0;
        if self.current.bytes.len() >= MAX_BYTES {
            self.finish_document();
        }
    }
}

impl ParallelDevice for Printer {
    fn host_lines(&mut self, lines: HostLines) {
        if lines.init {
            self.busy_ns = 0;
            self.strobe = false;
            return;
        }
        let started = lines.strobe && !self.strobe;
        self.strobe = lines.strobe;
        // A byte that comes while the printer is busy is lost
        if !started || self.busy_ns != 0 {
            return;
        }
        self.receive(lines.data);
        if lines.auto_feed && lines.data == b'\r' {
            self.receive(b'\n');
        }
        self.busy_ns = BUSY_NS + ACK_NS;
    }

    fn lines(&self) -> DeviceLines {
        DeviceLines {
            ack: (1..=ACK_NS).contains(&self.busy_ns),
            busy: self.busy_ns != 0,
            paper_end: false,
            select: true,
            error: false,
        }
    }

    fn take_acknowledge(&mut self) -> bool {
        std::mem::take(&mut self.acknowledged)
    }

    fn advance(&mut self, ns: u64) {
        if self.busy_ns != 0 {
            self.busy_ns = self.busy_ns.saturating_sub(ns);
            self.acknowledged |= self.busy_ns == 0;
        }
        if !self.current.bytes.is_empty() {
            self.quiet_ns += ns;
            if self.quiet_ns >= QUIET_NS {
                self.finish_document();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(bytes: &[u8]) -> String {
        Document {
            bytes: bytes.to_vec(),
        }
        .text()
    }

    #[test]
    fn code_page_is_complete() {
        assert_eq!(CODE_PAGE_437.chars().count(), 128);
        assert_eq!(text(b"\x80 \xE1 \xFE\r\n"), "Ç ß ■\n");
    }

    #[test]
    fn text_as_on_the_paper() {
        assert_eq!(text(b"Hello\r\n\r\nWorld"), "Hello\n\nWorld\n");
        assert_eq!(text(b"a\tb\r\n"), "a       b\n");
        assert_eq!(text(b"bold\rbold\r____\r\n"), "bold\n");
        assert_eq!(text(b"o\x08\"\r\n"), "\"\n");
        assert_eq!(text(b"one\r\n\x0Ctwo\r\n\x0C"), "one\n\u{C}two\n");
    }

    #[test]
    fn printer_codes_are_left_out() {
        assert_eq!(text(b"\x1B@\x1BE\x1B!\x08Bold\x1BF\x0F.\r\n"), "Bold.\n");
        assert_eq!(text(b"a\x1BK\x03\x00xyzb\r\n"), "ab\n");
        assert_eq!(text(b"a\x1B*\x21\x01\x00xyzb\r\n"), "ab\n");
        assert_eq!(text(b"a\x1B(t\x03\x00xyzb\r\n"), "ab\n");
        assert_eq!(text(b"a\x1BD\x08\x10\x00b\x1BC\x00\x0Bc\r\n"), "abc\n");
        assert_eq!(text(b"a\x1B*"), "a\n");
    }

    #[test]
    fn postscript_is_kept() {
        let document = Document {
            bytes: b"\x04%!PS-Adobe-3.0\n\x80".to_vec(),
        };
        assert_eq!(document.file(), ("ps", b"%!PS-Adobe-3.0\n\x80".to_vec()));
    }

    fn send(printer: &mut Printer, data: u8, auto_feed: bool) {
        for strobe in [true, false] {
            printer.host_lines(HostLines {
                data,
                strobe,
                auto_feed,
                ..Default::default()
            });
        }
    }

    #[test]
    fn a_document_ends_when_it_is_quiet() {
        let mut printer = Printer::new();
        send(&mut printer, b'A', false);
        send(&mut printer, b'x', false); // lost: still busy
        printer.advance(BUSY_NS + ACK_NS);
        send(&mut printer, b'\r', true);
        printer.advance(QUIET_NS - 1);
        assert!(printer.take_documents().is_empty());
        printer.advance(1);
        let documents = printer.take_documents();
        assert_eq!(documents.len(), 1);
        assert_eq!(documents[0].bytes, b"A\r\n");
        printer.advance(QUIET_NS);
        assert!(printer.take_documents().is_empty());
    }
}
