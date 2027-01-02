//! The picture: only what changed, exactly as it is, and roughly where that is too much.
//!
//! A picture is divided into tiles of 32 x 32 pixels. A tile that looks as before costs almost
//! nothing. The others are written pixel by pixel in short steps, much like the QOI format,
//! with two more: "as in the last picture", and "as the pixel above". The last picture can be
//! looked at with an offset, so that scrolling and windows that move stay small.
//!
//! When that is more than the network or the client can take in time, the tiles that need the
//! most are sent as JPEG instead. Once such a tile stands still, it is sent again exactly.
//!
//! A message, with the lowest byte first:
//!
//! | Bytes | What |
//! |---|---|
//! | 1 | [`PICTURE`] |
//! | 1 | 1 if a tile looks at the last picture with an offset |
//! | 2, 2 | Width and height. A new size starts with a black picture |
//! | 4 | The shape of a pixel: width divided by height (f32) |
//! | 4 | The number of the picture, which the client sends back when it has it ready |
//! | 4, n | Length, and the exact tiles: see [`step`] |
//! | 1 | How many JPEG images follow, each with: |
//! | 2, 2n | How many tiles it has, and their numbers |
//! | 4, n | Length, and the image, with the tiles in rows of as many as the screen has columns |
//! | 4 | After the images: when the picture was made, in milliseconds. Only differences count |

use jpeg_encoder::{ColorType, SamplingFactor};

pub const PICTURE: u8 = 1;
/// A message on `/play` with a picture as video. It begins like the other one.
pub const VIDEO: u8 = 2;
/// Of a tile, in pixels
const SIZE: usize = 32;

/// What begins a tile, or passes some. The numbers from 1 to 250 pass that many tiles.
mod tile {
    pub const MOST_PASSED: usize = 250;
    /// Pixels follow, without the last picture
    pub const ALONE: u8 = 0xfb;
    /// All as in the last picture, with the offset of the tile before
    pub const MOVED: u8 = 0xfc;
    /// Pixels follow, with the offset of the tile before
    pub const SAME_OFFSET: u8 = 0xfd;
    /// A new offset (two i16), then pixels
    pub const OFFSET: u8 = 0xfe;
    pub const END: u8 = 0xff;
}

/// What begins a step in a tile
mod step {
    // 0x00: a color that was used lately, by the number of its place
    /// The last color with -2 to 1 added to red, green and blue
    pub const NEAR: u8 = 0x40;
    /// Green with -32 to 31 added, then in a byte how much more red and blue get, -8 to 7
    pub const FAR: u8 = 0x80;
    /// As in the last picture, as the last pixel, or as the pixel above. The rest is the
    /// number of pixels less 1. The highest one says that a byte with more follows, and 255
    /// there that two bytes do.
    pub const BEFORE: (u8, usize) = (0xc0, 32);
    pub const LEFT: (u8, usize) = (0xe0, 16);
    pub const ABOVE: (u8, usize) = (0xf0, 12);
    /// Red, green and blue follow
    pub const COLOR: u8 = 0xfe;
}

/// How long a rough tile has to stand still before it is sent exactly
const STILL: u8 = 4;
/// After so many pictures with JPEG, it is tried whether all fits exactly again
const AGAIN: u32 = 15;

/// JPEG with less quality than this has one color for four pixels, and with more than the other
/// one for each
const WORSE_COLORS: u8 = 55;
const ALL_COLORS: u8 = 75;

/// Turns pictures into messages for one client
#[derive(Default)]
pub struct Encoder {
    width: usize,
    height: usize,
    /// What the client shows, but for the tiles that are `rough`. Blue is highest.
    old: Vec<u32>,
    /// 0 for a tile that the client has exactly, and otherwise 1 and how long it stands still
    rough: Vec<u8>,
    /// Where in `old` some pixels are, by their hash
    places: Vec<u32>,
    new: Vec<u32>,
    /// Tiles that need too much are sent as JPEG
    live: bool,
    /// How many pictures ago that began, or was last tried without
    tried: u32,
    /// Tiles in the last picture that changed, and the bytes that they took
    changed: usize,
    bytes: usize,
    quality: u8,
    /// JPEG has a color for each pixel, and not for each four. Those are also mixed with the ones
    /// of the tile beside it in the image, which shows as thin lines between tiles.
    has_all_colors: bool,
    /// The client is too slow for a color for each pixel
    has_few_colors: bool,
    number: u32,
}

/// A part of the picture
#[derive(Clone, Copy)]
struct Area {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

struct Exact {
    data: Vec<u8>,
    /// Tiles that are still to send
    left: Vec<u16>,
    has_offset: bool,
    changed: usize,
    /// For tiles that did not change, but are exact now
    better: usize,
}

impl Encoder {
    pub fn new() -> Self {
        Self {
            places: vec![u32::MAX; 1 << 16],
            quality: 80,
            has_all_colors: true,
            ..Self::default()
        }
    }

