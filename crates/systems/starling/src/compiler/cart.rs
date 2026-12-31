//! The text file of a game (`.s16`): the program, with pictures, maps, tunes and waves
//! among it. See <https://starling.56k.guru/guides/starling-16-lua/> for how
//! they are written.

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

/// A big picture for the drawing layer, in cells of 8x8 dots
#[derive(Debug, Default)]
pub struct Image {
    pub name: String,
    /// In cells
    pub width: usize,
    /// The row of colors of each cell, line after line
    pub rows: Vec<u8>,
    /// The dots of each cell
    pub cells: Vec<Cell>,
}

/// A cell of 8x8 dots
pub type Cell = [[u8; 8]; 8];

/// Hills, trees and the like between the drawings and the map: sprites side by side
#[derive(Debug, Default)]
pub struct Layer {
    pub name: String,
    /// Its height in pictures: 1, 2 or 4
    pub high: usize,
    /// Two pictures wide each, line after line
    pub pieces: Vec<Vec<Picture>>,
}

#[derive(Debug, Default)]
pub struct Cartridge {
    pub title: String,
    /// The program, with empty lines in the place of everything else
    pub code: String,
    /// The first one is the empty picture 0.
    pub pictures: Vec<Picture>,
    pub colors: Vec<(u8, u32)>,
    /// The row of colors that each picture has in a map
    pub picture_rows: Vec<u8>,
    pub maps: Vec<Map>,
    pub images: Vec<Image>,
    pub layers: Vec<Layer>,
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
    let rows = &mut reader.cartridge.picture_rows;
    rows.resize(reader.cartridge.pictures.len(), 0);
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

