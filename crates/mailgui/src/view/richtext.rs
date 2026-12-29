// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
//! Draws a message body (the safe block model from `mailcore::render`) with
//! native widgets. Nothing here can run code or fetch anything.

use iced::widget::text::{Span, Wrapping};
use iced::widget::{button, column, container, rich_text, row, span, text};
use iced::{Color, Element, Font, Length, font};
use mailcore::render::{Block, Inline, Link, RenderedMessage};

use super::marks::Marks;
use super::ui::{BOLD, at_start, is_rtl, muted};
use crate::app::Message;
use crate::theme;

const MONO: Font = Font::MONOSPACE;

fn italic() -> Font {
    Font {
        style: font::Style::Italic,
        ..Font::DEFAULT
    }
}

/// Only Latin, Greek and Cyrillic letters have an italic form; slanting other scripts needs a
/// font that may not exist and can turn the text into empty boxes.
fn has_italic(text: &str) -> bool {
    text.chars()
        .all(|c| !c.is_alphabetic() || (c as u32) < 0x0590)
}

/// Whether the first text of these blocks reads right to left.
fn blocks_rtl(blocks: &[Block]) -> bool {
    for b in blocks {
        if let Block::Paragraph(i) | Block::Heading { content: i, .. } = b {
            let t: String = i
                .iter()
                .filter_map(|x| match x {
                    Inline::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            if t.chars().any(char::is_alphabetic) {
                return is_rtl(&t);
            }
        }
    }
    false
}

/// Adds `text` to `out` in the style `style` gives it, with the places `marks` finds on a
/// coloured background (the one the person is at in a stronger colour).
fn push_marked<'a>(
    out: &mut Vec<Span<'a, Link, Font>>,
    text: &str,
    marks: &Marks,
    style: &dyn Fn(Span<'a, Link, Font>) -> Span<'a, Link, Font>,
) {
    let ranges = marks.ranges(text);
    if ranges.is_empty() {
        out.push(style(span(text.to_owned())));
        return;
    }
    let first = marks.claim(ranges.len());
    let mut at = 0;
    for (k, r) in ranges.iter().enumerate() {
        if r.start > at {
            out.push(style(span(text[at..r.start].to_owned())));
        }
        let piece = style(span(text[r.clone()].to_owned()));
        out.push(if Some(first + k) == marks.current() {
            piece
                .background(iced::Background::Color(theme::c().mark_now))
                .color(Color::BLACK)
        } else {
            piece
                .background(iced::Background::Color(theme::c().mark))
                .color(Color::BLACK)
        });
        at = r.end;
    }
    if at < text.len() {
        out.push(style(span(text[at..].to_owned())));
    }
}

fn spans<'a>(
    inlines: &'a [Inline],
    base: Color,
    heading: bool,
    marks: &Marks,
) -> Vec<Span<'a, Link, Font>> {
    let mut out: Vec<Span<'a, Link, Font>> = Vec::new();
    for inline in inlines {
        match inline {
            Inline::Text {
                text,
                bold,
                italic: it,
                code,
            } => {
                let (bold, it, code) = (*bold, *it, *code);
                let style = move |mut s: Span<'a, Link, Font>| {
                    s = s.color(base);
                    if code {
                        s = s
                            .font(MONO)
                            .background(iced::Background::Color(theme::c().panel));
                    } else if bold || heading {
                        s = s.font(BOLD);
                    } else if it && has_italic(text) {
                        s = s.font(italic());
                    }
                    s
                };
                if marks.is_empty() {
                    out.push(style(span(text.as_str())));
                } else {
                    push_marked(&mut out, text, marks, &style);
                }
            }
            Inline::Link(link) => {
                let color = if link.is_suspicious() {
                    theme::c().warn
                } else {
                    theme::c().accent
                };
                let label = link_label(link);
                let style =
                    |s: Span<'a, Link, Font>| s.color(color).underline(true).link(link.clone());
                if marks.is_empty() {
                    out.push(style(span(label)));
                } else {
                    push_marked(&mut out, &label, marks, &style);
                }
            }
            // Pictures are not loaded, and a note saying so for each one only gets in the
            // way of reading. The message's details say how many were left out.
            Inline::Image(_) => {}
            Inline::LineBreak => out.push(span("\n")),
        }
    }
    out
}

