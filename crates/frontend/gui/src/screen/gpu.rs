//! OpenGL side of the screen
//!
//! Everything here needs the context of the window to be current. The shaders
//! are GLSL 1.50 (OpenGL 3.2), the version that the window asks for.

use crate::display_filter::{DisplayFilter, Persistence};
use egui_glow::glow::{self, HasContext};
use emu_core::types::Frame;
use std::collections::HashMap;

/// A texture that can be drawn to
#[derive(Clone, Copy)]
struct Target {
    texture: glow::Texture,
    framebuffer: glow::Framebuffer,
}

pub struct Renderer {
    /// Without vertices, but a core context needs one to draw
    vertex_array: glow::VertexArray,
    persistence_program: glow::Program,
    /// Compiled filters. One that does not compile has the program of `None`.
    programs: HashMap<DisplayFilter, glow::Program>,
    filter: DisplayFilter,
    /// Last frame of the system
    source: glow::Texture,
    size: [i32; 2],
    /// Picture with afterglow, and the one before
    history: [Target; 2],
    history_size: [i32; 2],
    /// `history[0]` holds the picture on the screen
    history_valid: bool,
    /// Counts the frames, for noise that changes
    frames: u16,
}

impl Renderer {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        unsafe {
            let none = link(gl, &filter_source(DisplayFilter::None))?;
            Ok(Self {
                vertex_array: gl.create_vertex_array()?,
                persistence_program: link(gl, include_str!("shaders/persistence.glsl"))?,
                programs: HashMap::from([(DisplayFilter::None, none)]),
                filter: DisplayFilter::None,
                source: create_texture(gl)?,
                size: [0, 0],
                history: [create_target(gl)?, create_target(gl)?],
                history_size: [0, 0],
                history_valid: false,
                frames: 0,
            })
        }
    }

    /// Choose the filter. If it does not work on this GPU, the picture is
    /// shown without it and the error is returned once.
    pub fn set_filter(&mut self, gl: &glow::Context, filter: DisplayFilter) -> Result<(), String> {
        if self.filter != filter {
            self.filter = filter;
            self.forget_history();
        }
        if self.programs.contains_key(&filter) {
            return Ok(());
        }
        let linked = unsafe { link(gl, &filter_source(filter)) };
        let fallback = self.programs[&DisplayFilter::None];
        let program = linked.as_ref().copied().unwrap_or(fallback);
        self.programs.insert(filter, program);
        linked
            .map(|_| ())
            .map_err(|e| format!("The filter {} does not work here: {e}", filter.name()))
    }

    /// Start without afterglow of earlier pictures
    pub fn forget_history(&mut self) {
        self.history_valid = false;
    }

    /// Take over the next frame of the system
    pub fn upload(&mut self, gl: &glow::Context, frame: &Frame) {
        let size = [frame.width as i32, frame.height as i32];
        if frame.pixels.len() < frame.width as usize * frame.height as usize {
            return;
        }
        self.frames = self.frames.wrapping_add(1);
        // 0xAARRGGBB is BGRA in memory (as a number, on any machine)
        let pixels: &[u8] = bytemuck::cast_slice(&frame.pixels);
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.source));
            if self.size == size {
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    size[0],
                    size[1],
                    glow::BGRA,
                    glow::UNSIGNED_INT_8_8_8_8_REV,
                    glow::PixelUnpackData::Slice(Some(pixels)),
                );
            } else {
                allocate(gl, size, Some(pixels));
                self.size = size;
                self.history_valid = false;
            }
        }
        if let Some(persistence) = self.filter.persistence() {
            self.add_to_history(gl, persistence);
        }
    }

    fn add_to_history(&mut self, gl: &glow::Context, persistence: Persistence) {
        let (glow_part, lag) = match persistence {
            _ if !self.history_valid => (0.0, 0.0),
            Persistence::Glow(part) => (part, 0.0),
            Persistence::Lag(part) => (0.0, part),
        };
        let [previous, next] = self.history;
        unsafe {
            if self.history_size != self.size {
                for target in self.history {
                    gl.bind_texture(glow::TEXTURE_2D, Some(target.texture));
                    allocate(gl, self.size, None);
                }
                self.history_size = self.size;
            }
            let program = self.persistence_program;
            gl.use_program(Some(program));
            set_uniform(gl, program, "uGlow", &[glow_part]);
            set_uniform(gl, program, "uLag", &[lag]);
            gl.uniform_1_i32(gl.get_uniform_location(program, "uHistory").as_ref(), 1);
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(previous.texture));
            let area = [0, 0, self.size[0], self.size[1]];
            // egui clips what is drawn to the window
            let clipped = gl.is_enabled(glow::SCISSOR_TEST);
            gl.disable(glow::SCISSOR_TEST);
            self.run(gl, program, self.source, Some(next.framebuffer), area);
            if clipped {
                gl.enable(glow::SCISSOR_TEST);
            }
        }
        self.history = [next, previous];
        self.history_valid = true;
    }

    /// Draw the picture to `area` (left, bottom, width, height) of a framebuffer
    pub fn draw(
        &mut self,
        gl: &glow::Context,
        framebuffer: Option<glow::Framebuffer>,
        area: [i32; 4],
        pixels_per_point: f32,
    ) {
        if self.size[0] == 0 || area[2] <= 0 || area[3] <= 0 {
            return;
        }
        let picture = match self.filter.persistence() {
            Some(persistence) => {
                // The filter was chosen after the last frame
                if !self.history_valid {
                    self.add_to_history(gl, persistence);
                }
                self.history[0].texture
            }
            None => self.source,
        };
        let program = self.programs[&self.filter];
        let output = [area[2] as f32, area[3] as f32];
        unsafe {
            gl.use_program(Some(program));
            set_uniform(gl, program, "uSource", &self.size.map(|n| n as f32));
            set_uniform(gl, program, "uOutput", &output);
            set_uniform(gl, program, "uDot", &[pixels_per_point.round().max(1.0)]);
            set_uniform(gl, program, "uFrame", &[self.frames.into()]);
            self.run(gl, program, picture, framebuffer, area);
        }
    }

    /// Draw the picture to memory
    pub fn capture(
        &mut self,
        gl: &glow::Context,
        size: [i32; 2],
        pixels_per_point: f32,
    ) -> Result<Frame, String> {
        let mut frame = Frame::new(size[0] as u32, size[1] as u32);
        unsafe {
            let target = create_target(gl)?;
            gl.bind_texture(glow::TEXTURE_2D, Some(target.texture));
            allocate(gl, size, None);
            gl.disable(glow::SCISSOR_TEST);
            let area = [0, 0, size[0], size[1]];
            self.draw(gl, Some(target.framebuffer), area, pixels_per_point);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target.framebuffer));
            gl.read_pixels(
                0,
                0,
                size[0],
                size[1],
                glow::BGRA,
                glow::UNSIGNED_INT_8_8_8_8_REV,
                glow::PixelPackData::Slice(Some(bytemuck::cast_slice_mut(&mut frame.pixels))),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.delete_framebuffer(target.framebuffer);
            gl.delete_texture(target.texture);
        }
        // OpenGL starts at the bottom
        let rows = frame.pixels.chunks(size[0] as usize).rev();
        frame.pixels = rows.flatten().copied().collect();
        Ok(frame)
    }

    /// Run a program for each pixel of `area`. egui sets its own state again
    /// after a callback, apart from the framebuffer.
    unsafe fn run(
        &self,
        gl: &glow::Context,
        program: glow::Program,
        texture: glow::Texture,
        framebuffer: Option<glow::Framebuffer>,
        area: [i32; 4],
    ) {
        gl.bind_framebuffer(glow::FRAMEBUFFER, framebuffer);
        gl.viewport(area[0], area[1], area[2], area[3]);
        gl.disable(glow::BLEND);
        gl.use_program(Some(program));
        gl.uniform_1_i32(gl.get_uniform_location(program, "uTexture").as_ref(), 0);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.bind_vertex_array(Some(self.vertex_array));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
    }
}

