//! Loader for MAME ROM sets.
//!
//! A set is a zip archive with the mask ROMs of a handheld and one SVG file
//! per LCD panel. Which files belong to which game is listed in
//! [`games`](crate::games). A file is recognised by its name or its
//! checksum, so renamed dumps and revised artwork both work.

use std::io::{Cursor, Read};

use resvg::{tiny_skia, usvg};
use zip::ZipArchive;

use crate::artwork::{blend, Artwork, Segment};
use crate::cpu::{BuzzerSource, Model, MAX_SEGMENTS};
use crate::games::{Buzzer, Game, Layout, RomFile, GAMES};
use crate::handheld::{Handheld, LoadError, Piezo};
use crate::input::Matrix;

/// The artwork is scaled to fit this size.
const MAX_WIDTH: f32 = 960.0;
const MAX_HEIGHT: f32 = 720.0;
/// Space between two LCD panels, as part of the panel height.
const PANEL_GAP: f32 = 0.04;
const GAP_COLOR: u32 = 0xFF20_2020;

/// Larger than any file in a real set; protects against zip bombs.
const MAX_FILE_SIZE: u64 = 32 << 20;

type Archive<'a> = ZipArchive<Cursor<&'a [u8]>>;

pub fn is_zip(data: &[u8]) -> bool {
    data.starts_with(b"PK\x03\x04")
}

/// Whether the data is a zip archive with a supported game, even if some of
/// its files are missing.
pub fn is_set(data: &[u8]) -> bool {
    is_zip(data)
        && open(data).is_ok_and(|mut archive| {
            matches!(
                identify(&mut archive),
                Ok(_) | Err(LoadError::MissingFile { .. })
            )
        })
}

fn damaged(what: impl std::fmt::Display) -> LoadError {
    LoadError::Damaged(what.to_string())
}

fn open(data: &[u8]) -> Result<Archive<'_>, LoadError> {
    ZipArchive::new(Cursor::new(data)).map_err(damaged)
}

struct Entry {
    index: usize,
    name: String,
    crc32: u32,
}

impl Entry {
    fn is(&self, file: &RomFile) -> bool {
        self.crc32 == file.crc32 || self.name.eq_ignore_ascii_case(file.name)
    }
}

fn entries(archive: &mut Archive) -> Result<Vec<Entry>, LoadError> {
    (0..archive.len())
        .map(|index| {
            let file = archive.by_index_raw(index).map_err(damaged)?;
            let name = file.name().map_err(damaged)?;
            Ok(Entry {
                index,
                name: name.rsplit(['/', '\\']).next().unwrap_or(&name).to_string(),
                crc32: file.crc32(),
            })
        })
        .collect()
}

fn files(game: &Game) -> impl Iterator<Item = &RomFile> {
    [&game.program]
        .into_iter()
        .chain(&game.melody)
        .chain(game.screens)
}

/// Find the game whose files are in the archive.
fn identify(archive: &mut Archive) -> Result<(&'static Game, Vec<Entry>), LoadError> {
    let entries = entries(archive)?;
    let has = |file: &RomFile| entries.iter().any(|entry| entry.is(file));
    if let Some(game) = GAMES.iter().find(|game| files(game).all(has)) {
        return Ok((game, entries));
    }
    // Several games share a program, but the artwork is unique
    let partial = GAMES
        .iter()
        .find(|game| game.screens.iter().any(has))
        .or_else(|| GAMES.iter().find(|game| has(&game.program)));
    Err(match partial {
        Some(game) => LoadError::MissingFile {
            game: game.title.to_string(),
            file: files(game)
                .filter(|file| !has(file))
                .map(|file| file.name)
                .collect::<Vec<_>>()
                .join(", "),
        },
        None => LoadError::UnknownSet,
    })
}

fn read(archive: &mut Archive, entries: &[Entry], file: &RomFile) -> Result<Vec<u8>, LoadError> {
    // Prefer the exact file where a merged set has several candidates
    let entry = entries
        .iter()
        .find(|entry| entry.crc32 == file.crc32)
        .or_else(|| entries.iter().find(|entry| entry.is(file)))
        .ok_or(LoadError::UnknownSet)?;
    let source = archive.by_index(entry.index).map_err(damaged)?;
    let mut data = Vec::new();
    source
        .take(MAX_FILE_SIZE)
        .read_to_end(&mut data)
        .map_err(damaged)?;
    Ok(data)
}

