use std::borrow::Cow;
use std::sync::Arc;

use bray_base::shared_slice;
use bray_diagnostics::DiagnosticNameSource;
use bray_symbols::{
    AnyLocalSymbolId, AnySymbolId, CallableParameterSymbolId, LocalBindingSymbolId, NamedTypeSymbolId,
    ReceiverParameterSymbolId, SymbolName, TypeId,
};

use crate::{BoundExpressionId, BoundNodeOrigin, BoundPatternId, BoundUnresolvedReferenceKind};

/// The exact semantic identity reached by a bound reference expression.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum BoundReferenceTarget {
    /// A body-local identity.
    Local(AnyLocalSymbolId),
    /// A compilation-wide identity.
    Surface(AnySymbolId),
    /// An input as it was when the body started, which a postcondition names through `old`.
    Entry(EntryInput),
}

/// An input of a declaration whose value at the start of the body a postcondition can name.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum EntryInput {
    /// The receiver.
    Receiver(ReceiverParameterSymbolId),
    /// A declared parameter.
    Parameter(CallableParameterSymbolId),
    /// A parameter of a lambda or a callable type.
    Local(LocalBindingSymbolId),
}

impl EntryInput {
    /// Returns the input that a reference names, if it names one.
    pub fn try_new(target: BoundReferenceTarget) -> Option<Self> {
        match target {
            BoundReferenceTarget::Surface(AnySymbolId::ReceiverParameter(id)) => Some(Self::Receiver(id)),
            BoundReferenceTarget::Surface(AnySymbolId::CallableParameter(id)) => Some(Self::Parameter(id)),
            BoundReferenceTarget::Local(AnyLocalSymbolId::Binding(id)) => Some(Self::Local(id)),
            _ => None,
        }
    }
}

impl From<EntryInput> for BoundReferenceTarget {
    fn from(input: EntryInput) -> Self {
        match input {
            EntryInput::Receiver(id) => Self::Surface(id.into()),
            EntryInput::Parameter(id) => Self::Surface(id.into()),
            EntryInput::Local(id) => Self::Local(id.into()),
        }
    }
}

impl BoundReferenceTarget {
    /// Returns the declared identity that this reference names, without the time at which it reads the value.
    pub fn declared(self) -> Self {
        match self {
            Self::Entry(input) => input.into(),
            target => target,
        }
    }

    /// Returns the kind of the symbol that this reference names.
    pub fn symbol_kind(self) -> bray_symbols::SymbolKind {
        match self {
            Self::Local(symbol) => symbol.kind(),
            Self::Surface(symbol) => symbol.kind(),
            Self::Entry(input) => Self::from(input).symbol_kind(),
        }
    }

    /// Returns whether this target qualifies a path or type-associated member without producing a
    /// runtime value.
    pub fn is_compile_time_qualifier(self) -> bool {
        let Self::Surface(symbol) = self else {
            return false;
        };

        matches!(
            symbol,
            AnySymbolId::Package(_)
                | AnySymbolId::Module(_)
                | AnySymbolId::Trait(_)
                | AnySymbolId::GenericTypeParameter(_)
                | AnySymbolId::InherentTypeMember(_)
                | AnySymbolId::TraitTypeMember(_)
                | AnySymbolId::TraitTypeFulfillment(_)
                | AnySymbolId::InherentImplementation(_)
                | AnySymbolId::UnnamedTraitImplementation(_)
                | AnySymbolId::NamedTraitImplementation(_)
        ) || NamedTypeSymbolId::try_from_any(symbol).is_some()
    }
}

/// A value reference whose pattern-introduced local remains subject-dependent.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BoundPatternReferenceExpression {
    origin: BoundNodeOrigin,
    pattern: BoundPatternId,
    binding: LocalBindingSymbolId,
    name: SymbolName,
    unresolved_kind: BoundUnresolvedReferenceKind,
    candidates: Arc<[BoundReferenceTarget]>,
    is_recovered: bool,
}

