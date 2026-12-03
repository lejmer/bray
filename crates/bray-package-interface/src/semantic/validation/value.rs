use bray_symbols::{
    DependencyCallOutput, DependencyRequirement, DependencySubjectRoot, SemanticValue, SemanticVisitor,
};

use crate::validation::is_strictly_sorted;
use crate::{
    InterfaceIds, InterfaceLimit, InterfaceSemantics, InterfaceSymbolReference, InterfaceTypeId,
    InterfaceValidationError, InterfaceValidationLimits,
};

use super::saturating_u64;
use super::surface::{validate_index, validate_symbol};
use crate::semantic::model::{
    InterfaceConstantProjection, InterfaceConstantTerm, InterfaceConstantValueKind, InterfaceGenericArgument, InterfaceType,
};

impl InterfaceSemantics {
    pub(super) fn validate_value_graph(
        &self,
        symbol_count: usize,
        dependency_count: usize,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        for substitution in &*self.substitutions {
            validate_symbol(&substitution.owner, symbol_count, dependency_count)?;

            for binding in &*substitution.bindings {
                validate_symbol(&binding.parameter, symbol_count, dependency_count)?;

                match binding.argument {
                    InterfaceGenericArgument::Type(id) => {
                        validate_index(id.to_index(), self.types.len())?
                    }
                    InterfaceGenericArgument::Constant(id) => {
                        validate_index(id.to_index(), self.constant_terms.len())?;
                    }
                }
            }
        }

        for application in &*self.trait_applications {
            validate_symbol(&application.definition, symbol_count, dependency_count)?;

            validate_index(
                application.substitution.to_index(),
                self.substitutions.len(),
            )?;
        }

        for instance in &*self.callable_instances {
            validate_symbol(&instance.definition, symbol_count, dependency_count)?;
            validate_index(instance.substitution.to_index(), self.substitutions.len())?;
        }

        for instance in &*self.implementation_instances {
            validate_symbol(&instance.definition, symbol_count, dependency_count)?;
            validate_index(instance.substitution.to_index(), self.substitutions.len())?;
        }

        for ty in &*self.types {
            self.validate_type(ty, symbol_count, dependency_count, limits)?;
        }

        validate_type_depth(self, limits)?;

        for value in &*self.constant_values {
            validate_index(value.ty.to_index(), self.types.len())?;
            self.validate_constant_value(&value.kind, symbol_count, dependency_count, limits)?;
        }

        for term in &*self.constant_terms {
            self.validate_constant_term(term, symbol_count, dependency_count, limits)?;
        }

        for contract in &*self.dependency_contracts {
            for outcome in &*contract.captured_values {
                self.validate_references(outcome, symbol_count, dependency_count)?;
            }

            for row in contract.failure_outcomes.as_deref().into_iter().flatten() {
                self.validate_references(row, symbol_count, dependency_count)?;
            }

            for effect in &*contract.effects {
                self.validate_references(effect, symbol_count, dependency_count)?;
            }

            self.validate_captured_value_graph(contract, limits)?;
            self.validate_failure_outcomes(contract)?;

            if !is_strictly_sorted(&contract.requirements) || !is_strictly_sorted(&contract.synchronous_cleanup) {
                return Err(crate::semantic::codec::invalid_value(
                    crate::InterfaceValidationField::Constant,
                ));
            }

            for outcome in &*contract.captured_values {
                if outcome.effects.iter().any(|effect| contract.effects.binary_search(effect).is_err()) {
                    return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency));
                }

                if outcome.ownership.canonical() != outcome.ownership {
                    return Err(invalid_dependency());
                }

                validate_owned_result(&outcome.ownership, limits)?;
            }

            let storage_rows = contract.captured_values.iter().map(|outcome| {
                (outcome.references.as_ref(), outcome.stored_values.as_ref())
            }).chain(contract.failure_outcomes.as_deref().into_iter().flatten().map(|outcome| {
                (outcome.references.as_ref(), outcome.stored_values.as_ref())
            }));

            // Decoding sorts these sets but does not merge them, so a repeated destination or a
            // relation repeated with another provenance is a contradiction.
            for (references, stored_values) in storage_rows.clone() {
                let origin = |relation: &bray_symbols::DependencyBorrowRelation<_, _>| {
                    relation.clone().with_provenance(bray_symbols::DependencyReferenceProvenance::Alternatives)
                };

                if stored_values.windows(2).any(|pair| pair[0].destination() == pair[1].destination())
                    || references.windows(2).any(|pair| origin(&pair[0]) == origin(&pair[1]))
                {
                    return Err(invalid_dependency());
                }
            }

