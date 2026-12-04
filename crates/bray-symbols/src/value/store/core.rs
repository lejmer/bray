use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use crate::{
    GenericArgument, GenericOwnerId, GenericParameterSymbolId, NamedTypeSymbolId,
    SemanticReference, SemanticValue, SymbolGraph,
};

use super::{
    super::{
        CallableInstanceData, CallableInstanceId, ConstantTermData, ConstantTermId,
        ConstantValueData, ConstantValueId, ConstantValueKind, DependencyContractTemplateData,
        DependencyContractTemplateId, GenericSubstitutionData, GenericSubstitutionId,
        ImplementationInstanceData, ImplementationInstanceId, IntegerConstant,
        SemanticValueStoreCreateError, SemanticValueStoreError, SemanticValueStoreId,
        TraitApplicationData, TraitApplicationId, TypeData, TypeId,
    },
    table::SemanticTables,
};

#[cfg(test)]
use super::validation::{
    validate_application, validate_constant_term_data, validate_constant_value_data,
    validate_dependency_template_data, validate_value,
};

static NEXT_STORE_ID: AtomicU32 = AtomicU32::new(1);

/// A thread-safe canonical store for immutable semantic values.
///
/// Values are structurally interned. Equal data returns one exact typed ID within this store.
/// A fork accepts inherited IDs while remaining independent from subsequent parent mutations.
/// Callers supply well-formed values referencing IDs issued here or inherited when forking.
/// Looking up an unknown ID panics because it violates that compiler contract.
pub struct SemanticValueStore {
    id: SemanticValueStoreId,
    tables: SemanticTables,
}

impl SemanticValueStore {
    /// Returns the type beneath every borrow layer without granting access authority.
    pub fn unborrowed_type(&self, mut ty: TypeId) -> TypeId {
        loop {
            let data = self.type_data(ty);

            let TypeData::Borrow { target, .. } = data else {
                return ty;
            };

            ty = *target;
        }
    }

    /// Interns a named type using its declaration's generic parameters as open arguments.
    pub fn intern_open_named_type(
        &self,
        symbols: &SymbolGraph,
        definition: NamedTypeSymbolId,
    ) -> Result<Option<TypeId>, SemanticValueStoreError> {
        let (type_parameters, const_parameters) = match definition {
            NamedTypeSymbolId::Struct(id) => {
                let Some(symbol) = symbols.structure(id) else {
                    return Ok(None);
                };

                (
                    symbol.generic_type_parameters(),
                    symbol.generic_const_parameters(),
                )
            }
            NamedTypeSymbolId::Union(id) => {
                let Some(symbol) = symbols.union(id) else {
                    return Ok(None);
                };

                (
                    symbol.generic_type_parameters(),
                    symbol.generic_const_parameters(),
                )
            }
        };

        let mut parameters = type_parameters
            .iter()
            .copied()
            .map(GenericParameterSymbolId::Type)
            .chain(
                const_parameters
                    .iter()
                    .copied()
                    .map(GenericParameterSymbolId::Const),
            )
            .collect::<Vec<_>>();

        parameters.sort_by_key(|parameter| match parameter {
            GenericParameterSymbolId::Type(parameter) => symbols
                .generic_type_parameter(*parameter)
                .map(|parameter| parameter.ordinal()),
            GenericParameterSymbolId::Const(parameter) => symbols
                .generic_const_parameter(*parameter)
                .map(|parameter| parameter.ordinal()),
        });

        self.intern_open_named_type_from_parameters(definition, &parameters).map(Some)
    }

    /// Interns a named type with the exact generic parameters of its checked declaration in declaration order.
    pub fn intern_open_named_type_from_parameters(
        &self,
        definition: NamedTypeSymbolId,
        parameters: &[GenericParameterSymbolId],
    ) -> Result<TypeId, SemanticValueStoreError> {
        let owner = GenericOwnerId::try_new(definition.into_any()).expect("named type symbols are generic owners");

        let arguments = parameters.iter().copied()
            .map(|parameter| self.intern_generic_parameter_argument(parameter))
            .collect::<Result<Vec<_>, _>>()?;

        let substitution = GenericSubstitutionData::try_new(owner, parameters.iter().copied(), arguments)
            .expect("declared generic parameters match their open arguments");

        let substitution = self.intern_generic_substitution(substitution)?;

        self.intern_type(TypeData::Named {
            definition,
            substitution,
        })
    }

    /// Interns a named type whose declaration has no generic parameters.
    pub fn intern_non_generic_named_type(
        &self,
        definition: NamedTypeSymbolId,
    ) -> Result<TypeId, SemanticValueStoreError> {
        self.intern_open_named_type_from_parameters(definition, &[])
    }

    /// Creates an empty semantic value store with a process-unique checking identity.
    pub fn try_new() -> Result<Self, SemanticValueStoreCreateError> {
        Ok(Self {
            id: next_store_id()?,
            tables: SemanticTables::new(),
        })
    }

