use crate::core::alignment;
use crate::core::text::{Alignment, Shaping};
use crate::core::{Color, Font, Pixels, Point, Rectangle, Transformation};
use crate::graphics::text::cache::{self, Cache};
use crate::graphics::text::editor;
use crate::graphics::text::font_system;
use crate::graphics::text::paragraph;

use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::hash_map;

#[derive(Debug)]
pub struct Pipeline {
    glyph_cache: GlyphCache,
    cache: RefCell<Cache>,
}

impl Pipeline {
    pub fn new() -> Self {
        Pipeline {
            glyph_cache: GlyphCache::new(),
            cache: RefCell::new(Cache::new()),
        }
    }

    // TODO: Shared engine
    #[allow(dead_code)]
    pub fn load_font(&mut self, bytes: Cow<'static, [u8]>) {
        font_system()
            .write()
            .expect("Write font system")
            .load_font(bytes);

        self.cache = RefCell::new(Cache::new());
    }

    pub fn draw_paragraph(
        &mut self,
        paragraph: &paragraph::Weak,
        position: Point,
        color: Color,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: Option<&tiny_skia::Mask>,
        transformation: Transformation,
    ) {
        let Some(paragraph) = paragraph.upgrade() else {
            return;
        };

        let mut font_system = font_system().write().expect("Write font system");

        draw(
            font_system.raw(),
            &mut self.glyph_cache,
            paragraph.buffer(),
            position,
            color,
            pixels,
            clip_mask,
            transformation,
        );
    }

    pub fn draw_editor(
        &mut self,
        editor: &editor::Weak,
        position: Point,
        color: Color,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: Option<&tiny_skia::Mask>,
        transformation: Transformation,
    ) {
        let Some(editor) = editor.upgrade() else {
            return;
        };

        let mut font_system = font_system().write().expect("Write font system");

        draw(
            font_system.raw(),
            &mut self.glyph_cache,
            editor.buffer(),
            position,
            color,
            pixels,
            clip_mask,
            transformation,
        );
    }

    pub fn draw_cached(
        &mut self,
        content: &str,
        bounds: Rectangle,
        color: Color,
        size: Pixels,
        line_height: Pixels,
        font: Font,
        align_x: Alignment,
        align_y: alignment::Vertical,
        shaping: Shaping,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: Option<&tiny_skia::Mask>,
        transformation: Transformation,
    ) {
        let line_height = f32::from(line_height);

        let mut font_system = font_system().write().expect("Write font system");
        let font_system = font_system.raw();

        let key = cache::Key {
            bounds: bounds.size(),
            content,
            font,
            size: size.into(),
            line_height,
            shaping,
            align_x,
        };

        let (_, entry) = self.cache.get_mut().allocate(font_system, key);

        let width = entry.min_bounds.width;
        let height = entry.min_bounds.height;

        let x = match align_x {
            Alignment::Default | Alignment::Left | Alignment::Justified => {
                bounds.x
            }
            Alignment::Center => bounds.x - width / 2.0,
            Alignment::Right => bounds.x - width,
        };

        let y = match align_y {
            alignment::Vertical::Top => bounds.y,
            alignment::Vertical::Center => bounds.y - height / 2.0,
            alignment::Vertical::Bottom => bounds.y - height,
        };

        draw(
            font_system,
            &mut self.glyph_cache,
            &entry.buffer,
            Point::new(x, y),
            color,
            pixels,
            clip_mask,
            transformation,
        );
    }

    pub fn draw_raw(
        &mut self,
        buffer: &cosmic_text::Buffer,
        position: Point,
        color: Color,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: Option<&tiny_skia::Mask>,
        transformation: Transformation,
    ) {
        let mut font_system = font_system().write().expect("Write font system");

        draw(
            font_system.raw(),
            &mut self.glyph_cache,
            buffer,
            position,
            color,
            pixels,
            clip_mask,
            transformation,
        );
    }

    pub fn trim_cache(&mut self) {
        self.cache.get_mut().trim();
        self.glyph_cache.trim();
    }
}

fn draw(
    font_system: &mut cosmic_text::FontSystem,
    glyph_cache: &mut GlyphCache,
    buffer: &cosmic_text::Buffer,
    position: Point,
    color: Color,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip_mask: Option<&tiny_skia::Mask>,
    transformation: Transformation,
) {
    let position = position * transformation;

    let mut swash = cosmic_text::SwashCache::new();

    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            let physical_glyph = glyph.physical(
                (position.x, position.y),
                transformation.scale_factor(),
            );

            if let Some((buffer, placement)) = glyph_cache.allocate(
                physical_glyph.cache_key,
                glyph.color_opt.map(from_color).unwrap_or(color),
                font_system,
                &mut swash,
            ) {
                let opacity = color.a
                    * glyph
                        .color_opt
                        .map(|c| c.a() as f32 / 255.0)
                        .unwrap_or(1.0);

                let x = physical_glyph.x + placement.left;
                let y = physical_glyph.y - placement.top
                    + (run.line_y * transformation.scale_factor()).round()
                        as i32;

                // EMAYL: a letter that is not cut by a scroll area is copied
                // straight into the picture. The general routine below sets up
                // a whole drawing pipeline for every single letter.
                if clip_mask.is_none() {
                    blit_glyph(
                        pixels,
                        x,
                        y,
                        buffer,
                        placement.width,
                        placement.height,
                        opacity,
                    );
                    continue;
                }

                let pixmap = tiny_skia::PixmapRef::from_bytes(
                    buffer,
                    placement.width,
                    placement.height,
                )
                .expect("Create glyph pixel map");

                pixels.draw_pixmap(
                    x,
                    y,
                    pixmap,
                    &tiny_skia::PixmapPaint {
                        opacity,
                        ..tiny_skia::PixmapPaint::default()
                    },
                    tiny_skia::Transform::identity(),
                    clip_mask,
                );
            }
        }
    }
}