            for stored in storage_rows.clone().flat_map(|(_, stored)| stored) {
                for (endpoint, destination) in std::iter::once((stored.destination(), true))
                    .chain(stored.sources().iter().map(|source| (source, false))) {
                    let root = endpoint.subject().subject_root();

                    if !(matches!(root, DependencySubjectRoot::Receiver | DependencySubjectRoot::Parameter(_)
                            | DependencySubjectRoot::ProductStatic(_) | DependencySubjectRoot::ExactThreadStatic(_)
                            | DependencySubjectRoot::StaticInstance(..))
                        || destination && matches!(root, DependencySubjectRoot::Result)) {
                        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency));
                    }

                    limits.check(InterfaceLimit::SemanticTypeDepth, u64::from(endpoint.dereferences()))?;

                    if u64::from(endpoint.dereferences()) > bray_symbols::EXECUTION_CONDITION_WORK_LIMIT as u64 {
                        return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency));
                    }
                }
            }

            if !contract.cell_changes().all(bray_symbols::DependencyStorageEffect::is_cell_change)
                || contract.effects.iter().any(bray_symbols::DependencyStorageEffect::is_discharge)
            {
                return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency));
            }

            for effect in contract.effects.iter().chain(contract.cell_changes()) {
                if !effect.is_valid_route() {
                    return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency));
                }
            }

            for requirement in contract.output_requirements() {
                validate_dependency_requirement(requirement, 0, limits, &mut Vec::new())?;
                self.validate_references(requirement, symbol_count, dependency_count)?;
            }

            for requirement in contract.synchronous_cleanup() {
                validate_cleanup_requirement(requirement)?;
                self.validate_references(requirement, symbol_count, dependency_count)?;
            }
        }

        Ok(())
    }

    fn validate_type(
        &self,
        ty: &InterfaceType,
        symbol_count: usize,
        dependency_count: usize,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        match ty {
            InterfaceType::Named {
                definition,
                substitution,
            } => {
                validate_symbol(definition, symbol_count, dependency_count)?;
                validate_index(substitution.to_index(), self.substitutions.len())?;
            }
            InterfaceType::TypeParameter(parameter) => {
                validate_symbol(parameter, symbol_count, dependency_count)?;
            }
            InterfaceType::ContextualSelf(context) => {
                validate_symbol(context, symbol_count, dependency_count)?;
            }
            InterfaceType::TypeValuedMemberProjection {
                subject,
                application,
                member,
            } => {
                validate_index(subject.to_index(), self.types.len())?;
                validate_index(application.to_index(), self.trait_applications.len())?;
                validate_symbol(member, symbol_count, dependency_count)?;
            }
            InterfaceType::Tuple(elements) => {
                for id in &**elements {
                    validate_index(id.to_index(), self.types.len())?;
                }
            }
            InterfaceType::Array { element, length } => {
                validate_index(element.to_index(), self.types.len())?;
                validate_index(length.to_index(), self.constant_terms.len())?;
            }
            InterfaceType::FlexibleArray(id)
            | InterfaceType::Slice(id)
            | InterfaceType::Generator(id)
            | InterfaceType::Nullable(id) => {
                validate_index(id.to_index(), self.types.len())?;
            }
            InterfaceType::Borrow { target, .. } => {
                validate_index(target.to_index(), self.types.len())?;
            }
            InterfaceType::TraitView(application) => {
                validate_index(application.to_index(), self.trait_applications.len())?;
            }
            InterfaceType::OwnedIndirection { storage, target } => {
                validate_index(storage.to_index(), self.types.len())?;
                validate_index(target.to_index(), self.types.len())?;
            }
            InterfaceType::Callable {
                parameters,
                result,
                invocation_behavior,
                deferred_execution_behavior,
                ..
            } => {
                for parameter in &**parameters {
                    limits.check(
                        InterfaceLimit::StringLength,
                        saturating_u64(parameter.name.len()),
                    )?;

                    if parameter.name.is_empty() {
                        return Err(crate::semantic::codec::invalid_value(
                            crate::InterfaceValidationField::Constant,
                        ));
                    }

                    validate_index(parameter.ty.to_index(), self.types.len())?;
                }

                validate_index(result.to_index(), self.types.len())?;

                self.validate_callable_behavior(
                    invocation_behavior,
                    symbol_count,
                    dependency_count,
                )?;

                if let Some(behavior) = deferred_execution_behavior {
                    self.validate_callable_behavior(behavior, symbol_count, dependency_count)?;
                }
            }
        }

        Ok(())
    }

    fn validate_constant_value(
        &self,
        kind: &InterfaceConstantValueKind,
        symbol_count: usize,
        dependency_count: usize,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        match kind {
            InterfaceConstantValueKind::NullablePresent(id) => {
                validate_index(id.to_index(), self.constant_values.len())?;
            }
            InterfaceConstantValueKind::Tuple(values)
            | InterfaceConstantValueKind::Array(values) => {
                for id in &**values {
                    validate_index(id.to_index(), self.constant_values.len())?;
                }
            }
            InterfaceConstantValueKind::Product(fields) => {
                for field in fields.iter() {
                    validate_symbol(field.field(), symbol_count, dependency_count)?;
                    validate_index(field.value().to_index(), self.constant_values.len())?;
                }
            }
            InterfaceConstantValueKind::Union { variant, fields } => {
                validate_symbol(variant, symbol_count, dependency_count)?;

                for field in fields.iter() {
                    validate_symbol(field.field(), symbol_count, dependency_count)?;
                    validate_index(field.value().to_index(), self.constant_values.len())?;
                }
            }
            InterfaceConstantValueKind::String(value) => {
                limits.check(InterfaceLimit::StringLength, saturating_u64(value.len()))?;
            }
            InterfaceConstantValueKind::Boolean(_)
            | InterfaceConstantValueKind::Character(_)
            | InterfaceConstantValueKind::Integer(_)
            | InterfaceConstantValueKind::Real(_)
            | InterfaceConstantValueKind::Complex { .. }
            | InterfaceConstantValueKind::Unit
            | InterfaceConstantValueKind::NullableAbsent => {}
        }

        Ok(())
    }

    fn validate_constant_term(
        &self,
        term: &InterfaceConstantTerm,
        symbol_count: usize,
        dependency_count: usize,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        match term {
            InterfaceConstantTerm::Typed { term, ty } => {
                validate_index(term.to_index(), self.constant_terms.len())?;
                validate_index(ty.to_index(), self.types.len())?;
            }
            InterfaceConstantTerm::Value(id) => {
                validate_index(id.to_index(), self.constant_values.len())?;
            }
            InterfaceConstantTerm::IntegerLiteral { value, .. } => {
                limits.check(
                    InterfaceLimit::BlobLength,
                    saturating_u64(value.magnitude().len()),
                )?;
            }
            InterfaceConstantTerm::CallableArgument(_) => {}
            InterfaceConstantTerm::Parameter(symbol)
            | InterfaceConstantTerm::TargetProperty(symbol) => {
                validate_symbol(symbol, symbol_count, dependency_count)?;
            }
            InterfaceConstantTerm::Unary { operand, .. } => {
                validate_index(operand.to_index(), self.constant_terms.len())?;
            }
            InterfaceConstantTerm::RepeatedArray {
                value: left,
                count: right,
            }
            | InterfaceConstantTerm::Binary { left, right, .. } => {
                validate_index(left.to_index(), self.constant_terms.len())?;
                validate_index(right.to_index(), self.constant_terms.len())?;
            }
            InterfaceConstantTerm::Conversion { operand, target } => {
                validate_index(operand.to_index(), self.constant_terms.len())?;
                validate_index(target.to_index(), self.types.len())?;
            }
            InterfaceConstantTerm::VariantTest { subject, variant } => {
                validate_index(subject.to_index(), self.constant_terms.len())?;
                validate_symbol(variant, symbol_count, dependency_count)?;
            }
            InterfaceConstantTerm::NullablePresent(value) => {
                validate_index(value.to_index(), self.constant_terms.len())?;
            }
            InterfaceConstantTerm::Tuple(values) | InterfaceConstantTerm::Array(values) => {
                for value in values.iter() {
                    validate_index(value.to_index(), self.constant_terms.len())?;
                }
            }
            InterfaceConstantTerm::Product(fields) => {
                for field in fields.iter() {
                    validate_symbol(field.field(), symbol_count, dependency_count)?;
                    validate_index(field.value().to_index(), self.constant_terms.len())?;
                }
            }
            InterfaceConstantTerm::Union { variant, fields } => {
                validate_symbol(variant, symbol_count, dependency_count)?;

                for field in fields.iter() {
                    validate_symbol(field.field(), symbol_count, dependency_count)?;
                    validate_index(field.value().to_index(), self.constant_terms.len())?;
                }
            }
            InterfaceConstantTerm::TraitConstant {
                subject,
                application,
                member,
            } => {
                validate_index(subject.to_index(), self.types.len())?;
                validate_index(application.to_index(), self.trait_applications.len())?;
                validate_symbol(member, symbol_count, dependency_count)?;
            }
            InterfaceConstantTerm::DefinitionApplication {
                definition,
                substitution,
                selected_implementation,
            } => {
                validate_symbol(definition, symbol_count, dependency_count)?;
                validate_index(substitution.to_index(), self.substitutions.len())?;

                if let Some(id) = selected_implementation {
                    validate_index(id.to_index(), self.implementation_instances.len())?;
                }
            }
            InterfaceConstantTerm::Call {
                callable,
                selected_implementation,
                arguments,
                implementation_witnesses,
            } => {
                validate_index(callable.to_index(), self.callable_instances.len())?;

                if let Some(id) = selected_implementation {
                    validate_index(id.to_index(), self.implementation_instances.len())?;
                }

                for id in &**implementation_witnesses {
                    validate_index(id.to_index(), self.implementation_instances.len())?;
                }

                for id in &**arguments {
                    validate_index(id.to_index(), self.constant_terms.len())?;
                }
            }
            InterfaceConstantTerm::PredicateCall {
                predicate,
                substitution,
                arguments,
            } => {
                validate_symbol(predicate, symbol_count, dependency_count)?;
                validate_index(substitution.to_index(), self.substitutions.len())?;

                for id in &**arguments {
                    validate_index(id.to_index(), self.constant_terms.len())?;
                }
            }
            InterfaceConstantTerm::Projection { subject, kind } => {
                validate_index(subject.to_index(), self.constant_terms.len())?;
                self.validate_constant_projection(kind, symbol_count, dependency_count)?;
            }
        }

        Ok(())
    }

    fn validate_constant_projection(
        &self,
        projection: &InterfaceConstantProjection,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        match projection {
            InterfaceConstantProjection::ArrayElement(id) => {
                validate_index(id.to_index(), self.constant_terms.len())?;
            }
            InterfaceConstantProjection::ArraySlice { lower, upper } => {
                for bound in [lower, upper].into_iter().flatten() {
                    validate_index(bound.to_index(), self.constant_terms.len())?;
                }
            }
            InterfaceConstantProjection::ProductField(symbol)
            | InterfaceConstantProjection::UnionPayloadField(symbol) => {
                validate_symbol(symbol, symbol_count, dependency_count)?;
            }
            InterfaceConstantProjection::TupleElement(_)
            | InterfaceConstantProjection::ArrayElementOrdinal(_)
            | InterfaceConstantProjection::NullableValue => {}
        }

        Ok(())
    }

    /// Checks that every ID in a semantic value names a record or symbol of this interface.
    pub(in crate::semantic::validation) fn validate_references<T: SemanticValue<InterfaceIds>>(
        &self,
        value: &T,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        value.visit(&mut ReferenceValidator { semantics: self, symbol_count, dependency_count })
    }

    fn validate_static_reference(
        &self,
        reference: &crate::InterfaceStaticReference,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        validate_symbol(&reference.declaration, symbol_count, dependency_count)?;
        validate_index(reference.substitution.to_index(), self.substitutions.len())?;

        for witness in reference.selected_witnesses.iter() {
            validate_index(witness.to_index(), self.implementation_instances.len())?;
        }

        Ok(())
    }
}