    /// The client has nothing any more, and the next picture is made from a black one
    pub fn start_again(&mut self) {
        (self.width, self.height) = (0, 0);
        (self.live, self.bytes) = (false, 0);
    }

    /// For a picture that is not made here
    pub fn next_number(&mut self) -> u32 {
        self.number = self.number.wrapping_add(1);
        self.number
    }

    /// Like [`Encoder::encode`], but `None` if it does not fit exactly
    pub fn encode_exactly(
        &mut self,
        pixels: &[u32],
        size: (usize, usize),
        pixel_aspect: f64,
        budget: usize,
    ) -> Option<(u32, Vec<u8>)> {
        let number = self.number;
        let sent = self.encode(pixels, size, pixel_aspect, budget);
        if !self.live {
            return sent;
        }
        self.start_again();
        self.number = number;
        None
    }

    /// Whether there is something to send even if the picture stays the same
    pub fn is_rough(&self) -> bool {
        self.rough.iter().any(|&still| still > 0)
    }

    /// Of the JPEG images, 0 while there are none
    pub fn quality(&self) -> u8 {
        if self.live {
            self.quality
        } else {
            0
        }
    }

    /// The message for a picture with 0xRRGGBB pixels, and its number. `None` if the client
    /// shows it already. `budget` is about how many bytes it may have.
    pub fn encode(
        &mut self,
        pixels: &[u32],
        (width, height): (usize, usize),
        pixel_aspect: f64,
        budget: usize,
    ) -> Option<(u32, Vec<u8>)> {
        let is_new = (width, height) != (self.width, self.height);
        if is_new {
            (self.width, self.height) = (width, height);
            self.old = vec![0; width * height];
            self.rough = vec![0; width.div_ceil(SIZE) * height.div_ceil(SIZE)];
        }
        let mut new = std::mem::take(&mut self.new);
        new.clear();
        new.extend(pixels[..width * height].iter().map(|pixel| {
            let [blue, green, red, _] = pixel.to_le_bytes();
            u32::from_le_bytes([red, green, blue, 0])
        }));

        self.tried += 1;
        let exact = if !self.live {
            self.exact(&new, budget, None)
        } else if self.tried > AGAIN {
            self.tried = 0;
            // With room to spare, so that it does not go back and forth
            self.exact(&new, budget * 3 / 4, None)
        } else {
            None
        };
        let is_exact = exact.is_some();
        let exact = exact.or_else(|| {
            let most = (budget / self.changed.max(1)).clamp(200, 512);
            self.exact(&new, budget, Some(most))
        })?;
        let image = (!exact.left.is_empty()).then(|| self.rough_image(&new, &exact.left));
        let rough_bytes = image.as_ref().map_or(0, Vec::len);
        if self.live && is_exact {
            self.live = false;
        } else if !is_exact {
            if !self.live {
                (self.live, self.tried) = (true, 0);
            }
            self.adapt(rough_bytes, budget);
        }
        self.changed = exact.changed;
        self.bytes = exact.data.len() - exact.better + rough_bytes;

        for &tile in &exact.left {
            self.rough[usize::from(tile)] = 1;
        }
        self.new = std::mem::replace(&mut self.old, new);
        if exact.data == [tile::END] && image.is_none() && !is_new {
            return None;
        }

        let number = self.next_number();
        let mut message = Vec::with_capacity(exact.data.len() + rough_bytes + 1000);
        message.extend([PICTURE, exact.has_offset.into()]);
        message.extend((width as u16).to_le_bytes());
        message.extend((height as u16).to_le_bytes());
        message.extend((pixel_aspect as f32).to_le_bytes());
        message.extend(number.to_le_bytes());
        message.extend((exact.data.len() as u32).to_le_bytes());
        message.extend(exact.data);
        message.push(image.is_some().into());
        if let Some(data) = image {
            message.extend((exact.left.len() as u16).to_le_bytes());
            message.extend(exact.left.iter().flat_map(|tile| tile.to_le_bytes()));
            message.extend((data.len() as u32).to_le_bytes());
            message.extend(data);
        }
        Some((number, message))
    }

    /// JPEG has one color for four pixels from now on, which is half as much to unpack
    pub fn use_few_colors(&mut self) {
        self.has_few_colors = true;
        self.has_all_colors = false;
    }

    /// Choose the quality for the next picture
    fn adapt(&mut self, rough_bytes: usize, budget: usize) {
        if rough_bytes > budget * 6 / 5 {
            self.quality = (self.quality - 10).max(20);
        } else if rough_bytes < budget * 3 / 5 {
            self.quality = (self.quality + 2).min(90);
        }
        if self.quality < WORSE_COLORS {
            self.has_all_colors = false;
        } else if self.quality > ALL_COLORS && !self.has_few_colors {
            self.has_all_colors = true;
        }
    }