impl BoundPatternReferenceExpression {
    /// Creates one deferred pattern-local reference.
    pub fn new(
        origin: BoundNodeOrigin,
        pattern: BoundPatternId,
        binding: LocalBindingSymbolId,
        name: SymbolName,
        unresolved_kind: BoundUnresolvedReferenceKind,
        candidates: impl IntoIterator<Item = BoundReferenceTarget>,
        is_recovered: bool,
    ) -> Self {
        Self {
            origin,
            pattern,
            binding,
            name,
            unresolved_kind,
            candidates: shared_slice(candidates),
            is_recovered,
        }
    }

    /// Returns the source or synthesized origin.
    pub const fn origin(&self) -> BoundNodeOrigin {
        self.origin
    }

    /// Returns the pattern whose name resolution controls this reference.
    pub const fn pattern(&self) -> BoundPatternId {
        self.pattern
    }

    /// Returns the candidate local binding.
    pub const fn binding(&self) -> LocalBindingSymbolId {
        self.binding
    }

    /// Returns the referenced source name.
    pub const fn name(&self) -> &SymbolName {
        &self.name
    }

    /// Returns the ordinary lookup failure category.
    pub const fn unresolved_kind(&self) -> BoundUnresolvedReferenceKind {
        self.unresolved_kind
    }

    /// Returns viable ordinary lookup candidates in canonical order.
    pub fn candidates(&self) -> &[BoundReferenceTarget] {
        &self.candidates
    }

    /// Returns whether source recovery contributed to this reference.
    pub const fn is_recovered(&self) -> bool {
        self.is_recovered
    }
}

/// A resolved source reference.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct BoundNameExpression {
    origin: BoundNodeOrigin,
    target: BoundReferenceTarget,
    ty: Option<TypeId>,
    generic_argument_list: Option<bray_declarations::SyntaxAnchor>,
    is_recovered: bool,
    name_access: bray_symbols::NameAccess,
}

impl BoundNameExpression {
    /// Creates a resolved source reference.
    pub const fn new(
        origin: BoundNodeOrigin,
        target: BoundReferenceTarget,
        ty: Option<TypeId>,
        is_recovered: bool,
        name_access: bray_symbols::NameAccess,
    ) -> Self {
        Self {
            origin,
            target,
            ty,
            generic_argument_list: None,
            is_recovered,
            name_access,
        }
    }

    /// Returns the lexical accessibility retained for this reference or selection.
    pub const fn name_access(&self) -> bray_symbols::NameAccess {
        self.name_access
    }

    /// Returns the source or synthesized origin.
    pub const fn origin(self) -> BoundNodeOrigin {
        self.origin
    }

    /// Returns the exact referenced identity.
    pub const fn target(self) -> BoundReferenceTarget {
        self.target
    }

    /// Returns the resolved type when available.
    pub const fn ty(self) -> Option<TypeId> {
        self.ty
    }

    /// Retains the explicit generic application selected for this reference.
    ///
    /// The reference then reports its name through the argument list.
    pub(crate) fn set_generic_argument_list(&mut self, syntax: bray_declarations::SyntaxAnchor) {
        self.origin = origin_through(self.origin, syntax);
        self.generic_argument_list = Some(syntax);
    }

    /// Returns the explicit generic application selected for this reference.
    pub const fn generic_argument_list(self) -> Option<bray_declarations::SyntaxAnchor> {
        self.generic_argument_list
    }

    /// Returns whether recovery contributed to this expression.
    pub const fn is_recovered(self) -> bool {
        self.is_recovered
    }
}

/// Returns the origin of a path from its start through the generic arguments that are written after it.
fn origin_through(origin: BoundNodeOrigin, arguments: bray_declarations::SyntaxAnchor) -> BoundNodeOrigin {
    let BoundNodeOrigin::Source(source) = origin else {
        panic!("explicit generic arguments {arguments:?} apply to a source path {origin:?}");
    };

    BoundNodeOrigin::source(crate::BoundSourceAnchor::new(
        source.syntax().through(arguments),
        source.source_version(),
    ))
}

