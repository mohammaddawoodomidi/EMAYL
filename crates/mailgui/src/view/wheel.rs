// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Mouse-wheel scrolling a little faster than the toolkit's fixed 60 pixels per notch.
//!
//! The toolkit has no setting for the speed, so the wheel events are scaled on their way in.
//! Only wheels that report whole notches are scaled; a touchpad reports exact pixels and is
//! left alone, so that it follows the fingers one to one.

use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer};
use iced::{Element, Event, Length, Rectangle, Size, Vector};

/// How many times faster a notch of the wheel scrolls than the toolkit's own speed.
pub const WHEEL_SPEED: f32 = 1.6;

/// The same event with a wheel notch scaled, or `None` when nothing is to change.
pub fn quicker(event: &Event, factor: f32) -> Option<Event> {
    match event {
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x, y },
        }) if x.is_finite() && y.is_finite() => Some(Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines {
                x: x * factor,
                y: y * factor,
            },
        })),
        _ => None,
    }
}

/// Wraps a screen so that the wheel scrolls everything in it [`WHEEL_SPEED`] times faster.
pub fn faster<'a, Message: 'a>(content: Element<'a, Message>) -> Element<'a, Message> {
    Element::new(Quicker { content })
}

struct Quicker<'a, Message> {
    content: Element<'a, Message>,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Quicker<'_, Message> {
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
        let scaled = quicker(event, WHEEL_SPEED);
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            scaled.as_ref().unwrap_or(event),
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
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wheel_notch_is_scaled_and_exact_pixels_are_not() {
        let notch = Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 },
        });
        let scaled = quicker(&notch, WHEEL_SPEED);
        assert_eq!(
            scaled,
            Some(Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Lines {
                    x: 0.0,
                    y: -WHEEL_SPEED
                },
            }))
        );
        let touchpad = Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -7.0 },
        });
        assert!(quicker(&touchpad, WHEEL_SPEED).is_none());
        let other = Event::Mouse(mouse::Event::CursorLeft);
        assert!(quicker(&other, WHEEL_SPEED).is_none());
        let broken = Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines {
                x: f32::NAN,
                y: 1.0,
            },
        });
        assert!(quicker(&broken, WHEEL_SPEED).is_none());
    }
}
