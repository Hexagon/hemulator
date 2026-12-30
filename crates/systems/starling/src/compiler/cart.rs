//! The text file of a game (`.s16`): the program, with pictures, maps, tunes and waves
//! among it. See `docs/src/guides/starling-16-lua.md` for how they are written.

use super::layout::MOST_PICTURES;
use super::CompileError;

const SIZE: usize = 16;

/// A picture of 16x16 dots
pub type Picture = [[u8; SIZE]; SIZE];

#[derive(Debug, Default)]
pub struct Map {
    pub name: String,
    pub width: usize,
    pub rows: Vec<Vec<u8>>,
}

#[derive(Debug, Default)]
pub struct Cartridge {
    pub title: String,
    /// The program, with empty lines in the place of everything else
    pub code: String,
    /// The first one is the empty picture 0.
    pub pictures: Vec<Picture>,
    pub colors: Vec<(u8, u32)>,
    pub maps: Vec<Map>,
    /// Name and notes
    pub tunes: Vec<(String, String)>,
    pub waves: Vec<(String, [u8; 32])>,
}

struct Reader<'a> {
    lines: Vec<&'a str>,
    at: usize,
    cartridge: Cartridge,
    /// Pictures of the letters in maps
    letters: Vec<(char, u8)>,
}

/// Read a game. The program keeps its line numbers.
pub fn parse(text: &str) -> Result<Cartridge, CompileError> {
    let mut reader = Reader {
        lines: text.lines().collect(),
        at: 0,
        cartridge: Cartridge {
            pictures: vec![Picture::default()],
            ..Cartridge::default()
        },
        letters: Vec::new(),
    };
    reader.find_letters()?;
    let mut code = vec![""; reader.lines.len()];
    while let Some(line) = reader.lines.get(reader.at).copied() {
        let trimmed = line.trim();
        if let Some(title) = trimmed.strip_prefix("-- title:") {
            if reader.cartridge.title.is_empty() {
                reader.cartridge.title = title.trim().to_string();
            }
        }
        if let Some(section) = trimmed.strip_prefix('@') {
            reader.at += 1;
            reader.section(section)?;
        } else {
            code[reader.at] = line;
            reader.at += 1;
        }
    }
    reader.cartridge.code = code.join("\n");
    Ok(reader.cartridge)
}

impl<'a> Reader<'a> {
    /// A mistake in the line before the current one
    fn error<T>(&self, message: impl Into<String>) -> Result<T, CompileError> {
        Err(CompileError {
            line: self.at as u32,
            message: message.into(),
        })
    }

    /// `@tile` can come after the map.
    fn find_letters(&mut self) -> Result<(), CompileError> {
        for n in 0..self.lines.len() {
            let Some(rest) = self.lines[n].trim().strip_prefix("@tile ") else {
                continue;
            };
            self.at = n + 1;
            let mut words = rest.split_whitespace();
            let letter = words.next().and_then(|word| {
                let mut chars = word.chars();
                chars.next().filter(|_| chars.next().is_none())
            });
            let number = words.next().and_then(|word| word.parse().ok());
            match (letter, number) {
                (Some(letter), Some(number)) if number as usize <= MOST_PICTURES => {
                    self.letters.push((letter, number));
                }
                _ => return self.error("write `@tile`, a letter and a picture: @tile # 3"),
            }
        }
        self.at = 0;
        Ok(())
    }

    fn section(&mut self, section: &str) -> Result<(), CompileError> {
        let mut words = section.split_whitespace();
        let kind = words.next().unwrap_or("");
        let words: Vec<&str> = words.collect();
        match kind {
            "sprite" => self.picture(&words),
            "palette" => self.palette(),
            "tile" => Ok(()),
            "map" => self.map(&words),
            "tune" => {
                let name = self.name(&words, "tune")?;
                let notes = self.rows().join(" ");
                self.cartridge.tunes.push((name, notes));
                Ok(())
            }
            "wave" => self.wave(&words),
            _ => self.error(format!(
                "there is no `@{kind}`: use @sprite, @palette, @map, @tile, @tune or @wave"
            )),
        }
    }