/// A source member selector awaiting receiver-aware lookup.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum BoundMemberSelector {
    /// A named member selector.
    Name(SymbolName),
    /// A tuple element selector.
    TupleElement(u32),
    /// The `.*` selector, which names the target of a borrow, a box or a raw data pointer.
    Target,
}

impl DiagnosticNameSource for BoundMemberSelector {
    fn diagnostic_name(&self) -> Cow<'_, str> {
        match self {
            Self::Name(name) => name.diagnostic_name(),
            Self::TupleElement(position) => Cow::Owned(position.to_string()),
            Self::Target => Cow::Borrowed("*"),
        }
    }
}

/// A variant reference whose containing type is supplied contextually.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BoundLeadingDotVariantExpression {
    origin: BoundNodeOrigin,
    selector: Option<BoundMemberSelector>,
    ty: Option<TypeId>,
    is_recovered: bool,
}

impl BoundLeadingDotVariantExpression {
    /// Creates a contextually typed variant reference.
    pub const fn new(
        origin: BoundNodeOrigin,
        selector: Option<BoundMemberSelector>,
        ty: Option<TypeId>,
        is_recovered: bool,
    ) -> Self {
        Self { origin, selector, ty, is_recovered }
    }

    /// Returns the source or synthesized origin.
    pub const fn origin(&self) -> BoundNodeOrigin {
        self.origin
    }

    /// Returns the contextually selected variant.
    pub const fn selector(&self) -> Option<&BoundMemberSelector> {
        self.selector.as_ref()
    }

    /// Returns the resolved type when available.
    pub const fn ty(&self) -> Option<TypeId> {
        self.ty
    }

    /// Returns whether recovery contributed to this reference.
    pub const fn is_recovered(&self) -> bool {
        self.is_recovered
    }
}

/// An unqualified name awaiting variant lookup against a known expected union type.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BoundUnqualifiedVariantExpression {
    origin: BoundNodeOrigin,
    name: SymbolName,
    ty: Option<TypeId>,
    is_recovered: bool,
}

impl BoundUnqualifiedVariantExpression {
    /// Creates an unqualified variant reference after ordinary lookup found no declaration.
    pub const fn new(origin: BoundNodeOrigin, name: SymbolName, ty: Option<TypeId>, is_recovered: bool) -> Self {
        Self { origin, name, ty, is_recovered }
    }

    /// Returns the source or synthesized origin.
    pub const fn origin(&self) -> BoundNodeOrigin {
        self.origin
    }

    /// Returns the unqualified variant name.
    pub const fn name(&self) -> &SymbolName {
        &self.name
    }

    /// Returns the resolved type when available.
    pub const fn ty(&self) -> Option<TypeId> {
        self.ty
    }

    /// Returns whether source recovery contributed to this reference.
    pub const fn is_recovered(&self) -> bool {
        self.is_recovered
    }
}

/// A receiver member selection awaiting receiver-aware checking.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BoundMemberAccessExpression {
    origin: BoundNodeOrigin,
    receiver: BoundExpressionId,
    selector: Option<BoundMemberSelector>,
    ty: Option<TypeId>,
    generic_argument_list: Option<bray_declarations::SyntaxAnchor>,
    is_recovered: bool,
    name_access: bray_symbols::NameAccess,
}

impl BoundMemberAccessExpression {
    /// Creates a receiver member selection.
    pub const fn new(
        origin: BoundNodeOrigin,
        receiver: BoundExpressionId,
        selector: Option<BoundMemberSelector>,
        ty: Option<TypeId>,
        is_recovered: bool,
        name_access: bray_symbols::NameAccess,
    ) -> Self {
        Self {
            origin,
            receiver,
            selector,
            ty,
            generic_argument_list: None,
            is_recovered,
            name_access,
        }
    }

    /// Retains the generic arguments that are written after a member path that isn't called.
    ///
    /// The path then reports its name through the argument list.
    pub(crate) fn set_generic_argument_list(&mut self, syntax: bray_declarations::SyntaxAnchor) {
        self.origin = origin_through(self.origin, syntax);
        self.generic_argument_list = Some(syntax);
    }