    /// Creates an independent store that can read values inherited from this store.
    pub fn fork(&self) -> Result<Self, SemanticValueStoreCreateError> {
        Ok(Self {
            id: next_store_id()?,
            tables: self.tables.fork(),
        })
    }

    /// Returns the identity used for values first interned by this store.
    pub const fn id(&self) -> SemanticValueStoreId {
        self.id
    }

    /// Interns one canonical semantic type.
    pub fn intern_type(&self, data: TypeData) -> Result<TypeId, SemanticValueStoreError> {
        #[cfg(test)]
        validate_value(&self.tables, self.id, &data);

        self.tables.types.intern(self.id, data)
    }

    /// Interns the open semantic argument represented by one generic parameter.
    pub fn intern_generic_parameter_argument(
        &self,
        parameter: GenericParameterSymbolId,
    ) -> Result<GenericArgument, SemanticValueStoreError> {
        match parameter {
            GenericParameterSymbolId::Type(parameter) => self
                .intern_type(TypeData::TypeParameter(parameter))
                .map(GenericArgument::Type),
            GenericParameterSymbolId::Const(parameter) => self
                .intern_constant_term(ConstantTermData::Parameter(parameter))
                .map(GenericArgument::Constant),
        }
    }

    /// Returns immutable data for a type issued by this store.
    pub fn type_data(&self, id: TypeId) -> &TypeData {
        self.tables.types.get(self.id, id)
    }

    /// Interns one canonical fully evaluated constant value.
    pub fn intern_constant_value(
        &self,
        data: ConstantValueData,
    ) -> Result<ConstantValueId, SemanticValueStoreError> {
        #[cfg(test)]
        validate_constant_value_data(&self.tables, self.id, &data);

        self.tables.constant_values.intern(self.id, data)
    }

