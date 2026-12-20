use std::sync::Arc;

use bray_base::shared_slice;

use crate::{
    CallableConstness, CallableExecution, CallableParameterSymbolId, ReceiverParameterSymbolId, SemanticIds,
    SemanticValue, SemanticValueStore, StructFieldSymbolId, SymbolIds, SymbolOrdinal, TypeData, TypeExpressionTemplate,
    TypeId,
};

/// The ownership and mutation authority carried by an implicit receiver.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum ReceiverMode {
    /// Shared observation without mutation or consumption.
    #[semantic(tag = 1)]
    Shared,
    /// Exclusive mutation without consumption.
    #[semantic(tag = 2)]
    Mutable,
    /// Consumption without mutable local authority.
    #[semantic(tag = 3)]
    Consuming,
    /// Consumption with mutable local authority.
    #[semantic(tag = 4)]
    ConsumingMutable,
}

impl ReceiverMode {
    /// Returns the value passed for a receiver, including its borrow mode.
    pub fn input_type(
        self,
        values: &SemanticValueStore,
        target: TypeId,
    ) -> Result<TypeId, crate::SemanticValueStoreError> {
        let kind = match self {
            Self::Shared => crate::BorrowKind::Shared,
            Self::Mutable => crate::BorrowKind::Mutable,
            Self::Consuming | Self::ConsumingMutable => return Ok(target),
        };

        values.intern_type(TypeData::Borrow { kind, target })
    }
}

/// One callable parameter and its checked declared type in signature order.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CallableParameterSignature {
    parameter: CallableParameterSymbolId,
    ty: TypeId,
}

impl CallableParameterSignature {
    /// Creates one checked callable parameter signature entry.
    pub const fn new(parameter: CallableParameterSymbolId, ty: TypeId) -> Self {
        Self { parameter, ty }
    }

    /// Returns the exact parameter symbol.
    pub const fn parameter(self) -> CallableParameterSymbolId {
        self.parameter
    }

    /// Returns the checked declared parameter type.
    pub const fn ty(self) -> TypeId {
        self.ty
    }
}

/// An implicit receiver parameter and its checked declared type.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct ReceiverParameterSignature<I: SemanticIds = SymbolIds> {
    parameter: I::Symbol<ReceiverParameterSymbolId>,
    ty: I::Ty,
    mode: ReceiverMode,
}

impl Copy for ReceiverParameterSignature {}

impl<I: SemanticIds> ReceiverParameterSignature<I> {
    /// Creates one checked receiver signature entry.
    pub const fn new(parameter: I::Symbol<ReceiverParameterSymbolId>, ty: I::Ty, mode: ReceiverMode) -> Self {
        Self { parameter, ty, mode }
    }

    /// Returns the exact receiver parameter symbol.
    pub fn parameter(&self) -> I::Symbol<ReceiverParameterSymbolId> {
        self.parameter.clone()
    }

    /// Returns the checked declared receiver type.
    pub const fn ty(&self) -> I::Ty {
        self.ty
    }

    /// Returns the receiver's ownership and mutation mode.
    pub const fn mode(&self) -> ReceiverMode {
        self.mode
    }
}

/// The invocation mechanism selected independently of a callable's native address ABI.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CallableInvocation {
    /// Invoke a Bray body through its explicit panic and cancellation outcome.
    #[semantic(tag = 1)]
    Bray,
    /// Invoke a native ABI entry without a hidden Bray outcome parameter.
    #[semantic(tag = 2)]
    Native,
}

impl CallableInvocation {
    /// Selects the mechanism used by a callable value with this ABI.
    pub const fn for_abi(abi: crate::CallableAbi) -> Self {
        match abi {
            crate::CallableAbi::Bray => Self::Bray,
            crate::CallableAbi::C | crate::CallableAbi::System => Self::Native,
        }
    }
}

