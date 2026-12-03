use std::collections::HashSet;

use super::super::{
    ConstantTermData, ConstantTermId, ConstantValueId, ConstantValueKind,
    DependencyContractTemplateId, GenericArgument, GenericSubstitutionId, SemanticValueStoreId,
    TraitApplicationId, TypeData, TypeId,
};
use super::table::SemanticTables;
use crate::{SemanticReference, SemanticValue, SymbolIds};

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

        match work {
            ConcreteWork::Value(id) => {
                let value = tables.constant_values.get(store, id);

                if matches!(value.kind(), ConstantValueKind::Error) {
                    return false;
                }

                references.add(SemanticReference::Type(value.ty()));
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

                references.add_all(term);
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
                }
                ty => references.add_all(ty),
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
            }
            ConcreteWork::TraitApplication(id) => references.add_all(tables.trait_applications.get(store, id)),
            ConcreteWork::DependencyContract(id) => references.add_all(tables.dependency_contracts.get(store, id)),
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

/// Schedules what one semantic value refers to.
struct References<'a> {
    tables: &'a SemanticTables,
    store: SemanticValueStoreId,
    scope: TermScope,
    pending: &'a mut Vec<ConcreteWork>,
}

impl References<'_> {
    fn add_all(&mut self, value: &impl SemanticValue<SymbolIds>) {
        value.references(|reference| self.add(reference));
    }

    fn add(&mut self, reference: SemanticReference) {
        let work = match reference {
            SemanticReference::Type(id) => ConcreteWork::Type(id),
            SemanticReference::ConstantValue(id) => ConcreteWork::Value(id),
            SemanticReference::ConstantTerm(id) => ConcreteWork::Term(id, self.scope),
            SemanticReference::Substitution(id) => ConcreteWork::Substitution(id),
            SemanticReference::TraitApplication(id) => ConcreteWork::TraitApplication(id),
            SemanticReference::DependencyContract(id) => ConcreteWork::DependencyContract(id),
            SemanticReference::CallableInstance(id) => {
                ConcreteWork::Substitution(self.tables.callable_instances.get(self.store, id).substitution())
            }
            SemanticReference::ImplementationInstance(id) => {
                ConcreteWork::Substitution(self.tables.implementation_instances.get(self.store, id).substitution())
            }
            SemanticReference::ImplementationRequirement(id) => {
                self.pending.push(ConcreteWork::Type(id.subject()));

                ConcreteWork::TraitApplication(id.trait_application())
            }
            SemanticReference::StaticReference(id) => return self.add_all(self.tables.statics.get(self.store, id)),
            SemanticReference::Symbol(_) => return,
        };

        self.pending.push(work);
    }
}
