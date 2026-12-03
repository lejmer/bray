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
    let mut seen = HashSet::new();
    let mut pending = vec![root];

    while let Some(work) = pending.pop() {
        if !seen.insert(work) {
            continue;
        }

        let mut references = References {
            tables,
            store,
            scope: TermScope::Contract,
            pending: &mut pending,
        };

        let Ok(()) = match work {
            ConcreteWork::Value(id) => {
                let value = tables.constant_values.get(store, id);

                if matches!(value.kind(), ConstantValueKind::Error) {
                    return false;
                }

                references.ty(&value.ty())
            }
            ConcreteWork::Term(id, scope) => {
                let term = tables.constant_terms.get(store, id);

                let is_open = match term {
                    ConstantTermData::Parameter(_) => true,
                    ConstantTermData::CallableArgument(_) | ConstantTermData::TargetProperty(_) => {
                        scope == TermScope::Value
                    }
                    _ => false,
                };

                if is_open {
                    return false;
                }

                references.scope = scope;

                term.visit(&mut references)
            }
            ConcreteWork::Type(id) => match tables.types.get(store, id) {
                TypeData::Error
                | TypeData::TypeParameter(_)
                | TypeData::ContextualSelf(_)
                | TypeData::TypeValuedMemberProjection { .. } => return false,
                TypeData::Array { element, length } => {
                    if closed_terms {
                        pending.push(ConcreteWork::Term(*length, TermScope::Value));
                    } else if !append_closed_array_length_type(tables, store, *length, &mut pending)
                    {
                        return false;
                    }

                    pending.push(ConcreteWork::Type(*element));

                    Ok(())
                }
                ty => ty.visit(&mut references),
            },
            ConcreteWork::Substitution(id) => {
                for binding in tables.substitutions.get(store, id).bindings() {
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

                            pending.push(ConcreteWork::Value(*value));
                        }
                    }
                }

                Ok(())
            }
            ConcreteWork::TraitApplication(id) => tables
                .trait_applications
                .get(store, id)
                .visit(&mut references),
            ConcreteWork::DependencyContract(id) => tables
                .dependency_contracts
                .get(store, id)
                .visit(&mut references),
        };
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
                pending.push(ConcreteWork::Value(*value));

                return true;
            }
            _ => return false,
        }
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum ConcreteWork {
    Value(ConstantValueId),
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

/// Collects what one semantic value refers to.
struct References<'a> {
    tables: &'a SemanticTables,
    store: SemanticValueStoreId,
    scope: TermScope,
    pending: &'a mut Vec<ConcreteWork>,
}

impl SemanticVisitor<SymbolIds> for References<'_> {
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

    fn constant_value(&mut self, id: &ConstantValueId) -> Result<(), Infallible> {
        self.pending.push(ConcreteWork::Value(*id));

        Ok(())
    }

    fn constant_term(&mut self, id: &ConstantTermId) -> Result<(), Infallible> {
        self.pending.push(ConcreteWork::Term(*id, self.scope));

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