/// The immutable checked declaration signature of one callable symbol.
///
/// The canonical callable type carries caller-visible type identity. The entries retained here
/// preserve the exact declaration parameter identities needed by binding and diagnostics.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CallableSignature {
    invocation: CallableInvocation,
    callable_type: TypeId,
    receiver: Option<ReceiverParameterSignature>,
    parameters: Arc<[CallableParameterSignature]>,
    result: TypeId,
}

/// The storage that an entry of a `borrows(...)` or `writes(...)` clause starts from.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum AccessPathRoot {
    /// `self`.
    #[semantic(tag = 1)]
    Receiver,
    /// The parameter at this position of the declaration.
    #[semantic(tag = 2)]
    Parameter(SymbolOrdinal),
    /// `external`, the storage outside the program.
    #[semantic(tag = 3)]
    External,
}

/// A step of an access path in a `borrows(...)` or `writes(...)` entry, after its root.
///
/// A field step selects on the target of a borrow, as in an expression.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum AccessPathStep<I: SemanticIds = SymbolIds> {
    /// A field of a struct.
    #[semantic(tag = 1)]
    Field(I::Symbol<StructFieldSymbolId>),
    /// An element of a tuple.
    #[semantic(tag = 2)]
    TupleElement(SymbolOrdinal),
    /// `.*`, the target of a borrow, a box or a raw pointer.
    #[semantic(tag = 3)]
    Target,
    /// `[i]`, one element of an array, a slice or a raw pointer. The step doesn't keep which one.
    #[semantic(tag = 4)]
    Element,
    /// `[a..b]`, a range of elements of an array, a slice or a raw pointer. The step doesn't keep which one.
    #[semantic(tag = 5)]
    Range,
}

/// An entry of a `borrows(...)` or `writes(...)` clause: a root and the steps after it.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct AccessPath<I: SemanticIds = SymbolIds> {
    root: AccessPathRoot,
    steps: Arc<[AccessPathStep<I>]>,
    /// The kind of an entry of a `borrows(...)` clause written as a borrow of the path, such as `&item.name`.
    borrow: Option<crate::BorrowKind>,
}

impl<I: SemanticIds> AccessPath<I> {
    /// Creates a path from its root and the steps after it.
    pub fn new(root: AccessPathRoot, steps: impl IntoIterator<Item = AccessPathStep<I>>) -> Self {
        Self { root, steps: shared_slice(steps), borrow: None }
    }

    /// Returns the entry that borrows this path with a borrow of the given kind.
    #[must_use]
    pub fn borrowed(mut self, kind: crate::BorrowKind) -> Self {
        self.borrow = Some(kind);

        self
    }

    /// Returns the kind of the borrow that the entry writes, or none for an entry that names the value of the path.
    pub const fn borrow(&self) -> Option<crate::BorrowKind> {
        self.borrow
    }

    /// Returns the storage that the path starts from.
    pub const fn root(&self) -> AccessPathRoot {
        self.root
    }

    /// Returns the steps of the path after its root, in order.
    pub fn steps(&self) -> &[AccessPathStep<I>] {
        &self.steps
    }

    /// Whether what another entry names lies within what this one names. An element or a range covers every element or
    /// range of the same storage, because the steps don't keep which one they select.
    pub fn covers(&self, other: &Self) -> bool {
        self.root == other.root && Self::covers_kind(self.borrow, other.borrow) && other.steps.starts_with(&self.steps)
    }

    /// Whether an entry of the kind `kind` covers one of the kind `other` within its path. A borrow covers the borrows
    /// held in the storage that it reaches, and a mutable borrow covers a shared one. A value covers only values.
    pub const fn covers_kind(kind: Option<crate::BorrowKind>, other: Option<crate::BorrowKind>) -> bool {
        matches!(
            (kind, other),
            (Some(crate::BorrowKind::Mutable), _)
                | (Some(crate::BorrowKind::Shared), None | Some(crate::BorrowKind::Shared))
                | (None, None)
        )
    }
}

