//! Describes what's on screen as OSC 508 elements, for assistive technology.
//!
//! See <https://osc508.github.io/spec/>.

use std::{collections::HashMap, ops::Range};

use helix_core::{Rope, RopeSlice, Transaction};
use helix_view::{
    doc_mut, document::Mode, graphics::Rect, view_mut, Document, DocumentId, Editor, View, ViewId,
};
use osc508::{Action, ActionKind, ActionName, Bounds, Element, Live, Role, Selection};

/// The most text the protocol takes in one element, in bytes.
const MAX_VALUE: usize = 16 * 1024;
/// How much of a line that's longer than that is sent, in characters of up to four bytes.
const LONG_LINE: usize = MAX_VALUE / 4;

/// An element and the key of the element inside it that has the focus.
pub struct Described {
    pub element: Element,
    pub focus: Option<String>,
}

/// Where an element was drawn, unless it wasn't.
pub fn bounds(area: Rect) -> Option<Bounds> {
    (area.area() > 0).then_some(Bounds {
        col: area.x,
        row: area.y,
        cols: area.width,
        rows: area.height,
    })
}

/// The row of a list that was drawn in `area`, counted from the first one on screen.
pub fn row_bounds(area: Rect, row: usize) -> Option<Bounds> {
    let row = u16::try_from(row).ok().filter(|row| *row < area.height)?;
    bounds(area.clip_top(row).with_height(1))
}

pub fn option(
    key: String,
    label: String,
    selected: bool,
    pos: usize,
    size: usize,
    bounds: Option<Bounds>,
) -> Element {
    Element {
        bounds,
        label: Some(label),
        selected: Some(selected),
        pos: Some(pos + 1),
        size: Some(size),
        actions: vec![ActionName::Click, ActionName::Focus],
        ..Element::new(Role::Option, key)
    }
}

pub fn status(key: &str, text: String) -> Element {
    Element {
        label: Some(text),
        live: Some(Live::Polite),
        ..Element::new(Role::Status, key)
    }
}

/// The part of a document that was sent, which an action's offsets are for.
struct Window {
    doc: DocumentId,
    version: i32,
    chars: Range<usize>,
}

/// The characters to send of the lines `first` to `last`. If they don't all fit, the lines
/// furthest from the cursor are left out, and then the parts of the cursor's line it isn't in.
fn sent_chars(text: RopeSlice, mut first: usize, mut last: usize, cursor: usize) -> Range<usize> {
    let end_of = |line: usize| (line + 1).min(text.len_lines());
    let nearest = text.char_to_line(cursor).clamp(first, last);
    while first < last && text.line_to_byte(end_of(last)) - text.line_to_byte(first) > MAX_VALUE {
        if last - nearest > nearest - first {
            last -= 1;
        } else {
            first += 1;
        }
    }
    let (start, end) = (text.line_to_char(first), text.line_to_char(end_of(last)));
    if text.slice(start..end).len_bytes() <= MAX_VALUE {
        return start..end;
    }
    // The line is cut at fixed places, so that what's sent stays the same while the cursor moves
    // within one of the parts.
    let part = (cursor.clamp(start, end - 1) - start) / LONG_LINE;
    let start = start + part * LONG_LINE;
    start..(start + LONG_LINE).min(end)
}

/// The documents on screen, as they were last described.
#[derive(Default)]
pub struct Texts(HashMap<ViewId, Window>);

impl Texts {
    /// Forgets views that have closed.
    pub fn keep(&mut self, editor: &Editor) {
        self.0.retain(|id, _| editor.tree.contains(*id));
    }

    /// Describes the lines that are visible in a view.
    pub fn describe(&mut self, doc: &Document, view: &View, mode: Mode) -> Element {
        let text = doc.text().slice(..);
        let anchor = doc.view_offset(view.id).anchor.min(text.len_chars());
        let shown_first = text.char_to_line(anchor);
        let shown_last = view.estimate_last_doc_line(doc).max(shown_first);
        let selections = doc.selection(view.id);
        let range = selections.primary();
        // Helix's cursor is a selection of one character. To a screen reader, that's a caret.
        let selection =
            if mode == Mode::Insert || range.is_single_grapheme(text) || range.is_empty() {
                (range.cursor(text), range.cursor(text))
            } else {
                (range.anchor, range.head)
            };

        let chars = sent_chars(text, shown_first, shown_last, range.cursor(text));
        let value = text.slice(chars.clone()).to_string();
        let within = |pos: usize| pos.clamp(chars.start, chars.end) - chars.start;
        let selection = Selection {
            anchor: within(selection.0),
            focus: within(selection.1),
        };
        let mut description = format!(
            "lines {} to {} of {}",
            shown_first + 1,
            shown_last + 1,
            text.len_lines()
        );
        if selections.len() > 1 {
            description.push_str(&format!(", {} selections", selections.len()));
        }
        if doc.is_modified() {
            description.push_str(", modified");
        }
        self.0.insert(
            view.id,
            Window {
                doc: doc.id(),
                version: doc.version(),
                chars,
            },
        );
        let mut actions = vec![ActionName::SetSelection];
        if !doc.readonly {
            actions.push(ActionName::SetValue);
        }
        Element {
            multiline: true,
            readonly: doc.readonly,
            label: Some(doc.display_name().into_owned()),
            description: Some(description),
            value: Some(value),
            selection: Some(selection),
            bounds: bounds(view.inner_area(doc)),
            actions,
            ..Element::new(Role::Textbox, key(view.id))
        }
    }