/// What a link shows. A long raw address becomes just the site (`example.com/…`), because
/// the full address is one click away in the confirmation. A link with a warning keeps its
/// text exactly as the sender wrote it, so that a mismatch stays visible.
fn link_label(link: &Link) -> String {
    let text = link.text.trim();
    if link.is_suspicious() {
        return if text.is_empty() {
            link.url.clone()
        } else {
            text.to_owned()
        };
    }
    if link.host.is_empty() {
        // mailto: and tel: links read fine as they are.
        return if text.is_empty() {
            link.url.clone()
        } else {
            text.to_owned()
        };
    }
    if text.is_empty() {
        return link.host.clone();
    }
    let lower = text.to_ascii_lowercase();
    let is_address =
        lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("www.");
    if !is_address || text.chars().any(char::is_whitespace) {
        return text.to_owned();
    }
    let rest = lower
        .split_once("://")
        .map_or(lower.as_str(), |(_, r)| r)
        .trim_start_matches("www.");
    let has_path = rest
        .split_once('/')
        .is_some_and(|(_, tail)| !tail.trim_matches('/').is_empty())
        || rest.contains('?');
    if has_path {
        format!("{}/…", link.host)
    } else {
        link.host.clone()
    }
}

/// Whether some of these inlines would show anything a person reads.
fn has_visible(inlines: &[Inline]) -> bool {
    inlines.iter().any(|i| match i {
        Inline::Text { text, .. } => !text.trim().is_empty(),
        Inline::Link(_) => true,
        Inline::Image(_) | Inline::LineBreak => false,
    })
}

fn block_has_text(b: &Block) -> bool {
    match b {
        Block::Paragraph(i) | Block::Heading { content: i, .. } => has_visible(i),
        Block::Quote(inner) => inner.iter().any(block_has_text),
        Block::List { items, .. } => items.iter().any(|it| it.iter().any(block_has_text)),
        Block::Preformatted(s) => !s.trim().is_empty(),
        Block::Rule => false,
    }
}

/// A short line just before a quote that says whose words follow ("On Monday, Ann wrote:").
fn is_attribution(b: &Block) -> bool {
    let Block::Paragraph(inl) = b else {
        return false;
    };
    let t: String = inl
        .iter()
        .map(|i| match i {
            Inline::Text { text, .. } => text.as_str(),
            Inline::Link(l) => l.text.as_str(),
            _ => " ",
        })
        .collect();
    let t = t.trim();
    t.chars().count() <= 250 && t.ends_with(':')
}

/// Which top-level blocks are earlier messages quoted in a reply (the quote itself and the
/// line that introduces it). Empty when there is nothing else to read: a forwarded message
/// that is all quote must stay visible.
fn quoted_indexes(blocks: &[Block]) -> Vec<usize> {
    let main = blocks
        .iter()
        .any(|b| !matches!(b, Block::Quote(_)) && block_has_text(b) && !is_attribution(b));
    if !main {
        return Vec::new();
    }
    let mut hidden = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        if matches!(b, Block::Quote(_)) {
            if i > 0 && is_attribution(&blocks[i - 1]) && !hidden.contains(&(i - 1)) {
                hidden.push(i - 1);
            }
            hidden.push(i);
        }
    }
    hidden
}

fn heading_size(level: u8) -> f32 {
    match level {
        1 => 24.0,
        2 => 20.0,
        3 => 18.0,
        _ => 16.0,
    }
}

fn blocks_view<'a>(
    blocks: &'a [Block],
    rm: &'a RenderedMessage,
    base: Color,
    depth: usize,
    marks: &Marks,
) -> Element<'a, Message> {
    let mut col = column![].spacing(10).width(Length::Fill);
    for b in blocks {
        if matches!(b, Block::Paragraph(i) if !has_visible(i)) {
            continue;
        }
        col = col.push(block_view(b, rm, base, depth, marks));
    }
    col.into()
}