/// An `isolated(storage = ..., from = ...)` postcondition of a declaration. After a call, nothing that `from` reaches
/// holds an indirection whose target lies in the storage that `storage` names.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct Isolation<I: SemanticIds = SymbolIds> {
    storage: AccessPath<I>,
    from: AccessPath<I>,
}

impl<I: SemanticIds> Isolation<I> {
    /// Creates the postcondition from the storage that nothing points into and the path that it is isolated from.
    pub const fn new(storage: AccessPath<I>, from: AccessPath<I>) -> Self {
        Self { storage, from }
    }

    /// Returns the storage that nothing points into.
    pub const fn storage(&self) -> &AccessPath<I> {
        &self.storage
    }

    /// Returns the path, or `external`, that the storage is isolated from.
    pub const fn from(&self) -> &AccessPath<I> {
        &self.from
    }
}

/// The immutable declaration signature template of one callable symbol.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
#[semantic(family = Declaration)]
pub struct CallableSignatureTemplate<I: SemanticIds = SymbolIds> {
    invocation: CallableInvocation,
    callable_type: I::DeclaredType,
    receiver: Option<ReceiverParameterSignature<I>>,
    parameters: Arc<[I::Symbol<CallableParameterSymbolId>]>,
    result: I::DeclaredType,
    borrows: Option<Arc<[AccessPath<I>]>>,
    writes: Option<Arc<[AccessPath<I>]>>,
    isolated: Arc<[Isolation<I>]>,
    has_body: bool,
}

/// A canonical callable signature template could not expose its parameter type templates.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CallableSignatureTemplateError {
    /// The signature's canonical type is not callable.
    InvalidCallableType,
    /// The callable type and declaration parameter identities have different lengths.
    ParameterCountMismatch,
    /// The requested ordinal does not identify the exact declaration parameter.
    ParameterIdentityMismatch,
}

impl<I: SemanticIds> CallableSignatureTemplate<I> {
    /// Retains the declaration's selected body or native invocation mechanism.
    pub const fn with_invocation(mut self, invocation: CallableInvocation) -> Self {
        self.invocation = invocation;

        self
    }

    /// Returns the selected mechanism for a direct call to this declaration.
    pub const fn invocation(&self) -> CallableInvocation {
        self.invocation
    }

    /// Creates a callable signature template in declaration order.
    pub fn new(
        callable_type: I::DeclaredType,
        receiver: Option<ReceiverParameterSignature<I>>,
        parameters: impl IntoIterator<Item = I::Symbol<CallableParameterSymbolId>>,
        result: I::DeclaredType,
    ) -> Self {
        Self {
            invocation: CallableInvocation::Bray,
            callable_type,
            receiver,
            parameters: shared_slice(parameters),
            result,
            borrows: None,
            writes: None,
            isolated: Arc::from([]),
            has_body: false,
        }
    }

    /// Returns a signature with its declaration-body presence set.
    pub fn with_body(mut self, has_body: bool) -> Self {
        self.has_body = has_body;

        self
    }

    /// Returns a signature with the storage that its `borrows(...)` clause names, or none when it has no clause.
    pub fn with_borrows(mut self, borrows: Option<Arc<[AccessPath<I>]>>) -> Self {
        self.borrows = borrows;

        self
    }

    /// Returns the storage that the `borrows(...)` clause names. Without a clause, the result type decides which borrows
    /// a result can keep.
    pub fn borrows(&self) -> Option<&[AccessPath<I>]> {
        self.borrows.as_deref()
    }

    /// Returns a signature with the storage that its `writes(...)` clause names, or none when it has no clause.
    pub fn with_writes(mut self, writes: Option<Arc<[AccessPath<I>]>>) -> Self {
        self.writes = writes;

        self
    }

    /// Returns the storage that the `writes(...)` clause names. Without a clause, a call can change anything, unless the
    /// declaration is `const`.
    pub fn writes(&self) -> Option<&[AccessPath<I>]> {
        self.writes.as_deref()
    }

