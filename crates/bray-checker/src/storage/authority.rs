use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    AnyBoundNodeId, BoundBlockItem, BoundExpression, BoundExpressionId, BoundPatternId, BoundStructuredExpressionKind,
    BoundUnitKind, BoundUnitRoot, CheckedExpressionSemantics, SelectedOperation, SemanticSelection, StorageAccessId,
    StorageAccessPlan, StorageAccessPurpose, StorageAccessRoot, StorageBinding, StorageBindingTarget, StorageIdentity,
    StorageIdentityId, StoragePlan, StorageProjection,
};
use bray_diagnostics::{DiagnosticBag, DiagnosticKind, DiagnosticNote, DiagnosticNoteKind};
use bray_symbols::{
    AnySymbolId, BorrowKind, CallableParameterMode, CallableSignatureQuery, LocalBindingSymbolId, ReceiverMode,
    SymbolQueryRequest, TypeData, TypeExpressionTemplate,
};

use crate::typing::expression::{is_sequence, pattern_binding_reference};
use crate::typing::representation::is_unsized;
use crate::{CheckerQueryResult, CheckerRequestContext, CheckerSemanticQueryProvider, CheckerUnitView};

/// Reports each access that changes or moves storage without the right to do so.
///
/// That right doesn't depend on control flow. It follows from the declarations of the binding and the fields on the
/// access path, and from the borrows that the path crosses. A binding that a pattern found in other storage needs `mut`
/// like every other one, and the storage has to be changeable as well.
pub(super) fn check_access_authority<C>(
    request: CheckerUnitView<'_, C>,
    expressions: &CheckedExpressionSemantics,
    storage: &StoragePlan,
) -> CheckerQueryResult<DiagnosticBag, C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    let mut authority = AccessAuthority {
        request,
        expressions,
        storage,
        bindings: pattern_bindings(request),
        mutable_inputs: None,
        mutable_fields: BTreeMap::new(),
    };

    let mut reported = BTreeSet::new();
    let mut diagnostics = DiagnosticBag::new();

    for plan in storage.access_plans().iter().copied() {
        let Some(kind) = authority.missing_authority(plan)? else {
            continue;
        };

        if !reported.insert((kind, plan.access())) {
            continue;
        }

        let purpose = storage.effective_purpose(plan);
        let diagnostic = super::diagnostic::storage_access_diagnostic(request, storage, kind, plan.access(), purpose)?;

        diagnostics.add(match kind {
            DiagnosticKind::CheckingMissingMutationAuthority => {
                diagnostic.with_note(DiagnosticNote::new(authority.mutation_hint(plan)))
            }
            _ => diagnostic,
        });
    }

    Ok(diagnostics)
}

/// Returns the storage that a planned borrow reaches. A borrow that reuses the capability of an input still reaches the
/// field or element that the plan names.
pub(crate) fn borrowed_access(storage: &StoragePlan, plan: StorageAccessPlan) -> Option<StorageAccessId> {
    let borrow = storage.borrow_capability(storage.borrow_for_plan(plan)?)?;

    Some(if borrow.occurrence() == Some(plan.occurrence()) {
        borrow.access()
    } else {
        plan.access()
    })
}

/// Returns whether an access takes the value of a place that it reaches through a borrow, a box, a field or an element.
pub fn takes_place_value(storage: &StoragePlan, plan: StorageAccessPlan) -> bool {
    let access = plan.access();

    let takes_value = matches!(
        storage.effective_purpose(plan),
        StorageAccessPurpose::Move | StorageAccessPurpose::Copy
    );

    takes_value
        && (path_borrow(storage, access).is_some()
            || storage
                .resolved_projections(access)
                .is_some_and(|projections| !projections.is_empty()))
}

/// Returns the parts of the matched value that a path starts at when it starts at a binding of several alternatives.
fn alternative_accesses(storage: &StoragePlan, access: StorageAccessId) -> &[StorageAccessId] {
    let root = storage.root_identity(access).and_then(|root| storage.identity(root));

    let Some(StorageIdentity::Alternative { alternative, .. }) = root else {
        return &[];
    };

    storage
        .alternative(alternative)
        .expect("a pattern with alternatives keeps the storage of each")
        .accesses()
}