    fn name(&self, words: &[&str], kind: &str) -> Result<String, CompileError> {
        let is_letter = |c: char| c.is_ascii_alphabetic() || c == '_';
        match words {
            [name]
                if name.starts_with(is_letter)
                    && name.chars().all(|c| is_letter(c) || c.is_ascii_digit()) =>
            {
                Ok(name.to_string())
            }
            _ => self.error(format!("`@{kind}` needs a name, such as `@{kind} first`")),
        }
    }

    /// The lines up to an empty one, or the next section
    fn rows(&mut self) -> Vec<&'a str> {
        let mut rows = Vec::new();
        while let Some(line) = self.lines.get(self.at) {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('@') || line.starts_with("--") {
                break;
            }
            rows.push(line);
            self.at += 1;
        }
        rows
    }

    fn picture(&mut self, words: &[&str]) -> Result<(), CompileError> {
        let number = words.first().and_then(|word| word.parse::<usize>().ok());
        let Some(number) = number.filter(|n| (1..=MOST_PICTURES).contains(n)) else {
            return self.error(format!(
                "`@sprite` needs a number from 1 to {MOST_PICTURES}"
            ));
        };
        let (wide, high) = match words.get(1) {
            None => (1, 1),
            Some(&"16x16") => (1, 1),
            Some(&"32x16") => (2, 1),
            Some(&"16x32") => (1, 2),
            Some(&"32x32") => (2, 2),
            Some(&"16x64") => (1, 4),
            Some(&"32x64") => (2, 4),
            _ => {
                return self.error("a picture has 16x16, 32x16, 16x32, 32x32, 16x64 or 32x64 dots")
            }
        };
        // The chip finds the parts of a big sprite by their numbers.
        let step = match (wide, high) {
            (1, 1) => 1,
            (2, 1) => 2,
            (_, high) => high * 2,
        };
        if number % step != 0 || number + step - 1 > MOST_PICTURES {
            return self.error(format!("a picture of this size needs a multiple of {step}"));
        }
        let pictures = &mut self.cartridge.pictures;
        pictures.resize(pictures.len().max(number + step), Picture::default());
        for y in 0..high * SIZE {
            let Some(line) = self.lines.get(self.at) else {
                break;
            };
            let line = line.trim_end();
            let dots: Option<Vec<u8>> = line
                .chars()
                .map(|c| match c {
                    '.' => Some(0),
                    c => c.to_digit(16).map(|digit| digit as u8),
                })
                .collect();
            let Some(dots) = dots.filter(|dots| !dots.is_empty()) else {
                break;
            };
            self.at += 1;
            if dots.len() > wide * SIZE {
                return self.error(format!("this picture is {} dots wide", wide * SIZE));
            }
            for (x, dot) in dots.into_iter().enumerate() {
                let part = number + y / SIZE * 2 + x / SIZE;
                self.cartridge.pictures[part][y % SIZE][x % SIZE] = dot;
            }
        }
        Ok(())
    }

    fn palette(&mut self) -> Result<(), CompileError> {
        for row in self.rows() {
            let mut words = row.split_whitespace();
            let number = words.next().and_then(|word| word.parse().ok());
            let rgb = words.next().map(|word| word.trim_start_matches('#'));
            let rgb = rgb.and_then(|word| u32::from_str_radix(word, 16).ok());
            match (number, rgb) {
                (Some(number), Some(rgb)) if rgb <= 0xFF_FFFF => {
                    self.cartridge.colors.push((number, rgb));
                }
                _ => return self.error("a color is a number up to 255 and RRGGBB: 3 FF8000"),
            }
        }
        Ok(())
    }

    fn map(&mut self, words: &[&str]) -> Result<(), CompileError> {
        let name = if words.is_empty() {
            "map".into()
        } else {
            self.name(words, "map")?
        };
        let first = self.at;
        let mut map = Map {
            name,
            ..Map::default()
        };
        for (y, row) in self.rows().into_iter().enumerate() {
            let mut cells = Vec::new();
            for letter in row.chars() {
                let found = self.letters.iter().find(|(other, _)| *other == letter);
                cells.push(match (letter, found) {
                    (_, Some((_, number))) => *number,
                    ('.' | ' ', None) => 0,
                    _ => {
                        self.at = first + y + 1;
                        return self.error(format!(
                            "which picture is `{letter}`? Add a line such as `@tile {letter} 3`"
                        ));
                    }
                });
            }
            map.width = map.width.max(cells.len());
            map.rows.push(cells);
        }
        if map.width > 128 || map.rows.len() > 64 {
            return self.error("a map can be up to 128 letters wide and 64 lines high");
        }
        self.cartridge.maps.push(map);
        Ok(())
    }

    fn wave(&mut self, words: &[&str]) -> Result<(), CompileError> {
        let name = self.name(words, "wave")?;
        let rows = self.rows();
        let steps = rows.iter().flat_map(|row| row.split_whitespace());
        let steps: Vec<u8> = steps.map_while(|word| word.parse().ok()).collect();
        match <[u8; 32]>::try_from(steps) {
            Ok(steps) if steps.iter().all(|step| *step < 32) => {
                self.cartridge.waves.push((name, steps));
                Ok(())
            }
            _ => self.error("a wave has 32 numbers from 0 to 31"),
        }
    }
}