    fn area(&self, tile: usize) -> Area {
        let columns = self.width.div_ceil(SIZE);
        let (x, y) = (tile % columns * SIZE, tile / columns * SIZE);
        Area {
            x,
            y,
            width: SIZE.min(self.width - x),
            height: SIZE.min(self.height - y),
        }
    }

    /// Write the tiles exactly. With `most`, those that need more bytes than that are left,
    /// and without it, this gives up when all are more than the budget.
    fn exact(&mut self, new: &[u32], budget: usize, most: Option<usize>) -> Option<Exact> {
        let mut out = Exact {
            data: Vec::new(),
            left: Vec::new(),
            has_offset: false,
            changed: 0,
            better: 0,
        };
        let mut recent = [0; 64];
        let mut offset = (0, 0);
        let mut places_known = false;
        let mut passed = 0;
        // What is likely left of the budget for tiles that only get better
        let mut better = budget.saturating_sub(self.bytes);
        let mut is_better = Vec::new();
        let mut cells = Vec::with_capacity(SIZE * SIZE);
        for tile in 0..self.rough.len() {
            let area = self.area(tile);
            let is_same = self.is_same(new, area, (0, 0));
            let rough = self.rough[tile];
            let mut limit = most.unwrap_or(usize::MAX);
            if is_same {
                if rough > 0 && rough <= STILL {
                    self.rough[tile] += 1;
                }
                if rough <= STILL || better == 0 {
                    passed += 1;
                    continue;
                }
                limit = usize::MAX;
            } else {
                out.changed += 1;
                if most.is_some() && rough > 0 && self.looks_heavy(new, area) {
                    out.left.push(tile as u16);
                    passed += 1;
                    continue;
                }
            }

            let start = (out.data.len(), recent, offset);
            let waiting = passed;
            pass(&mut passed, &mut out.data);
            if !is_same && offset != (0, 0) && self.is_same(new, area, offset) {
                out.data.push(tile::MOVED);
                out.has_offset = true;
                is_better.push(tile);
                continue;
            }
            let best = if is_same {
                None
            } else {
                self.best_offset(new, area, offset, &mut places_known)
            };
            match best {
                None => out.data.push(tile::ALONE),
                Some(best) if best == offset => out.data.push(tile::SAME_OFFSET),
                Some((x, y)) => {
                    offset = (x, y);
                    out.data.push(tile::OFFSET);
                    out.data.extend((x as i16).to_le_bytes());
                    out.data.extend((y as i16).to_le_bytes());
                }
            }
            cells.clear();
            for row in area.rows(self.width, (0, 0)) {
                cells.extend(new[row].iter().map(|&pixel| (pixel, u32::MAX)));
            }
            if let Some((best, seen)) = best.and_then(|best| Some((best, self.seen(area, best)?))) {
                for (new_row, old_row) in seen
                    .rows(self.width, (0, 0))
                    .zip(seen.rows(self.width, best))
                {
                    let (x, y) = (new_row.start % self.width, new_row.start / self.width);
                    let first = (y - area.y) * area.width + x - area.x;
                    for (cell, &old) in cells[first..].iter_mut().zip(&self.old[old_row]) {
                        cell.1 = old;
                    }
                }
            }
            let end = out.data.len().saturating_add(limit);
            if write_pixels(&cells, area.width, &mut recent, &mut out.data, end) {
                out.has_offset |= best.is_some_and(|best| best != (0, 0));
                is_better.push(tile);
                if is_same {
                    better = better.saturating_sub(out.data.len() - start.0);
                    out.better += out.data.len() - start.0;
                }
            } else {
                // As if it had not been there
                out.data.truncate(start.0);
                (recent, offset) = (start.1, start.2);
                passed = waiting + 1;
                out.left.push(tile as u16);
            }
            if most.is_none() && out.data.len() > budget {
                self.changed = out.changed;
                return None;
            }
        }
        out.data.push(tile::END);
        for tile in is_better {
            self.rough[tile] = 0;
        }
        Some(out)
    }

    /// Whether all of it is in the last picture, moved by `offset`
    fn is_same(&self, new: &[u32], area: Area, offset: (i32, i32)) -> bool {
        self.seen(area, offset)
            .is_some_and(|seen| (seen.width, seen.height) == (area.width, area.height))
            && area
                .rows(self.width, (0, 0))
                .zip(area.rows(self.width, offset))
                .all(|(new_row, old_row)| new[new_row] == self.old[old_row])
    }