fn block_view<'a>(
    b: &'a Block,
    rm: &'a RenderedMessage,
    base: Color,
    depth: usize,
    marks: &Marks,
) -> Element<'a, Message> {
    match b {
        Block::Paragraph(inl) => {
            let s = spans(inl, base, false, marks);
            if s.is_empty() {
                return column![].into();
            }
            let rtl = is_rtl(&s.iter().map(|x| &*x.text).collect::<String>());
            let t = rich_text(s)
                .size(15)
                .line_height(1.45)
                .wrapping(Wrapping::WordOrGlyph)
                .on_link_click(Message::LinkClicked);
            at_start(rtl, if rtl { t } else { t.width(Length::Fill) })
        }
        Block::Heading { level, content } => {
            let s = spans(content, base, true, marks);
            let rtl = is_rtl(&s.iter().map(|x| &*x.text).collect::<String>());
            let t = rich_text(s)
                .size(heading_size(*level))
                .wrapping(Wrapping::WordOrGlyph)
                .on_link_click(Message::LinkClicked);
            at_start(rtl, if rtl { t } else { t.width(Length::Fill) })
        }
        Block::Quote(inner) => {
            if depth >= 6 {
                return muted("[earlier messages not shown]").into();
            }
            row![
                container(iced::widget::space())
                    .width(3)
                    .height(Length::Fill)
                    .style(theme::quote_bar),
                container(blocks_view(inner, rm, theme::c().muted, depth + 1, marks))
                    .padding(iced::Padding {
                        left: 4.0,
                        ..iced::Padding::ZERO
                    })
                    .width(Length::Fill)
            ]
            .spacing(10)
            .height(Length::Shrink)
            .into()
        }
        Block::List { ordered, items } => {
            let mut col = column![].spacing(6).width(Length::Fill);
            for (i, item) in items.iter().enumerate() {
                let marker = if *ordered {
                    format!("{}.", i + 1)
                } else {
                    "•".to_owned()
                };
                let rtl = blocks_rtl(item);
                let mark = container(text(marker).size(15).color(theme::c().muted))
                    .width(24)
                    .align_x(if rtl {
                        iced::alignment::Horizontal::Right
                    } else {
                        iced::alignment::Horizontal::Left
                    });
                let content = blocks_view(item, rm, base, depth + 1, marks);
                col = col.push(if rtl {
                    row![content, mark].spacing(4)
                } else {
                    row![mark, content].spacing(4)
                });
            }
            col.into()
        }
        Block::Preformatted(s) => {
            let inner: Element<'a, Message> = if marks.is_empty() {
                text(s.as_str())
                    .font(MONO)
                    .size(13)
                    .color(base)
                    .wrapping(Wrapping::WordOrGlyph)
                    .into()
            } else {
                let style = move |p: Span<'a, Link, Font>| p.font(MONO).color(base);
                let mut out = Vec::new();
                push_marked(&mut out, s, marks, &style);
                rich_text(out)
                    .size(13)
                    .wrapping(Wrapping::WordOrGlyph)
                    .on_link_click(Message::LinkClicked)
                    .into()
            };
            container(inner)
                .padding(10)
                .width(Length::Fill)
                .style(theme::code_block)
                .into()
        }
        Block::Rule => container(iced::widget::space())
            .width(Length::Fill)
            .height(1)
            .style(theme::quote_bar)
            .into(),
    }
}