/// Load the game in a ROM set.
pub fn load(data: &[u8]) -> Result<Handheld, LoadError> {
    let mut archive = open(data)?;
    let (game, entries) = identify(&mut archive)?;

    let program = read(&mut archive, &entries, &game.program)?;
    let melody = match &game.melody {
        Some(file) => read(&mut archive, &entries, file)?,
        None => Vec::new(),
    };
    let mut panels = Vec::new();
    for file in game.screens {
        panels.push(parse_svg(&read(&mut archive, &entries, file)?)?);
    }

    let is_sm500 = game.model.is_sm500_type();
    Ok(Handheld {
        title: game.title.to_string(),
        model: game.model,
        buzzer: match (game.model, game.buzzer) {
            (Model::Sm510, Buzzer::Usual) => BuzzerSource::Divider(2),
            _ => BuzzerSource::Direct,
        },
        piezo: Piezo {
            r_mask: 1 << game.piezo_pin,
            s_mask: u8::from(game.buzzer == Buzzer::WithS1),
        },
        program,
        melody,
        matrix: Matrix {
            rows: game.inputs.rows.to_vec(),
            fixed_row: game
                .inputs
                .last_row_fixed
                .then(|| game.inputs.rows.len() - 1),
            ba: game.inputs.ba,
            b: game.inputs.b,
            select_shift: u8::from(is_sm500 || game.buzzer == Buzzer::WithS1),
        },
        response: game.response,
        artwork: compose(&panels, game.layout, is_sm500)?,
    })
}

/// Arrange the panels on one canvas and draw them.
fn compose(panels: &[usvg::Tree], layout: Layout, is_sm500: bool) -> Result<Artwork, LoadError> {
    let sideways = layout == Layout::SideBySide;
    // Work with panels of the same height (or width when stacked)
    let sizes: Vec<(f32, f32)> = panels
        .iter()
        .map(|panel| {
            let (w, h) = (panel.size().width(), panel.size().height());
            if sideways {
                (w / h, 1.0)
            } else {
                (1.0, h / w)
            }
        })
        .collect();
    let gap = if panels.len() > 1 { PANEL_GAP } else { 0.0 };
    let sum = |sizes: &mut dyn Iterator<Item = f32>| sizes.sum::<f32>() + gap;
    let (total_w, total_h) = if sideways {
        (sum(&mut sizes.iter().map(|s| s.0)), 1.0)
    } else {
        (1.0, sum(&mut sizes.iter().map(|s| s.1)))
    };
    let scale = (MAX_WIDTH / total_w).min(MAX_HEIGHT / total_h);
    let width = (total_w * scale).round().max(1.0) as u32;
    let height = (total_h * scale).round().max(1.0) as u32;

    let mut artwork = Artwork {
        width,
        height,
        background: vec![GAP_COLOR; (width * height) as usize],
        segments: Vec::new(),
    };
    let (mut x, mut y) = (0.0, 0.0);
    for (panel, (w, h)) in panels.iter().zip(sizes) {
        let area = (
            (x * scale).round() as u32,
            (y * scale).round() as u32,
            ((w * scale).round() as u32).clamp(1, width),
            ((h * scale).round() as u32).clamp(1, height),
        );
        draw_panel(panel, area, is_sm500, &mut artwork)?;
        if sideways {
            x += w + gap;
        } else {
            y += h + gap;
        }
    }
    Ok(artwork)
}

fn draw_panel(
    tree: &usvg::Tree,
    (left, top, width, height): (u32, u32, u32, u32),
    is_sm500: bool,
    artwork: &mut Artwork,
) -> Result<(), LoadError> {
    let to_panel = tiny_skia::Transform::from_scale(
        width as f32 / tree.size().width(),
        height as f32 / tree.size().height(),
    );
    let mut canvas =
        tiny_skia::Pixmap::new(width, height).ok_or_else(|| damaged("the artwork is empty"))?;
    let mut images = Vec::new();
    draw_group(tree.root(), to_panel, is_sm500, &mut canvas, &mut images);

    for (y, row) in canvas.pixels().chunks_exact(width as usize).enumerate() {
        let start = (top as usize + y) * artwork.width as usize + left as usize;
        if let Some(out) = artwork.background.get_mut(start..start + row.len()) {
            for (out, pixel) in out.iter_mut().zip(row) {
                *out = blend(0xFFFF_FFFF, rgba(pixel));
            }
        }
    }
    artwork.segments.extend(images.into_iter().map(|mut image| {
        image.x += left;
        image.y += top;
        image
    }));
    Ok(())
}