/// Checks the IDs a semantic value refers to against the interface's tables.
struct ReferenceValidator<'a> {
    semantics: &'a InterfaceSemantics,
    symbol_count: usize,
    dependency_count: usize,
}

impl ReferenceValidator<'_> {
    fn symbol(&self, reference: &InterfaceSymbolReference) -> Result<(), InterfaceValidationError> {
        validate_symbol(reference, self.symbol_count, self.dependency_count)
    }
}

impl SemanticVisitor<InterfaceIds> for ReferenceValidator<'_> {
    type Error = InterfaceValidationError;

    fn variant(&mut self, _index: u32) -> Result<(), InterfaceValidationError> {
        Ok(())
    }

    fn word(&mut self, _value: u32) -> Result<(), InterfaceValidationError> {
        Ok(())
    }

    fn count(&mut self, _count: usize) -> Result<(), InterfaceValidationError> {
        Ok(())
    }

    fn ty(&mut self, id: &InterfaceTypeId) -> Result<(), InterfaceValidationError> {
        validate_index(id.to_index(), self.semantics.types.len())
    }

    fn constant_term(&mut self, id: &crate::InterfaceConstantTermId) -> Result<(), InterfaceValidationError> {
        validate_index(id.to_index(), self.semantics.constant_terms.len())
    }

    fn substitution(&mut self, id: &crate::InterfaceGenericSubstitutionId) -> Result<(), InterfaceValidationError> {
        validate_index(id.to_index(), self.semantics.substitutions.len())
    }

    fn callable_instance(&mut self, id: &crate::InterfaceCallableInstanceId) -> Result<(), InterfaceValidationError> {
        validate_index(id.to_index(), self.semantics.callable_instances.len())
    }

    fn implementation_instance(
        &mut self,
        id: &crate::InterfaceImplementationInstanceId,
    ) -> Result<(), InterfaceValidationError> {
        validate_index(id.to_index(), self.semantics.implementation_instances.len())
    }

    fn implementation_requirement(
        &mut self,
        (subject, application): &(InterfaceTypeId, crate::InterfaceTraitApplicationId),
    ) -> Result<(), InterfaceValidationError> {
        self.ty(subject)?;

        validate_index(application.to_index(), self.semantics.trait_applications.len())
    }

    fn static_declaration(&mut self, id: &InterfaceSymbolReference) -> Result<(), InterfaceValidationError> {
        self.symbol(id)
    }

    fn static_reference(&mut self, id: &crate::InterfaceStaticReference) -> Result<(), InterfaceValidationError> {
        self.semantics.validate_static_reference(id, self.symbol_count, self.dependency_count)
    }

    fn static_selection(&mut self, id: &crate::InterfaceStaticReference) -> Result<(), InterfaceValidationError> {
        self.static_reference(id)
    }

    fn struct_field(&mut self, id: &InterfaceSymbolReference) -> Result<(), InterfaceValidationError> {
        self.symbol(id)
    }

    fn union_payload_field(&mut self, id: &InterfaceSymbolReference) -> Result<(), InterfaceValidationError> {
        self.symbol(id)
    }

    fn union_variant(&mut self, id: &InterfaceSymbolReference) -> Result<(), InterfaceValidationError> {
        self.symbol(id)
    }

    fn default_provider(&mut self, id: &InterfaceSymbolReference) -> Result<(), InterfaceValidationError> {
        self.symbol(id)
    }

    fn self_context(&mut self, id: &InterfaceSymbolReference) -> Result<(), InterfaceValidationError> {
        self.symbol(id)
    }
}

