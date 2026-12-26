use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};

use bray_base::{StableDigestHasher, shared_str};

use crate::id::SourceId;
use crate::identity::SourceIdentity;
use crate::line_index::LineIndex;
use crate::origin::SourceOrigin;
use crate::span::SourceSpan;
use crate::stable::SourceLayout;
use crate::text::{TextRange, TextSize, TextSizeOverflow};
use crate::version::SourceVersion;

/// Immutable source text plus identity and provenance metadata.
///
/// Every syntax node holds the snapshot of its source, so clones share all of its data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceSnapshot(Arc<SourceSnapshotData>);

impl Hash for SourceSnapshot {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.source_id().hash(state);
        self.identity().hash(state);
        self.origin().hash(state);
        self.version().hash(state);
        self.text_digest().hash(state);
    }
}

#[derive(Debug, Eq, PartialEq)]
struct SourceSnapshotData {
    source_id: SourceId,
    identity: SourceIdentity,
    origin: SourceOrigin,
    version: SourceVersion,
    text_len: TextSize,
    text: Arc<str>,
    text_digest: Derived<[u8; 32]>,
    line_index: Derived<LineIndex>,
    layout: Derived<SourceLayout>,
}

/// A value that is computed once from the text of a snapshot.
///
/// The value follows from the text, so it takes no part in the identity of a snapshot.
#[derive(Debug)]
struct Derived<T>(OnceLock<T>);

impl<T> Default for Derived<T> {
    fn default() -> Self {
        Self(OnceLock::new())
    }
}

impl<T> PartialEq for Derived<T> {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl<T> Eq for Derived<T> {}

impl SourceSnapshot {
    /// Creates an immutable source snapshot.
    pub fn new(
        source_id: SourceId,
        identity: SourceIdentity,
        origin: SourceOrigin,
        version: impl Into<SourceVersion>,
        text: impl Into<Arc<str>>,
    ) -> Result<Self, TextSizeOverflow> {
        let text = shared_str(text);
        let text_len = TextSize::try_from(text.len())?;

        Ok(Self(Arc::new(SourceSnapshotData {
            source_id,
            identity,
            origin,
            version: version.into(),
            text_len,
            text,
            text_digest: Derived::default(),
            line_index: Derived::default(),
            layout: Derived::default(),
        })))
    }

    /// Returns the index that maps text offsets to line-column and LSP positions.
    pub fn line_index(&self) -> &LineIndex {
        self.0
            .line_index
            .0
            .get_or_init(|| LineIndex::new(&self.0.text).expect("the text of a snapshot fits its offsets"))
    }

    /// Returns the table that maps between text offsets and stable positions.
    ///
    /// # Panics
    ///
    /// Panics before the source is parsed, because the table follows from the syntax.
    pub fn layout(&self) -> &SourceLayout {
        self.0
            .layout
            .0
            .get()
            .unwrap_or_else(|| panic!("source {:?} has no layout before it is parsed", self.0.source_id))
    }

    /// Returns the span that reports `range`, which starts and ends in or at the text of tokens.
    pub fn span(&self, range: TextRange) -> SourceSpan {
        SourceSpan::new(self.0.source_id, self.layout().stable_range(range))
    }

    /// Publishes the stable position table that the parser built for this text.
    ///
    /// A source can be parsed more than once. The text determines the table, so the first one stays.
    pub fn publish_layout(&self, layout: impl FnOnce() -> SourceLayout) {
        self.0.layout.0.get_or_init(layout);
    }

    /// Returns the source snapshot identity.
    pub fn source_id(&self) -> SourceId {
        self.0.source_id
    }

    /// Returns the logical source identity.
    pub fn identity(&self) -> SourceIdentity {
        self.0.identity
    }

    /// Returns the source origin.
    pub fn origin(&self) -> &SourceOrigin {
        &self.0.origin
    }

    /// Returns the source version.
    pub fn version(&self) -> SourceVersion {
        self.0.version
    }

    /// Returns the stable digest of the source text.
    pub fn text_digest(&self) -> &[u8; 32] {
        self.0.text_digest.0.get_or_init(|| {
            let mut hasher = StableDigestHasher::new();

            hasher.write(self.bytes());

            hasher.finalize()
        })
    }

    /// Returns the source text.
    pub fn text(&self) -> &str {
        self.0.text.as_ref()
    }