/// Source-over blend of one premultiplied glyph picture (`w` x `h`, four bytes per
/// pixel, alpha last) onto `pixels` with its top-left corner at (`x`, `y`).
/// The result equals `draw_pixmap` with default settings, give or take one step
/// of 255 in a channel (see the test below).
fn blit_glyph(
    pixels: &mut tiny_skia::PixmapMut<'_>,
    x: i32,
    y: i32,
    src: &[u8],
    w: u32,
    h: u32,
    opacity: f32,
) {
    let (pw, ph) = (pixels.width() as i32, pixels.height() as i32);
    let (w, h) = (w as i32, h as i32);

    let (x0, y0) = (x.max(0), y.max(0));
    let (x1, y1) = ((x + w).min(pw), (y + h).min(ph));

    if x0 >= x1 || y0 >= y1 || src.len() < (w * h * 4) as usize {
        return;
    }

    // 0..=256, so that "fully opaque" needs no scaling at all.
    let op = (opacity.clamp(0.0, 1.0) * 256.0).round() as u32;
    if op == 0 {
        return;
    }

    let stride = pw as usize * 4;
    let data = pixels.data_mut();

    for row in y0..y1 {
        let s0 = (((row - y) * w + (x0 - x)) * 4) as usize;
        let d0 = row as usize * stride + x0 as usize * 4;
        let n = (x1 - x0) as usize * 4;

        for (s, d) in src[s0..s0 + n]
            .chunks_exact(4)
            .zip(data[d0..d0 + n].chunks_exact_mut(4))
        {
            let sa = u32::from(s[3]);
            if sa == 0 {
                continue;
            }

            if op == 256 && sa == 255 {
                d.copy_from_slice(s);
                continue;
            }

            let scale = |v: u32| if op == 256 { v } else { (v * op + 128) >> 8 };
            let inverse = 255 - scale(sa);

            for (dc, sc) in d.iter_mut().zip(s) {
                let v = scale(u32::from(*sc)) + div255(u32::from(*dc) * inverse);
                *dc = v.min(255) as u8;
            }
        }
    }
}

/// `v / 255`, rounded.
fn div255(v: u32) -> u32 {
    let v = v + 128;
    (v + (v >> 8)) >> 8
}

#[cfg(test)]
mod blit_tests {
    use super::*;

    /// Small deterministic generator, so that the test needs nothing else.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }
    }

    fn glyph(rng: &mut Rng, w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        for _ in 0..w * h {
            // A valid premultiplied pixel: no channel above the alpha.
            let a = match rng.next() % 4 {
                0 => 0,
                1 => 255,
                _ => rng.next() % 256,
            };
            for _ in 0..3 {
                out.push((rng.next() % 256).min(a) as u8);
            }
            out.push(a as u8);
        }
        out
    }

    #[test]
    fn the_direct_copy_matches_the_general_drawing_routine() {
        let mut rng = Rng(7);
        let mut worst = 0i32;

        for round in 0..400 {
            let (w, h) = (1 + rng.next() % 14, 1 + rng.next() % 18);
            let src = glyph(&mut rng, w, h);
            // Positions inside, across the right and bottom edges, and past them. Past the
            // top or left edge `draw_pixmap` spills one extra row or column of the letter,
            // so those are checked against the copy itself instead (next test).
            let x = (rng.next() % 60) as i32;
            let y = (rng.next() % 40) as i32;
            let opacity = match round % 3 {
                0 => 1.0,
                1 => 0.5,
                _ => (rng.next() % 101) as f32 / 100.0,
            };

            let mut base = tiny_skia::Pixmap::new(48, 36).expect("pixmap");
            for px in base.data_mut().chunks_exact_mut(4) {
                let a = (rng.next() % 256) as u8;
                for c in px.iter_mut().take(3) {
                    *c = (rng.next() % 256).min(u32::from(a)) as u8;
                }
                px[3] = a;
            }

            let mut expected = base.clone();
            let pixmap =
                tiny_skia::PixmapRef::from_bytes(&src, w, h).expect("glyph");
            expected.as_mut().draw_pixmap(
                x,
                y,
                pixmap,
                &tiny_skia::PixmapPaint {
                    opacity,
                    ..tiny_skia::PixmapPaint::default()
                },
                tiny_skia::Transform::identity(),
                None,
            );

            let mut got = base.clone();
            blit_glyph(&mut got.as_mut(), x, y, &src, w, h, opacity);

            for (a, b) in expected.data().iter().zip(got.data()) {
                worst = worst.max((i32::from(*a) - i32::from(*b)).abs());
            }
        }

        assert!(worst <= 2, "largest difference was {worst} out of 255");
    }

    #[test]
    fn a_letter_over_the_top_or_left_edge_gets_exactly_its_visible_part() {
        let mut rng = Rng(11);
        for _ in 0..200 {
            let (w, h) = (1 + rng.next() % 14, 1 + rng.next() % 18);
            let src = glyph(&mut rng, w, h);
            let (x, y) = (
                -((rng.next() % (w + 4)) as i32),
                -((rng.next() % (h + 4)) as i32),
            );

            // The same letter drawn on a bigger picture, moved right and down by 20, and
            // then looked at through the window that starts at 20.
            let mut small = tiny_skia::Pixmap::new(30, 30).expect("pixmap");
            let mut big = tiny_skia::Pixmap::new(50, 50).expect("pixmap");
            blit_glyph(&mut small.as_mut(), x, y, &src, w, h, 1.0);
            blit_glyph(&mut big.as_mut(), x + 20, y + 20, &src, w, h, 1.0);

            for row in 0..30usize {
                for col in 0..30usize {
                    let a = &small.data()[(row * 30 + col) * 4..][..4];
                    let b = &big.data()[((row + 20) * 50 + col + 20) * 4..][..4];
                    assert_eq!(a, b, "x {x} y {y} w {w} h {h} at {col},{row}");
                }
            }
        }
    }
}