/// Requirements a synchronous body imposes on its callers: type cleanup and closed cleanup calls.
fn validate_cleanup_requirement(
    requirement: &DependencyRequirement<InterfaceIds>,
) -> Result<(), InterfaceValidationError> {
    match requirement {
        DependencyRequirement::SynchronousCleanup(_)
        | DependencyRequirement::SynchronousInputCleanup { .. }
        | DependencyRequirement::FinalizerBodyCleanup(_)
        | DependencyRequirement::DefaultCleanup { .. } => Ok(()),
        DependencyRequirement::ResultCall {
            output: DependencyCallOutput::SynchronousCleanup,
            inputs,
            ..
        } if inputs.is_empty() => Ok(()),
        _ => Err(invalid_dependency()),
    }
}

/// Checks the meaning of an output requirement. Its references are checked separately.
fn validate_dependency_requirement(
    requirement: &DependencyRequirement<InterfaceIds>,
    depth: u64,
    limits: InterfaceValidationLimits,
    scopes: &mut Vec<usize>,
) -> Result<(), InterfaceValidationError> {
    limits.check(InterfaceLimit::SemanticTypeDepth, depth)?;

    let nested = |requirements: &[DependencyRequirement<InterfaceIds>], scopes: &mut Vec<usize>| {
        requirements.iter().try_for_each(|nested| {
            validate_dependency_requirement(nested, depth.saturating_add(1), limits, scopes)
        })
    };

    match requirement {
        DependencyRequirement::CleanupDependencies { requirements, .. } => nested(requirements, scopes),
        DependencyRequirement::SynchronousCleanup(_)
        | DependencyRequirement::SynchronousInputCleanup { .. }
        | DependencyRequirement::FinalizerBodyCleanup(_)
        | DependencyRequirement::DefaultCleanup { .. } => Err(invalid_dependency()),
        DependencyRequirement::Variable { depth, ordinal } => {
            let count = usize::try_from(*depth)
                .ok()
                .and_then(|depth| scopes.iter().rev().nth(depth))
                .copied();

            if count.is_some_and(|count| u64::from(ordinal.raw()) < count as u64) {
                Ok(())
            } else {
                Err(invalid_dependency())
            }
        }
        DependencyRequirement::FixedPoint { definitions, result } => {
            scopes.push(definitions.len());

            for definition in definitions.iter() {
                nested(definition, scopes)?;
            }

            nested(result, scopes)?;
            scopes.pop();

            Ok(())
        }
        DependencyRequirement::ResultCall { output, inputs, .. } => {
            if *output == DependencyCallOutput::SynchronousCleanup
                || inputs.windows(2).any(|pair| pair[0].root() >= pair[1].root())
            {
                return Err(invalid_dependency());
            }

            for input in inputs.iter() {
                if !matches!(input.root(), DependencySubjectRoot::Receiver | DependencySubjectRoot::Parameter(_)) {
                    return Err(invalid_dependency());
                }

                nested(input.values(), scopes)?;
                nested(input.storage(), scopes)?;
            }

            Ok(())
        }
        DependencyRequirement::Direct { .. } => Ok(()),
        DependencyRequirement::Guarded(guarded) => nested(guarded.requirements(), scopes),
    }
}