    /// The part of an area that is in the last picture when it is moved by `offset`. `None`
    /// if the client does not have that part exactly. For no offset it is about what was
    /// sent, also roughly.
    fn seen(&self, area: Area, offset: (i32, i32)) -> Option<Area> {
        if offset == (0, 0) {
            return Some(area);
        }
        let clip = |start: usize, length: usize, offset: i32, end: usize| {
            let first = (start as i32).max(-offset);
            let last = ((start + length) as i32).min(end as i32 - offset);
            (first < last).then(|| (first as usize, (last - first) as usize))
        };
        let (x, width) = clip(area.x, area.width, offset.0, self.width)?;
        let (y, height) = clip(area.y, area.height, offset.1, self.height)?;
        let (left, top) = (
            (x as i32 + offset.0) as usize,
            (y as i32 + offset.1) as usize,
        );
        let columns = self.width.div_ceil(SIZE);
        let mut rows = top / SIZE..=(top + height - 1) / SIZE;
        let is_exact = rows.all(|row| {
            let mut tiles = left / SIZE..=(left + width - 1) / SIZE;
            tiles.all(|column| self.rough[row * columns + column] == 0)
        });
        is_exact.then_some(Area {
            x,
            y,
            width,
            height,
        })
    }

    /// How many pixels are the same, in every fourth row
    fn likeness(&self, new: &[u32], area: Area, offset: (i32, i32)) -> usize {
        let Some(area) = self.seen(area, offset) else {
            return 0;
        };
        let rows = area.rows(self.width, (0, 0));
        rows.zip(area.rows(self.width, offset))
            .step_by(4)
            .map(|(new_row, old_row)| {
                let pairs = new[new_row].iter().zip(&self.old[old_row]);
                pairs.filter(|(new, old)| new == old).count()
            })
            .sum()
    }

    /// Where the tile was in the last picture. `None` if the client does not have it.
    fn best_offset(
        &mut self,
        new: &[u32],
        area: Area,
        last: (i32, i32),
        places_known: &mut bool,
    ) -> Option<(i32, i32)> {
        let here = self.rough[area.y / SIZE * self.width.div_ceil(SIZE) + area.x / SIZE] == 0;
        let mut best = (0, None);
        if here {
            best = (self.likeness(new, area, (0, 0)), Some((0, 0)));
        }
        if last != (0, 0) {
            let likeness = self.likeness(new, area, last);
            if likeness > best.0 {
                best = (likeness, Some(last));
            }
        }
        // Good enough, as only every fourth row was counted
        if best.0 * 20 >= area.width * area.height || area.width < SIZE {
            return best.1;
        }
        if !*places_known {
            *places_known = true;
            learn_places(&self.old, self.width, &mut self.places);
        }
        let mut tried = [(0, 0); 8];
        let mut count = 0;
        for column in [0, SIZE / 2] {
            for (y, row) in area.rows(self.width, (0, 0)).enumerate() {
                let Some(place) = place(&new[row.start + column..][..LOOK]) else {
                    continue;
                };
                let at = self.places[place];
                if at == u32::MAX || at as usize >= self.old.len() {
                    continue;
                }
                let (old_x, old_y) = (at as usize % self.width, at as usize / self.width);
                let offset = (
                    old_x as i32 - (area.x + column) as i32,
                    old_y as i32 - (area.y + y) as i32,
                );
                if offset == (0, 0) || tried[..count].contains(&offset) {
                    continue;
                }
                let likeness = self.likeness(new, area, offset);
                if likeness > best.0 {
                    best = (likeness, Some(offset));
                }
                tried[count] = offset;
                count += 1;
                if count == tried.len() {
                    return best.1;
                }
            }
        }
        best.1
    }

    /// A quick look at whether a tile needs many bytes, as most pixels are new colors
    fn looks_heavy(&self, new: &[u32], area: Area) -> bool {
        let mut pixels = 0;
        let mut easy = 0;
        for row in area.rows(self.width, (0, 0)).step_by(8) {
            let row = &new[row];
            pixels += row.len();
            easy += row.windows(2).filter(|pair| pair[0] == pair[1]).count();
        }
        easy * 2 < pixels
    }

    /// The tiles as one JPEG image, of which a few parts are made at the same time. A client
    /// with a slow processor unpacks one image sooner than several.
    fn rough_image(&self, new: &[u32], tiles: &[u16]) -> Vec<u8> {
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let columns = self.width.div_ceil(SIZE).min(tiles.len());
        // Whole rows, so that the tiles lie in the image as on the screen
        let rows = tiles.len().div_ceil(columns);
        let rows_each = rows.div_ceil(threads.min(4)).max(4);
        let parts: Vec<_> = tiles.chunks(rows_each * columns).collect();
        let (first, others) = parts.split_first().expect("there are tiles");
        let parts = std::thread::scope(|scope| {
            let others: Vec<_> = others
                .iter()
                .map(|part| scope.spawn(move || self.rough_part(new, part, columns)))
                .collect();
            let mut parts = vec![self.rough_part(new, first, columns)];
            parts.extend(others.into_iter().filter_map(|part| part.join().ok()));
            parts
        });
        // So many pixels are packed together
        let group = if self.has_all_colors { 8 } else { 16 };
        let interval = columns * rows_each * (SIZE / group) * (SIZE / group);
        join_images(parts, (rows * SIZE) as u16, interval as u16)
    }