fn from_color(color: cosmic_text::Color) -> Color {
    let [r, g, b, a] = color.as_rgba();

    Color::from_rgba8(r, g, b, a as f32 / 255.0)
}

#[derive(Debug, Clone, Default)]
struct GlyphCache {
    entries: FxHashMap<
        (cosmic_text::CacheKey, [u8; 3]),
        (Vec<u32>, cosmic_text::Placement),
    >,
    recently_used: FxHashSet<(cosmic_text::CacheKey, [u8; 3])>,
    trim_count: usize,
}

impl GlyphCache {
    const TRIM_INTERVAL: usize = 300;
    const CAPACITY_LIMIT: usize = 16 * 1024;

    fn new() -> Self {
        GlyphCache::default()
    }

    fn allocate(
        &mut self,
        cache_key: cosmic_text::CacheKey,
        color: Color,
        font_system: &mut cosmic_text::FontSystem,
        swash: &mut cosmic_text::SwashCache,
    ) -> Option<(&[u8], cosmic_text::Placement)> {
        let [r, g, b, _a] = color.into_rgba8();
        let key = (cache_key, [r, g, b]);

        if let hash_map::Entry::Vacant(entry) = self.entries.entry(key) {
            // TODO: Outline support
            let image = swash.get_image_uncached(font_system, cache_key)?;

            let glyph_size = image.placement.width as usize
                * image.placement.height as usize;

            if glyph_size == 0 {
                return None;
            }

            let mut buffer = vec![0u32; glyph_size];

            match image.content {
                cosmic_text::SwashContent::Mask => {
                    let mut i = 0;

                    // TODO: Blend alpha

                    for _y in 0..image.placement.height {
                        for _x in 0..image.placement.width {
                            buffer[i] = bytemuck::cast(
                                tiny_skia::ColorU8::from_rgba(
                                    b,
                                    g,
                                    r,
                                    image.data[i],
                                )
                                .premultiply(),
                            );

                            i += 1;
                        }
                    }
                }
                cosmic_text::SwashContent::Color => {
                    let mut i = 0;

                    for _y in 0..image.placement.height {
                        for _x in 0..image.placement.width {
                            // TODO: Blend alpha
                            buffer[i >> 2] = bytemuck::cast(
                                tiny_skia::ColorU8::from_rgba(
                                    image.data[i + 2],
                                    image.data[i + 1],
                                    image.data[i],
                                    image.data[i + 3],
                                )
                                .premultiply(),
                            );

                            i += 4;
                        }
                    }
                }
                cosmic_text::SwashContent::SubpixelMask => {
                    // TODO
                }
            }

            let _ = entry.insert((buffer, image.placement));
        }

        let _ = self.recently_used.insert(key);

        self.entries.get(&key).map(|(buffer, placement)| {
            (bytemuck::cast_slice(buffer.as_slice()), *placement)
        })
    }

    pub fn trim(&mut self) {
        if self.trim_count > Self::TRIM_INTERVAL
            || self.recently_used.len() >= Self::CAPACITY_LIMIT
        {
            self.entries
                .retain(|key, _| self.recently_used.contains(key));

            self.recently_used.clear();

            self.entries.shrink_to(Self::CAPACITY_LIMIT);
            self.recently_used.shrink_to(Self::CAPACITY_LIMIT);

            self.trim_count = 0;
        } else {
            self.trim_count += 1;
        }
    }
}