    /// `@tile` can come after the map. The last number is the row of colors.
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
            let row = words.next().map(|word| word.parse::<u8>());
            match (letter, number) {
                (Some(letter), Some(number)) if number as usize <= MOST_PICTURES => {
                    self.letters.push((letter, number));
                    match row {
                        None => {}
                        Some(Ok(row)) if row < 16 => {
                            let rows = &mut self.cartridge.picture_rows;
                            rows.resize(rows.len().max(number as usize + 1), 0);
                            rows[number as usize] = row;
                        }
                        _ => return self.error("a row of colors is a number from 0 to 15"),
                    }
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
            "image" => self.image(&words),
            "layer" => self.layer(&words),
            "tune" => {
                let name = self.name(&words, "tune")?;
                let notes = self.rows().join(" ");
                self.cartridge.tunes.push((name, notes));
                Ok(())
            }
            "wave" => self.wave(&words),
            _ => self.error(format!(
                "there is no `@{kind}`: use @sprite, @palette, @map, @tile, @image, @layer, @tune or @wave"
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

    fn layer(&mut self, words: &[&str]) -> Result<(), CompileError> {
        let name = self.name(words, "layer")?;
        let first = self.at;
        let mut lines: Vec<Vec<u8>> = Vec::new();
        for (y, line) in self.rows().into_iter().enumerate() {
            let digit = |c: char| if c == '.' { Some(0) } else { c.to_digit(16) };
            let dots: Option<Vec<u8>> = line.chars().map(|c| Some(digit(c)? as u8)).collect();
            self.at = first + y + 1;
            let wide = lines.first().map_or(line.len(), Vec::len);
            let Some(dots) = dots.filter(|dots| dots.len() == wide) else {
                return self
                    .error("the lines of a layer have the same number of dots, 1 to f or `.`");
            };
            if !wide.is_multiple_of(32) || !(256..=512).contains(&wide) {
                return self.error("a layer is 256 to 512 dots wide, in steps of 32");
            }
            if y == 64 {
                return self.error("a layer can be up to 64 lines high");
            }
            lines.push(dots);
        }
        if lines.is_empty() {
            return self.error("a layer needs lines of dots");
        }
        let high = lines.len().div_ceil(SIZE).next_power_of_two();
        let wide = lines[0].len() / 32;
        let dot = |x: usize, y: usize| lines.get(y).map_or(0, |line| line[x]);
        let part = |piece: usize, n: usize| -> Picture {
            let (left, top) = (piece * 32 + n % 2 * SIZE, n / 2 * SIZE);
            std::array::from_fn(|y| std::array::from_fn(|x| dot(left + x, top + y)))
        };
        let pieces = (0..wide).map(|piece| (0..high * 2).map(|n| part(piece, n)).collect());
        let pieces = pieces.collect();
        let layer = Layer { name, high, pieces };
        self.cartridge.layers.push(layer);
        Ok(())
    }

    /// Lines of dots. Behind the first one of every eight, there can be the rows of colors
    /// of its cells.
    fn image(&mut self, words: &[&str]) -> Result<(), CompileError> {
        let name = self.name(words, "image")?;
        let first = self.at;
        let mut image = Image {
            name,
            ..Image::default()
        };
        for (y, line) in self.rows().into_iter().enumerate() {
            let digits = |word: &str| -> Option<Vec<u8>> {
                let digit = |c: char| if c == '.' { Some(0) } else { c.to_digit(16) };
                word.chars().map(|c| Some(digit(c)? as u8)).collect()
            };
            let mut words = line.split_whitespace();
            let dots = words.next().and_then(digits).unwrap_or_default();
            let rows = words.next().map_or(Some(Vec::new()), digits);
            if y == 0 {
                image.width = dots.len() / 8;
            }
            self.at = first + y + 1;
            if dots.is_empty() || dots.len() != image.width * 8 || image.width > 32 {
                return self.error(
                    "the lines of an image have the same number of dots: 8, 16, and so on up to 256",
                );
            }
            if y == 224 {
                return self.error("an image can be up to 224 lines high");
            }
            if y % 8 == 0 {
                let Some(mut rows) = rows.filter(|rows| rows.len() <= image.width) else {
                    return self.error("the rows of colors are one of 0 to f for every 8 dots");
                };
                rows.resize(image.width, 0);
                image.rows.extend(rows);
                image
                    .cells
                    .resize(image.cells.len() + image.width, Cell::default());
            }
            for (x, dots) in dots.chunks(8).enumerate() {
                image.cells[y / 8 * image.width + x][y % 8].copy_from_slice(dots);
            }
        }
        if image.width == 0 {
            return self.error("an image needs lines of dots");
        }
        self.cartridge.images.push(image);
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
        let row = |y: usize| std::array::from_fn(|x| picture[top + y][left + x]);
        cell_words(&std::array::from_fn(row))
    })
}

/// One tile
pub fn cell_words(cell: &Cell) -> [u16; 16] {
    std::array::from_fn(|n| {
        let dots = &cell[n % 8];
        let byte = |bit: usize| {
            dots.iter()
                .fold(0, |byte, dot| byte << 1 | (dot >> bit & 1) as u16)
        };
        let bits = n / 8 * 2;
        byte(bits + 1) << 8 | byte(bits)
    })
}

/// A layer as the library wants it: how many pieces it has, the pictures in each, for each
/// piece whether there is something in it, and the pictures as sprites
pub fn layer_words(layer: &Layer) -> Vec<u16> {
    let mut words = vec![layer.pieces.len() as u16, layer.high as u16 * 2];
    let is_empty = |piece: &Vec<Picture>| piece.iter().flatten().flatten().all(|dot| *dot == 0);
    words.extend(layer.pieces.iter().map(|piece| !is_empty(piece) as u16));
    let pictures = layer.pieces.iter().flatten();
    words.extend(pictures.flat_map(sprite_words));
    words
}

/// An image as the library wants it: its size in cells, the row of colors of each cell, and
/// the tiles
pub fn image_words(image: &Image) -> Vec<u16> {
    let height = image.rows.len() / image.width;
    let mut words = vec![image.width as u16, height as u16];
    let rows = image.rows.chunks(2);
    words.extend(rows.map(|two| (two[0] as u16) << 8 | *two.get(1).unwrap_or(&0) as u16));
    words.extend(image.cells.iter().flat_map(cell_words));
    words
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
            ("\n@tile # 1 16\n", 2),
            ("@image i\n", 1),
            ("@image i\n1234567\n", 2),
            ("@image i\n12345678\n1234567812345678\n", 3),
            ("@image i\n12345678 12\n", 2),
            ("@layer l\n", 1),
            ("@layer l\n1234\n", 2),
        ] {
            assert_eq!(parse(text).unwrap_err().line, line, "{text}");
        }
    }

    #[test]
    fn images_have_cells_with_rows() {
        let text = "@tile # 1 5\n@sprite 1\n1\n@image i\n1.......2....... 3f\n........2.......\n";
        let cartridge = parse(text).unwrap();
        assert_eq!(cartridge.picture_rows, [0, 5]);
        let image = &cartridge.images[0];
        assert_eq!((image.width, &image.rows[..]), (2, &[3, 15][..]));
        assert_eq!([image.cells[0][0][0], image.cells[1][1][0]], [1, 2]);
        let words = image_words(image);
        assert_eq!(words[..5], [2, 1, 0x030F, 0x0080, 0]);
        assert_eq!(words[3 + 16..][..2], [0x8000, 0x8000]);
        assert_eq!(words.len(), 3 + 32);
    }

    #[test]
    fn layers_have_pieces() {
        let line = ".".repeat(48) + "1" + &".".repeat(207) + "\n";
        let text = format!("@layer trees\n{}", line.repeat(17));
        let cartridge = parse(&text).unwrap();
        let words = layer_words(&cartridge.layers[0]);
        // Eight pieces of 2x2 pictures, and only the second one has something
        assert_eq!(words[..10], [8, 4, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(words.len(), 10 + 8 * 4 * 64);
        let pictures: Vec<_> = words[10..]
            .chunks(64)
            .map(|p| p.iter().any(|w| *w != 0))
            .collect();
        let used: Vec<usize> = (0..32).filter(|n| pictures[*n]).collect();
        assert_eq!(used, [5, 7]);
        assert!(parse(&format!("@layer t\n{}", line.repeat(65))).is_err());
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