const fn invalid_dependency() -> InterfaceValidationError {
    crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency)
}

fn validate_type_depth(
    semantics: &InterfaceSemantics,
    limits: InterfaceValidationLimits,
) -> Result<(), InterfaceValidationError> {
    let depth = interface_type_graph_depth(&semantics.types).map_err(|_| {
        crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Constant)
    })?;

    limits.check(InterfaceLimit::SemanticTypeDepth, depth)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::semantic) enum InterfaceTypeGraphError {
    MissingReference(u32),
    Cycle,
}

pub(in crate::semantic) fn interface_type_graph_depth(
    types: &[InterfaceType],
) -> Result<u64, InterfaceTypeGraphError> {
    #[derive(Clone, Copy)]
    enum VisitState {
        Unvisited,
        Visiting,
        Complete(u64),
    }

    let mut states = vec![VisitState::Unvisited; types.len()];
    let mut maximum = 0_u64;

    for root in 0..types.len() {
        if matches!(states[root], VisitState::Complete(_)) {
            continue;
        }

        let mut pending = vec![(root, false)];

        while let Some((index, exiting)) = pending.pop() {
            let Some(ty) = types.get(index) else {
                return Err(InterfaceTypeGraphError::MissingReference(
                    u32::try_from(index).unwrap_or(u32::MAX),
                ));
            };

            if exiting {
                let mut depth = 1_u64;

                for child in direct_type_children(ty) {
                    let Some(child) = child.to_index() else {
                        return Err(InterfaceTypeGraphError::MissingReference(child.raw()));
                    };

                    let Some(VisitState::Complete(child_depth)) = states.get(child).copied() else {
                        return Err(InterfaceTypeGraphError::Cycle);
                    };

                    depth = depth.max(child_depth.saturating_add(1));
                }

                states[index] = VisitState::Complete(depth);
                maximum = maximum.max(depth);

                continue;
            }

            match states[index] {
                VisitState::Complete(_) => continue,
                VisitState::Visiting => return Err(InterfaceTypeGraphError::Cycle),
                VisitState::Unvisited => states[index] = VisitState::Visiting,
            }

            pending.push((index, true));

            for child in direct_type_children(ty).into_iter().rev() {
                let Some(index) = child.to_index() else {
                    return Err(InterfaceTypeGraphError::MissingReference(child.raw()));
                };

                match states.get(index).copied() {
                    Some(VisitState::Unvisited) => pending.push((index, false)),
                    Some(VisitState::Visiting) => {
                        return Err(InterfaceTypeGraphError::Cycle);
                    }
                    Some(VisitState::Complete(_)) => {}
                    None => {
                        return Err(InterfaceTypeGraphError::MissingReference(child.raw()));
                    }
                }
            }
        }
    }

    Ok(maximum)
}