    /// Interns the recovery constant value for one semantic type.
    pub fn intern_error_constant_value(
        &self,
        ty: TypeId,
    ) -> Result<ConstantValueId, SemanticValueStoreError> {
        self.intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Error))
    }

    /// Returns the immutable referent of a constant observation without reading runtime storage.
    pub fn observed_constant_value(&self, mut value: ConstantValueId) -> ConstantValueId {
        while let ConstantValueKind::Borrowed(referent) = self.constant_value_data(value).kind() {
            value = *referent;
        }

        value
    }

    /// Returns immutable data for a constant value issued by this store.
    pub fn constant_value_data(&self, id: ConstantValueId) -> &ConstantValueData {
        self.tables.constant_values.get(self.id, id)
    }

    /// Returns a shared handle to a constant value issued by this store, for values that outlive the read.
    pub fn shared_constant_value_data(&self, id: ConstantValueId) -> Arc<ConstantValueData> {
        Arc::clone(self.tables.constant_values.shared(self.id, id))
    }

    /// Interns one canonical checked constant term.
    pub fn intern_constant_term(
        &self,
        data: ConstantTermData,
    ) -> Result<ConstantTermId, SemanticValueStoreError> {
        #[cfg(test)]
        validate_constant_term_data(&self.tables, self.id, &data);

        self.tables.constant_terms.intern(self.id, data)
    }

    /// Interns a condition that holds when all of the given ones do, or none for no conditions.
    pub fn intern_conjunction(
        &self,
        conditions: impl IntoIterator<Item = ConstantTermId>,
    ) -> Option<ConstantTermId> {
        conditions.into_iter().reduce(|left, right| {
            self.intern_constant_term(ConstantTermData::Binary {
                operation: crate::ConstantBinaryOperation::LogicalAnd,
                left,
                right,
            }).expect("joined conditions belong to this store")
        })
    }

    /// Returns immutable data for a constant term issued by this store.
    pub fn constant_term_data(&self, id: ConstantTermId) -> &ConstantTermData {
        self.tables.constant_terms.get(self.id, id)
    }

    /// Returns whether a term has no unresolved inputs or generic arguments.
    ///
    /// Closed terms may still require checked evaluation and can fail during that evaluation.
    pub fn constant_term_is_closed(&self, id: ConstantTermId) -> bool {
        super::concrete::constant_term_is_closed(&self.tables, self.id, id)
    }

    /// Returns the integer represented by a checked constant term when it is already known.
    pub fn constant_term_integer(&self, id: ConstantTermId) -> Option<IntegerConstant> {
        let data = self.constant_term_data(id);

        match data {
            ConstantTermData::Typed { term, .. } => self.constant_term_integer(*term),
            ConstantTermData::IntegerLiteral { value, .. } => Some(value.clone()),
            ConstantTermData::Value(value) => {
                let value = self.constant_value_data(*value);

                let ConstantValueKind::Integer(value) = value.kind() else {
                    return None;
                };

                Some(value.clone())
            }
            _ => None,
        }
    }

    /// Interns the full specialization and target of one selected static.
    pub fn intern_static_reference(
        &self, selection: crate::StaticReferenceSelection,
    ) -> Result<crate::StaticReferenceId, SemanticValueStoreError> {
        self.tables.statics.intern(self.id, selection)
    }

    /// Returns the selected static reference issued by this store.
    pub fn static_reference(&self, id: crate::StaticReferenceId) -> &crate::StaticReferenceSelection {
        self.tables.statics.get(self.id, id)
    }

    /// Reports every ID that the referenced value names where it is written. A callable type's contract and
    /// the contents of a constant value are defined elsewhere.
    pub fn written_references(&self, reference: SemanticReference, mut report: impl FnMut(SemanticReference)) {
        match reference {
            SemanticReference::Type(id) => match self.type_data(id) {
                TypeData::Callable(callable) => {
                    for parameter in callable.parameters() {
                        report(SemanticReference::Type(parameter.ty()));
                    }

                    report(SemanticReference::Type(callable.result()));
                }
                ty => ty.references(report),
            },
            SemanticReference::ConstantValue(id) => report(SemanticReference::Type(self.constant_value_data(id).ty())),
            SemanticReference::ConstantTerm(id) => self.constant_term_data(id).references(report),
            SemanticReference::Substitution(id) => self.generic_substitution_data(id).references(report),
            SemanticReference::TraitApplication(id) => self.trait_application_data(id).references(report),
            SemanticReference::CallableInstance(id) => self.callable_instance_data(id).references(report),
            SemanticReference::ImplementationInstance(id) => self.implementation_instance_data(id).references(report),
            SemanticReference::StaticReference(id) => self.static_reference(id).references(report),
            SemanticReference::ImplementationRequirement(id) => {
                report(SemanticReference::Type(id.subject()));
                report(SemanticReference::TraitApplication(id.trait_application()));
            }
            SemanticReference::DependencyContract(_) | SemanticReference::Symbol(_) => {}
        }
    }

    /// Returns a shared handle to a static reference issued by this store, for values that outlive the read.
    pub fn shared_static_reference(&self, id: crate::StaticReferenceId) -> Arc<crate::StaticReferenceSelection> {
        Arc::clone(self.tables.statics.shared(self.id, id))
    }

    /// Interns one canonical ordered generic substitution.
    pub fn intern_generic_substitution(
        &self,
        data: GenericSubstitutionData,
    ) -> Result<GenericSubstitutionId, SemanticValueStoreError> {
        #[cfg(test)]
        validate_value(&self.tables, self.id, &data);

        self.tables.substitutions.intern(self.id, data)
    }

    /// Returns immutable data for a generic substitution issued by this store.
    pub fn generic_substitution_data(
        &self,
        id: GenericSubstitutionId,
    ) -> &GenericSubstitutionData {
        self.tables.substitutions.get(self.id, id)
    }

    /// Interns the same inherited generic bindings for a declaration that consumes them.
    pub fn inherit_generic_substitution(
        &self,
        id: GenericSubstitutionId,
        owner: GenericOwnerId,
    ) -> Result<GenericSubstitutionId, SemanticValueStoreError> {
        let substitution = self.generic_substitution_data(id);

        self.intern_generic_substitution(substitution.with_owner(owner))
    }

    /// Returns whether all arguments are closed values without unresolved generic types.
    pub fn substitution_is_concrete(&self, id: GenericSubstitutionId) -> bool {
        super::concrete::substitution_is_concrete(&self.tables, self.id, id)
    }

    /// Returns whether a type contains no unresolved generic types or associated projections.
    pub fn type_is_concrete(&self, ty: TypeId) -> bool {
        super::concrete::type_is_concrete(&self.tables, self.id, ty)
    }

    /// Interns one canonical trait application.
    pub fn intern_trait_application(
        &self,
        data: TraitApplicationData,
    ) -> Result<TraitApplicationId, SemanticValueStoreError> {
        #[cfg(test)]
        validate_application(&self.tables, self.id, data.definition().into(), data.substitution());

        self.tables.trait_applications.intern(self.id, data)
    }

    /// Returns immutable data for a trait application issued by this store.
    pub fn trait_application_data(&self, id: TraitApplicationId) -> &TraitApplicationData {
        self.tables.trait_applications.get(self.id, id)
    }

    /// Interns one canonical substituted callable definition.
    pub fn intern_callable_instance(
        &self,
        data: CallableInstanceData,
    ) -> Result<CallableInstanceId, SemanticValueStoreError> {
        #[cfg(test)]
        validate_application(&self.tables, self.id, data.definition().symbol(), data.substitution());

        self.tables.callable_instances.intern(self.id, data)
    }

    /// Returns immutable data for a callable instance issued by this store.
    pub fn callable_instance_data(&self, id: CallableInstanceId) -> &CallableInstanceData {
        self.tables.callable_instances.get(self.id, id)
    }

    /// Interns one canonical selected implementation instance.
    pub fn intern_implementation_instance(
        &self,
        data: ImplementationInstanceData,
    ) -> Result<ImplementationInstanceId, SemanticValueStoreError> {
        #[cfg(test)]
        validate_application(&self.tables, self.id, data.definition().into_any(), data.substitution());

        self.tables.implementation_instances.intern(self.id, data)
    }

    /// Returns immutable data for an implementation instance issued by this store.
    pub fn implementation_instance_data(
        &self,
        id: ImplementationInstanceId,
    ) -> &ImplementationInstanceData {
        self.tables
            .implementation_instances
            .get(self.id, id)
    }

    /// Interns one normalized portable dependency-contract template.
    pub fn intern_dependency_contract_template(
        &self,
        data: DependencyContractTemplateData,
    ) -> Result<DependencyContractTemplateId, SemanticValueStoreError> {
        #[cfg(test)]
        validate_dependency_template_data(&self.tables, self.id, &data);

        self.tables.dependency_contracts.intern(self.id, data)
    }

    /// Returns the dependency-contract template with no requirements.
    pub fn empty_dependency_contract_template(
        &self,
    ) -> Result<DependencyContractTemplateId, SemanticValueStoreError> {
        self.intern_dependency_contract_template(DependencyContractTemplateData::new([]))
    }

    /// Returns immutable data for a dependency-contract template issued by this store.
    pub fn dependency_contract_template_data(
        &self,
        id: DependencyContractTemplateId,
    ) -> &DependencyContractTemplateData {
        self.tables.dependency_contracts.get(self.id, id)
    }

    /// Returns a shared handle to a dependency-contract template issued by this store, for values that
    /// outlive the read.
    pub fn shared_dependency_contract_template_data(
        &self,
        id: DependencyContractTemplateId,
    ) -> Arc<DependencyContractTemplateData> {
        Arc::clone(self.tables.dependency_contracts.shared(self.id, id))
    }
}