fn rgba(pixel: &tiny_skia::PremultipliedColorU8) -> [u8; 4] {
    [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
}

/// Draw the static parts of a group and collect the segments in it.
fn draw_group(
    group: &usvg::Group,
    to_panel: tiny_skia::Transform,
    is_sm500: bool,
    canvas: &mut tiny_skia::Pixmap,
    segments: &mut Vec<Segment>,
) {
    let parent = to_panel.pre_concat(group.abs_transform());
    for node in group.children() {
        if let Some(index) = segment_index(node.id(), is_sm500) {
            segments.extend(draw_segment(node, index, parent, to_panel, canvas));
            continue;
        }
        match node {
            usvg::Node::Group(inner) if contains_segment(inner, is_sm500) => {
                draw_group(inner, to_panel, is_sm500, canvas, segments);
            }
            _ => {
                if let Some(bounds) = node.abs_layer_bounding_box() {
                    let place = parent.pre_translate(bounds.x(), bounds.y());
                    resvg::render_node(node, place, &mut canvas.as_mut());
                }
            }
        }
    }
}

fn contains_segment(group: &usvg::Group, is_sm500: bool) -> bool {
    group.children().iter().any(|node| {
        segment_index(node.id(), is_sm500).is_some()
            || matches!(node, usvg::Node::Group(inner) if contains_segment(inner, is_sm500))
    })
}

/// Draw one segment into an image of its own, cropped to the panel.
///
/// `parent` transforms from the coordinates of the node to the panel, and
/// `to_panel` from those of the whole picture.
fn draw_segment(
    node: &usvg::Node,
    index: usize,
    parent: tiny_skia::Transform,
    to_panel: tiny_skia::Transform,
    canvas: &tiny_skia::Pixmap,
) -> Option<Segment> {
    let bounds = node.abs_layer_bounding_box()?;
    let area = bounds.transform(to_panel)?;
    let x = area.left().floor().max(0.0);
    let y = area.top().floor().max(0.0);
    let right = area.right().ceil().min(canvas.width() as f32);
    let bottom = area.bottom().ceil().min(canvas.height() as f32);
    if right <= x || bottom <= y {
        return None;
    }
    let mut image = tiny_skia::Pixmap::new((right - x) as u32, (bottom - y) as u32)?;
    // The renderer moves the node to the origin; move it back
    let place = parent
        .post_translate(-x, -y)
        .pre_translate(bounds.x(), bounds.y());
    resvg::render_node(node, place, &mut image.as_mut())?;
    Some(Segment {
        index,
        x: x as u32,
        y: y as u32,
        width: image.width(),
        pixels: image.pixels().iter().map(rgba).collect(),
    })
}

/// Prefix of the element ids that [`parse_svg`] gives to segments.
const SEGMENT_ID: &str = "lcd-segment-";

/// Parse the SVG file of an LCD panel.
///
/// MAME marks a segment with a `<title>` child holding its position. The
/// renderer drops titles, so they are turned into ids first.
fn parse_svg(data: &[u8]) -> Result<usvg::Tree, LoadError> {
    let source = std::str::from_utf8(data).map_err(damaged)?;
    let options = usvg::roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let document =
        usvg::roxmltree::Document::parse_with_options(source, options).map_err(damaged)?;

    // (range to replace, replacement), in document order
    let mut edits = Vec::new();
    for (number, node) in document.descendants().enumerate() {
        let title = node
            .children()
            .find(|child| child.tag_name().name() == "title")
            .and_then(|title| title.text())
            .map(str::trim);
        let Some(title) = title.filter(|title| parse_position(title).is_some()) else {
            continue;
        };
        let id = format!("{SEGMENT_ID}{title}-{number}");
        match node.attribute_node("id") {
            Some(old) => edits.push((old.range_value(), id)),
            None => {
                // After "<name"
                let start = node.range().start;
                let name = source[start..]
                    .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
                    .unwrap_or(0);
                let at = start + name;
                edits.push((at..at, format!(" id=\"{id}\"")));
            }
        }
    }

    let mut text = String::with_capacity(source.len() + 32 * edits.len());
    let mut copied = 0;
    for (range, replacement) in edits {
        text.push_str(&source[copied..range.start]);
        text.push_str(&replacement);
        copied = range.end;
    }
    text.push_str(&source[copied..]);
    usvg::Tree::from_str(
        &text,
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    )
    .map_err(damaged)
}

/// Parse a position such as "2.0.3".
fn parse_position(text: &str) -> Option<[usize; 3]> {
    let mut parts = text.split('.').map(|part| part.parse().ok());
    let position = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(position)
}

/// Segment number of an SVG element, see [`crate::cpu::SegmentBits`].
fn segment_index(id: &str, is_sm500: bool) -> Option<usize> {
    let (position, _) = id.strip_prefix(SEGMENT_ID)?.rsplit_once('-')?;
    let [group, segment, common] = parse_position(position)?;
    let (segments, commons) = if is_sm500 { (4, 2) } else { (16, 4) };
    let index = (group * segments + segment) * commons + common;
    (segment < segments && common < commons && index < MAX_SEGMENTS).then_some(index)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// A panel of 100x50 with a white backdrop and one segment that covers
    /// the left half, inside a group that is moved.
    fn panel(title: &str) -> String {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 50" width="100pt" height="50pt">
            <rect width="100" height="50" fill="#ffffff"/>
            <g transform="translate(-10 0)"><g id="old"><title>{title}</title>
            <path transform="translate(10 0)" d="M0 0H50V50H0z" fill="#000000"/></g></g></svg>"##
        )
    }

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    /// A Donkey Kong set with a program and artwork made for testing.
    pub fn test_set(program: &[u8]) -> Vec<u8> {
        zip(&[
            ("dk-52", program),
            ("gnw_dkong_top.svg", panel("0.0.0").as_bytes()),
            ("gnw_dkong_bottom.svg", panel("1.15.3").as_bytes()),
        ])
    }

    #[test]
    fn loads_a_set_by_file_names() {
        let set = test_set(&[0; 0x1000]);
        assert!(is_set(&set));
        let game = load(&set).unwrap();
        assert_eq!(game.title, "Game & Watch: Donkey Kong");
        let art = &game.artwork;
        // Two 2:1 panels and a gap
        assert_eq!((art.width, art.height), (692, 720));
        let places: Vec<_> = art
            .segments
            .iter()
            .map(|s| (s.index, s.x, s.width, s.y > 300))
            .collect();
        assert_eq!(places, [(0, 0, 346, false), (127, 0, 346, true)]);
        assert!(art.segments[0].pixels.iter().all(|p| *p == [0, 0, 0, 255]));
        assert_eq!(art.background[0], 0xFFFF_FFFF);
        assert_eq!(art.background[(360 * 692 + 5) as usize], GAP_COLOR);
    }

    #[test]
    fn names_what_is_missing() {
        let set = zip(&[("DK-52", &[0; 4]), ("gnw_dkong_top.svg", b"")]);
        assert!(is_set(&set));
        let error = load(&set).unwrap_err().to_string();
        assert!(error.contains("Donkey Kong") && error.contains("gnw_dkong_bottom.svg"));
        assert!(!error.contains("dk-52"));
    }

    #[test]
    fn rejects_other_archives() {
        let other = zip(&[("game.nes", b"NES")]);
        assert!(!is_set(&other));
        assert!(matches!(load(&other), Err(LoadError::UnknownSet)));
        assert!(matches!(load(b"PK\x03\x04"), Err(LoadError::Damaged(_))));
    }

    #[test]
    fn segment_numbers() {
        assert_eq!(segment_index("lcd-segment-2.0.3-17", false), Some(131));
        assert_eq!(segment_index("lcd-segment-8.3.1-17", true), Some(71));
        assert_eq!(segment_index("lcd-segment-0.4.0-17", true), None);
        assert_eq!(segment_index("path2.0.3", false), None);
    }
}