/// A picture as the HuC6270 wants it for a sprite: 16 words for each of the four bits
pub fn sprite_words(picture: &Picture) -> impl Iterator<Item = u16> + '_ {
    (0..4).flat_map(move |bit| {
        let row = move |row: &[u8; SIZE]| {
            let dots = row.iter();
            dots.fold(0, |word, dot| word << 1 | (dot >> bit & 1) as u16)
        };
        picture.iter().map(row)
    })
}

/// And as four tiles for the background: two bits in the bytes of eight words, then the
/// other two
pub fn tile_words(picture: &Picture) -> impl Iterator<Item = u16> + '_ {
    let parts = [(0, 0), (8, 0), (0, 8), (8, 8)];
    parts.into_iter().flat_map(move |(left, top)| {
        [0u32, 2].into_iter().flat_map(move |bits| {
            (0..8).map(move |y| {
                let dots = &picture[top + y][left..left + 8];
                let byte = |bit: u32| {
                    dots.iter()
                        .fold(0, |byte, dot| byte << 1 | (dot >> bit & 1) as u16)
                };
                byte(bits + 1) << 8 | byte(bits)
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_comes_out_and_the_lines_stay() {
        let text = "-- title: Test\nx = 1\n@sprite 2\n.1\nf.\n@palette\n3 ff0000\n\n@tile # 2\n\
                    @map\n#.\n..#\n\n@tune song\nC4 -\nD4\n\ny = 2\n";
        let cartridge = parse(text).unwrap();
        assert_eq!(cartridge.title, "Test");
        assert_eq!(cartridge.pictures.len(), 3);
        assert_eq!(cartridge.pictures[2][0][..2], [0, 1]);
        assert_eq!(cartridge.pictures[2][1][0], 15);
        assert_eq!(cartridge.colors, [(3, 0xFF_0000)]);
        assert_eq!(cartridge.maps[0].rows, [vec![2, 0], vec![0, 0, 2]]);
        assert_eq!(cartridge.tunes, [("song".into(), "C4 - D4".into())]);
        assert_eq!(cartridge.code.lines().nth(17), Some("y = 2"));
    }

    #[test]
    fn mistakes_have_their_line() {
        for (text, line) in [
            ("\n@sprite 0\n", 2),
            ("@sprite 3 32x32\n", 1),
            ("@map\n..\n.Q\n", 3),
            ("@wave w\n1 2 3\n", 2),
            ("@nothing\n", 1),
        ] {
            assert_eq!(parse(text).unwrap_err().line, line, "{text}");
        }
    }

    #[test]
    fn big_pictures_have_parts() {
        let row = "1".repeat(16) + &"2".repeat(16) + "\n";
        let text = format!("@sprite 4 32x32\n{}", row.repeat(32));
        let cartridge = parse(&text).unwrap();
        let first = |n: usize| cartridge.pictures[n][15][3];
        assert_eq!([4, 5, 6, 7].map(first), [1, 2, 1, 2]);
    }
}