/// Returns the access that the borrows on a path give, or `None` when the path crosses no borrow. One shared
/// borrow on the path makes the whole path shared. A path from a binding of several alternatives is shared as soon as one
/// of them is.
fn path_borrow(storage: &StoragePlan, access: StorageAccessId) -> Option<BorrowKind> {
    let is_shared = alternative_accesses(storage, access)
        .iter()
        .any(|alternative| path_borrow(storage, *alternative) == Some(BorrowKind::Shared));

    if is_shared {
        return Some(BorrowKind::Shared);
    }

    let record = storage.access(access)?;

    let read = storage.reference_route(access).and_then(|(_, route)| route.borrow_authority());

    let Some(mut capability) = record.root().borrow_capability() else {
        let StorageAccessRoot::Storage(_) = record.root() else {
            return None;
        };

        return read;
    };

    // The route also reads the borrows stored in what the capability reaches.
    if read == Some(BorrowKind::Shared) {
        return read;
    }

    loop {
        let borrow = storage
            .borrow_capability(capability)
            .expect("a borrowed access has a checked capability");

        if borrow.kind() == BorrowKind::Shared {
            return Some(BorrowKind::Shared);
        }

        let Some(parent) = borrow.parent() else {
            return Some(BorrowKind::Mutable);
        };

        capability = parent;
    }
}

/// What a pattern says about a binding that it introduces.
struct PatternBinding {
    pattern: BoundPatternId,
    is_mutable: bool,
}

struct AccessAuthority<'view, C>
where
    C: CheckerRequestContext + ?Sized,
{
    request: CheckerUnitView<'view, C>,
    expressions: &'view CheckedExpressionSemantics,
    storage: &'view StoragePlan,
    bindings: BTreeMap<LocalBindingSymbolId, PatternBinding>,
    /// The inputs that the callable declares as mutable, read from its signature when an access first needs them.
    mutable_inputs: Option<BTreeSet<StorageIdentityId>>,
    mutable_fields: BTreeMap<AnySymbolId, bool>,
}

