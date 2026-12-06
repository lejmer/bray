use super::layout::{self, BreakKind, LayoutElement};

enum PendingWhitespace {
    None,
    Space,
    OptionalBreak {
        space_when_flat: bool,
    },
    FillBreak {
        space_when_flat: bool,
    },
    RequiredBreak(u8),
}

pub(super) struct FormatWriter {
    elements: Vec<LayoutElement>,
    line_ending: &'static str,
    maximum_width: usize,
    final_newline: bool,
    pending: PendingWhitespace,
    line_start: bool,
    continuation_pending: bool,
}

impl FormatWriter {
    pub(super) fn new(
        line_ending: &'static str,
        maximum_width: usize,
        final_newline: bool,
    ) -> Self {
        Self {
            elements: Vec::new(),
            line_ending,
            maximum_width,
            final_newline,
            pending: PendingWhitespace::None,
            line_start: true,
            continuation_pending: false,
        }
    }

    pub(super) fn begin_group(&mut self) {
        self.flush_layout();
        self.elements.push(LayoutElement::GroupStart);
    }

    pub(super) fn end_group(&mut self) {
        self.flush_layout();
        self.elements.push(LayoutElement::GroupEnd);
    }

    pub(super) fn increase_indent(&mut self) {
        self.elements.push(LayoutElement::Indent(1));
    }

    pub(super) fn decrease_indent(&mut self) {
        self.elements.push(LayoutElement::Indent(-1));
    }

    pub(super) fn begin_block_item(
        &mut self,
        item: usize,
        previous: Option<usize>,
        category_boundary: bool,
    ) {
        self.flush_layout();

        self.elements.push(LayoutElement::BlockItemStart {
            item,
            previous,
            category_boundary,
        });
    }

    pub(super) fn end_block_item(&mut self, item: usize) {
        self.elements.push(LayoutElement::BlockItemEnd(item));
    }

    pub(super) fn is_line_start(&self) -> bool {
        self.line_start || matches!(self.pending, PendingWhitespace::RequiredBreak(_))
    }

    pub(super) fn request_newlines(&mut self, count: u8) {
        let count = match self.pending {
            PendingWhitespace::RequiredBreak(pending) => pending.max(count),
            _ => count,
        };

        self.pending = PendingWhitespace::RequiredBreak(count);
    }

    pub(super) fn set_newlines(&mut self, count: u8) {
        self.pending = PendingWhitespace::RequiredBreak(count);
    }

    pub(super) fn request_space(&mut self) {
        if self.is_line_start() {
            return;
        }

        match &mut self.pending {
            pending @ PendingWhitespace::None => *pending = PendingWhitespace::Space,
            PendingWhitespace::FillBreak {
                space_when_flat, ..
            } => *space_when_flat = true,
            _ => {}
        }
    }

    pub(super) fn request_space_when_flat(&mut self) {
        if self.is_line_start() {
            return;
        }

        match &mut self.pending {
            pending @ PendingWhitespace::None => *pending = PendingWhitespace::Space,
            PendingWhitespace::OptionalBreak { space_when_flat }
            | PendingWhitespace::FillBreak {
                space_when_flat, ..
            } => *space_when_flat = true,
            PendingWhitespace::Space | PendingWhitespace::RequiredBreak(_) => {}
        }
    }

    pub(super) fn request_optional_break(&mut self, space_when_flat: bool) {
        if !matches!(self.pending, PendingWhitespace::RequiredBreak(_)) {
            self.pending = PendingWhitespace::OptionalBreak { space_when_flat };
        }
    }

    pub(super) fn request_fill_break(&mut self, space_when_flat: bool) {
        if !matches!(self.pending, PendingWhitespace::RequiredBreak(_)) {
            self.pending = PendingWhitespace::FillBreak { space_when_flat };
        }
    }

    /// Starts an operator's continuation, which indents the lines that follow
    /// when the operator ends its line.
    pub(super) fn begin_continuation(&mut self) {
        self.elements.push(LayoutElement::ContinuationStart);
        self.continuation_pending = true;
    }

    pub(super) fn end_continuation(&mut self) {
        self.elements.push(LayoutElement::ContinuationEnd);
        self.continuation_pending = false;
    }

    /// Returns whether an operator's continuation started and no text followed it yet.
    pub(super) const fn continues_operator(&self) -> bool {
        self.continuation_pending
    }

    pub(super) fn clear_space(&mut self) {
        if matches!(self.pending, PendingWhitespace::Space) {
            self.pending = PendingWhitespace::None;
        }
    }

    pub(super) fn omit_trailing_comma_when_flat(&mut self) {
        for element in self.elements.iter_mut().rev() {
            match element {
                LayoutElement::Text(text) if text.as_ref() == "," => {
                    *element = LayoutElement::TrailingComma;

                    break;
                }
                LayoutElement::Text(_) | LayoutElement::Comment(_) => break,
                _ => {}
            }
        }
    }

    pub(super) fn write(&mut self, text: &str) {
        self.flush_layout();
        self.elements.push(LayoutElement::Text(text.into()));
        self.line_start = false;
        self.continuation_pending = false;
    }

    /// Writes a preserved comment, which leaves a pending continuation open.
    pub(super) fn write_comment(&mut self, text: &str) {
        self.flush_layout();
        self.elements.push(LayoutElement::Comment(text.into()));
        self.line_start = text.ends_with('\n');
    }

    pub(super) fn write_exact(&mut self, text: &str) {
        self.flush_layout();
        self.elements.push(LayoutElement::Text(text.into()));
        self.continuation_pending = false;
        self.line_start = text.ends_with('\n');
    }

    pub(super) fn finish(self) -> String {
        layout::render(
            &self.elements,
            self.line_ending,
            self.maximum_width,
            self.final_newline,
        )
    }

    fn flush_layout(&mut self) {
        let pending = std::mem::replace(&mut self.pending, PendingWhitespace::None);

        match pending {
            PendingWhitespace::None => {}
            PendingWhitespace::Space => self.elements.push(LayoutElement::Space),
            PendingWhitespace::OptionalBreak { space_when_flat } => {
                self.elements
                    .push(LayoutElement::Break(BreakKind::Optional {
                        space_when_flat,
                    }));
            }
            PendingWhitespace::FillBreak { space_when_flat } => self
                .elements
                .push(LayoutElement::Break(BreakKind::Fill { space_when_flat })),
            PendingWhitespace::RequiredBreak(count) if !self.elements.is_empty() => {
                self.elements
                    .push(LayoutElement::Break(BreakKind::Required(count)));

                self.line_start = true;
            }
            PendingWhitespace::RequiredBreak(_) => {}
        }
    }
}
