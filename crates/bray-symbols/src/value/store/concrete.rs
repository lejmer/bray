use std::collections::HashSet;
use std::convert::Infallible;

use super::super::{
    CallableInstanceId, ConstantTermData, ConstantTermId, ConstantValueId, ConstantValueKind,
    DependencyContractTemplateId, GenericArgument, GenericSubstitutionId, ImplementationInstanceId,
    SemanticValueStoreId, TraitApplicationId, TypeData, TypeId,
};
use super::table::SemanticTables;
use crate::{
    ImplementationRequirementKey, SemanticSymbol, SemanticValue, SemanticVisitor,
    StaticReferenceId, StaticReferenceSelection, SymbolIds,
};

pub(super) fn substitution_is_concrete(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    root: GenericSubstitutionId,
) -> bool {
    is_concrete(tables, store, ConcreteWork::Substitution(root))
}

pub(super) fn type_is_concrete(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    root: TypeId,
) -> bool {
    is_concrete(tables, store, ConcreteWork::Type(root))
}

pub(super) fn constant_term_is_closed(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    root: ConstantTermId,
) -> bool {
    is_concrete(tables, store, ConcreteWork::Term(root, TermScope::Value))
}

fn is_concrete(tables: &SemanticTables, store: SemanticValueStoreId, root: ConcreteWork) -> bool {
    let closed_terms = matches!(root, ConcreteWork::Term(..));
    let mut pending = vec![root];

    let mut terms = HashSet::new();
    let mut types = HashSet::new();
    let mut substitutions = HashSet::new();
    let mut trait_applications = HashSet::new();
    let mut dependency_contracts = HashSet::new();

    while let Some(work) = pending.pop() {
        match work {
            ConcreteWork::Term(id, scope) if terms.insert((id, scope)) => {
                let nested = |term| ConcreteWork::Term(term, scope);

                match tables.constant_terms.get(store, id) {
                    ConstantTermData::Parameter(_) => return false,
                    ConstantTermData::CallableArgument(_) | ConstantTermData::TargetProperty(_) => {
                        if scope == TermScope::Value {
                            return false;
                        }
                    }
                    ConstantTermData::Value(value) => {
                        if !append_closed_value_type(tables, store, *value, &mut pending) {
                            return false;
                        }
                    }
                    ConstantTermData::IntegerLiteral { .. } => {}
                    ConstantTermData::Typed { term, ty } => {
                        pending.push(ConcreteWork::Type(*ty));
                        pending.push(nested(*term));
                    }
                    ConstantTermData::Unary { operand, .. }
                    | ConstantTermData::NullablePresent(operand)
                    | ConstantTermData::VariantTest {
                        subject: operand, ..
                    } => {
                        pending.push(nested(*operand));
                    }
                    ConstantTermData::Conversion { operand, target } => {
                        pending.push(ConcreteWork::Type(*target));
                        pending.push(nested(*operand));
                    }
                    ConstantTermData::RepeatedArray {
                        value: left,
                        count: right,
                    }
                    | ConstantTermData::Binary { left, right, .. } => {
                        pending.push(nested(*left));
                        pending.push(nested(*right));
                    }
                    ConstantTermData::Tuple(elements) | ConstantTermData::Array(elements) => {
                        pending.extend(elements.iter().copied().map(nested));
                    }
                    ConstantTermData::Product(fields) => {
                        pending.extend(
                            fields
                                .iter()
                                .map(|field| nested(*field.value())),
                        );
                    }
                    ConstantTermData::Union { fields, .. } => {
                        pending.extend(
                            fields
                                .iter()
                                .map(|field| nested(*field.value())),
                        );
                    }
                    ConstantTermData::TraitConstant { requirement, .. } => {
                        pending.push(ConcreteWork::Type(requirement.subject()));

                        pending.push(ConcreteWork::TraitApplication(
                            requirement.trait_application(),
                        ));
                    }
                    ConstantTermData::DefinitionApplication {
                        substitution,
                        selected_implementation,
                        ..
                    } => {
                        pending.push(ConcreteWork::Substitution(*substitution));

                        if let Some(implementation) = selected_implementation {
                            let implementation =
                                tables.implementation_instances.get(store, *implementation);

                            pending.push(ConcreteWork::Substitution(implementation.substitution()));
                        }
                    }
                    ConstantTermData::Call {
                        callable,
                        arguments,
                        selected_implementation,
                        implementation_witnesses,
                    } => {
                        let callable = tables.callable_instances.get(store, *callable);

                        pending.push(ConcreteWork::Substitution(callable.substitution()));
                        pending.extend(arguments.iter().copied().map(nested));

                        for implementation in implementation_witnesses
                            .iter()
                            .copied()
                            .chain(*selected_implementation)
                        {
                            let implementation =
                                tables.implementation_instances.get(store, implementation);

                            pending.push(ConcreteWork::Substitution(implementation.substitution()));
                        }
                    }
                    ConstantTermData::PredicateCall {
                        predicate,
                        arguments,
                    } => {
                        pending.push(ConcreteWork::Substitution(predicate.substitution()));
                        pending.extend(arguments.iter().copied().map(nested));
                    }
                    ConstantTermData::Projection(projection) => {
                        pending.push(nested(projection.subject()));
                        pending.extend(projection.kind().term_references().map(nested));
                    }
                }
            }
            ConcreteWork::Type(id) if types.insert(id) => {
                let data = tables.types.get(store, id);

                match data {
                    TypeData::Error
                    | TypeData::TypeParameter(_)
                    | TypeData::ContextualSelf(_)
                    | TypeData::TypeValuedMemberProjection { .. } => {
                        return false;
                    }
                    TypeData::ExactInteger { .. } => {}
                    TypeData::Named { substitution, .. } => {
                        pending.push(ConcreteWork::Substitution(*substitution));
                    }
                    TypeData::Tuple(elements) => {
                        pending.extend(elements.iter().copied().map(ConcreteWork::Type));
                    }
                    TypeData::Array { element, length } => {
                        pending.push(ConcreteWork::Type(*element));

                        if closed_terms {
                            pending.push(ConcreteWork::Term(*length, TermScope::Value));
                        } else if !append_closed_array_length_type(
                            tables,
                            store,
                            *length,
                            &mut pending,
                        ) {
                            return false;
                        }
                    }
                    TypeData::FlexibleArray(target)
                    | TypeData::Slice(target)
                    | TypeData::Generator(target)
                    | TypeData::Nullable(target)
                    | TypeData::Borrow { target, .. } => {
                        pending.push(ConcreteWork::Type(*target));
                    }
                    TypeData::TraitView(application) => {
                        pending.push(ConcreteWork::TraitApplication(*application));
                    }
                    TypeData::OwnedIndirection { storage, target } => {
                        pending.push(ConcreteWork::Type(*storage));
                        pending.push(ConcreteWork::Type(*target));
                    }
                    TypeData::Callable(callable) => {
                        pending.extend(
                            callable
                                .parameters()
                                .iter()
                                .map(|parameter| ConcreteWork::Type(parameter.ty())),
                        );

                        pending.push(ConcreteWork::Type(callable.result()));

                        let Ok(()) = callable.phase_behaviors().visit(&mut ContractReferences {
                            tables,
                            store,
                            pending: &mut pending,
                        });
                    }
                }
            }
            ConcreteWork::Substitution(id) if substitutions.insert(id) => {
                let substitution = tables.substitutions.get(store, id);

                for binding in substitution.bindings() {
                    match binding.argument() {
                        GenericArgument::Type(ty) => pending.push(ConcreteWork::Type(ty)),
                        GenericArgument::Constant(term) if closed_terms => {
                            pending.push(ConcreteWork::Term(term, TermScope::Value));
                        }
                        GenericArgument::Constant(term) => {
                            let ConstantTermData::Value(value) =
                                tables.constant_terms.get(store, term)
                            else {
                                return false;
                            };

                            if !append_closed_value_type(tables, store, *value, &mut pending) {
                                return false;
                            }
                        }
                    }
                }
            }
            ConcreteWork::TraitApplication(id) if trait_applications.insert(id) => {
                let application = tables.trait_applications.get(store, id);

                pending.push(ConcreteWork::Substitution(application.substitution()));
            }
            ConcreteWork::DependencyContract(id) if dependency_contracts.insert(id) => {
                let Ok(()) = tables.dependency_contracts.get(store, id).visit(
                    &mut ContractReferences {
                        tables,
                        store,
                        pending: &mut pending,
                    },
                );
            }
            ConcreteWork::Term(..)
            | ConcreteWork::Type(_)
            | ConcreteWork::Substitution(_)
            | ConcreteWork::TraitApplication(_)
            | ConcreteWork::DependencyContract(_) => {}
        }
    }

    true
}