    /// Returns a cheap shared handle to the immutable source text.
    pub fn shared_text(&self) -> Arc<str> {
        // Cloning the Arc shares immutable source text without copying bytes.
        Arc::clone(&self.0.text)
    }

    /// Returns the source text as UTF-8 bytes.
    pub fn bytes(&self) -> &[u8] {
        self.text().as_bytes()
    }

    /// Returns the source text slice covered by `range`.
    ///
    /// Returns `None` when the range is outside the text or does not align with
    /// UTF-8 scalar boundaries.
    pub fn text_slice(&self, range: TextRange) -> Option<&str> {
        range.slice_str(self.text())
    }

    /// Returns the source byte slice covered by `range`.
    pub fn byte_slice(&self, range: TextRange) -> Option<&[u8]> {
        range.slice_bytes(self.bytes())
    }

    /// Returns the source text byte length.
    pub fn text_len(&self) -> TextSize {
        self.0.text_len
    }

    /// Returns the full source text range.
    pub fn full_range(&self) -> TextRange {
        TextRange::new(TextSize::ZERO, self.0.text_len)
    }

    /// Returns whether the source text is empty.
    pub fn is_empty(&self) -> bool {
        self.0.text_len.bytes() == 0
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::SourceSnapshot;
    use crate::{SourceId, SourceIdentity, SourceOrigin, SourceVersion, TextRange, TextSize};

    #[test]
    fn snapshots_store_immutable_text_metadata() {
        let snapshot = match SourceSnapshot::new(
            SourceId::new(2),
            SourceIdentity::new(9),
            SourceOrigin::virtual_source("buffer"),
            SourceVersion::new(4),
            "module main\n",
        ) {
            Ok(snapshot) => snapshot,
            Err(error) => panic!("test source should fit in TextSize: {error:?}"),
        };

        assert_eq!(snapshot.source_id(), SourceId::new(2));
        assert_eq!(snapshot.identity(), SourceIdentity::new(9));
        assert_eq!(snapshot.origin().kind(), crate::SourceOriginKind::Virtual);
        assert_eq!(snapshot.version(), SourceVersion::new(4));
        assert_eq!(snapshot.text(), "module main\n");
        assert_eq!(snapshot.bytes(), b"module main\n");
        assert_eq!(snapshot.text_len(), TextSize::new(12));

        assert_eq!(snapshot.full_range(), TextRange::new(TextSize::ZERO, TextSize::new(12)));

        assert!(!snapshot.is_empty());
    }

    #[test]
    fn snapshots_share_immutable_text_when_cloned() {
        let snapshot = snapshot("module main\n");
        let cloned = snapshot.clone();
        let original_text = snapshot.shared_text();
        let cloned_text = cloned.shared_text();

        assert_eq!(original_text.as_ref(), "module main\n");
        assert!(Arc::ptr_eq(&original_text, &cloned_text));
    }

    #[test]
    fn snapshots_slice_source_text_by_text_range() {
        let snapshot = snapshot("aébc");

        assert_eq!(
            snapshot.text_slice(TextRange::new(TextSize::new(1), TextSize::new(3))),
            Some("é")
        );

        assert_eq!(snapshot.text_slice(TextRange::new(TextSize::new(2), TextSize::new(3))), None);

        assert_eq!(
            snapshot.byte_slice(TextRange::new(TextSize::new(2), TextSize::new(4))),
            Some(&snapshot.bytes()[2..4])
        );
    }

    #[test]
    fn source_snapshots_are_send_and_sync() {
        assert_send_sync::<SourceSnapshot>();
    }

    #[test]
    fn text_digests_follow_the_text_alone() {
        let first = snapshot("abc");

        assert_eq!(first.text_digest(), snapshot("abc").text_digest());
        assert_ne!(first.text_digest(), snapshot("abcd").text_digest());
    }

    fn assert_send_sync<T: Send + Sync>() {}

    fn snapshot(text: &str) -> SourceSnapshot {
        match SourceSnapshot::new(
            SourceId::new(2),
            SourceIdentity::new(9),
            SourceOrigin::virtual_source("buffer"),
            SourceVersion::new(4),
            text,
        ) {
            Ok(snapshot) => snapshot,
            Err(error) => panic!("test source should fit in TextSize: {error:?}"),
        }
    }
}