fn direct_type_children(ty: &InterfaceType) -> Vec<InterfaceTypeId> {
    match ty {
        InterfaceType::Tuple(elements) => elements.to_vec(),
        InterfaceType::Array { element, .. }
        | InterfaceType::FlexibleArray(element)
        | InterfaceType::Slice(element)
        | InterfaceType::Generator(element)
        | InterfaceType::Nullable(element)
        | InterfaceType::Borrow {
            target: element, ..
        } => vec![*element],
        InterfaceType::OwnedIndirection { storage, target } => vec![*storage, *target],
        InterfaceType::Callable {
            parameters, result, ..
        } => parameters
            .iter()
            .map(|parameter| parameter.ty)
            .chain([*result])
            .collect(),
        InterfaceType::Named { .. }
        | InterfaceType::TypeParameter(_)
        | InterfaceType::ContextualSelf(_)
        | InterfaceType::TraitView(_) => Vec::new(),
        InterfaceType::TypeValuedMemberProjection { subject, .. } => vec![*subject],
    }
}

#[cfg(test)]
mod tests {
    use crate::{InterfaceConstantProjection, InterfaceConstantTerm, InterfaceConstantTermId, InterfaceConstantValue, InterfaceConstantValueId, InterfaceConstantValueKind, InterfaceType, InterfaceTypeId};
    use bray_symbols::{DependencyWitnessCarrier, IntegerConstant};
    use crate::{
        InterfaceDependencyContract, InterfaceSemantics,
        InterfaceValidationLimits,
    };
    use bray_symbols::{DependencyStoredValue, DependencyStoredValuePath, SymbolOrdinal};
    use bray_symbols::{DependencyProjection, DependencyRequirement, DependencySubject, DependencySubjectRoot as Root};