    /// Returns the generic arguments that are written after a member path that isn't called.
    pub const fn generic_argument_list(&self) -> Option<bray_declarations::SyntaxAnchor> {
        self.generic_argument_list
    }

    /// Returns the lexical accessibility retained for this reference or selection.
    pub const fn name_access(&self) -> bray_symbols::NameAccess {
        self.name_access
    }

    /// Returns the source or synthesized origin.
    pub const fn origin(&self) -> BoundNodeOrigin {
        self.origin
    }

    /// Returns the selected receiver.
    pub const fn receiver(&self) -> BoundExpressionId {
        self.receiver
    }

    /// Returns the requested source member selector.
    pub const fn selector(&self) -> Option<&BoundMemberSelector> {
        self.selector.as_ref()
    }

    /// Returns the resolved type when available.
    pub const fn ty(&self) -> Option<TypeId> {
        self.ty
    }

    /// Returns whether recovery contributed to this selection.
    pub const fn is_recovered(&self) -> bool {
        self.is_recovered
    }

    pub(crate) fn operands(&self) -> &[BoundExpressionId] {
        std::slice::from_ref(&self.receiver)
    }
}

/// A trait-qualified member selection preserving its trait application.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BoundTraitQualifiedMemberExpression {
    origin: BoundNodeOrigin,
    receiver: BoundExpressionId,
    trait_reference: BoundExpressionId,
    selector: Option<BoundMemberSelector>,
    ty: Option<TypeId>,
    generic_argument_list: Option<bray_declarations::SyntaxAnchor>,
    is_recovered: bool,
    name_access: bray_symbols::NameAccess,
}

impl BoundTraitQualifiedMemberExpression {
    /// Creates a trait-qualified receiver member selection.
    pub const fn new(
        origin: BoundNodeOrigin,
        receiver: BoundExpressionId,
        trait_reference: BoundExpressionId,
        selector: Option<BoundMemberSelector>,
        ty: Option<TypeId>,
        is_recovered: bool,
        name_access: bray_symbols::NameAccess,
    ) -> Self {
        Self {
            origin,
            receiver,
            trait_reference,
            selector,
            ty,
            generic_argument_list: None,
            is_recovered,
            name_access,
        }
    }

    /// Retains the generic arguments that are written after a member path that isn't called.
    ///
    /// The path then reports its name through the argument list.
    pub(crate) fn set_generic_argument_list(&mut self, syntax: bray_declarations::SyntaxAnchor) {
        self.origin = origin_through(self.origin, syntax);
        self.generic_argument_list = Some(syntax);
    }

    /// Returns the generic arguments that are written after a member path that isn't called.
    pub const fn generic_argument_list(&self) -> Option<bray_declarations::SyntaxAnchor> {
        self.generic_argument_list
    }

    /// Returns the lexical accessibility retained for this reference or selection.
    pub const fn name_access(&self) -> bray_symbols::NameAccess {
        self.name_access
    }

    /// Returns the source or synthesized origin.
    pub const fn origin(&self) -> BoundNodeOrigin {
        self.origin
    }

    /// Returns the selected receiver.
    pub const fn receiver(&self) -> BoundExpressionId {
        self.receiver
    }

    /// Returns the bound name identifying the trait and its generic arguments.
    pub const fn trait_reference(&self) -> BoundExpressionId {
        self.trait_reference
    }

    /// Returns the requested source member selector.
    pub const fn selector(&self) -> Option<&BoundMemberSelector> {
        self.selector.as_ref()
    }

    /// Returns the resolved type when available.
    pub const fn ty(&self) -> Option<TypeId> {
        self.ty
    }

    /// Returns whether recovery contributed to this selection.
    pub const fn is_recovered(&self) -> bool {
        self.is_recovered
    }

    pub(crate) fn operands(&self) -> &[BoundExpressionId] {
        std::slice::from_ref(&self.receiver)
    }
}