    fn rough_part(&self, new: &[u32], tiles: &[u16], columns: usize) -> Vec<u8> {
        let (width, height) = (columns * SIZE, tiles.len().div_ceil(columns) * SIZE);
        let mut colors = vec![0; width * height * 3];
        for (place, &tile) in tiles.iter().enumerate() {
            let area = self.area(tile.into());
            let (left, top) = (place % columns * SIZE, place / columns * SIZE);
            for y in 0..SIZE {
                // The last row and column are repeated, so that no edge is seen
                let row = (area.y + y.min(area.height - 1)) * self.width + area.x;
                let target = &mut colors[((top + y) * width + left) * 3..][..SIZE * 3];
                for (x, color) in target.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                    let pixel = new[row + x.min(area.width - 1)];
                    color.copy_from_slice(&pixel.to_le_bytes()[..3]);
                }
            }
        }
        let mut data = Vec::new();
        let mut encoder = jpeg_encoder::Encoder::new(&mut data, self.quality);
        encoder.set_sampling_factor(if self.has_all_colors {
            SamplingFactor::F_1_1
        } else {
            SamplingFactor::F_2_2
        });
        let encoded = encoder.encode(&colors, width as u16, height as u16, ColorType::Rgb);
        if let Err(error) = encoded {
            log::error!("A part of the picture was not encoded: {error}");
        }
        data
    }
}

impl Area {
    /// Where the rows are in a picture, moved by `offset`
    fn rows(
        self,
        width: usize,
        offset: (i32, i32),
    ) -> impl Iterator<Item = std::ops::Range<usize>> {
        let x = (self.x as i32 + offset.0) as usize;
        let y = (self.y as i32 + offset.1) as usize;
        (y..y + self.height).map(move |y| y * width + x..y * width + x + self.width)
    }
}

/// Make one JPEG image of some that lie below each other. All but the last have `interval`
/// groups of blocks. Each part begins anew, which JPEG has restart markers for.
fn join_images(parts: Vec<Vec<u8>>, height: u16, interval: u16) -> Vec<u8> {
    const START_OF_FRAME: u8 = 0xc0;
    const START_OF_SCAN: u8 = 0xda;
    const RESTART_INTERVAL: u8 = 0xdd;
    const RESTART: u8 = 0xd0;
    const END: [u8; 2] = [0xff, 0xd9];

    let count = parts.len();
    let mut joined = Vec::with_capacity(parts.iter().map(Vec::len).sum::<usize>() + 16);
    for (number, mut part) in parts.into_iter().enumerate() {
        // Each segment has 0xff, its kind and its length
        let (mut at, mut frame) = (2, None);
        while part.get(at + 1).is_some_and(|&kind| kind != START_OF_SCAN) {
            if part[at + 1] == START_OF_FRAME {
                frame = Some(at);
            }
            at += 2 + usize::from(u16::from_be_bytes([part[at + 2], part[at + 3]]));
        }
        let Some(frame) = frame.filter(|_| at + 3 < part.len()) else {
            // It was not encoded, which is logged
            return joined;
        };
        if count == 1 {
            return part;
        }
        let pixels = at + 2 + usize::from(u16::from_be_bytes([part[at + 2], part[at + 3]]));
        if number == 0 {
            part[frame + 5..frame + 7].copy_from_slice(&height.to_be_bytes());
            joined.extend(&part[..at]);
            joined.extend([0xff, RESTART_INTERVAL, 0, 4]);
            joined.extend(interval.to_be_bytes());
            joined.extend(&part[at..part.len() - END.len()]);
        } else {
            joined.extend([0xff, RESTART + (number - 1) as u8 % 8]);
            joined.extend(&part[pixels..part.len() - END.len()]);
        }
    }
    joined.extend(END);
    joined
}

/// How many pixels in a row are looked up
const LOOK: usize = 8;

/// The place of some pixels in the table. `None` if they have one color only, as that is
/// everywhere.
fn place(pixels: &[u32]) -> Option<usize> {
    if pixels[0] == pixels[1] {
        return None;
    }
    let hash = pixels.iter().fold(0u32, |hash, pixel| {
        (hash ^ pixel).wrapping_mul(0x9e37_79b1).rotate_left(13)
    });
    Some((hash >> 16) as usize)
}