fn append_closed_array_length_type(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    mut term: ConstantTermId,
    pending: &mut Vec<ConcreteWork>,
) -> bool {
    loop {
        match tables.constant_terms.get(store, term) {
            ConstantTermData::IntegerLiteral { .. } => return true,
            ConstantTermData::Typed { term: inner, ty } => {
                pending.push(ConcreteWork::Type(*ty));
                term = *inner;
            }
            ConstantTermData::Value(value) => {
                return append_closed_value_type(tables, store, *value, pending);
            }
            _ => return false,
        }
    }
}

fn append_closed_value_type(
    tables: &SemanticTables,
    store: SemanticValueStoreId,
    value: ConstantValueId,
    pending: &mut Vec<ConcreteWork>,
) -> bool {
    let value = tables.constant_values.get(store, value);

    if matches!(value.kind(), ConstantValueKind::Error) {
        return false;
    }

    pending.push(ConcreteWork::Type(value.ty()));

    true
}

enum ConcreteWork {
    Term(ConstantTermId, TermScope),
    Type(TypeId),
    Substitution(GenericSubstitutionId),
    TraitApplication(TraitApplicationId),
    DependencyContract(DependencyContractTemplateId),
}

/// Where a constant term occurs.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum TermScope {
    /// A value that must be known on its own.
    Value,
    /// A callable type's contract, which may refer to call arguments and the target.
    Contract,
}