fn next_store_id() -> Result<SemanticValueStoreId, SemanticValueStoreCreateError> {
    let raw = NEXT_STORE_ID
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
            current.checked_add(1)
        })
        .map_err(|_| SemanticValueStoreCreateError::IdentitySpaceExhausted)?;

    Ok(SemanticValueStoreId::new(raw))
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, thread};

    use super::SemanticValueStore;
    use crate::{
        AnySymbolId, CallableAbi, CallableConstness, CallableDefinitionId, CallableDependencyContracts,
        CallableExecution, CallableInstanceData, CallablePhaseBehaviors, CallableTrust,
        CallableTypeData, ConstantBinaryOperation, ConstantTermData, ConstantValueData,
        ConstantValueKind, DependencyContractTemplateData, DependencyRequirement,
        DependencyRequirementKind, DependencySubject, DependencySubjectRoot, FunctionSymbolId,
        GenericArgument, GenericConstParameterSymbolId, GenericOwnerId, GenericParameterSymbolId,
        GenericSubstitutionData, GenericTypeParameterSymbolId, ImplementationInstanceData,
        ImplementationSymbolId, InherentImplementationSymbolId, IntegerConstant, IntegerSign,
        NamedTypeSymbolId, PredicateDomain, PredicateSemanticSummary, StructSymbolId, SymbolId,
        SymbolOrdinal, TraitApplicationData, TraitSymbolId, TypeData,
    };

    fn store() -> SemanticValueStore {
        match SemanticValueStore::try_new() {
            Ok(store) => store,
            Err(error) => panic!("semantic store creation failed: {error:?}"),
        }
    }

    fn generic_owner(symbol: AnySymbolId) -> GenericOwnerId {
        match GenericOwnerId::try_new(symbol) {
            Some(owner) => owner,
            None => panic!("test symbol must support generic substitutions"),
        }
    }

    fn empty_substitution(
        store: &SemanticValueStore,
        symbol: AnySymbolId,
    ) -> crate::GenericSubstitutionId {
        let data = GenericSubstitutionData::try_new(
            generic_owner(symbol),
            std::iter::empty::<GenericParameterSymbolId>(),
            std::iter::empty::<GenericArgument>(),
        );

        let data = match data {
            Ok(data) => data,
            Err(error) => panic!("empty substitution construction failed: {error:?}"),
        };

        match store.intern_generic_substitution(data) {
            Ok(id) => id,
            Err(error) => panic!("empty substitution interning failed: {error:?}"),
        }
    }

    fn concrete_named_type(store: &SemanticValueStore, raw: u32) -> crate::TypeId {
        let definition = StructSymbolId::from_symbol_id(SymbolId::new(raw));

        let substitution = empty_substitution(store, definition.into());

        let data = TypeData::Named {
            definition: NamedTypeSymbolId::from(definition),
            substitution,
        };

        match store.intern_type(data) {
            Ok(id) => id,
            Err(error) => panic!("named type interning failed: {error:?}"),
        }
    }

    #[test]
    fn value_order_and_hashes_do_not_depend_on_interning_order() {
        let digest = |id: crate::TypeId| {
            let mut hash = std::hash::DefaultHasher::new();

            std::hash::Hash::hash(&id, &mut hash);

            std::hash::Hasher::finish(&hash)
        };

        let forward = store();
        let forward = [1, 2, 3].map(|raw| concrete_named_type(&forward, raw));

        let reversed = store();
        let mut backward = [3, 2, 1].map(|raw| concrete_named_type(&reversed, raw));

        backward.reverse();

        // Slots differ between the stores, but contents order and hash each value the same way.
        assert_ne!(forward.map(crate::TypeId::slot), backward.map(crate::TypeId::slot));
        assert_eq!(forward.map(digest), backward.map(digest));

        for left in 0..3 {
            for right in 0..3 {
                assert_eq!(forward[left].cmp(&forward[right]), backward[left].cmp(&backward[right]));
            }
        }
    }

    #[test]
    fn equal_values_reuse_one_id() {
        let store = store();
        let first = store.intern_type(TypeData::Error);
        let second = store.intern_type(TypeData::Error);

        assert_eq!(first, second);
    }

    #[test]
    fn typed_integer_terms_preserve_known_integer_queries() {
        let store = store();
        let ty = concrete_named_type(&store, 1);
        let integer = IntegerConstant::new(IntegerSign::NonNegative, [42]);

        let term = store
            .intern_constant_term(ConstantTermData::IntegerLiteral {
                ty: crate::TargetSizedIntegerType::Usize,
                value: integer.clone(),
            })
            .unwrap_or_else(|error| panic!("integer term must intern: {error:?}"));

        let typed = store
            .intern_constant_term(ConstantTermData::typed(term, ty))
            .unwrap_or_else(|error| panic!("typed integer term must intern: {error:?}"));

        assert_eq!(store.constant_term_integer(typed), Some(integer));
    }

    #[test]
    fn foreign_ids_are_rejected() {
        let first = store();
        let second = store();

        let Ok(id) = first.intern_type(TypeData::Error) else {
            panic!("error type interning must succeed");
        };

        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = second.type_data(id);
            }))
            .is_err()
        );
    }

    #[test]
    fn forked_stores_share_inherited_values_without_sharing_mutations() {
        let parent = store();

        let Ok(inherited) = parent.intern_type(TypeData::Error) else {
            panic!("inherited type must intern");
        };

        let child = match parent.fork() {
            Ok(child) => child,
            Err(error) => panic!("semantic store fork failed: {error:?}"),
        };

        assert_eq!(child.type_data(inherited), &TypeData::Error);

        let parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(9));

        let Ok(child_value) = child.intern_type(TypeData::TypeParameter(parameter)) else {
            panic!("child type must intern");
        };

        assert_eq!(child_value.store_id(), child.id());

        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = parent.type_data(child_value);
            }))
            .is_err()
        );
    }

    #[test]
    fn foreign_references_are_rejected_before_interning() {
        let first = store();
        let second = store();

        let Ok(foreign) = first.intern_type(TypeData::Error) else {
            panic!("error type interning must succeed");
        };

        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = second.intern_type(TypeData::Slice(foreign));
            }))
            .is_err()
        );
    }

    #[test]
    fn every_semantic_table_uses_structural_canonicalization() {
        let store = store();

        let dependency = DependencyContractTemplateData::new([]);
        let first_dependency = store.intern_dependency_contract_template(dependency.clone());
        let second_dependency = store.intern_dependency_contract_template(dependency);

        assert_eq!(first_dependency, second_dependency);

        let ty = concrete_named_type(&store, 10);

        let value = ConstantValueData::new(ty, ConstantValueKind::Boolean(true));
        let first_value = store.intern_constant_value(value.clone());
        let second_value = store.intern_constant_value(value);

        assert_eq!(first_value, second_value);

        let Ok(value) = first_value else {
            panic!("constant value interning must succeed");
        };

        let term = ConstantTermData::Value(value);

        assert_eq!(
            store.intern_constant_term(term.clone()),
            store.intern_constant_term(term)
        );

        let trait_definition = TraitSymbolId::from_symbol_id(SymbolId::new(11));
        let trait_substitution = empty_substitution(&store, trait_definition.into());

        let application = TraitApplicationData::new(trait_definition, trait_substitution);

        assert_eq!(
            store.intern_trait_application(application),
            store.intern_trait_application(application)
        );

        let function = FunctionSymbolId::from_symbol_id(SymbolId::new(12));

        let callable = match CallableDefinitionId::try_new(function.into()) {
            Some(callable) => callable,
            None => panic!("function must be a callable definition"),
        };

        let callable_substitution = empty_substitution(&store, function.into());
        let callable = CallableInstanceData::new(callable, callable_substitution);

        assert_eq!(
            store.intern_callable_instance(callable),
            store.intern_callable_instance(callable)
        );

        let implementation = InherentImplementationSymbolId::from_symbol_id(SymbolId::new(13));
        let implementation_substitution = empty_substitution(&store, implementation.into());

        let implementation = ImplementationInstanceData::new(
            ImplementationSymbolId::from(implementation),
            implementation_substitution,
        );

        assert_eq!(
            store.intern_implementation_instance(implementation),
            store.intern_implementation_instance(implementation)
        );

        let data = TypeData::Slice(ty);

        assert_eq!(store.intern_type(data.clone()), store.intern_type(data));
    }

    #[test]
    fn concrete_substitutions_are_distinct_from_open_substitutions() {
        let store = store();

        let function = FunctionSymbolId::from_symbol_id(SymbolId::new(20));
        let owner = generic_owner(function.into());

        let type_parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(21));
        let const_parameter = GenericConstParameterSymbolId::from_symbol_id(SymbolId::new(22));

        let ty = concrete_named_type(&store, 23);

        let value = match store
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Boolean(true)))
        {
            Ok(value) => value,
            Err(error) => panic!("constant value interning failed: {error:?}"),
        };

        let term = match store.intern_constant_term(ConstantTermData::Value(value)) {
            Ok(term) => term,
            Err(error) => panic!("constant term interning failed: {error:?}"),
        };

        let concrete_data = GenericSubstitutionData::try_new(
            owner,
            [
                GenericParameterSymbolId::from(type_parameter),
                GenericParameterSymbolId::from(const_parameter),
            ],
            [GenericArgument::Type(ty), GenericArgument::Constant(term)],
        );

        let concrete_data = match concrete_data {
            Ok(data) => data,
            Err(error) => panic!("concrete substitution construction failed: {error:?}"),
        };

        let concrete = match store.intern_generic_substitution(concrete_data) {
            Ok(id) => id,
            Err(error) => panic!("concrete substitution interning failed: {error:?}"),
        };

        assert!(store.substitution_is_concrete(concrete));

        let open_type = match store.intern_type(TypeData::TypeParameter(type_parameter)) {
            Ok(ty) => ty,
            Err(error) => panic!("open type interning failed: {error:?}"),
        };

        let open_data = GenericSubstitutionData::try_new(
            owner,
            [GenericParameterSymbolId::from(type_parameter)],
            [GenericArgument::Type(open_type)],
        );

        let open_data = match open_data {
            Ok(data) => data,
            Err(error) => panic!("open substitution construction failed: {error:?}"),
        };

        let open = match store.intern_generic_substitution(open_data) {
            Ok(id) => id,
            Err(error) => panic!("open substitution interning failed: {error:?}"),
        };

        assert!(!store.substitution_is_concrete(open));

        // A surrounding concrete aggregate does not close an unresolved argument.
        for (element, expected) in [(ty, true), (open_type, false)] {
            let nested = store
                .intern_type(TypeData::tuple([element]))
                .expect("fixture type must be interned");

            let data = GenericSubstitutionData::try_new(
                owner,
                [GenericParameterSymbolId::from(type_parameter)],
                [GenericArgument::Type(nested)],
            )
            .expect("fixture generic substitution data must be valid");

            let substitution = store
                .intern_generic_substitution(data)
                .expect("fixture generic substitution must be interned");

            assert_eq!(store.substitution_is_concrete(substitution), expected);
        }
    }

    #[test]
    fn callable_types_stay_open_while_their_contract_names_a_generic_parameter() {
        let store = store();
        let unit = concrete_named_type(&store, 91);

        let dependency = store
            .empty_dependency_contract_template()
            .expect("fixture dependency contract must be interned");

        let parameter = ConstantTermData::Parameter(GenericConstParameterSymbolId::from_symbol_id(
            SymbolId::new(92),
        ));

        // A contract may refer to the arguments of the call it describes.
        let argument = ConstantTermData::CallableArgument(SymbolOrdinal::new(0));

        for (condition, concrete) in [(argument, true), (parameter, false)] {
            let condition = store
                .intern_constant_term(condition)
                .expect("fixture constant term must be interned");

            let predicate = PredicateSemanticSummary::new(dependency)
                .with_condition(Some(condition), PredicateDomain::Value);

            let dependencies = CallableDependencyContracts::for_execution(
                CallableExecution::Synchronous,
                dependency,
                dependency,
            );

            let callable = CallableTypeData::new(
                [],
                unit,
                CallableConstness::Runtime,
                CallableTrust::Safe,
                CallableAbi::Bray,
                dependencies,
            )
            .with_phase_behaviors(
                CallablePhaseBehaviors::empty(dependencies).with_predicates([predicate], []),
            );

            let ty = store
                .intern_type(TypeData::Callable(callable))
                .expect("fixture type must be interned");

            assert_eq!(store.type_is_concrete(ty), concrete);
        }
    }

    #[test]
    fn closed_constant_terms_reuse_concreteness_without_closing_generic_inputs() {
        let store = store();
        let ty = concrete_named_type(&store, 91);

        let value = store
            .intern_constant_value(ConstantValueData::new(
                ty,
                ConstantValueKind::Integer(IntegerConstant::from_u64(1)),
            ))
            .expect("fixture constant value must be interned");

        let value = store
            .intern_constant_term(ConstantTermData::Value(value))
            .expect("fixture constant term must be interned");

        let parameter = store
            .intern_constant_term(ConstantTermData::Parameter(
                GenericConstParameterSymbolId::from_symbol_id(SymbolId::new(92)),
            ))
            .expect("fixture constant term must be interned");

        for (operand, closed) in [(value, true), (parameter, false)] {
            let sum = store
                .intern_constant_term(ConstantTermData::Binary {
                    operation: ConstantBinaryOperation::Add,
                    left: operand,
                    right: value,
                })
                .expect("fixture constant term must be interned");

            assert_eq!(store.constant_term_is_closed(sum), closed);
        }

        let projection = store
            .intern_constant_term(ConstantTermData::Projection(
                crate::ConstantProjection::new(
                    parameter,
                    crate::ConstantProjectionKind::TupleElement(SymbolOrdinal::new(0)),
                ),
            ))
            .expect("fixture constant term must be interned");

        assert!(!store.constant_term_is_closed(projection));
    }

    #[test]
    fn closed_helper_arguments_do_not_weaken_concrete_substitution_requirements() {
        let store = store();
        let ty = concrete_named_type(&store, 93);
        let definition = crate::FunctionSymbolId::from_symbol_id(SymbolId::new(94));
        let parameter = GenericConstParameterSymbolId::from_symbol_id(SymbolId::new(95));

        let value = store
            .intern_constant_value(ConstantValueData::new(
                ty,
                ConstantValueKind::Integer(IntegerConstant::from_u64(1)),
            ))
            .expect("fixture constant value must be interned");

        let value = store
            .intern_constant_term(ConstantTermData::Value(value))
            .expect("fixture constant term must be interned");

        let open = store
            .intern_constant_term(ConstantTermData::Parameter(parameter))
            .expect("fixture constant term must be interned");

        for (operand, closed) in [(value, true), (open, false)] {
            let sum = store
                .intern_constant_term(ConstantTermData::Binary {
                    operation: ConstantBinaryOperation::Add,
                    left: operand,
                    right: value,
                })
                .expect("fixture constant term must be interned");

            let substitution = store
                .intern_generic_substitution(
                    GenericSubstitutionData::try_new(
                        generic_owner(definition.into()),
                        [parameter.into()],
                        [GenericArgument::Constant(sum)],
                    )
                    .expect("fixture generic substitution data must be valid"),
                )
                .expect("fixture generic substitution must be interned");

            let callable = store
                .intern_callable_instance(crate::CallableInstanceData::new(
                    crate::CallableDefinitionId::try_new(definition.into())
                        .expect("fixture callable definition id must be valid"),
                    substitution,
                ))
                .expect("fixture callable instance must be interned");

            let term = store
                .intern_constant_term(ConstantTermData::Call {
                    callable,
                    selected_implementation: None,
                    implementation_witnesses: [].into(),
                    arguments: [].into(),
                })
                .expect("fixture constant term must be interned");

            assert_eq!(store.constant_term_is_closed(term), closed);
            assert!(!store.substitution_is_concrete(substitution));
        }
    }

    #[test]
    fn only_array_lengths_accept_concrete_integer_literal_terms() {
        let store = store();
        let owner = generic_owner(StructSymbolId::from_symbol_id(SymbolId::new(70)).into());
        let type_parameter = GenericTypeParameterSymbolId::from_symbol_id(SymbolId::new(71));
        let const_parameter = GenericConstParameterSymbolId::from_symbol_id(SymbolId::new(72));
        let concrete = concrete_named_type(&store, 73);

        let open = store
            .intern_type(TypeData::TypeParameter(type_parameter))
            .expect("fixture type must be interned");

        let literal = store
            .intern_constant_term(ConstantTermData::IntegerLiteral {
                ty: crate::TargetSizedIntegerType::Usize,
                value: IntegerConstant::from_u64(2),
            })
            .expect("fixture constant term must be interned");

        let typed = store
            .intern_constant_term(ConstantTermData::Typed {
                term: literal,
                ty: concrete,
            })
            .expect("fixture constant term must be interned");

        let open_typed = store
            .intern_constant_term(ConstantTermData::Typed {
                term: literal,
                ty: open,
            })
            .expect("fixture constant term must be interned");

        let parameter = store
            .intern_constant_term(ConstantTermData::Parameter(const_parameter))
            .expect("fixture constant term must be interned");

        let value = store
            .intern_constant_value(ConstantValueData::new(
                concrete,
                ConstantValueKind::Integer(IntegerConstant::from_u64(2)),
            ))
            .expect("fixture constant value must be interned");

        let materialized = store
            .intern_constant_term(ConstantTermData::Value(value))
            .expect("fixture constant term must be interned");

        let typed_materialized = store
            .intern_constant_term(ConstantTermData::Typed {
                term: materialized,
                ty: concrete,
            })
            .expect("fixture constant term must be interned");

        let error_value = store
            .intern_error_constant_value(concrete)
            .expect("fixture error constant value must be interned");

        let error = store
            .intern_constant_term(ConstantTermData::Value(error_value))
            .expect("fixture constant term must be interned");

        for (term, array_concrete, const_concrete) in [
            (literal, true, false),
            (typed, true, false),
            (open_typed, false, false),
            (parameter, false, false),
            (materialized, true, true),
            (typed_materialized, true, false),
            (error, false, false),
        ] {
            let array = store
                .intern_type(TypeData::Array {
                    element: concrete,
                    length: term,
                })
                .expect("fixture type must be interned");

            for (parameter, argument, expected) in [
                (
                    GenericParameterSymbolId::from(type_parameter),
                    GenericArgument::Type(array),
                    array_concrete,
                ),
                (
                    GenericParameterSymbolId::from(const_parameter),
                    GenericArgument::Constant(term),
                    const_concrete,
                ),
            ] {
                let substitution = store
                    .intern_generic_substitution(
                        GenericSubstitutionData::try_new(owner, [parameter], [argument])
                            .expect("fixture generic substitution data must be valid"),
                    )
                    .expect("fixture generic substitution must be interned");

                assert_eq!(store.substitution_is_concrete(substitution), expected);
            }
        }
    }

    #[test]
    fn application_substitutions_must_belong_to_the_definition() {
        let store = store();

        let function = FunctionSymbolId::from_symbol_id(SymbolId::new(30));
        let substitution = empty_substitution(&store, function.into());
        let trait_definition = TraitSymbolId::from_symbol_id(SymbolId::new(31));
        let application = TraitApplicationData::new(trait_definition, substitution);

        let _expected = generic_owner(trait_definition.into());
        let _actual = generic_owner(function.into());

        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = store.intern_trait_application(application);
            }))
            .is_err()
        );
    }

    #[test]
    fn open_constant_term_order_is_part_of_identity() {
        let store = store();

        let parameter = GenericConstParameterSymbolId::from_symbol_id(SymbolId::new(40));

        let left = match store.intern_constant_term(ConstantTermData::Parameter(parameter)) {
            Ok(term) => term,
            Err(error) => panic!("parameter term interning failed: {error:?}"),
        };

        let ty = concrete_named_type(&store, 41);

        let value = match store
            .intern_constant_value(ConstantValueData::new(ty, ConstantValueKind::Boolean(true)))
        {
            Ok(value) => value,
            Err(error) => panic!("constant value interning failed: {error:?}"),
        };

        let right = match store.intern_constant_term(ConstantTermData::Value(value)) {
            Ok(term) => term,
            Err(error) => panic!("value term interning failed: {error:?}"),
        };

        let first = store.intern_constant_term(ConstantTermData::Binary {
            operation: ConstantBinaryOperation::Add,
            left,
            right,
        });

        let second = store.intern_constant_term(ConstantTermData::Binary {
            operation: ConstantBinaryOperation::Add,
            left: right,
            right: left,
        });

        assert_ne!(first, second);
    }

    #[test]
    fn equivalent_dependency_templates_ignore_input_order_and_duplicates() {
        let store = store();

        let first_subject =
            DependencySubject::root(DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)));

        let second_subject = DependencySubject::root(DependencySubjectRoot::Result);

        let first =
            DependencyRequirement::direct(first_subject, DependencyRequirementKind::StorageAlive);

        let second = DependencyRequirement::direct(
            second_subject,
            DependencyRequirementKind::StorageInitialized,
        );

        let left =
            DependencyContractTemplateData::new([first.clone(), second.clone(), first.clone()]);

        let right = DependencyContractTemplateData::new([second, first]);

        assert_eq!(
            store.intern_dependency_contract_template(left),
            store.intern_dependency_contract_template(right)
        );
    }

    #[test]
    fn concurrent_equal_construction_reuses_one_id() {
        let store = Arc::new(store());

        let mut threads = Vec::new();

        for _ in 0..8 {
            let store = Arc::clone(&store);

            threads.push(thread::spawn(move || store.intern_type(TypeData::Error)));
        }

        let mut ids = Vec::new();

        for thread in threads {
            let result = match thread.join() {
                Ok(result) => result,
                Err(_) => panic!("semantic interning thread panicked"),
            };

            let id = match result {
                Ok(id) => id,
                Err(error) => panic!("semantic interning failed: {error:?}"),
            };

            ids.push(id);
        }

        assert!(ids.windows(2).all(|pair| pair[0] == pair[1]));
    }

    #[test]
    fn semantic_store_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<SemanticValueStore>();
    }

    #[test]
    fn unborrowed_types_remove_only_outer_borrow_layers() {
        let values = store();

        let unit = values
            .intern_type(TypeData::tuple([]))
            .expect("fixture type must be interned");

        let shared = values
            .intern_type(TypeData::Borrow {
                kind: crate::BorrowKind::Shared,
                target: unit,
            })
            .expect("fixture type must be interned");

        let mutable = values
            .intern_type(TypeData::Borrow {
                kind: crate::BorrowKind::Mutable,
                target: shared,
            })
            .expect("fixture type must be interned");

        let nullable = values
            .intern_type(TypeData::Nullable(shared))
            .expect("fixture type must be interned");

        for ty in [unit, shared, mutable] {
            assert_eq!(values.unborrowed_type(ty), unit);
        }

        assert_eq!(values.unborrowed_type(nullable), nullable);

        let foreign = store()
            .intern_type(TypeData::tuple([]))
            .expect("fixture type must be interned");

        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || values.unborrowed_type(foreign)
            ))
            .is_err()
        );
    }
}