impl<C> AccessAuthority<'_, C>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    /// Returns whether the accessed value is the initializer of a local binding that writes its type.
    fn initializes_declared_type(&self, plan: StorageAccessPlan) -> bool {
        let Some(expression) = plan.occurrence().expression() else {
            return false;
        };

        self.request
            .unit()
            .tree()
            .blocks()
            .flat_map(|(_, block)| block.items())
            .any(|item| {
                matches!(item, BoundBlockItem::LocalBinding(binding)
                    if binding.initializer() == expression && binding.declared_type().is_some())
            })
    }

    fn missing_authority(
        &mut self,
        plan: StorageAccessPlan,
    ) -> CheckerQueryResult<Option<DiagnosticKind>, C::UpstreamError> {
        let record = self.storage.access(plan.access()).expect("an access plan names its access");

        if record.is_recovered() {
            return Ok(None);
        }

        // A slice or a trait view has no fixed size, so no storage can hold it as a value of its own. The value of a
        // block or a call takes it from an expression inside, which has the error.
        if takes_place_value(self.storage, plan) && is_unsized(self.request.semantic_values(), record.reached_type()) {
            // The declared type of a binding is the mistake if it asks for such a value, and has its own error.
            return Ok((!self.initializes_declared_type(plan)).then_some(DiagnosticKind::CheckingUnsizedValue));
        }

        // A raw place gets its authority from the trusted requirements of the access, not from the pointer's storage.
        if self
            .storage
            .resolved_projections(plan.access())
            .is_some_and(|projections| projections.iter().any(|projection| projection.is_raw_place()))
        {
            return Ok(None);
        }

        let changed = match self.storage.effective_purpose(plan) {
            StorageAccessPurpose::Move => {
                // Moving a borrow takes the borrow value alone, and leaves the storage that it reaches. A shared borrow
                // can be copied as well, so it can leave storage that the program only shares.
                let allowed = match (self.moved_borrow(plan.access()), path_borrow(self.storage, plan.access())) {
                    (Some(BorrowKind::Shared), _) => true,
                    (Some(BorrowKind::Mutable), path) => path != Some(BorrowKind::Shared),
                    (None, path) => path.is_none() && self.owns_root(plan.access()),
                };

                return Ok((!allowed).then_some(DiagnosticKind::CheckingMissingStorageOwnership));
            }
            StorageAccessPurpose::Write | StorageAccessPurpose::Assignment => Some(plan.access()),
            StorageAccessPurpose::Borrow(BorrowKind::Mutable) => {
                let operand = borrowed_access(self.storage, plan);

                if let Some(operand) = operand
                    && let Some(reborrowed) = self.reborrowed(plan, operand)
                {
                    let allowed = reborrowed == BorrowKind::Mutable
                        && path_borrow(self.storage, operand) != Some(BorrowKind::Shared);

                    return Ok((!allowed).then_some(DiagnosticKind::CheckingMissingMutationAuthority));
                }

                operand
            }
            StorageAccessPurpose::Read
            | StorageAccessPurpose::Initialize
            | StorageAccessPurpose::Copy
            | StorageAccessPurpose::Borrow(BorrowKind::Shared)
            | StorageAccessPurpose::ValueTransfer
            | StorageAccessPurpose::Member
            | StorageAccessPurpose::Index
            | StorageAccessPurpose::Slice
            | StorageAccessPurpose::Projection => None,
        };

        let Some(changed) = changed else {
            return Ok(None);
        };

        let allowed = !self.changes_unnamed_value(plan)
            && self.bindings_allow_mutation(plan)
            && self.storage_allows_mutation(changed)?;

        Ok((!allowed).then_some(DiagnosticKind::CheckingMissingMutationAuthority))
    }

    /// Returns the kind of the borrow that `operand` stores when the planned borrow reaches through it, or `None` when
    /// the plan borrows the operand itself.
    fn reborrowed(&self, plan: StorageAccessPlan, operand: StorageAccessId) -> Option<BorrowKind> {
        let values = self.request.semantic_values();
        let expression = plan.occurrence().expression();

        let reached = if let Some(SemanticSelection::Operation(SelectedOperation::TraitView(view))) =
            expression.and_then(|expression| self.expressions.selections().expression(expression))
        {
            view.requirement.subject()
        } else {
            let TypeData::Borrow { target, .. } = values.type_data(self.storage.access(plan.access())?.reached_type())
            else {
                return None;
            };

            *target
        };

        match values.type_data(self.storage.access(operand)?.reached_type()) {
            TypeData::Borrow { kind, target } if *target == reached => Some(*kind),
            _ => None,
        }
    }

    /// Returns the kind of the borrow that a move takes, or `None` when the value isn't a borrow.
    fn moved_borrow(&self, access: StorageAccessId) -> Option<BorrowKind> {
        let record = self.storage.access(access).expect("a checked access keeps its record");

        match self.request.semantic_values().type_data(record.reached_type()) {
            TypeData::Borrow { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    fn owns_root(&self, access: StorageAccessId) -> bool {
        let root = self.storage.root_identity(access).and_then(|root| self.storage.identity(root));

        // The part that a binding of several alternatives observes is only known at run time, so nothing could record that
        // the part is gone.
        root.is_none_or(|root| {
            !matches!(root, StorageIdentity::Static(_) | StorageIdentity::Alternative { .. })
                && !root.borrows_input_storage(self.request.unit().key().kind())
        })
    }

    /// Whether an assignment changes a temporary without a name. Nothing can read its new value.
    fn changes_unnamed_value(&self, plan: StorageAccessPlan) -> bool {
        self.storage.effective_purpose(plan) == StorageAccessPurpose::Write
            && self.is_temporary(plan.access())
            && self.changed_binding(plan.expression()).is_none()
    }

    /// Returns the hint that says how to make a change valid.
    fn mutation_hint(&self, plan: StorageAccessPlan) -> DiagnosticNoteKind {
        if self.changes_unnamed_value(plan) {
            return DiagnosticNoteKind::AssignToNamedStorage;
        }

        let record = self.storage.access(plan.access()).expect("an access plan names its access");

        // Replacing a whole binding that holds a `&mut` borrow usually means to change what it borrows.
        let replaces_borrow = matches!(
            self.storage.effective_purpose(plan),
            StorageAccessPurpose::Write | StorageAccessPurpose::Assignment
        ) && record.projections().is_empty()
            && matches!(
                self.request.semantic_values().type_data(record.reached_type()),
                TypeData::Borrow { kind: BorrowKind::Mutable, .. }
            );

        if replaces_borrow {
            DiagnosticNoteKind::WriteThroughBorrow
        } else {
            DiagnosticNoteKind::MakeStorageMutable
        }
    }

    /// Whether an access stays in the storage of a temporary value.
    fn is_temporary(&self, access: StorageAccessId) -> bool {
        let root = self.storage.root_identity(access).and_then(|root| self.storage.identity(root));

        path_borrow(self.storage, access).is_none()
            && matches!(
                root,
                Some(
                    StorageIdentity::Temporary(_)
                        | StorageIdentity::Evaluated(_)
                        | StorageIdentity::InvocationResult(_)
                )
            )
    }

    /// Whether each binding that a change goes through is declared `mut`. A binding that observes its value goes on in the
    /// value that the pattern matched.
    fn bindings_allow_mutation(&self, plan: StorageAccessPlan) -> bool {
        let mut changed = self
            .changed_expression(plan)
            .and_then(|expression| self.changed_binding(expression));

        while let Some(binding) = changed {
            let Some(declared) = self.bindings.get(&binding) else {
                return true;
            };

            if !declared.is_mutable {
                return false;
            }

            changed = self
                .observed_subject(binding, declared.pattern)
                .filter(|subject| !self.is_borrow(*subject))
                .and_then(|subject| self.changed_binding(subject));
        }

        true
    }

    /// Returns the expression whose value a plan changes, or `None` when it only hands on the borrow that
    /// the expression holds.
    fn changed_expression(&self, plan: StorageAccessPlan) -> Option<BoundExpressionId> {
        let expression = plan.expression();

        if let Some(BoundExpression::Structured(part)) = self.request.view().expression(expression)
            && part.kind() == BoundStructuredExpressionKind::Borrow
        {
            return part.operands().first().copied();
        }

        let is_handed_on = matches!(self.storage.effective_purpose(plan), StorageAccessPurpose::Borrow(_))
            && self.is_borrow(expression);

        (!is_handed_on).then_some(expression)
    }

    /// Returns the binding that changes with an expression. A change behind a borrow leaves the binding as it is.
    fn changed_binding(&self, mut expression: BoundExpressionId) -> Option<LocalBindingSymbolId> {
        loop {
            let subject = match self.request.view().expression(expression)? {
                BoundExpression::MemberAccess(member) => member.receiver(),
                BoundExpression::Structured(part) => match part.kind() {
                    BoundStructuredExpressionKind::NullablePropagation => *part.operands().first()?,
                    BoundStructuredExpressionKind::ElementIndex | BoundStructuredExpressionKind::SliceIndex => {
                        let subject = *part.operands().first()?;
                        let ty = self.expressions.types().expression(subject)?.ty();

                        // The index of another type selects a method that has its own access to its receiver.
                        if !is_sequence(self.request.semantic_values(), ty) {
                            return None;
                        }

                        subject
                    }
                    _ => return None,
                },
                _ => return pattern_binding_reference(self.request, expression),
            };

            if self.is_borrow(subject) {
                return None;
            }

            expression = subject;
        }
    }

    fn is_borrow(&self, expression: BoundExpressionId) -> bool {
        self.expressions
            .types()
            .expression(expression)
            .is_some_and(|ty| matches!(self.request.semantic_values().type_data(ty.ty()), TypeData::Borrow { .. }))
    }

    /// Returns the matched value that a binding observes, or `None` when the binding has storage of its own.
    fn observed_subject(&self, binding: LocalBindingSymbolId, pattern: BoundPatternId) -> Option<BoundExpressionId> {
        let observes = match self.storage.binding(StorageBindingTarget::Local(binding))? {
            StorageBinding::Access(_) => true,
            StorageBinding::Identity(identity) => {
                matches!(self.storage.identity(identity), Some(StorageIdentity::Alternative { .. }))
            }
        };

        if !observes {
            return None;
        }

        self.storage
            .occurrence_plans(AnyBoundNodeId::Pattern(pattern).into())
            .next()
            .map(StorageAccessPlan::expression)
    }

    fn storage_allows_mutation(&mut self, access: StorageAccessId) -> CheckerQueryResult<bool, C::UpstreamError> {
        Ok(self.root_allows_mutation(access)? && self.fields_allow_mutation(access)?)
    }

    fn root_allows_mutation(&mut self, access: StorageAccessId) -> CheckerQueryResult<bool, C::UpstreamError> {
        if let Some(borrow) = path_borrow(self.storage, access) {
            return Ok(borrow == BorrowKind::Mutable);
        }

        let Some(root) = self.storage.root_identity(access) else {
            // Recovery left this access without storage, and its own error is already reported.
            return Ok(true);
        };

        Ok(match self.storage.identity(root).expect("a checked access keeps its storage") {
            StorageIdentity::LocalOwned(AnyBoundNodeId::Pattern(_)) => {
                self.bindings.iter().any(|(binding, declared)| {
                    declared.is_mutable
                        && self.storage.binding(StorageBindingTarget::Local(*binding))
                            == Some(StorageBinding::Identity(root))
                })
            }
            StorageIdentity::Alternative { .. } => {
                for access in alternative_accesses(self.storage, access) {
                    if !self.storage_allows_mutation(*access)? {
                        return Ok(false);
                    }
                }

                true
            }
            StorageIdentity::Parameter(_) | StorageIdentity::Receiver(_) | StorageIdentity::AnonymousParameter(_) => {
                self.input_is_mutable(root)?
            }
            StorageIdentity::Result(_)
            | StorageIdentity::Temporary(_)
            | StorageIdentity::Evaluated(_)
            | StorageIdentity::InvocationInput { .. }
            | StorageIdentity::CustomIndexBorrow(_)
            | StorageIdentity::InvocationResult(_)
            | StorageIdentity::ScopedCapability { .. }
            | StorageIdentity::ScopedResultReplacement(_)
            | StorageIdentity::Allocation(_)
            | StorageIdentity::CompilerCreated(_)
            | StorageIdentity::Error(_) => true,
            StorageIdentity::Static(_)
            | StorageIdentity::LocalOwned(_)
            | StorageIdentity::PredicateParameter(_)
            | StorageIdentity::ContractParameter(_)
            | StorageIdentity::PostconditionResult(_)
            | StorageIdentity::Entry(_) => false,
        })
    }

    fn input_is_mutable(&mut self, input: StorageIdentityId) -> CheckerQueryResult<bool, C::UpstreamError> {
        if self.mutable_inputs.is_none() {
            self.mutable_inputs = Some(mutable_inputs(self.request, self.storage)?);
        }

        Ok(self.mutable_inputs.as_ref().is_some_and(|inputs| inputs.contains(&input)))
    }

    /// Whether each field on the path can change. A field that holds a borrow doesn't need to: the path goes on in
    /// the storage that the borrow reaches, and leaves the field as it is.
    fn fields_allow_mutation(&mut self, access: StorageAccessId) -> CheckerQueryResult<bool, C::UpstreamError> {
        let record = self.storage.access(access).expect("a checked access keeps its record");

        let Some(root) = self.storage.root_identity(access) else {
            return Ok(true);
        };

        let projections = self
            .storage
            .resolved_projections(access)
            .expect("an access with a root keeps its projections");

        let mut allowed = true;

        for (index, projection) in projections.iter().enumerate() {
            let field = match projection {
                StorageProjection::ProductField(field) => Some(AnySymbolId::StructField(*field)),
                StorageProjection::ActiveUnionPayloadField { field, .. } => {
                    Some(AnySymbolId::UnionPayloadField(*field))
                }
                _ => None,
            };

            if let Some(field) = field {
                allowed &= self.field_allows_mutation(field)?;
            }

            if allowed {
                continue;
            }

            let stored = self
                .storage
                .access_at(root, &projections[..=index])
                .and_then(|prefix| self.storage.access(prefix))
                .map(|prefix| self.request.semantic_values().type_data(prefix.reached_type()));

            allowed = matches!(
                stored,
                Some(TypeData::Borrow { target, .. })
                    if index + 1 < projections.len() || *target == record.reached_type()
            );
        }

        Ok(allowed)
    }

    fn field_allows_mutation(&mut self, field: AnySymbolId) -> CheckerQueryResult<bool, C::UpstreamError> {
        if let Some(mutable) = self.mutable_fields.get(&field) {
            return Ok(*mutable);
        }

        let mutable = self.request.member_allows_mutation(field)?;

        self.mutable_fields.insert(field, mutable);

        Ok(mutable)
    }
}

/// Returns the bindings that the patterns of a body introduce. Alternatives share their bindings, and each of them has to
/// declare a binding `mut` to make it mutable.
fn pattern_bindings<C>(request: CheckerUnitView<'_, C>) -> BTreeMap<LocalBindingSymbolId, PatternBinding>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut found = BTreeMap::new();

    for (id, pattern) in request.unit().tree().patterns() {
        let named = pattern.bindings().iter().map(|binding| (*binding, pattern.is_mutable()));

        // The shorthand for a field can't say `mut`.
        let shorthand = pattern
            .entries()
            .iter()
            .filter_map(|entry| entry.binding())
            .map(|binding| (binding, false));

        for (binding, is_mutable) in named.chain(shorthand) {
            found
                .entry(binding)
                .and_modify(|declared: &mut PatternBinding| declared.is_mutable &= is_mutable)
                .or_insert(PatternBinding { pattern: id, is_mutable });
        }
    }

    found
}

/// Returns the storage of the parameters and the receiver that a callable declares as mutable.
fn mutable_inputs<C>(
    request: CheckerUnitView<'_, C>,
    storage: &StoragePlan,
) -> CheckerQueryResult<BTreeSet<StorageIdentityId>, C::UpstreamError>
where
    C: CheckerRequestContext + CheckerSemanticQueryProvider<CallableSignatureQuery> + ?Sized,
{
    if !matches!(
        request.unit().key().kind(),
        BoundUnitKind::CallableBody | BoundUnitKind::AnonymousCallable | BoundUnitKind::RuntimeDefault
    ) {
        return Ok(BTreeSet::new());
    }

    if matches!(request.unit().root(), BoundUnitRoot::AnonymousCallable { .. }) {
        let mut mutable = BTreeSet::new();

        for parameter in request.unit().local_symbols().anonymous_parameters() {
            if parameter.mode() == CallableParameterMode::Mutable {
                insert_identity(&mut mutable, storage, StorageBindingTarget::AnonymousParameter(parameter.id()));
            }
        }

        return Ok(mutable);
    }

    let Some(callable) = request.containing_callable() else {
        return Ok(BTreeSet::new());
    };

    let signature = request.resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))?;

    let mut mutable = BTreeSet::new();

    let modes = parameter_modes(request, callable.into_any(), signature.value().callable_type())?;

    if modes.len() != signature.value().parameters().len() {
        panic!(
            "The callable signature and callable type disagree about their parameter count. in mutable_inputs, callable: {:?}, signature_parameters: {:?}, type_parameters: {:?}",
            callable.into_any(),
            signature.value().parameters().len(),
            modes.len()
        );
    }

    for (parameter, mode) in signature.value().parameters().iter().copied().zip(modes) {
        if mode == CallableParameterMode::Mutable {
            insert_identity(&mut mutable, storage, StorageBindingTarget::Parameter(parameter));
        }
    }

    if let Some(receiver) = signature.value().receiver()
        && matches!(receiver.mode(), ReceiverMode::Mutable | ReceiverMode::ConsumingMutable)
    {
        insert_identity(&mut mutable, storage, StorageBindingTarget::Receiver(receiver.parameter()));
    }

    Ok(mutable)
}