/// Collects what the contract of a callable type refers to.
struct ContractReferences<'a> {
    tables: &'a SemanticTables,
    store: SemanticValueStoreId,
    pending: &'a mut Vec<ConcreteWork>,
}

impl SemanticVisitor<SymbolIds> for ContractReferences<'_> {
    type Error = Infallible;

    fn variant(&mut self, _tag: u32) -> Result<(), Infallible> {
        Ok(())
    }

    fn word(&mut self, _value: u32) -> Result<(), Infallible> {
        Ok(())
    }

    fn count(&mut self, _count: usize) -> Result<(), Infallible> {
        Ok(())
    }

    fn ty(&mut self, id: &TypeId) -> Result<(), Infallible> {
        self.pending.push(ConcreteWork::Type(*id));

        Ok(())
    }

    fn constant_term(&mut self, id: &ConstantTermId) -> Result<(), Infallible> {
        self.pending
            .push(ConcreteWork::Term(*id, TermScope::Contract));

        Ok(())
    }

    fn substitution(&mut self, id: &GenericSubstitutionId) -> Result<(), Infallible> {
        self.pending.push(ConcreteWork::Substitution(*id));

        Ok(())
    }

    fn trait_application(&mut self, id: &TraitApplicationId) -> Result<(), Infallible> {
        self.pending.push(ConcreteWork::TraitApplication(*id));

        Ok(())
    }

    fn dependency_contract(
        &mut self,
        id: &DependencyContractTemplateId,
    ) -> Result<(), Infallible> {
        self.pending.push(ConcreteWork::DependencyContract(*id));

        Ok(())
    }

    fn callable_instance(&mut self, id: &CallableInstanceId) -> Result<(), Infallible> {
        let callable = self.tables.callable_instances.get(self.store, *id);

        self.substitution(&callable.substitution())
    }

    fn implementation_instance(&mut self, id: &ImplementationInstanceId) -> Result<(), Infallible> {
        let implementation = self.tables.implementation_instances.get(self.store, *id);

        self.substitution(&implementation.substitution())
    }

    fn implementation_requirement(
        &mut self,
        id: &ImplementationRequirementKey,
    ) -> Result<(), Infallible> {
        self.ty(&id.subject())?;

        self.trait_application(&id.trait_application())
    }

    fn symbol<S: SemanticSymbol>(&mut self, _id: &S) -> Result<(), Infallible> {
        Ok(())
    }

    fn static_reference(&mut self, id: &StaticReferenceId) -> Result<(), Infallible> {
        self.static_selection(self.tables.statics.get(self.store, *id))
    }

    fn static_selection(&mut self, selection: &StaticReferenceSelection) -> Result<(), Infallible> {
        self.substitution(&selection.substitution())
    }
}
