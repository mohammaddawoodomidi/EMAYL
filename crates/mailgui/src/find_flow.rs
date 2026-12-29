// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Finding words inside the open message (Ctrl+F), and marking the words of a search in the
//! messages it found.

use iced::Task;
use iced::widget::operation::{
    AbsoluteOffset, RelativeOffset, focus, scroll_to, select_all, snap_to,
};
use iced::widget::selector::{self, Target};

use crate::app::{App, BodyState, FIND_INPUT, Message, READER_SCROLL};
use crate::view::marks::{Marks, Mode};
use crate::view::richtext::{Scan, scan_body};

/// The find bar of the reader.
#[derive(Debug, Clone, Default)]
pub struct Find {
    pub query: String,
    /// Which found place is the one shown in the stronger colour (counted from 0).
    pub current: usize,
}

#[derive(Debug, Clone)]
pub enum FindMsg {
    /// Ctrl+F.
    Open,
    Query(String),
    Next,
    Prev,
    Close,
    /// Where the current place really is (pixels from the top of the message area), once
    /// the screen has been asked.
    Land(f32),
}

/// How many lines of the open message fit on screen, roughly (to put a found place near the
/// top of the view).
const SCREEN_LINES: f32 = 30.0;
/// Pixels of one line of body text, and the space kept above a found place.
const LINE_PX: f32 = 20.0;
const LAND_MARGIN_PX: f32 = 70.0;

impl App {
    /// What the open message(s) should mark: the find bar's words while it is open, otherwise
    /// the words of the search that is on screen.
    pub fn reader_marks(&self) -> Marks {
        if let Some(f) = &self.find {
            return Marks::new([f.query.as_str()], Mode::Contains, Some(f.current));
        }
        if self.search.trim().is_empty() {
            return Marks::none();
        }
        let q = mailcore::store::SearchQuery::parse(&self.search);
        Marks::new(q.words(), Mode::WordStart, None)
    }

    /// The marked places of the messages shown, in the order they are drawn.
    pub fn find_scan(&self, marks: &Marks) -> Scan {
        let mut acc = Scan::default();
        if let Some(r) = &self.reader {
            // The newest message comes first on screen.
            for m in r.messages.iter().rev() {
                if !r.expanded.contains(&m.id) {
                    continue;
                }
                if let Some(BodyState::Ready(rm)) = self.bodies.get(&m.id) {
                    scan_body(rm, r.quotes_open.contains(&m.id), marks, &mut acc);
                }
            }
        }
        acc
    }

    pub(crate) fn on_find(&mut self, msg: FindMsg) -> Task<Message> {
        self.lock.last_activity = crate::app::unix_now();
        match msg {
            FindMsg::Open => {
                // Without a message open there is nothing to look in: go to the search box.
                if self.reader.is_none() {
                    return focus(iced::widget::Id::new(crate::app::SEARCH_INPUT));
                }
                if self.find.is_none() {
                    self.find = Some(Find::default());
                }
                Task::batch([
                    focus(iced::widget::Id::new(FIND_INPUT)),
                    select_all(iced::widget::Id::new(FIND_INPUT)),
                ])
            }
            FindMsg::Query(text) => {
                if let Some(f) = &mut self.find {
                    f.query = text;
                    f.current = 0;
                }
                self.show_current_find()
            }
            FindMsg::Next | FindMsg::Prev => {
                let marks = self.reader_marks();
                let total = self.find_scan(&marks).total;
                if let Some(f) = &mut self.find
                    && total > 0
                {
                    f.current = if matches!(msg, FindMsg::Next) {
                        (f.current + 1) % total
                    } else {
                        (f.current + total - 1) % total
                    };
                }
                self.show_current_find()
            }
            FindMsg::Close => {
                self.find = None;
                Task::none()
            }
            FindMsg::Land(y) => {
                // A little above the place, so that the lines before it show too.
                let y = (y - LAND_MARGIN_PX).max(0.0);
                scroll_to(
                    iced::widget::Id::new(READER_SCROLL),
                    AbsoluteOffset { x: 0.0, y },
                )
            }
        }
    }

    /// Scrolls the message so that the current place is in view. First a quick guess from the
    /// length of the text (so something moves at once), then the real position: every block
    /// of the message is drawn under a name, the screen is asked where the block of the current
    /// place is, and the view is moved there.
    fn show_current_find(&self) -> Task<Message> {
        let Some(f) = &self.find else {
            return Task::none();
        };
        let marks = self.reader_marks();
        let scan = self.find_scan(&marks);
        let Some(at) = scan.at.get(f.current) else {
            return Task::none();
        };
        let height = scan.height + 12.0;
        let range = (height - SCREEN_LINES).max(1.0);
        let y = ((at + 6.0 - 3.0) / range).clamp(0.0, 1.0);
        let guess = snap_to(
            iced::widget::Id::new(READER_SCROLL),
            RelativeOffset { x: 0.0, y },
        );
        let (Some(block), Some(inside)) = (
            scan.block.get(f.current).copied(),
            scan.in_block.get(f.current).copied(),
        ) else {
            return guess;
        };
        let exact = selector::find(selector::id(READER_SCROLL))
            .then(move |scroll| match scroll {
                Some(Target::Scrollable { content_bounds, .. }) => selector::find(selector::id(
                    crate::view::marks::block_id(block),
                ))
                .map(move |found| {
                    found.map(|b| b.bounds().y - content_bounds.y + inside * LINE_PX)
                }),
                _ => Task::done(None),
            })
            .and_then(|y| Task::done(Message::Find(FindMsg::Land(y))));
        guess.chain(exact)
    }
}