fn parameter_modes<C>(
    request: CheckerUnitView<'_, C>,
    callable_symbol: AnySymbolId,
    callable: &TypeExpressionTemplate,
) -> CheckerQueryResult<Vec<CallableParameterMode>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    match callable {
        TypeExpressionTemplate::Callable(callable) => {
            Ok(callable.parameters().iter().map(|parameter| parameter.mode()).collect())
        }
        TypeExpressionTemplate::Resolved(ty) | TypeExpressionTemplate::InherentTypeMember { ty, .. } => {
            let data = request.semantic_values().type_data(*ty);

            let TypeData::Callable(callable) = data else {
                panic!(
                    "A callable declaration's resolved type is not callable. in parameter_modes, callable: {:?}",
                    callable_symbol
                );
            };

            Ok(callable.parameters().iter().map(|parameter| parameter.mode()).collect())
        }
        TypeExpressionTemplate::CallableContract { target, .. } => parameter_modes(request, callable_symbol, target),
        TypeExpressionTemplate::Named { .. }
        | TypeExpressionTemplate::TypeValuedMemberProjection { .. }
        | TypeExpressionTemplate::Tuple(_)
        | TypeExpressionTemplate::Array { .. }
        | TypeExpressionTemplate::FlexibleArray(_)
        | TypeExpressionTemplate::Slice(_)
        | TypeExpressionTemplate::Nullable(_)
        | TypeExpressionTemplate::Borrow { .. }
        | TypeExpressionTemplate::OwnedIndirection { .. }
        | TypeExpressionTemplate::TraitView(_) => panic!(
            "A callable declaration's resolved type is not callable. in parameter_modes, callable: {:?}",
            callable_symbol
        ),
    }
}

fn insert_identity(mutable: &mut BTreeSet<StorageIdentityId>, storage: &StoragePlan, target: StorageBindingTarget) {
    let identity = match storage.binding(target) {
        Some(StorageBinding::Identity(identity)) => Some(identity),
        Some(StorageBinding::Access(access)) => storage.root_identity(access),
        None => None,
    };

    if let Some(identity) = identity {
        mutable.insert(identity);
    }
}
