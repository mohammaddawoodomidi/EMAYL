use crate::core::{Color, Rectangle, Size};
use crate::graphics::compositor::{self, Information};
use crate::graphics::error::{self, Error};
use crate::graphics::{self, Shell, Viewport};
use crate::{Renderer, Settings};

use std::num::NonZeroU32;

pub struct Compositor {
    context: softbuffer::Context<Box<dyn compositor::Display>>,
    settings: Settings,
}

pub struct Surface {
    window: softbuffer::Surface<
        Box<dyn compositor::Display>,
        Box<dyn compositor::Window>,
    >,
    clip_mask: tiny_skia::Mask,
    background_color: Color,
}

impl crate::graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        display: impl compositor::Display,
        _compatible_window: impl compositor::Window,
        _shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, Error> {
        match backend {
            None | Some("tiny-skia") | Some("tiny_skia") => {
                Ok(new(settings.into(), display))
            }
            Some(backend) => Err(Error::GraphicsAdapterNotFound {
                backend: "tiny-skia",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(
            self.settings.default_font,
            self.settings.default_text_size,
        )
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        let window = softbuffer::Surface::new(
            &self.context,
            Box::new(window.clone()) as _,
        )
        .expect("Create softbuffer surface for window");

        let mut surface = Surface {
            window,
            clip_mask: tiny_skia::Mask::new(1, 1).expect("Create clip mask"),
            background_color: Color::BLACK,
        };

        if width > 0 && height > 0 {
            self.configure_surface(&mut surface, width, height);
        }

        surface
    }

    fn configure_surface(
        &mut self,
        surface: &mut Self::Surface,
        width: u32,
        height: u32,
    ) {
        surface
            .window
            .resize(
                NonZeroU32::new(width).expect("Non-zero width"),
                NonZeroU32::new(height).expect("Non-zero height"),
            )
            .expect("Resize surface");

        surface.clip_mask =
            tiny_skia::Mask::new(width, height).expect("Create clip mask");
    }

    fn information(&self) -> Information {
        Information {
            adapter: String::from("CPU"),
            backend: String::from("tiny-skia"),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        present(
            renderer,
            surface,
            viewport,
            background_color,
            on_pre_present,
        )
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        screenshot(renderer, viewport, background_color)
    }
}

pub fn new(
    settings: Settings,
    display: impl compositor::Display,
) -> Compositor {
    #[allow(unsafe_code)]
    let context = softbuffer::Context::new(Box::new(display) as _)
        .expect("Create softbuffer context");

    Compositor { context, settings }
}

pub fn present(
    renderer: &mut Renderer,
    surface: &mut Surface,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    let physical_size = viewport.physical_size();

    let mut buffer = surface
        .window
        .buffer_mut()
        .map_err(|_| compositor::SurfaceError::Lost)?;

    // EMAYL: the whole window is drawn on every present, never only the parts that seem to
    // have changed. Drawing only changed parts relies on the window keeping the previous
    // picture exactly as it was, and on every widget reporting its own changes correctly; when
    // either fails, old pixels show through under the new ones (letters drawn over letters).
    // Drawing everything cannot go wrong that way, on any system.
    let damage = frame_damage(viewport);
    surface.background_color = background_color;

    let mut pixels = tiny_skia::PixmapMut::from_bytes(
        bytemuck::cast_slice_mut(&mut buffer),
        physical_size.width,
        physical_size.height,
    )
    .expect("Create pixel map");

    renderer.draw(
        &mut pixels,
        &mut surface.clip_mask,
        viewport,
        &damage,
        background_color,
    );

    on_pre_present();
    buffer.present().map_err(|_| compositor::SurfaceError::Lost)
}

/// The part of the window drawn on every present: all of it.
pub(crate) fn frame_damage(viewport: &Viewport) -> [Rectangle; 1] {
    [Rectangle::with_size(viewport.logical_size())]
}

pub fn screenshot(
    renderer: &mut Renderer,
    viewport: &Viewport,
    background_color: Color,
) -> Vec<u8> {
    let size = viewport.physical_size();

    let mut offscreen_buffer: Vec<u32> =
        vec![0; size.width as usize * size.height as usize];

    let mut clip_mask = tiny_skia::Mask::new(size.width, size.height)
        .expect("Create clip mask");

    renderer.draw(
        &mut tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut offscreen_buffer),
            size.width,
            size.height,
        )
        .expect("Create offscreen pixel map"),
        &mut clip_mask,
        viewport,
        &[Rectangle::with_size(Size::new(
            size.width as f32,
            size.height as f32,
        ))],
        background_color,
    );

    offscreen_buffer.iter().fold(
        Vec::with_capacity(offscreen_buffer.len() * 4),
        |mut acc, pixel| {
            const A_MASK: u32 = 0xFF_00_00_00;
            const R_MASK: u32 = 0x00_FF_00_00;
            const G_MASK: u32 = 0x00_00_FF_00;
            const B_MASK: u32 = 0x00_00_00_FF;

            let a = ((A_MASK & pixel) >> 24) as u8;
            let r = ((R_MASK & pixel) >> 16) as u8;
            let g = ((G_MASK & pixel) >> 8) as u8;
            let b = (B_MASK & pixel) as u8;

            acc.extend([r, g, b, a]);
            acc
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::Editor as _;
    use crate::core::{Point, Renderer as _, Transformation, renderer};
    use crate::core::text::Renderer as _;

    fn frame(
        renderer: &mut Renderer,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        mask: &mut tiny_skia::Mask,
        viewport: &Viewport,
        editor: &crate::graphics::text::Editor,
    ) {
        let bounds = Rectangle::with_size(viewport.logical_size());
        renderer.reset(bounds);
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                ..renderer::Quad::default()
            },
            Color::WHITE,
        );
        renderer.fill_editor(editor, Point::new(4.0, 4.0), Color::BLACK, bounds);
        renderer.draw(pixels, mask, viewport, &frame_damage(viewport), Color::WHITE);
    }

    // The window keeps its old picture between frames. Drawing a frame on top of the one before
    // (as the window does) must give exactly the picture of that frame drawn on a clean surface,
    // however the text was changed in between. Old letters must never show through.
    #[test]
    fn a_frame_drawn_over_the_previous_one_equals_a_frame_drawn_clean() {
        let viewport = Viewport::with_physical_size(Size::new(240, 120), 1.0);
        let mut editor = crate::graphics::text::Editor::with_text(
            "first line of text\nsecond line of text\nthird line of text\nfourth line",
        );
        editor.update(
            Size::new(232.0, 112.0),
            crate::core::Font::DEFAULT,
            crate::core::Pixels(14.0),
            crate::core::text::LineHeight::default(),
            crate::core::text::Wrapping::Word,
            &mut crate::core::text::highlighter::PlainText,
        );
        let mut renderer = Renderer::new(crate::core::Font::DEFAULT, crate::core::Pixels(14.0));
        let mut mask = tiny_skia::Mask::new(240, 120).expect("mask");
        let mut kept = vec![0u32; 240 * 120];
        for step in 0..4 {
            match step {
                1 => editor.perform(crate::core::text::editor::Action::Scroll { lines: 2 }),
                2 => editor.perform(crate::core::text::editor::Action::Edit(
                    crate::core::text::editor::Edit::Paste(std::sync::Arc::new(
                        "inserted words ".to_owned(),
                    )),
                )),
                3 => editor.perform(crate::core::text::editor::Action::Scroll { lines: -2 }),
                _ => {}
            }
            let mut over = tiny_skia::PixmapMut::from_bytes(
                bytemuck::cast_slice_mut(&mut kept),
                240,
                120,
            )
            .expect("pixels");
            frame(&mut renderer, &mut over, &mut mask, &viewport, &editor);
            let mut clean = vec![0u32; 240 * 120];
            let mut fresh = tiny_skia::PixmapMut::from_bytes(
                bytemuck::cast_slice_mut(&mut clean),
                240,
                120,
            )
            .expect("pixels");
            let mut renderer2 =
                Renderer::new(crate::core::Font::DEFAULT, crate::core::Pixels(14.0));
            frame(&mut renderer2, &mut fresh, &mut mask, &viewport, &editor);
            assert!(kept == clean, "step {step}: old pixels remain");
        }
        let _ = Transformation::IDENTITY;
    }
}