fn filter_source(filter: DisplayFilter) -> String {
    [include_str!("shaders/common.glsl"), shader(filter)].concat()
}

unsafe fn link(gl: &glow::Context, fragment_source: &str) -> Result<glow::Program, String> {
    let program = gl.create_program()?;
    let sources = [
        (glow::VERTEX_SHADER, include_str!("shaders/vertex.glsl")),
        (glow::FRAGMENT_SHADER, fragment_source),
    ];
    let mut log = String::new();
    for (kind, source) in sources {
        let shader = gl.create_shader(kind)?;
        gl.shader_source(shader, source);
        gl.compile_shader(shader);
        if !gl.get_shader_compile_status(shader) {
            log += &gl.get_shader_info_log(shader);
        }
        gl.attach_shader(program, shader);
        // Deleted together with the program
        gl.delete_shader(shader);
    }
    gl.link_program(program);
    if gl.get_program_link_status(program) {
        return Ok(program);
    }
    log += &gl.get_program_info_log(program);
    gl.delete_program(program);
    Err(log.trim().to_string())
}

/// Set a float or vec2. Uniforms that a shader does not use are ignored.
unsafe fn set_uniform(gl: &glow::Context, program: glow::Program, name: &str, value: &[f32]) {
    let location = gl.get_uniform_location(program, name);
    match value {
        [x] => gl.uniform_1_f32(location.as_ref(), *x),
        [x, y] => gl.uniform_2_f32(location.as_ref(), *x, *y),
        _ => unreachable!("uniforms are floats or vec2"),
    }
}