    /// Returns a signature with the `isolated(...)` postconditions of its unconditional `ensures(...)` clauses.
    pub fn with_isolated(mut self, isolated: impl IntoIterator<Item = Isolation<I>>) -> Self {
        self.isolated = shared_slice(isolated);

        self
    }

    /// Returns the `isolated(...)` postconditions of the unconditional `ensures(...)` clauses.
    pub fn isolated(&self) -> &[Isolation<I>] {
        &self.isolated
    }

    /// Returns the complete callable type template.
    pub const fn callable_type(&self) -> &I::DeclaredType {
        &self.callable_type
    }

    /// Returns the implicit receiver when this callable has one.
    pub fn receiver(&self) -> Option<ReceiverParameterSignature<I>> {
        self.receiver.clone()
    }

    /// Returns ordinary parameters in declaration order.
    pub fn parameters(&self) -> &[I::Symbol<CallableParameterSymbolId>] {
        &self.parameters
    }

    /// Returns the declared result type template.
    pub const fn result(&self) -> &I::DeclaredType {
        &self.result
    }

    /// Returns whether the declaration supplies an executable body.
    pub const fn has_body(&self) -> bool {
        self.has_body
    }
}

impl CallableSignatureTemplate {
    /// Returns whether calls through this signature are allowed in constant contexts.
    pub fn constness(
        &self,
        semantic_values: &SemanticValueStore,
    ) -> Result<CallableConstness, CallableSignatureTemplateError> {
        match self.callable_type() {
            TypeExpressionTemplate::Callable(callable) => Ok(callable.constness()),
            TypeExpressionTemplate::Resolved(ty) => {
                let data = semantic_values.type_data(*ty);

                let TypeData::Callable(callable) = data else {
                    return Err(CallableSignatureTemplateError::InvalidCallableType);
                };

                Ok(callable.constness())
            }
            _ => Err(CallableSignatureTemplateError::InvalidCallableType),
        }
    }

    /// Returns the callable execution mode carried by this signature.
    pub fn execution(
        &self,
        semantic_values: &SemanticValueStore,
    ) -> Result<CallableExecution, CallableSignatureTemplateError> {
        match self.callable_type() {
            TypeExpressionTemplate::Callable(callable) => Ok(callable.execution()),
            TypeExpressionTemplate::Resolved(ty) => {
                let data = semantic_values.type_data(*ty);

                let TypeData::Callable(callable) = data else {
                    return Err(CallableSignatureTemplateError::InvalidCallableType);
                };

                Ok(callable.execution())
            }
            _ => Err(CallableSignatureTemplateError::InvalidCallableType),
        }
    }

    /// Returns parameter type templates in declaration parameter order.
    pub fn parameter_type_templates(
        &self,
        semantic_values: &SemanticValueStore,
    ) -> Result<Vec<TypeExpressionTemplate>, CallableSignatureTemplateError> {
        // Callers own the returned templates. Recursive template storage remains Arc-shared.
        let types = match self.callable_type() {
            TypeExpressionTemplate::Callable(callable) => callable
                .parameters()
                .iter()
                .map(|parameter| parameter.ty().clone())
                .collect::<Vec<_>>(),
            TypeExpressionTemplate::Resolved(ty) => {
                let data = semantic_values.type_data(*ty);

                let TypeData::Callable(callable) = data else {
                    return Err(CallableSignatureTemplateError::InvalidCallableType);
                };

                callable
                    .parameters()
                    .iter()
                    .map(|parameter| TypeExpressionTemplate::Resolved(parameter.ty()))
                    .collect()
            }
            _ => return Err(CallableSignatureTemplateError::InvalidCallableType),
        };

        if types.len() != self.parameters().len() {
            return Err(CallableSignatureTemplateError::ParameterCountMismatch);
        }

        Ok(types)
    }

