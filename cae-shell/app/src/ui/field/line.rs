//! Shape, measure and paint the field, its selection and its caret together.

use gpui::{
    App, Bounds, Element, ElementId, ElementInputHandler, Entity, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, ShapedLine, Style, TextRun, UnderlineStyle, Window, fill, point, px, relative, size,
};

use super::{Field, theme};

/// The text itself, the selection behind it and the caret in it: drawn by
/// hand, because where the caret goes is a question for the shaped line and
/// nothing else has one.
pub(super) struct Line {
    pub(super) field: Entity<Field>,
}

pub(super) struct Shaped {
    line: ShapedLine,
    selection: Option<Bounds<Pixels>>,
    caret: Option<Bounds<Pixels>>,
}

impl IntoElement for Line {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Line {
    type RequestLayoutState = ();
    type PrepaintState = Shaped;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Shaped {
        let field = self.field.read(cx);
        let style = window.text_style();
        let empty = field.text.is_empty();
        let shown = field.shown();

        let run = TextRun {
            len: shown.len(),
            font: style.font(),
            color: if empty { theme::text_faint() } else { style.color },
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        // What is still being composed is underlined, which is how every
        // other text field on the desktop says so.
        let composed;
        let runs = match field.marked.as_ref().filter(|_| !empty) {
            Some(marked) => {
                let (from, to) = (field.shown_offset(marked.start), field.shown_offset(marked.end));
                let composing = UnderlineStyle { color: Some(run.color), thickness: px(1.), wavy: false };
                composed = [
                    TextRun { len: from, ..run.clone() },
                    TextRun { len: to - from, underline: Some(composing), ..run.clone() },
                    TextRun { len: shown.len() - to, ..run },
                ]
                .into_iter()
                .filter(|run| run.len > 0)
                .collect::<Vec<_>>();
                composed.as_slice()
            }
            None => std::slice::from_ref(&run),
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window.text_system().shape_line(shown, font_size, runs, None);

        let x = |offset: usize| bounds.left() + if empty { px(0.) } else { line.x_for_index(field.shown_offset(offset)) };
        let (selection, caret) = if field.selection.is_empty() {
            let visible = field.caret_shown && window.is_window_active() && field.focus.is_focused(window);
            let caret = visible.then(|| Bounds::new(point(x(field.caret()), bounds.top()), size(px(1.5), bounds.size.height)));
            (None, caret)
        } else {
            let selected = Bounds::from_corners(
                point(x(field.selection.start), bounds.top()),
                point(x(field.selection.end), bounds.bottom()),
            );
            (Some(selected), None)
        };
        Shaped { line, selection, caret }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        shaped: &mut Shaped,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.field.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.field.clone()), cx);

        if let Some(selection) = shaped.selection.take() {
            window.paint_quad(fill(selection, theme::white(0.16)));
        }
        let _ = shaped.line.paint(bounds.origin, window.line_height(), gpui::TextAlign::Left, None, window, cx);
        let focused = focus.is_focused(window);
        let active = focused && window.is_window_active();
        if active
            && let Some(caret) = shaped.caret.take()
        {
            window.paint_quad(fill(caret, theme::accent()));
        }

        let line = shaped.line.clone();
        self.field.update(cx, |field, cx| {
            field.line = Some(line);
            field.bounds = Some(bounds);
            // Switching windows pauses the caret without ending an edit.
            field.focused = focused;
            field.painted(active, cx);
        });
    }
}