/// The main text of a message. Earlier messages quoted in a reply are folded away behind one
/// small button; `quotes_open` unfolds them.
pub fn body<'a>(
    rm: &'a RenderedMessage,
    id: i64,
    quotes_open: bool,
    marks: &Marks,
) -> Element<'a, Message> {
    if rm.body.is_empty() {
        return muted("(This message has no text.)").into();
    }
    if !rm.body.iter().any(block_has_text) {
        return muted("(This message is made of pictures only.)").into();
    }
    let hidden = quoted_indexes(&rm.body);
    let toggle = |open: bool| -> Element<'a, Message> {
        button(
            text(if open {
                "Hide quoted text"
            } else {
                "Show quoted text"
            })
            .size(12)
            .color(theme::c().muted),
        )
        .padding(iced::Padding::from([3, 10]))
        .style(theme::ghost)
        .on_press(Message::ToggleQuotes(id))
        .into()
    };
    let mut col = column![].spacing(10).width(Length::Fill);
    let mut placed = false;
    for (i, b) in rm.body.iter().enumerate() {
        if hidden.contains(&i) {
            if !placed {
                col = col.push(toggle(quotes_open));
                placed = true;
            }
            if !quotes_open {
                continue;
            }
        }
        if matches!(b, Block::Paragraph(inl) if !has_visible(inl)) {
            continue;
        }
        col = col.push(top_block(b, rm, marks));
    }
    col.into()
}

/// One block of the message body. While something is marked it is given a name (see
/// `marks::block_id`) so that the program can ask where it is drawn and scroll to it.
fn top_block<'a>(b: &'a Block, rm: &'a RenderedMessage, marks: &Marks) -> Element<'a, Message> {
    let n = marks.next_block();
    let view = block_view(b, rm, theme::c().text, 0, marks);
    if marks.is_empty() {
        view
    } else {
        container(view).id(super::marks::block_id(n)).into()
    }
}

/// Where the marked places are in the messages shown, counted in the same order as they are
/// drawn, with a rough idea of how far down each one is (in lines).
#[derive(Debug, Default)]
pub struct Scan {
    pub total: usize,
    /// The height of everything scanned, in lines.
    pub height: f32,
    /// How far down each marked place is, in lines.
    pub at: Vec<f32>,
    /// Which top-level block (counted as `marks::block_id` counts them) each place is in.
    pub block: Vec<usize>,
    /// How far down inside its block each place is, in lines.
    pub in_block: Vec<f32>,
    /// The number of the next top-level block.
    pub blocks: usize,
}

fn scan_inlines(inlines: &[Inline], marks: &Marks, acc: &mut Scan) {
    let texts: Vec<String> = inlines
        .iter()
        .filter_map(|i| match i {
            Inline::Text { text, .. } => Some(text.clone()),
            Inline::Link(l) => Some(link_label(l)),
            _ => None,
        })
        .collect();
    let chars: usize = texts.iter().map(|t| t.chars().count()).sum();
    if chars == 0 {
        return;
    }
    let lines = chars.div_ceil(90).max(1) as f32;
    let mut before = 0usize;
    for t in &texts {
        for r in marks.ranges(t) {
            let n = t[..r.start].chars().count();
            acc.at
                .push(acc.height + (before + n) as f32 / chars as f32 * lines);
            acc.total += 1;
        }
        before += t.chars().count();
    }
    acc.height += lines + 0.7;
}

fn scan_blocks(blocks: &[Block], marks: &Marks, acc: &mut Scan) {
    for b in blocks {
        match b {
            Block::Paragraph(i) | Block::Heading { content: i, .. } => scan_inlines(i, marks, acc),
            Block::Quote(inner) => scan_blocks(inner, marks, acc),
            Block::List { items, .. } => {
                for it in items {
                    scan_blocks(it, marks, acc);
                }
            }
            Block::Preformatted(s) => {
                let chars = s.chars().count().max(1);
                let lines = s.lines().count().max(1) as f32;
                for r in marks.ranges(s) {
                    let n = s[..r.start].chars().count();
                    acc.at.push(acc.height + n as f32 / chars as f32 * lines);
                    acc.total += 1;
                }
                acc.height += lines + 0.7;
            }
            Block::Rule => acc.height += 0.7,
        }
    }
}

/// Adds the marked places of one message (as `body` draws it) to `acc`.
pub fn scan_body(rm: &RenderedMessage, quotes_open: bool, marks: &Marks, acc: &mut Scan) {
    acc.height += 4.0; // the heading of the message
    if rm.body.is_empty() || !rm.body.iter().any(block_has_text) {
        return;
    }
    let hidden = quoted_indexes(&rm.body);
    for (i, b) in rm.body.iter().enumerate() {
        if hidden.contains(&i) && !quotes_open {
            continue;
        }
        if matches!(b, Block::Paragraph(i) if !has_visible(i)) {
            continue;
        }
        let (first, top) = (acc.total, acc.height);
        scan_blocks(std::slice::from_ref(b), marks, acc);
        for k in first..acc.total {
            acc.block.push(acc.blocks);
            acc.in_block.push((acc.at[k] - top).max(0.0));
        }
        acc.blocks += 1;
    }
}