    #[test]
    fn stored_values_require_physical_input_and_output_roots() {
        for (destination, source, valid) in [
            (Root::Result, Root::Parameter(SymbolOrdinal::new(0)), true),
            (Root::EvaluationStorage, Root::Parameter(SymbolOrdinal::new(0)), false),
            (Root::Result, Root::ScopedCapability(SymbolOrdinal::new(0)), false),
            (Root::Result, Root::Result, false),
        ] {
            let path = |root| DependencyStoredValuePath::new(DependencySubject::new(root, []), 0);

            let semantics = InterfaceSemantics {
                dependency_contracts: vec![InterfaceDependencyContract::new([])
                    .with_captured_values([crate::InterfaceNormalOutcome::new(None, [])
                        .with_storage([], [DependencyStoredValue::new(path(destination), [path(source)], true)])])].into(),
                ..InterfaceSemantics::default()
            };

            let result = semantics.validate_value_graph(0, 0, InterfaceValidationLimits::default());

            if valid { assert_eq!(result, Ok(())); }
            else { assert_eq!(result, Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency))); }
        }
    }

    #[test]
    fn outcomes_reject_contradictory_duplicates() {
        use bray_symbols::{
            CapturedReportPayload, CapturedValueTemplate, DependencyBorrowRelation, DependencyOwnedResult,
            DependencyReferenceKind, DependencyReferenceProvenance,
        };

        let parameter = |ordinal| DependencySubject::new(Root::Parameter(SymbolOrdinal::new(ordinal)), []);
        let result = DependencySubject::new(Root::Result, []);
        let path = |subject| DependencyStoredValuePath::new(subject, 0);
        let stored = |source| DependencyStoredValue::new(path(result.clone()), [path(parameter(source))], true);
        let relation = DependencyBorrowRelation::new(Some(parameter(0)), result.clone(), DependencyReferenceKind::Borrow);
        let payload = |complete| CapturedReportPayload { destination: result.clone(), requirements: [].into(), complete };

        let validate = |outcome: crate::InterfaceNormalOutcome| InterfaceSemantics {
            dependency_contracts: vec![InterfaceDependencyContract::new([]).with_captured_values([outcome])].into(),
            ..InterfaceSemantics::default()
        }.validate_value_graph(0, 0, InterfaceValidationLimits::default());

        let valid = crate::InterfaceNormalOutcome::new(None, [])
            .with_report_payloads([payload(true)])
            .with_storage([relation.clone()], [stored(0)]);

        assert_eq!(validate(valid.clone()), Ok(()));

        let mut writes = valid.clone();

        writes.bindings = [
            (parameter(0), CapturedValueTemplate::Unknown),
            (parameter(0), CapturedValueTemplate::Deferred { alternatives: [].into(), unknown: true }),
        ].into();

        let mut payloads = valid.clone();

        payloads.report_payloads = [payload(false), payload(true)].into();

        let mut stored_values = valid.clone();

        stored_values.stored_values = [stored(0), stored(1)].into();

        let mut references = valid.clone();

        references.references = [relation.clone().with_provenance(DependencyReferenceProvenance::Exact), relation].into();

        let mut ownership = valid;

        ownership.ownership = DependencyOwnedResult::Choice([].into());

        for outcome in [writes, payloads, stored_values, references, ownership] {
            assert_eq!(
                validate(outcome),
                Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Dependency)),
            );
        }
    }

    #[test]
    fn owned_transfer_outputs_reject_computation_even_without_a_callable() {

        let input = InterfaceConstantTermId::new(0);

        for (projection, valid) in [
            (
                InterfaceConstantProjection::TupleElement(SymbolOrdinal::new(0)),
                true,
            ),
            (
                InterfaceConstantProjection::ArrayElementOrdinal(SymbolOrdinal::new(0)),
                true,
            ),
            (InterfaceConstantProjection::NullableValue, true),
            (InterfaceConstantProjection::ArrayElement(input), false),
            (
                InterfaceConstantProjection::ArraySlice {
                    lower: None,
                    upper: None,
                },
                false,
            ),
        ] {
            let semantics = InterfaceSemantics {
                constant_terms: vec![InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(
                    0,
                ))]
                .into(),
                dependency_contracts: vec![InterfaceDependencyContract {
                    captured_values: [crate::InterfaceNormalOutcome::new(None, []).with_ownership(
                        bray_symbols::DependencyOwnedResult::Transfer(
                            bray_symbols::DependencyOwnedTransfer::new(input, [projection]),
                        ),
                    )].into(),
                    ..InterfaceDependencyContract::new([])
                }].into(),
                ..InterfaceSemantics::default()
            };

            assert_eq!(
                semantics
                    .validate_value_graph(0, 0, InterfaceValidationLimits::default())
                    .is_ok(),
                valid
            );
        }
    }

    #[test]
    fn carrier_array_paths_require_fixed_unsigned_ordinals() {

        for (kind, dynamic, valid) in [
            (
                InterfaceConstantValueKind::Integer(IntegerConstant::from_u64(0)),
                false,
                true,
            ),
            (
                InterfaceConstantValueKind::Integer(IntegerConstant::from_u64(u64::from(u32::MAX))),
                false,
                true,
            ),
            (
                InterfaceConstantValueKind::Integer(IntegerConstant::from_u64(
                    u64::from(u32::MAX) + 1,
                )),
                false,
                false,
            ),
            (InterfaceConstantValueKind::Boolean(false), false, false),
            (
                InterfaceConstantValueKind::Integer(IntegerConstant::from_u64(0)),
                true,
                false,
            ),
        ] {
            let term = if dynamic {
                InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(0))
            } else {
                InterfaceConstantTerm::Value(InterfaceConstantValueId::new(0))
            };

            let semantics = InterfaceSemantics {
                types: vec![InterfaceType::Tuple([].into())].into(),
                constant_values: vec![InterfaceConstantValue::new(InterfaceTypeId::new(0), kind)]
                    .into(),
                constant_terms: vec![term].into(),
                dependency_contracts: vec![InterfaceDependencyContract::new([]).with_captured_values([crate::InterfaceNormalOutcome::new(None, []).with_carriers([
                    DependencyWitnessCarrier::new(
                        InterfaceConstantTermId::new(0),
                        [DependencyProjection::Element(
                            InterfaceConstantTermId::new(0),
                        )],
                    ),
                ])])]
                .into(),
                ..InterfaceSemantics::default()
            };

            assert_eq!(
                semantics
                    .validate_value_graph(0, 0, InterfaceValidationLimits::default())
                    .is_ok(),
                valid
            );
        }
    }

    #[test]
    fn dependency_variables_must_address_an_enclosing_equation() {
        for (depth, ordinal, valid) in [(0, 0, true), (1, 0, false), (0, 1, false)] {
            let variable =
                DependencyRequirement::variable(depth, SymbolOrdinal::new(ordinal));

            let semantics = InterfaceSemantics {
                dependency_contracts: vec![InterfaceDependencyContract::new([
                    DependencyRequirement::fixed_point(
                        [vec![variable.clone()]],
                        [variable],
                    ),
                ])]
                .into(),
                ..InterfaceSemantics::default()
            };

            let result = semantics.validate_value_graph(0, 0, InterfaceValidationLimits::default());

            if valid {
                assert_eq!(result, Ok(()));
            } else {
                assert_eq!(
                    result,
                    Err(crate::semantic::codec::invalid_value(
                        crate::InterfaceValidationField::Dependency
                    ))
                );
            }
        }

        let semantics = InterfaceSemantics {
            dependency_contracts: vec![InterfaceDependencyContract::new([
                DependencyRequirement::variable(0, SymbolOrdinal::new(0)),
            ])]
            .into(),
            ..InterfaceSemantics::default()
        };

        assert!(
            semantics
                .validate_value_graph(0, 0, InterfaceValidationLimits::default())
                .is_err()
        );
    }
}

