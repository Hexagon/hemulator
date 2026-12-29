//! A Starling-16 cartridge is a text file (`.s16`): the program, with the
//! pictures of its sprites among it.
//!
//! ```text
//! -- title: My game
//! function draw()
//!   cls(1)
//!   spr(1, 100, 100)
//! end
//!
//! @sprite 1
//! ......7777......
//! ....77777777....
//! ```
//!
//! A line `@sprite N` (N from 1 to 255) is followed by up to 16 rows of up
//! to 16 pixels: `.` or `0` is see-through, `1` to `9` and `a` to `f` are
//! colors 1 to 15 of the palette row the sprite is drawn with. A line
//! `@palette` is followed by lines `N RRGGBB` that change colors of the
//! palette. Everything else is the program.

use crate::video::SPRITE_SIZE;

pub struct Cartridge {
    pub title: String,
    pub code: String,
    pub sprites: Vec<(usize, [u8; SPRITE_SIZE * SPRITE_SIZE])>,
    pub palette: Vec<(usize, u32)>,
}

fn pixel_row(line: &str) -> Option<Vec<u8>> {
    let line = line.trim_end();
    if line.is_empty() || line.chars().count() > SPRITE_SIZE {
        return None;
    }
    line.chars()
        .map(|c| match c {
            '.' => Some(0),
            c => c.to_digit(16).map(|d| d as u8),
        })
        .collect()
}

/// Read a cartridge. The program keeps its line numbers: lines of sprites
/// become empty lines of it.
pub fn parse(text: &str) -> Result<Cartridge, String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut code = Vec::with_capacity(lines.len());
    let mut sprites = Vec::new();
    let mut palette = Vec::new();
    let mut title = String::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if title.is_empty() {
            if let Some(t) = trimmed.strip_prefix("-- title:") {
                title = t.trim().to_string();
            }
        }
        if let Some(rest) = trimmed.strip_prefix("@sprite") {
            let n: usize = rest
                .trim()
                .parse()
                .ok()
                .filter(|n| (1..=255).contains(n))
                .ok_or_else(|| format!("line {}: `@sprite` needs a number from 1 to 255", i + 1))?;
            code.push("");
            i += 1;
            let mut pixels = [0u8; SPRITE_SIZE * SPRITE_SIZE];
            let mut row = 0;
            while row < SPRITE_SIZE && i < lines.len() {
                let Some(values) = pixel_row(lines[i]) else {
                    break;
                };
                pixels[row * SPRITE_SIZE..row * SPRITE_SIZE + values.len()]
                    .copy_from_slice(&values);
                code.push("");
                row += 1;
                i += 1;
            }
            sprites.push((n, pixels));
            continue;
        }
        if trimmed == "@palette" {
            code.push("");
            i += 1;
            while i < lines.len() {
                let mut parts = lines[i].split_whitespace();
                let (Some(n), Some(rgb), None) = (parts.next(), parts.next(), parts.next()) else {
                    break;
                };
                let (Ok(n), Ok(rgb)) = (
                    n.parse::<usize>(),
                    u32::from_str_radix(rgb.trim_start_matches('#'), 16),
                ) else {
                    break;
                };
                if n > 255 || rgb > 0xFF_FFFF {
                    return Err(format!(
                        "line {}: a palette color is `N RRGGBB` with N up to 255",
                        i + 1
                    ));
                }
                palette.push((n, rgb));
                code.push("");
                i += 1;
            }
            continue;
        }
        code.push(line);
        i += 1;
    }
    Ok(Cartridge {
        title,
        code: code.join("\n"),
        sprites,
        palette,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprites_and_palette_come_out_and_lines_stay() {
        let text = "-- title: Test\nx = 1\n@sprite 2\n.1\nf.\n@palette\n3 ff0000\ny = 2\n";
        let cart = parse(text).unwrap();
        assert_eq!(cart.title, "Test");
        assert_eq!(cart.sprites.len(), 1);
        let (n, px) = &cart.sprites[0];
        assert_eq!(*n, 2);
        assert_eq!((px[0], px[1], px[16]), (0, 1, 15));
        assert_eq!(cart.palette, vec![(3, 0xFF0000)]);
        // y = 2 is still on line 8
        assert_eq!(cart.code.lines().nth(7), Some("y = 2"));
        assert!(parse("@sprite 0\n").is_err());
    }
}