    /// Returns caller-visible parameter names in declaration order.
    pub fn parameter_names(
        &self,
        semantic_values: &SemanticValueStore,
    ) -> Result<Vec<crate::CallableParameterName>, CallableSignatureTemplateError> {
        // Callers own the returned names. Canonical spellings remain Arc-shared.
        let names = match self.callable_type() {
            TypeExpressionTemplate::Callable(callable) => callable
                .parameters()
                .iter()
                .map(|parameter| parameter.name().clone())
                .collect::<Vec<_>>(),
            TypeExpressionTemplate::Resolved(ty) => {
                let data = semantic_values.type_data(*ty);

                let TypeData::Callable(callable) = data else {
                    return Err(CallableSignatureTemplateError::InvalidCallableType);
                };

                callable.parameters().iter().map(|parameter| parameter.name().clone()).collect()
            }
            _ => return Err(CallableSignatureTemplateError::InvalidCallableType),
        };

        if names.len() != self.parameters().len() {
            return Err(CallableSignatureTemplateError::ParameterCountMismatch);
        }

        Ok(names)
    }

    /// Returns one parameter's type template by exact declaration identity and ordinal.
    pub fn parameter_type_template(
        &self,
        parameter: CallableParameterSymbolId,
        ordinal: u32,
        semantic_values: &SemanticValueStore,
    ) -> Result<TypeExpressionTemplate, CallableSignatureTemplateError> {
        let ordinal =
            usize::try_from(ordinal).map_err(|_| CallableSignatureTemplateError::ParameterIdentityMismatch)?;

        if self.parameters().get(ordinal).copied() != Some(parameter) {
            return Err(CallableSignatureTemplateError::ParameterIdentityMismatch);
        }

        // The caller needs an independent template. Recursive template storage remains Arc-shared.
        match self.callable_type() {
            TypeExpressionTemplate::Callable(callable) => {
                if callable.parameters().len() != self.parameters().len() {
                    return Err(CallableSignatureTemplateError::ParameterCountMismatch);
                }

                callable
                    .parameters()
                    .get(ordinal)
                    .map(|parameter| parameter.ty().clone())
                    .ok_or(CallableSignatureTemplateError::ParameterIdentityMismatch)
            }
            TypeExpressionTemplate::Resolved(ty) => {
                let data = semantic_values.type_data(*ty);

                let TypeData::Callable(callable) = data else {
                    return Err(CallableSignatureTemplateError::InvalidCallableType);
                };

                if callable.parameters().len() != self.parameters().len() {
                    return Err(CallableSignatureTemplateError::ParameterCountMismatch);
                }

                callable
                    .parameters()
                    .get(ordinal)
                    .map(|parameter| TypeExpressionTemplate::Resolved(parameter.ty()))
                    .ok_or(CallableSignatureTemplateError::ParameterIdentityMismatch)
            }
            _ => Err(CallableSignatureTemplateError::InvalidCallableType),
        }
    }
}

impl CallableSignature {
    /// Returns receiver-first passed types, preserving the receiver's declared access mode.
    pub fn input_types(
        &self,
        values: &crate::SemanticValueStore,
    ) -> Result<Vec<TypeId>, crate::SemanticValueStoreError> {
        let receiver = self
            .receiver
            .map(|receiver| receiver.mode().input_type(values, receiver.ty()))
            .transpose()?;

        Ok(receiver
            .into_iter()
            .chain(self.parameters.iter().map(|parameter| parameter.ty()))
            .collect())
    }

    /// Retains the declaration's selected body or native invocation mechanism.
    pub const fn with_invocation(mut self, invocation: CallableInvocation) -> Self {
        self.invocation = invocation;

        self
    }

    /// Returns the selected mechanism for a direct call to this declaration.
    pub const fn invocation(&self) -> CallableInvocation {
        self.invocation
    }

    /// Creates a checked callable signature in declaration order.
    pub fn new(
        callable_type: TypeId,
        receiver: Option<ReceiverParameterSignature>,
        parameters: impl IntoIterator<Item = CallableParameterSignature>,
        result: TypeId,
    ) -> Self {
        Self {
            invocation: CallableInvocation::Bray,
            callable_type,
            receiver,
            parameters: shared_slice(parameters),
            result,
        }
    }

