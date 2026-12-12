//! Translate GPUI input, selection and composition into byte ranges for the editor.

use std::ops::Range;

use gpui::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window, point};

use super::{Field, FieldEvent};

impl Field {
    // The input handler counts in UTF-16, because the platforms it was
    // written for do. The text here is UTF-8.

    fn utf16_at(&self, offset: usize) -> usize {
        self.text[..offset].encode_utf16().count()
    }

    fn utf16_range(&self, range: &Range<usize>) -> Range<usize> {
        let start = self.utf16_at(range.start);
        start..start + self.text[range.clone()].encode_utf16().count()
    }

    /// Where an edit the input handler describes lands: the range it names,
    /// or what is being composed, or the selection.
    fn edited(&self, range_utf16: Option<Range<usize>>) -> Range<usize> {
        range_utf16
            .map(|range| byte_range(&self.text, range))
            .or(self.marked.clone())
            .unwrap_or(self.selection.clone())
    }
}

/// Locate both boundaries in one pass. A position inside a surrogate
/// pair rounds up to the next valid UTF-8 boundary.
fn byte_range(text: &str, range: Range<usize>) -> Range<usize> {
    let mut start = None;
    let mut units = 0;
    for (at, ch) in text.char_indices() {
        if units >= range.start {
            start.get_or_insert(at);
        }
        if units >= range.end {
            return start.unwrap_or(at)..at;
        }
        units += ch.len_utf16();
    }
    start.unwrap_or(text.len())..text.len()
}

impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = byte_range(&self.text, range_utf16);
        actual.replace(self.utf16_range(&range));
        Some(self.text[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: self.utf16_range(&self.selection), reversed: self.reversed })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.utf16_range(range))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace(self.edited(range_utf16), text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        selected_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.edited(range_utf16);
        self.text.replace_range(range.clone(), text);
        self.marked = (!text.is_empty()).then(|| range.start..range.start + text.len());
        // The input method selects within the replacement.
        self.selection = selected_utf16
            .map(|selected| byte_range(text, selected))
            .map(|selected| selected.start + range.start..selected.end + range.start)
            .unwrap_or(range.start + text.len()..range.start + text.len());
        self.stir(cx);
        cx.emit(FieldEvent::Changed);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line = self.line.as_ref()?;
        let range = byte_range(&self.text, range_utf16);
        let (from, to) = (self.shown_offset(range.start), self.shown_offset(range.end));
        Some(Bounds::from_corners(
            point(bounds.left() + line.x_for_index(from), bounds.top()),
            point(bounds.left() + line.x_for_index(to), bounds.bottom()),
        ))
    }

    fn character_index_for_point(&mut self, at: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let local = self.bounds?.localize(&at)?;
        let shown = self.line.as_ref()?.index_for_x(local.x)?;
        Some(self.utf16_at(if self.secret { self.text_offset(shown) } else { shown }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_offsets_stop_at_utf8_boundaries() {
        for text in ["", "abc", "føæ", "a𝄞b", "👩‍💻咖啡", "é"] {
            let at = |offset| text.char_indices()
                .find(|(i, _)| text[..*i].encode_utf16().count() >= offset)
                .map_or(text.len(), |(i, _)| i);
            for end in 0..=text.encode_utf16().count() + 2 {
                for start in 0..=end {
                    assert_eq!(byte_range(text, start..end), at(start)..at(end));
                }
            }
        }
        assert_eq!(byte_range("𝄞", 1..2), 4..4);
    }
}