    /// Changes the text or moves the caret of the view an action is for.
    pub fn act(&mut self, action: &Action, editor: &mut Editor) -> bool {
        let Some((&id, window)) = self.0.iter_mut().find(|(id, _)| key(**id) == action.key) else {
            return false;
        };
        if !editor.tree.contains(id) || editor.tree.get(id).doc != window.doc {
            return false;
        }
        // The offsets are for the text as it was sent.
        if editor
            .document(window.doc)
            .is_none_or(|doc| doc.version() != window.version)
        {
            return false;
        }
        editor.focus(id);
        let view = view_mut!(editor, id);
        let doc = doc_mut!(editor, &window.doc);
        let text = doc.text();
        let Range { start, end } = window.chars.clone();
        match &action.kind {
            ActionKind::SetSelection(to) => {
                let at = |offset: usize| start.saturating_add(offset).min(end);
                doc.set_selection(
                    id,
                    helix_core::Selection::single(at(to.anchor), at(to.focus)),
                );
            }
            ActionKind::SetValue(value) if !doc.readonly => {
                // What was sent has a space for each control character, so compare with that,
                // and leave what hasn't changed as it is.
                let sent: String = text
                    .slice(start..end)
                    .chars()
                    .map(|c| {
                        if c.is_control() && c != '\n' && c != '\t' {
                            ' '
                        } else {
                            c
                        }
                    })
                    .collect();
                let ending = doc.line_ending.as_str();
                let changes: Vec<_> =
                    helix_core::diff::compare_ropes(&Rope::from(sent), &Rope::from(value.as_str()))
                        .changes_iter()
                        .map(|(from, to, new)| {
                            let new = new.map(|new| new.replace('\n', ending).into());
                            (start + from, start + to, new)
                        })
                        .collect();
                let transaction = Transaction::change(text, changes.into_iter());
                doc.apply(&transaction, id);
                if editor.mode != Mode::Insert {
                    doc.append_changes_to_history(view);
                }
            }
            _ => return false,
        }
        editor.ensure_cursor_in_view(id);
        true
    }
}

fn key(view: ViewId) -> String {
    format!("view:{view:?}")
}

pub fn mode(editor: &Editor) -> &'static str {
    match editor.mode() {
        Mode::Normal => "Normal mode",
        Mode::Insert => "Insert mode",
        Mode::Select => "Select mode",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(text: &str, first: usize, last: usize, cursor: usize) -> Range<usize> {
        let text = Rope::from(text);
        let chars = sent_chars(text.slice(..), first, last, cursor);
        assert!(text.slice(chars.clone()).len_bytes() <= MAX_VALUE);
        chars
    }

    #[test]
    fn rows_are_where_they_were_drawn() {
        let row = |row| row_bounds(Rect::new(2, 3, 20, 2), row).map(|at| (at.col, at.row, at.cols));
        assert_eq!(row(0), Some((2, 3, 20)));
        assert_eq!(row(1), Some((2, 4, 20)));
        assert_eq!(row(2), None);
        assert_eq!(bounds(Rect::default()), None);
    }

    #[test]
    fn visible_lines_are_sent_whole() {
        assert_eq!(sent("one\ntwo\nthree\n", 1, 2, 5), 4..14);
        assert_eq!(sent("", 0, 0, 0), 0..0);
    }

    #[test]
    fn lines_far_from_the_cursor_are_left_out() {
        let line = "a".repeat(999) + "\n";
        let text = line.repeat(40);
        assert_eq!(sent(&text, 0, 39, 0), 0..16_000);
        assert_eq!(sent(&text, 0, 39, 39_999), 24_000..40_000);
        let around = sent(&text, 0, 39, 20_500);
        assert_eq!(around.len(), 16_000);
        assert!(around.contains(&20_500));
    }

    #[test]
    fn part_of_a_long_line_is_sent() {
        // Each character takes four bytes.
        let text = format!("short\n{}\nshort\n", "\u{1f600}".repeat(10_000));
        let start = 6;
        let second = start + LONG_LINE..start + 2 * LONG_LINE;
        assert_eq!(sent(&text, 0, 2, start), start..start + LONG_LINE);
        // The same part for every cursor in it.
        assert_eq!(sent(&text, 0, 2, second.start), second);
        assert_eq!(sent(&text, 0, 2, second.end - 1), second);
        // The last part has the line break.
        assert_eq!(
            sent(&text, 0, 2, start + 10_000),
            start + 2 * LONG_LINE..start + 10_001
        );
    }
}