#[cfg(test)]
mod tests {
    use mailcore::render::{ImageRef, ImageSource, LinkFlag};

    use super::*;

    fn t(s: &str) -> Inline {
        Inline::Text {
            text: s.into(),
            bold: false,
            italic: false,
            code: false,
        }
    }
    fn para(s: &str) -> Block {
        Block::Paragraph(vec![t(s)])
    }
    fn link(text: &str, url: &str, host: &str, flags: Vec<LinkFlag>) -> Link {
        Link {
            text: text.into(),
            url: url.into(),
            host: host.into(),
            host_ascii: host.into(),
            flags,
        }
    }

    #[test]
    fn raw_addresses_are_shortened_to_the_site() {
        let l = link(
            "https://www.example.com/track?id=9f8e7d6c5b4a&u=123456",
            "https://www.example.com/track?id=9f8e7d6c5b4a&u=123456",
            "www.example.com",
            vec![],
        );
        assert_eq!(link_label(&l), "www.example.com/…");
        let bare = link(
            "https://example.com/",
            "https://example.com/",
            "example.com",
            vec![],
        );
        assert_eq!(link_label(&bare), "example.com");
        let empty = link("", "https://example.com/a", "example.com", vec![]);
        assert_eq!(link_label(&empty), "example.com");
    }

    #[test]
    fn readable_link_text_is_kept() {
        let l = link(
            "Read the full report",
            "https://example.com/r/1",
            "example.com",
            vec![],
        );
        assert_eq!(link_label(&l), "Read the full report");
        let mail = link("write to Ann", "mailto:ann@example.com", "", vec![]);
        assert_eq!(link_label(&mail), "write to Ann");
        // Text with spaces is a sentence, even if it starts like an address.
        let s = link(
            "https://example.com is our home",
            "https://example.com/",
            "example.com",
            vec![],
        );
        assert_eq!(link_label(&s), "https://example.com is our home");
    }

    #[test]
    fn a_link_with_a_warning_is_never_rewritten() {
        let shown = "https://mybank.com/login";
        let l = link(
            shown,
            "https://evil.example/login",
            "evil.example",
            vec![LinkFlag::TextShowsOtherSite {
                shown: "mybank.com".into(),
            }],
        );
        assert_eq!(link_label(&l), shown);
    }

    #[test]
    fn quoted_replies_are_found_with_their_introduction() {
        let body = vec![
            para("Sounds good, Thursday works."),
            para("On Mon, 3 Nov, Ann wrote:"),
            Block::Quote(vec![para("Can we meet Thursday?")]),
        ];
        assert_eq!(quoted_indexes(&body), vec![1, 2]);
        // A colon-ended line that does not lead into a quote is ordinary text.
        let body = vec![para("Things to bring:"), para("Your laptop.")];
        assert!(quoted_indexes(&body).is_empty());
    }

    #[test]
    fn a_message_that_is_only_a_quote_stays_fully_visible() {
        let fwd = vec![
            para("Forwarded message:"),
            Block::Quote(vec![para("The whole content.")]),
        ];
        assert!(quoted_indexes(&fwd).is_empty());
        let just_quote = vec![Block::Quote(vec![para("Only this.")])];
        assert!(quoted_indexes(&just_quote).is_empty());
    }

    #[test]
    fn pictures_alone_are_not_text() {
        let img = Inline::Image(ImageRef {
            alt: "logo".into(),
            source: ImageSource::Dropped,
            width: None,
            height: None,
        });
        assert!(!has_visible(&[img.clone(), Inline::LineBreak, t("  ")]));
        assert!(has_visible(&[img, t("Hello")]));
    }
}