    /// Retains checked caller predicates and completion facts independently of body-effect queries.
    pub fn with_predicate_contracts(
        mut self,
        values: &SemanticValueStore,
        clauses: &[crate::CallableContractClause],
        substitution: crate::GenericSubstitutionId,
    ) -> Result<Self, crate::SemanticValueStoreError> {
        let data = values.type_data(self.callable_type);

        let TypeData::Callable(callable) = data else {
            panic!("checked callable signature must retain its callable type");
        };

        let mut requirements = Vec::new();
        let mut guarantees = Vec::new();

        for clause in clauses {
            let Some(predicate) = clause.predicate() else {
                continue;
            };

            let condition = predicate
                .condition()
                .map(|condition| values.substitute_constant_term(condition, substitution))
                .transpose()?;

            let predicate = crate::PredicateSemanticSummary::new()
                .with_condition(condition, predicate.domain())
                .with_assertion(predicate.assertion());

            match clause.kind() {
                crate::CallableContractClauseKind::Requires => requirements.push(predicate),
                crate::CallableContractClauseKind::Ensures => guarantees.push(predicate),
                crate::CallableContractClauseKind::Static => {}
            }
        }

        if !requirements.is_empty() || !guarantees.is_empty() {
            let phases = callable.phase_behaviors().clone().with_predicates(requirements, guarantees);

            self.callable_type =
                values.intern_type(TypeData::Callable(callable.clone().with_phase_behaviors(phases)))?;
        }

        Ok(self)
    }

    /// Replaces the promises of body execution. A call that doesn't promise `total` may unwind.
    pub fn with_body_execution_properties(
        mut self,
        values: &SemanticValueStore,
        properties: Vec<crate::ExecutionProperty>,
    ) -> Result<Self, crate::SemanticValueStoreError> {
        let TypeData::Callable(callable) = values.type_data(self.callable_type) else {
            panic!("checked callable signature must retain its callable type");
        };

        let phases = callable.phase_behaviors();

        if phases.body().execution_properties() == properties.as_slice() {
            return Ok(self);
        }

        let total = properties.contains(&crate::ExecutionProperty::Total);

        let phases = phases
            .clone()
            .with_execution_properties(properties)
            .with_invocation_may_unwind(phases.invocation().may_unwind() || !total);

        self.callable_type = values.intern_type(TypeData::Callable(callable.clone().with_phase_behaviors(phases)))?;

        Ok(self)
    }

    /// Retains conditional execution promises on an exposed callable value.
    pub fn with_execution_promises(
        mut self,
        values: &SemanticValueStore,
        promises: &[crate::CallableExecutionPromise],
        substitution: crate::GenericSubstitutionId,
    ) -> Result<Self, crate::SemanticValueStoreError> {
        if promises.is_empty() {
            return Ok(self);
        }

        let data = values.type_data(self.callable_type);

        let TypeData::Callable(callable) = data else {
            panic!("checked callable signature must retain its callable type");
        };

        let promises = promises
            .iter()
            .map(|promise| values.substitute_value(promise, substitution))
            .collect::<Result<Vec<_>, _>>()?;

        let phases = callable.phase_behaviors().clone().with_execution_promises(promises);

        self.callable_type = values.intern_type(TypeData::Callable(callable.clone().with_phase_behaviors(phases)))?;

        Ok(self)
    }

    /// Transforms every type in the signature while preserving declaration identities and modes.
    pub fn try_map_types<E>(self, mut transform: impl FnMut(TypeId) -> Result<TypeId, E>) -> Result<Self, E> {
        let callable_type = transform(self.callable_type)?;

        let receiver = self
            .receiver
            .map(|receiver| {
                transform(receiver.ty())
                    .map(|ty| ReceiverParameterSignature::new(receiver.parameter(), ty, receiver.mode()))
            })
            .transpose()?;

        let parameters = self
            .parameters
            .iter()
            .map(|parameter| {
                transform(parameter.ty()).map(|ty| CallableParameterSignature::new(parameter.parameter(), ty))
            })
            .collect::<Result<Vec<_>, _>>()?;

        let result = transform(self.result)?;

        Ok(Self::new(callable_type, receiver, parameters, result).with_invocation(self.invocation))
    }

