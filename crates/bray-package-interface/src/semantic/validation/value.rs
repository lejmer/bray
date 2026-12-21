use bray_symbols::{SemanticReference, SemanticValue};

use crate::{
    InterfaceIds, InterfaceLimit, InterfaceSemantics, InterfaceTypeId, InterfaceValidationError,
    InterfaceValidationLimits, PackageInterfaceSurface,
};

use bray_diagnostics::DiagnosticInterfaceSemanticRule as Rule;

use super::lookup::declaration_subject;
use super::saturating_u64;
use super::surface::{validate_index, validate_symbol};
use crate::InterfaceValidationField as Field;
use crate::semantic::codec::broken_rule;
use crate::semantic::model::{InterfaceConstantTerm, InterfaceConstantValueKind, InterfaceType};

impl InterfaceSemantics {
    pub(super) fn validate_value_graph(
        &self,
        symbol_count: usize,
        dependency_count: usize,
        limits: InterfaceValidationLimits,
    ) -> Result<(), InterfaceValidationError> {
        self.validate_all_references(&self.substitutions, symbol_count, dependency_count)?;
        self.validate_all_references(&self.trait_applications, symbol_count, dependency_count)?;
        self.validate_all_references(&self.callable_instances, symbol_count, dependency_count)?;
        self.validate_all_references(&self.implementation_instances, symbol_count, dependency_count)?;
        self.validate_all_references(&self.types, symbol_count, dependency_count)?;

        for ty in &*self.types {
            if let InterfaceType::Callable(callable) = ty {
                for parameter in callable.parameters() {
                    limits.check(InterfaceLimit::StringLength, saturating_u64(parameter.name().as_str().len()))?;
                }

                self.validate_phase_behaviors(callable.phase_behaviors())?;
            }
        }

        validate_type_depth(self, limits)?;

        self.validate_all_references(&self.constant_values, symbol_count, dependency_count)?;
        self.validate_all_references(&self.constant_terms, symbol_count, dependency_count)?;

        for value in &*self.constant_values {
            if let InterfaceConstantValueKind::String(value) = value.kind() {
                limits.check(InterfaceLimit::StringLength, saturating_u64(value.len()))?;
            }
        }

        for term in &*self.constant_terms {
            if let InterfaceConstantTerm::IntegerLiteral { value, .. } = term {
                limits.check(InterfaceLimit::BlobLength, saturating_u64(value.magnitude().len()))?;
            }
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
        let mut result = Ok(());

        value.references(|reference| {
            if result.is_ok() {
                result = self.validate_reference(reference, symbol_count, dependency_count);
            }
        });

        result
    }

    fn validate_reference(
        &self,
        reference: SemanticReference<InterfaceIds>,
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        match reference {
            SemanticReference::Type(id) => validate_index(Field::Type, id.raw(), self.types.len()),
            SemanticReference::ConstantValue(id) => {
                validate_index(Field::ConstantValue, id.raw(), self.constant_values.len())
            }
            SemanticReference::ConstantTerm(id) => {
                validate_index(Field::ConstantTerm, id.raw(), self.constant_terms.len())
            }
            SemanticReference::Substitution(id) => {
                validate_index(Field::Substitution, id.raw(), self.substitutions.len())
            }
            SemanticReference::TraitApplication(id) => {
                validate_index(Field::TraitApplication, id.raw(), self.trait_applications.len())
            }
            SemanticReference::CallableInstance(id) => {
                validate_index(Field::CallableInstance, id.raw(), self.callable_instances.len())
            }
            SemanticReference::ImplementationInstance(id) => {
                validate_index(Field::ImplementationInstance, id.raw(), self.implementation_instances.len())
            }
            SemanticReference::ImplementationRequirement((subject, application)) => {
                validate_index(Field::Type, subject.raw(), self.types.len())?;

                validate_index(Field::TraitApplication, application.raw(), self.trait_applications.len())
            }
            SemanticReference::StaticReference(id) => self.validate_references(&id, symbol_count, dependency_count),
            SemanticReference::Symbol(id) => validate_symbol(&id, symbol_count, dependency_count),
        }
    }

    pub(in crate::semantic::validation) fn validate_all_references<T: SemanticValue<InterfaceIds>>(
        &self,
        values: &[T],
        symbol_count: usize,
        dependency_count: usize,
    ) -> Result<(), InterfaceValidationError> {
        values
            .iter()
            .try_for_each(|value| self.validate_references(value, symbol_count, dependency_count))
    }

    /// Checks that a callable instance names a callable definition with its own substitution.
    pub(in crate::semantic::validation) fn validate_callable_instance(
        &self,
        instance: crate::InterfaceCallableInstanceId,
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        let instance = self.callable_instance_at(instance)?;

        let substitution = self.substitution_at(instance.substitution())?;

        if !super::surface::validate_symbol_kind(&instance.definition(), surface)?.is_callable() {
            return Err(broken_rule(
                Rule::CallTargetNotCallable,
                declaration_subject(&instance.definition()),
            ));
        }

        if substitution.owner() != instance.definition() {
            return Err(broken_rule(
                Rule::SubstitutionOwner,
                declaration_subject(&instance.definition()),
            ));
        }

        Ok(())
    }
}

fn validate_type_depth(
    semantics: &InterfaceSemantics,
    limits: InterfaceValidationLimits,
) -> Result<(), InterfaceValidationError> {
    let field = crate::InterfaceValidationField::Type;

    let depth = interface_type_graph_depth(&semantics.types).map_err(|error| match error {
        InterfaceTypeGraphError::MissingReference(index) => {
            crate::semantic::codec::malformed(crate::InterfaceMalformedCause::InvalidReference {
                field,
                index: u64::from(index),
                available: semantics.types.len() as u64,
            })
        }
        InterfaceTypeGraphError::Cycle(index) => {
            crate::semantic::codec::malformed(crate::InterfaceMalformedCause::Cycle { field, index: index as u64 })
        }
    })?;

    limits.check(InterfaceLimit::SemanticTypeDepth, depth)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::semantic) enum InterfaceTypeGraphError {
    MissingReference(u32),
    /// The type at this index reaches itself.
    Cycle(usize),
}

pub(in crate::semantic) fn interface_type_graph_depth(types: &[InterfaceType]) -> Result<u64, InterfaceTypeGraphError> {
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
                        return Err(InterfaceTypeGraphError::Cycle(child));
                    };

                    depth = depth.max(child_depth.saturating_add(1));
                }

                states[index] = VisitState::Complete(depth);
                maximum = maximum.max(depth);

                continue;
            }

            match states[index] {
                VisitState::Complete(_) => continue,
                VisitState::Visiting => return Err(InterfaceTypeGraphError::Cycle(index)),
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
                        return Err(InterfaceTypeGraphError::Cycle(index));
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
        | InterfaceType::Borrow { target: element, .. } => vec![*element],
        InterfaceType::OwnedIndirection { storage, target } => vec![*storage, *target],
        InterfaceType::Callable(callable) => callable
            .parameters()
            .iter()
            .map(|parameter| parameter.ty())
            .chain([callable.result()])
            .collect(),
        InterfaceType::Error
        | InterfaceType::ExactInteger { .. }
        | InterfaceType::Named { .. }
        | InterfaceType::TypeParameter(_)
        | InterfaceType::ContextualSelf(_)
        | InterfaceType::TraitView(_) => Vec::new(),
        InterfaceType::TypeValuedMemberProjection { subject, .. } => vec![*subject],
    }
}