unsafe fn create_texture(gl: &glow::Context) -> Result<glow::Texture, String> {
    let texture = gl.create_texture()?;
    gl.bind_texture(glow::TEXTURE_2D, Some(texture));
    // The shaders read single pixels
    for (name, value) in [
        (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
        (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
        (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
        (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
    ] {
        gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
    }
    Ok(texture)
}

unsafe fn create_target(gl: &glow::Context) -> Result<Target, String> {
    let texture = create_texture(gl)?;
    allocate(gl, [1, 1], None);
    let framebuffer = gl.create_framebuffer()?;
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
    gl.framebuffer_texture_2d(
        glow::FRAMEBUFFER,
        glow::COLOR_ATTACHMENT0,
        glow::TEXTURE_2D,
        Some(texture),
        0,
    );
    gl.bind_framebuffer(glow::FRAMEBUFFER, None);
    Ok(Target {
        texture,
        framebuffer,
    })
}

/// Give the bound texture a size and a content
unsafe fn allocate(gl: &glow::Context, size: [i32; 2], pixels: Option<&[u8]>) {
    gl.tex_image_2d(
        glow::TEXTURE_2D,
        0,
        glow::RGBA8 as i32,
        size[0],
        size[1],
        0,
        glow::BGRA,
        glow::UNSIGNED_INT_8_8_8_8_REV,
        glow::PixelUnpackData::Slice(pixels),
    );
}

/// GLSL source of the `effect` function
fn shader(filter: DisplayFilter) -> &'static str {
    match filter {
        DisplayFilter::None | DisplayFilter::PhosphorPersistence => {
            include_str!("shaders/none.glsl")
        }
        DisplayFilter::SonyTrinitron => include_str!("shaders/sony_trinitron.glsl"),
        DisplayFilter::Ibm5151 => include_str!("shaders/ibm5151.glsl"),
        DisplayFilter::Commodore1702 => include_str!("shaders/commodore1702.glsl"),
        DisplayFilter::VgaMonitor => include_str!("shaders/vga_monitor.glsl"),
        DisplayFilter::SharpLcd => include_str!("shaders/sharp_lcd.glsl"),
        DisplayFilter::RcaVictor => include_str!("shaders/rca_victor.glsl"),
        DisplayFilter::SonyPvm => include_str!("shaders/sony_pvm.glsl"),
        DisplayFilter::ArcadeMonitor => include_str!("shaders/arcade_monitor.glsl"),
        DisplayFilter::AmberMonitor => include_str!("shaders/amber_monitor.glsl"),
        DisplayFilter::AtariSm124 => include_str!("shaders/atari_sm124.glsl"),
        DisplayFilter::PlasmaDisplay => include_str!("shaders/plasma_display.glsl"),
        DisplayFilter::CompositeTv => concat!(
            include_str!("shaders/tv.glsl"),
            include_str!("shaders/composite_tv.glsl")
        ),
        DisplayFilter::AntennaTv => concat!(
            include_str!("shaders/tv.glsl"),
            include_str!("shaders/antenna_tv.glsl")
        ),
        DisplayFilter::VhsTape => concat!(
            include_str!("shaders/tv.glsl"),
            include_str!("shaders/vhs_tape.glsl")
        ),
        DisplayFilter::GameBoy => concat!(
            include_str!("shaders/four_shades.glsl"),
            include_str!("shaders/game_boy.glsl")
        ),
        DisplayFilter::GameBoyPocket => concat!(
            include_str!("shaders/four_shades.glsl"),
            include_str!("shaders/game_boy_pocket.glsl")
        ),
        DisplayFilter::GameBoyColor => include_str!("shaders/game_boy_color.glsl"),
        DisplayFilter::GameGear => include_str!("shaders/game_gear.glsl"),
        DisplayFilter::DstnLaptop => include_str!("shaders/dstn_laptop.glsl"),
        DisplayFilter::VirtualBoy => include_str!("shaders/virtual_boy.glsl"),
    }
}

#[cfg(test)]
mod tests {
    //! These need a display with OpenGL, for example Xvfb:
    //! `xvfb-run cargo test -p emu_gui --lib screen -- --ignored --test-threads 1`
    //! Set `SCREEN_TEST_OUT` to a folder to get the pictures as PNG files.
    use super::*;

    /// Run with a current context
    fn with_gl(test: impl FnOnce(&glow::Context)) {
        let sdl = sdl2::init().unwrap();
        let video = sdl.video().unwrap();
        video
            .gl_attr()
            .set_context_profile(sdl2::video::GLProfile::Core);
        video.gl_attr().set_context_version(3, 2);
        let window = video.window("test", 64, 64).opengl().hidden().build();
        let window = window.unwrap();
        let _context = window.gl_create_context().unwrap();
        let gl = unsafe {
            glow::Context::from_loader_function(|s| video.gl_get_proc_address(s) as *const _)
        };
        test(&gl);
        assert_eq!(unsafe { gl.get_error() }, glow::NO_ERROR);
    }

    fn frame(width: u32, height: u32, color: impl Fn(u32, u32) -> u32) -> Frame {
        let mut frame = Frame::new(width, height);
        for y in 0..height {
            for x in 0..width {
                frame.pixels[(y * width + x) as usize] = 0xFF00_0000 | color(x, y);
            }
        }
        frame
    }

    fn show(gl: &glow::Context, filter: DisplayFilter, frame: &Frame, size: [i32; 2]) -> Frame {
        let mut renderer = Renderer::new(gl).unwrap();
        renderer.set_filter(gl, filter).unwrap();
        renderer.upload(gl, frame);
        renderer.capture(gl, size, 1.0).unwrap()
    }

    /// Average of a channel, 0 to 1. `light` averages light instead of values.
    fn mean(frame: &Frame, shift: u32, light: bool) -> f32 {
        let values = frame
            .pixels
            .iter()
            .map(|p| (p >> shift & 0xFF) as f32 / 255.0);
        let sum: f32 = values.map(|v| if light { v * v } else { v }).sum();
        sum / frame.pixels.len() as f32
    }

    #[test]
    #[ignore = "needs a display with OpenGL"]
    fn no_filter_keeps_the_pixels() {
        with_gl(|gl| {
            let pattern = frame(5, 3, |x, y| 0x30_10_05 * (x + 1) + y);
            let same = show(gl, DisplayFilter::None, &pattern, [5, 3]);
            assert_eq!(same.pixels, pattern.pixels);
            let large = show(gl, DisplayFilter::None, &pattern, [20, 12]);
            for (i, pixel) in large.pixels.iter().enumerate() {
                assert_eq!(*pixel, pattern.pixels[i / 20 / 4 * 5 + i % 20 / 4]);
            }
        });
    }

    #[test]
    #[ignore = "needs a display with OpenGL"]
    fn a_small_window_loses_no_columns() {
        with_gl(|gl| {
            // One white column of 640. Without averaging it disappears.
            for column in 300..310 {
                let picture = frame(640, 4, |x, _| if x == column { 0xFFFFFF } else { 0 });
                let small = show(gl, DisplayFilter::None, &picture, [512, 4]);
                let sum = mean(&small, 0, false) * 512.0;
                assert!((sum - 0.8).abs() < 0.02, "column {column}: {sum}");
            }
        });
    }

    #[test]
    #[ignore = "needs a display with OpenGL"]
    fn filters_look_as_described() {
        with_gl(|gl| {
            let grey = frame(320, 240, |_, _| 0x808080);
            let white = frame(320, 240, |_, _| 0xFFFFFF);
            for filter in DisplayFilter::ALL {
                for size in [[1280, 960], [800, 600], [320, 240], [200, 150]] {
                    let out = show(gl, filter, &grey, size);
                    let light = [16, 8, 0].map(|shift| mean(&out, shift, true));
                    // Some have one color, which is not always green
                    let brightest = light.into_iter().fold(0.0, f32::max);
                    println!("{} {size:?}: {light:.3?}", filter.name());
                    // Half grey is a quarter of the light of white
                    let expected = match filter {
                        DisplayFilter::SharpLcd => 0.15..0.30,
                        DisplayFilter::GameBoyColor => 0.18..0.32,
                        _ => 0.20..0.32,
                    };
                    assert!(expected.contains(&brightest), "{} {size:?}", filter.name());
                }
                let out = show(gl, filter, &white, [1280, 960]);
                let light = [16, 8, 0].map(|shift| mean(&out, shift, true));
                println!("{} white: {light:.3?}", filter.name());
                let brightest = light.into_iter().fold(0.0, f32::max);
                assert!(brightest > 0.4, "{} is too dark", filter.name());
            }
            // Between the lines a CRT is darker than on them
            for filter in [
                DisplayFilter::SonyTrinitron,
                DisplayFilter::SonyPvm,
                DisplayFilter::RcaVictor,
            ] {
                let out = show(gl, filter, &grey, [1280, 960]);
                let green = |y: usize| out.pixels[y * 1280 + 640] >> 8 & 0xFF;
                assert!(green(480) + 20 < green(482), "{}", filter.name());
            }
        });
    }

    #[test]
    #[ignore = "needs a display with OpenGL"]
    fn color_monitors_keep_bright_colors() {
        with_gl(|gl| {
            for filter in [
                DisplayFilter::SonyTrinitron,
                DisplayFilter::SonyPvm,
                DisplayFilter::Commodore1702,
                DisplayFilter::VgaMonitor,
                DisplayFilter::ArcadeMonitor,
                DisplayFilter::CompositeTv,
            ] {
                for color in [0xFFFFFF, 0xE0A040, 0x40C0F0] {
                    let picture = frame(320, 240, |_, _| color);
                    let out = show(gl, filter, &picture, [1280, 960]);
                    // Darker corners take the same part of every channel
                    let kept = [16, 8, 0]
                        .map(|shift| mean(&out, shift, true) / mean(&picture, shift, true));
                    println!("{} {color:06X}: {kept:.3?}", filter.name());
                    let least = kept.iter().copied().fold(f32::MAX, f32::min);
                    let most = kept.iter().copied().fold(0.0, f32::max);
                    assert!((0.9..1.1).contains(&most), "{}", filter.name());
                    // These have more vivid colors on purpose
                    let vivid = [DisplayFilter::SonyTrinitron, DisplayFilter::ArcadeMonitor];
                    if !vivid.contains(&filter) {
                        assert!(most - least < 0.05, "{}", filter.name());
                    }
                }
            }
        });
    }

    #[test]
    #[ignore = "needs a display with OpenGL"]
    fn small_text_is_readable_on_a_vga_monitor() {
        with_gl(|gl| {
            // A black stroke, one pixel wide, on white
            let picture = frame(640, 480, |x, _| if x == 320 { 0 } else { 0xFFFFFF });
            for scale in [1, 2, 3] {
                let size = [640 * scale, 480 * scale];
                let out = show(gl, DisplayFilter::VgaMonitor, &picture, size);
                let row = (240 * size[0]) as usize;
                let green = |x: i32| out.pixels[row + x as usize] >> 8 & 0xFF;
                let stroke = green(320 * scale + scale / 2);
                let paper = green(310 * scale);
                println!("scale {scale}: {stroke} on {paper}");
                assert!(stroke < 100 && paper > 230, "{stroke} on {paper}");
            }
        });
    }

    #[test]
    #[ignore = "needs a display with OpenGL"]
    fn noise_moves_with_the_frames() {
        with_gl(|gl| {
            let grey = frame(64, 48, |_, _| 0x808080);
            for filter in DisplayFilter::ALL {
                let mut renderer = Renderer::new(gl).unwrap();
                renderer.set_filter(gl, filter).unwrap();
                let mut picture = |next: bool| {
                    if next {
                        renderer.upload(gl, &grey);
                    }
                    renderer.capture(gl, [256, 192], 1.0).unwrap().pixels
                };
                let first = picture(true);
                // Still while the emulation is paused
                assert_eq!(first, picture(false), "{}", filter.name());
                let noisy = [DisplayFilter::AntennaTv, DisplayFilter::VhsTape];
                let moves = first != picture(true);
                assert_eq!(moves, noisy.contains(&filter), "{}", filter.name());
            }
        });
    }

    #[test]
    #[ignore = "needs a display with OpenGL"]
    fn a_game_boy_keeps_its_four_shades() {
        with_gl(|gl| {
            let bars = frame(160, 144, |x, _| 0x555555 * (x / 40));
            let out = show(gl, DisplayFilter::GameBoy, &bars, [640, 576]);
            // In the middle of pixels, away from the shadow of the next bar
            let shade = |bar: usize| out.pixels[(288 + 2) * 640 + bar * 160 + 82];
            let green = [0, 1, 2, 3].map(|bar| shade(bar) >> 8 & 0xFF);
            println!("{green:?}");
            assert!(green.windows(2).all(|two| two[0] + 25 < two[1]));
            // All of a bar has the same shade
            let row = &out.pixels[290 * 640..][..640];
            assert!((20..36).all(|x| row[x * 4 + 2] == row[82]));
        });
    }

    #[test]
    #[ignore = "needs a display with OpenGL"]
    fn afterglow_reduces_flicker_and_fades_out() {
        with_gl(|gl| {
            let white = frame(4, 4, |_, _| 0xFFFFFF);
            let black = frame(4, 4, |_, _| 0);
            for filter in [
                DisplayFilter::PhosphorPersistence,
                DisplayFilter::Ibm5151,
                DisplayFilter::AmberMonitor,
                DisplayFilter::SharpLcd,
                DisplayFilter::GameBoy,
                DisplayFilter::DstnLaptop,
            ] {
                let mut renderer = Renderer::new(gl).unwrap();
                renderer.set_filter(gl, filter).unwrap();
                let mut level = |frame: &Frame| {
                    renderer.upload(gl, frame);
                    let out = renderer.capture(gl, [4, 4], 1.0).unwrap();
                    (out.pixels[5] >> 8 & 0xFF) as i32
                };
                let dark = level(&black);
                level(&white);
                let first = level(&black);
                assert!(first > dark + 30, "{}: {first}", filter.name());
                for _ in 0..60 {
                    level(&black);
                }
                assert!((level(&black) - dark).abs() <= 1, "{}", filter.name());
            }
        });
    }

    #[test]
    #[ignore = "writes pictures to SCREEN_TEST_OUT"]
    fn write_pictures() {
        let Ok(folder) = std::env::var("SCREEN_TEST_OUT") else {
            return;
        };
        let input = std::env::var("SCREEN_TEST_IN").expect("a PNG file");
        let image = image::open(input).unwrap().to_rgb8();
        let picture = frame(image.width(), image.height(), |x, y| {
            let [r, g, b] = image.get_pixel(x, y).0;
            u32::from_be_bytes([0, r, g, b])
        });
        let scale = std::env::var("SCREEN_TEST_SCALE").map_or(4.0, |s| s.parse().unwrap());
        let size = [image.width(), image.height()].map(|n| (n as f32 * scale) as i32);
        with_gl(|gl| {
            for filter in DisplayFilter::ALL {
                let start = std::time::Instant::now();
                let out = show(gl, filter, &picture, size);
                println!("{:?}: {:?}", filter, start.elapsed());
                let rgb = out.pixels.iter().flat_map(|p| {
                    let [_, r, g, b] = p.to_be_bytes();
                    [r, g, b]
                });
                image::RgbImage::from_vec(out.width, out.height, rgb.collect())
                    .unwrap()
                    .save(format!("{folder}/{filter:?}.png"))
                    .unwrap();
            }
        });
    }
}
