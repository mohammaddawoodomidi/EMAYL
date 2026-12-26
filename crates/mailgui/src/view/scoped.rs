// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Part of a screen drawn with another set of colours than the rest.
//!
//! The program draws everything with one set of colours that is set at the start of each frame
//! (see `theme::c`). Some things are not read from it when the screen is built but when each
//! piece is drawn (the fill of a card, the colour of a button when the mouse is over it). To put
//! a piece of the screen on a different set (a white page to read on, with dark text, in a dark
//! theme), both must be switched: the colours while the piece is built, and the colours while
//! it is drawn. [`scoped`] does both; the colours are put back at once, so nothing else is
//! affected, and pop-ups that belong to the piece (a tooltip) keep the colours of the theme.

use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Rectangle, Size, Vector};

use crate::theme::{self, Colors};

/// Builds a piece of the screen with `colors` and wraps it so that it is drawn with them too.
pub fn scoped<'a, Message: 'a>(
    colors: Colors,
    build: impl FnOnce() -> Element<'a, Message>,
) -> Element<'a, Message> {
    let before = theme::c();
    theme::use_colors(colors);
    let content = build();
    theme::use_colors(before);
    Element::new(Scoped { content, colors })
}

struct Scoped<'a, Message> {
    content: Element<'a, Message>,
    colors: Colors,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Scoped<'_, Message> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let before = theme::c();
        theme::use_colors(self.colors);
        // Text with no colour of its own takes the colour handed down from above; that must be
        // the dark text of this palette too, not the light text of the theme around it.
        let style = renderer::Style {
            text_color: self.colors.text,
        };
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            &style,
            layout,
            cursor,
            viewport,
        );
        theme::use_colors(before);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