/// Checks an ownership layout's nesting and that its paths select owned storage, not elements.
fn validate_owned_result(
    result: &bray_symbols::DependencyOwnedResult<InterfaceConstantProjection, crate::InterfaceConstantTermId>,
    limits: InterfaceValidationLimits,
) -> Result<(), InterfaceValidationError> {
    let mut pending = vec![(result, 1_u64)];

    while let Some((result, depth)) = pending.pop() {
        limits.check(InterfaceLimit::SemanticTypeDepth, depth)?;

        match result {
            bray_symbols::DependencyOwnedResult::Transfer(transfer) => {
                if transfer.output().iter().any(selects_element) {
                    return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Reference));
                }

                let mut masks = vec![(transfer.preservation(), depth.saturating_add(1))];

                while let Some((mask, depth)) = masks.pop() {
                    limits.check(InterfaceLimit::SemanticTypeDepth, depth)?;
                    limits.check(InterfaceLimit::RecordCount, saturating_u64(mask.children().len()))?;

                    for (projection, child) in mask.children() {
                        if selects_element(projection) {
                            return Err(crate::semantic::codec::invalid_value(crate::InterfaceValidationField::Reference));
                        }

                        masks.push((child, depth.saturating_add(1)));
                    }
                }
            }
            bray_symbols::DependencyOwnedResult::Case { result, .. } => {
                pending.push((result, depth.saturating_add(1)))
            }
            bray_symbols::DependencyOwnedResult::All(values)
            | bray_symbols::DependencyOwnedResult::Choice(values) => {
                pending.extend(values.iter().map(|value| (value, depth.saturating_add(1))))
            }
        }
    }

    Ok(())
}

const fn selects_element(projection: &InterfaceConstantProjection) -> bool {
    matches!(projection, InterfaceConstantProjection::ArrayElement(_) | InterfaceConstantProjection::ArraySlice { .. })
}
