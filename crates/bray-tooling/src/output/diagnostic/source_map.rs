use bray_source::{SourceLocation, SourceSnapshot, SourceSpan, SourceStore, TextSpan};

use crate::output::SourceOriginOutput;

pub(crate) struct DiagnosticSourceMap<'source> {
    sources: Option<&'source SourceStore>,
}

impl<'source> DiagnosticSourceMap<'source> {
    pub(crate) const fn new(sources: Option<&'source SourceStore>) -> Self {
        Self { sources }
    }

    pub(crate) fn resolve(&self, span: SourceSpan) -> Option<SourceLocation<'_>> {
        let resolved = self.resolve_source_span(span)?;

        Some(resolved.location)
    }

    pub(crate) fn resolve_source_span(&self, span: SourceSpan) -> Option<ResolvedSourceSpan<'_>> {
        let sources = self.sources?;
        let snapshot = sources.get(span.source_id())?;
        let location = SourceLocation::resolve(snapshot, span)?;

        Some(ResolvedSourceSpan { snapshot, location })
    }

    /// Returns the text of a span. Only spans of text can be reported without their source.
    pub(crate) fn text_span(&self, span: SourceSpan) -> TextSpan {
        self.sources
            .and_then(|sources| sources.get(span.source_id()))
            .map(|snapshot| span.resolve(snapshot))
            .or_else(|| span.text())
            .unwrap_or_else(|| panic!("a diagnostic from a parsed source is reported with that source: {span:?}"))
    }

    pub(crate) fn source_origin(&self, span: SourceSpan) -> Option<SourceOriginOutput> {
        self.sources?
            .get(span.source_id())
            .map(|snapshot| SourceOriginOutput::from_origin(snapshot.origin()))
    }
}

pub(crate) struct ResolvedSourceSpan<'source> {
    pub(crate) snapshot: &'source SourceSnapshot,
    pub(crate) location: SourceLocation<'source>,
}