    /// Returns the canonical callable type.
    pub const fn callable_type(&self) -> TypeId {
        self.callable_type
    }

    /// Returns the implicit receiver when this callable has one.
    pub const fn receiver(&self) -> Option<ReceiverParameterSignature> {
        self.receiver
    }

    /// Returns ordinary parameters in declaration order.
    pub fn parameters(&self) -> &[CallableParameterSignature] {
        &self.parameters
    }

    /// Returns the checked result type.
    pub const fn result(&self) -> TypeId {
        self.result
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::{
        CallableAbi, CallableConstness, CallableDependencyContracts, CallableParameterData, CallableParameterMode,
        CallableParameterName, CallableParameterSignature, CallableParameterSymbolId, CallableParameterTypeTemplate,
        CallablePosition, CallableSignature, CallableSignatureTemplate, CallableSignatureTemplateError, CallableTrust,
        CallableTypeData, CallableTypeTemplate, DependencyContractTemplateData, ReceiverMode,
        ReceiverParameterSignature, ReceiverParameterSymbolId, SemanticValueStore, SymbolId, TypeData,
        TypeExpressionTemplate,
    };

    #[test]
    fn callable_signatures_preserve_parameter_order_and_identity() {
        let first = CallableParameterSymbolId::from_symbol_id(SymbolId::new(2));
        let second = CallableParameterSymbolId::from_symbol_id(SymbolId::new(3));

        let Ok(store) = SemanticValueStore::try_new() else {
            panic!("semantic value store identity must be available");
        };

        let Ok(ty) = store.intern_type(TypeData::Error) else {
            panic!("error type must be valid");
        };

        let signature = CallableSignature::new(
            ty,
            None,
            [
                CallableParameterSignature::new(first, ty),
                CallableParameterSignature::new(second, ty),
            ],
            ty,
        );

        assert_eq!(
            signature.parameters(),
            &[
                CallableParameterSignature::new(first, ty),
                CallableParameterSignature::new(second, ty),
            ]
        );

        assert_eq!(signature.callable_type(), ty);
        assert_eq!(signature.result(), ty);
    }

    #[test]
    fn callable_signature_type_mapping_preserves_declaration_structure() {
        let receiver = ReceiverParameterSymbolId::from_symbol_id(SymbolId::new(1));
        let parameter = CallableParameterSymbolId::from_symbol_id(SymbolId::new(2));

        let Ok(store) = SemanticValueStore::try_new() else {
            panic!("semantic value store identity must be available");
        };

        let Ok(source) = store.intern_type(TypeData::Error) else {
            panic!("error type must be valid");
        };

        let Ok(mapped) = store.intern_type(TypeData::Tuple(Arc::from([]))) else {
            panic!("empty tuple type must be valid");
        };

        let signature = CallableSignature::new(
            source,
            Some(ReceiverParameterSignature::new(
                receiver,
                source,
                ReceiverMode::ConsumingMutable,
            )),
            [CallableParameterSignature::new(parameter, source)],
            source,
        );

        let transformed = signature
            .try_map_types(|ty| {
                assert_eq!(ty, source);

                Ok::<_, ()>(mapped)
            })
            .unwrap_or_else(|()| panic!("signature type mapping must succeed"));

        assert_eq!(transformed.callable_type(), mapped);
        assert_eq!(transformed.result(), mapped);

        assert_eq!(
            transformed.receiver(),
            Some(ReceiverParameterSignature::new(
                receiver,
                mapped,
                ReceiverMode::ConsumingMutable,
            ))
        );

        assert_eq!(transformed.parameters(), &[CallableParameterSignature::new(parameter, mapped)]);
    }

    #[test]
    fn callable_signature_templates_expose_canonical_parameter_types() {
        let Ok(store) = SemanticValueStore::try_new() else {
            panic!("semantic value store identity must be available");
        };

        let Ok(ty) = store.intern_type(TypeData::Error) else {
            panic!("error type must be valid");
        };

        let Ok(dependency) = store.intern_dependency_contract_template(DependencyContractTemplateData::new([])) else {
            panic!("empty dependency contract must be valid");
        };

        let Some(name) = CallableParameterName::try_new("value") else {
            panic!("test parameter name must be valid");
        };

        let callable = CallableTypeData::new(
            [CallableParameterData::new(
                name,
                CallablePosition::NamedOnly,
                CallableParameterMode::Immutable,
                ty,
            )],
            ty,
            CallableConstness::Runtime,
            CallableTrust::Safe,
            CallableAbi::Bray,
            CallableDependencyContracts::synchronous(dependency),
        );

        let Ok(callable) = store.intern_type(TypeData::Callable(callable)) else {
            panic!("callable type must be valid");
        };

        let parameter = CallableParameterSymbolId::from_symbol_id(SymbolId::new(2));

        let signature = CallableSignatureTemplate::new(
            TypeExpressionTemplate::Resolved(callable),
            None,
            [parameter],
            TypeExpressionTemplate::Resolved(ty),
        );

        assert_eq!(
            signature.parameter_type_templates(&store),
            Ok(vec![TypeExpressionTemplate::Resolved(ty)])
        );

        assert_eq!(
            signature.parameter_type_template(parameter, 0, &store),
            Ok(TypeExpressionTemplate::Resolved(ty))
        );
    }

    #[test]
    fn callable_signature_templates_expose_one_exact_unresolved_parameter_type() {
        let Ok(store) = SemanticValueStore::try_new() else {
            panic!("semantic value store identity must be available");
        };

        let Ok(ty) = store.intern_type(TypeData::Error) else {
            panic!("error type must be valid");
        };

        let Ok(dependency) = store.intern_dependency_contract_template(DependencyContractTemplateData::new([])) else {
            panic!("empty dependency contract must be valid");
        };

        let Some(first_name) = CallableParameterName::try_new("first") else {
            panic!("test parameter name must be valid");
        };

        let Some(second_name) = CallableParameterName::try_new("second") else {
            panic!("test parameter name must be valid");
        };

        let first = CallableParameterSymbolId::from_symbol_id(SymbolId::new(2));
        let second = CallableParameterSymbolId::from_symbol_id(SymbolId::new(3));
        let first_type = TypeExpressionTemplate::Resolved(ty);
        let second_type = TypeExpressionTemplate::Slice(Arc::new(first_type.clone()));

        let callable = CallableTypeTemplate::new(
            [
                CallableParameterTypeTemplate::new(
                    first_name,
                    CallablePosition::NamedOnly,
                    CallableParameterMode::Immutable,
                    first_type,
                ),
                CallableParameterTypeTemplate::new(
                    second_name,
                    CallablePosition::NamedOnly,
                    CallableParameterMode::Immutable,
                    second_type.clone(),
                ),
            ],
            TypeExpressionTemplate::Resolved(ty),
            CallableConstness::Runtime,
            CallableTrust::Safe,
            CallableAbi::Bray,
            CallableDependencyContracts::synchronous(dependency),
        );

        let signature = CallableSignatureTemplate::new(
            TypeExpressionTemplate::Callable(callable),
            None,
            [first, second],
            TypeExpressionTemplate::Resolved(ty),
        );

        assert_eq!(signature.parameter_type_template(second, 1, &store), Ok(second_type));

        assert_eq!(
            signature.parameter_type_template(first, 1, &store),
            Err(CallableSignatureTemplateError::ParameterIdentityMismatch)
        );
    }
}