/// Every eighth row is enough, since a tile has 32
fn learn_places(old: &[u32], width: usize, places: &mut [u32]) {
    places.fill(u32::MAX);
    for (y, row) in old.chunks_exact(width).enumerate().step_by(8) {
        for (x, pixels) in row.windows(LOOK).enumerate() {
            if let Some(place) = place(pixels) {
                places[place] = (y * width + x) as u32;
            }
        }
    }
}

fn pass(tiles: &mut usize, out: &mut Vec<u8>) {
    while *tiles > 0 {
        let now = (*tiles).min(tile::MOST_PASSED);
        out.push(now as u8);
        *tiles -= now;
    }
}

/// The place of a color among the ones that were used lately
fn recent_place(pixel: u32) -> usize {
    (pixel.wrapping_mul(0x9e37_79b1) >> 26) as usize
}

/// Each cell is a pixel and the one in the last picture. False if it would go past `end`.
fn write_pixels(
    cells: &[(u32, u32)],
    width: usize,
    recent: &mut [u32; 64],
    out: &mut Vec<u8>,
    end: usize,
) -> bool {
    let mut last = 0;
    let mut at = 0;
    while at < cells.len() {
        if out.len() > end {
            return false;
        }
        let rest = &cells[at..];
        let before = rest.iter().take_while(|(new, old)| new == old).count();
        let left = rest.iter().take_while(|(new, _)| *new == last).count();
        let above = if at < width {
            0
        } else {
            let above = rest.iter().zip(&cells[at - width..]);
            above.take_while(|(new, above)| new.0 == above.0).count()
        };
        let longest = before.max(left).max(above);
        if longest > 0 {
            let (kind, most) = match longest {
                _ if longest == before => step::BEFORE,
                _ if longest == left => step::LEFT,
                _ => step::ABOVE,
            };
            out.push(kind + longest.min(most) as u8 - 1);
            if let Some(more) = longest.checked_sub(most) {
                match u8::try_from(more) {
                    Ok(more) if more < 255 => out.push(more),
                    _ => {
                        out.push(255);
                        out.extend((more as u16).to_le_bytes());
                    }
                }
            }
            at += longest;
            last = cells[at - 1].0;
            continue;
        }
        let pixel = rest[0].0;
        let place = recent_place(pixel);
        if recent[place] == pixel {
            out.push(place as u8);
        } else {
            recent[place] = pixel;
            let ([r, g, b, _], [lr, lg, lb, _]) = (pixel.to_le_bytes(), last.to_le_bytes());
            let [dr, dg, db] = [(r, lr), (g, lg), (b, lb)].map(|(a, b)| a.wrapping_sub(b) as i8);
            let (more_red, more_blue) = (dr.wrapping_sub(dg), db.wrapping_sub(dg));
            if [dr, dg, db].iter().all(|d| (-2..2).contains(d)) {
                let bits = |d: i8| (d + 2) as u8;
                out.push(step::NEAR | bits(dr) << 4 | bits(dg) << 2 | bits(db));
            } else if (-32..32).contains(&dg)
                && [more_red, more_blue].iter().all(|d| (-8..8).contains(d))
            {
                out.push(step::FAR | (dg + 32) as u8);
                out.push(((more_red + 8) as u8) << 4 | (more_blue + 8) as u8);
            } else {
                out.extend([step::COLOR, r, g, b]);
            }
        }
        last = pixel;
        at += 1;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the client does, in `web/picture.js`
    #[derive(Default)]
    struct Client {
        size: (usize, usize),
        pixels: Vec<u32>,
        /// Tiles that came as JPEG
        rough: Vec<u16>,
    }

    struct Reader<'a>(&'a [u8]);

    impl<'a> Reader<'a> {
        fn take(&mut self, length: usize) -> &'a [u8] {
            let (taken, rest) = self.0.split_at(length);
            self.0 = rest;
            taken
        }
        fn byte(&mut self) -> u8 {
            self.take(1)[0]
        }
        fn short(&mut self) -> usize {
            u16::from_le_bytes(self.take(2).try_into().unwrap()).into()
        }
        fn long(&mut self) -> usize {
            u32::from_le_bytes(self.take(4).try_into().unwrap()) as usize
        }
    }

    impl Client {
        fn read(&mut self, message: &[u8]) {
            let mut reader = Reader(message);
            assert_eq!(reader.byte(), PICTURE);
            let has_offset = reader.byte();
            let size = (reader.short(), reader.short());
            if size != self.size {
                self.size = size;
                self.pixels = vec![0; size.0 * size.1];
            }
            reader.take(8);
            let length = reader.long();
            let offset = self.read_exact(reader.take(length));
            assert_eq!(has_offset, u8::from(offset));
            self.rough.clear();
            for _ in 0..reader.byte() {
                let count = reader.short();
                self.rough.extend((0..count).map(|_| reader.short() as u16));
                let length = reader.long();
                assert_eq!(reader.take(length)[..2], [0xff, 0xd8]);
            }
            assert!(reader.0.is_empty());
        }

        fn read_exact(&mut self, data: &[u8]) -> bool {
            let mut reader = Reader(data);
            let (width, height) = self.size;
            let old = self.pixels.clone();
            let mut recent = [0; 64];
            let mut offset = (0, 0);
            let mut has_offset = false;
            let mut tile = 0;
            loop {
                let kind = reader.byte();
                if kind == tile::END {
                    break;
                }
                if usize::from(kind) <= tile::MOST_PASSED {
                    tile += usize::from(kind);
                    continue;
                }
                if kind == tile::OFFSET {
                    offset = (reader.short() as i16, reader.short() as i16);
                }
                let columns = width.div_ceil(SIZE);
                let (left, top) = (tile % columns * SIZE, tile / columns * SIZE);
                let (w, h) = (SIZE.min(width - left), SIZE.min(height - top));
                let place = |at: usize| (top + at / w) * width + left + at % w;
                let before = |at: usize| {
                    let moved = i32::from(offset.1) * width as i32 + i32::from(offset.0);
                    old[(place(at) as i32 + moved) as usize]
                };
                has_offset |= kind != tile::ALONE && offset != (0, 0);
                tile += 1;
                if kind == tile::MOVED {
                    for at in 0..w * h {
                        self.pixels[place(at)] = before(at);
                    }
                    continue;
                }
                let (mut at, mut last) = (0, 0u32);
                while at < w * h {
                    let step = reader.byte();
                    let run = match step {
                        step::COLOR => None,
                        0xf0.. => Some(step::ABOVE),
                        0xe0.. => Some(step::LEFT),
                        0xc0.. => Some(step::BEFORE),
                        _ => None,
                    };
                    if let Some((kind, most)) = run {
                        let mut length = usize::from(step - kind) + 1;
                        if length == most {
                            let more = usize::from(reader.byte());
                            length += if more == 255 { reader.short() } else { more };
                        }
                        for _ in 0..length {
                            last = match kind {
                                0xc0 => before(at),
                                0xe0 => last,
                                _ => self.pixels[place(at - w)],
                            };
                            self.pixels[place(at)] = last;
                            at += 1;
                        }
                        continue;
                    }
                    let [r, g, b, _] = last.to_le_bytes();
                    let add = |to: u8, d: u8, less: u8| to.wrapping_add(d).wrapping_sub(less);
                    last = match step {
                        0..0x40 => recent[usize::from(step)],
                        0x40..0x80 => u32::from_le_bytes([
                            add(r, step >> 4 & 3, 2),
                            add(g, step >> 2 & 3, 2),
                            add(b, step & 3, 2),
                            0,
                        ]),
                        0x80..0xc0 => {
                            let green = step & 63;
                            let more = reader.byte();
                            u32::from_le_bytes([
                                add(r, green + (more >> 4), 40),
                                add(g, green, 32),
                                add(b, green + (more & 15), 40),
                                0,
                            ])
                        }
                        _ => {
                            let color = reader.take(3);
                            u32::from_le_bytes([color[0], color[1], color[2], 0])
                        }
                    };
                    recent[recent_place(last)] = last;
                    self.pixels[place(at)] = last;
                    at += 1;
                }
            }
            assert!(reader.0.is_empty());
            has_offset
        }

        fn shows(&self, pixels: &[u32]) -> bool {
            let swap = |pixel: u32| pixel.swap_bytes() >> 8;
            self.pixels.iter().zip(pixels).all(|(a, &b)| *a == swap(b))
        }
    }

    /// Colors without any order, always the same ones
    fn noise(seed: u32) -> impl Iterator<Item = u32> {
        let next = |x: &u32| {
            let x = x ^ x << 13;
            let x = x ^ x >> 17;
            Some(x ^ x << 5)
        };
        std::iter::successors(Some(seed), next).map(|x| x >> 8)
    }

    /// Waves of colors, with a square somewhere
    fn scene(width: usize, height: usize, move_by: usize, square: usize) -> Vec<u32> {
        let pixel = |x: usize, y: usize| {
            if (square..square + 40).contains(&x) && (20..50).contains(&y) {
                return 0xffffff;
            }
            let x = x + move_by;
            ((x * x / 7 + y * 3) as u32 & 0xff) << 16
                | ((x * 5) as u32 & 0xf0) << 8
                | (y as u32 / 9)
        };
        (0..width * height)
            .map(|i| pixel(i % width, i / width))
            .collect()
    }

    #[test]
    fn pictures_arrive_exactly() {
        for size in [(256, 240), (160, 144), (1, 1), (33, 65), (704, 240)] {
            let (mut encoder, mut client) = (Encoder::new(), Client::default());
            for time in 0..12 {
                let scene = scene(size.0, size.1, time * 3, time * 5);
                let sent = encoder.encode(&scene, size, 1.0, usize::MAX);
                client.read(&sent.expect("it changed").1);
                assert!(client.shows(&scene), "{size:?} {time}");
                assert_eq!(encoder.encode(&scene, size, 1.0, usize::MAX), None);
            }
        }
    }

    #[test]
    fn noise_and_black_arrive_exactly() {
        let size = (100, 70);
        let (mut encoder, mut client) = (Encoder::new(), Client::default());
        // Few colors use the places of colors, and many use the whole ones
        for mask in [0xffffff, 0x030303, 0, 0x404040, 0x0f0f0f] {
            let scene: Vec<u32> = noise(7).map(|x| x & mask).take(7000).collect();
            client.read(&encoder.encode(&scene, size, 1.0, usize::MAX).unwrap().1);
            assert!(client.shows(&scene), "{mask:x}");
        }
    }

    #[test]
    fn a_picture_that_moves_is_small() {
        let size = (256, 224);
        let wall: Vec<u32> = noise(3).map(|x| x & 0xf0f0f0).take(512 * 224).collect();
        let at = |x: usize| -> Vec<u32> {
            let rows = wall.as_chunks::<512>().0.iter();
            rows.flat_map(|row| &row[x..x + 256]).copied().collect()
        };
        let (mut encoder, mut client) = (Encoder::new(), Client::default());
        for x in (0..60).step_by(3) {
            let scene = at(x);
            let message = encoder.encode(&scene, size, 1.0, usize::MAX).unwrap().1;
            client.read(&message);
            assert!(client.shows(&scene));
            // Only the edge is new
            assert!(x == 0 || message.len() < 8000, "{}", message.len());
        }
    }

    #[test]
    fn joined_images_are_as_one() {
        let (width, rows) = (96, 64);
        let encode = |colors: &[u8], interval: u16| {
            let mut data = Vec::new();
            let mut encoder = jpeg_encoder::Encoder::new(&mut data, 70);
            encoder.set_sampling_factor(SamplingFactor::F_2_2);
            encoder.set_restart_interval(interval);
            let height = (colors.len() / 3 / width) as u16;
            let encoded = encoder.encode(colors, width as u16, height, ColorType::Rgb);
            encoded.unwrap();
            data
        };
        let interval = (width / 16 * rows / 16) as u16;
        for height in [64, 128, 160, 224] {
            let scene = scene(width, height, 5, 30);
            let colors: Vec<u8> = scene
                .iter()
                .flat_map(|pixel| pixel.to_le_bytes().into_iter().take(3))
                .collect();
            let parts = colors.chunks(width * rows * 3);
            let parts = parts.map(|part| encode(part, 0)).collect();
            let whole = encode(&colors, if height > rows { interval } else { 0 });
            assert!(
                join_images(parts, height as u16, interval) == whole,
                "{height}"
            );
        }
    }

    #[test]
    fn it_is_exact_again_as_soon_as_that_fits() {
        let size = (320, 240);
        let mut encoder = Encoder::new();
        // Everything moves
        let mut is_exact = |from: usize, budget: usize| -> Vec<bool> {
            let show = |i| {
                let scene = scene(size.0, size.1, i * 7, 40);
                let _ = encoder.encode(&scene, size, 1.0, budget).unwrap();
                encoder.quality() == 0
            };
            (from..from + 40).map(show).collect()
        };
        assert!(is_exact(0, 600_000).iter().all(|&is| is));
        assert!(!is_exact(40, 2_000).iter().any(|&is| is));
        let after = is_exact(80, 600_000);
        assert!(!after[0] && after[20..].iter().all(|&is| is), "{after:?}");
    }

    #[test]
    fn what_is_too_much_is_rough_until_it_stands_still() {
        let size = (320, 240);
        let (mut encoder, mut client) = (Encoder::new(), Client::default());
        let budget = 20_000;
        let mut scene = Vec::new();
        for time in 1..30 {
            scene = noise(time).map(|x| x & 0x3f3f3f).take(320 * 240).collect();
            // A part is easy
            scene[..320 * 64].fill(time);
            let message = encoder.encode(&scene, size, 1.0, budget).unwrap().1;
            client.read(&message);
            assert!(
                client.rough.iter().all(|&tile| tile >= 20),
                "{:?}",
                client.rough
            );
            assert!(!client.rough.is_empty());
        }
        assert!(encoder.is_rough());
        let mut messages = 0;
        while encoder.is_rough() {
            if let Some((_, message)) = encoder.encode(&scene, size, 1.0, budget) {
                assert!(message.len() < budget * 2, "{}", message.len());
                client.read(&message);
                assert!(client.rough.is_empty());
            }
            messages += 1;
            assert!(messages < 100);
        }
        assert!(client.shows(&scene));
        assert_eq!(encoder.encode(&scene, size, 1.0, budget), None);
    }
}
