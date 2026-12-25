use bray_diagnostics::DiagnosticInterfaceDeclarationRule as Rule;

use bray_symbols::InterfaceSymbolId;

use crate::semantic::codec::decoding::surface;
use crate::semantic::codec::traversal::decode_value;
use crate::semantic::model::{
    InterfaceAbiDependency, InterfaceCallFacts, InterfaceCallableContract, InterfaceCallableParameterDefault,
    InterfaceCallableSignature, InterfaceCoherenceRecord, InterfaceConstraint, InterfaceDeclarationTemplate,
    InterfaceDeclaredType, InterfaceGenericDeclaration, InterfaceGenericNeeds, InterfacePredicateDefinition,
    InterfaceSemanticRecordKind, InterfaceTargetPropertyDependency, InterfaceTraitRefinement,
    InterfaceTypeRequirements,
};
use crate::{InterfaceSymbolReference, InterfaceValidationError};

use super::build::{PendingRecord, SelectionBuilder, directory_rule};

impl<'bytes, 'records> SelectionBuilder<'bytes, 'records> {
    pub(super) fn include_callable_contract(
        &mut self,
        index: u32,
        owner: InterfaceSymbolId,
    ) -> Result<(), InterfaceValidationError> {
        let contract: InterfaceCallableContract =
            self.tables.contracts.callables.decode(index, &mut self.context, decode_value)?;

        if contract.owner != InterfaceSymbolReference::Local(owner) {
            return Err(directory_rule(
                Rule::DirectoryRecordOwner,
                &InterfaceSymbolReference::Local(owner),
            ));
        }

        self.include_value(&contract);

        if contract.has_execution_semantics() {
            // Execution validation reads the owner's signature.
            self.enqueue_owned_record(owner, InterfaceSemanticRecordKind::CallableSignature)?;
        }

        self.records.callable_contracts.insert(index, contract);

        Ok(())
    }

    pub(super) fn include_call_facts(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let record: InterfaceCallFacts =
            self.tables
                .contracts
                .call_facts
                .decode(index, &mut self.context, decode_value)?;

        if record.owner != self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.include_value(&record);
        self.records.call_facts.insert(index, record);

        Ok(())
    }

    pub(super) fn include_type_requirements(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let record: InterfaceTypeRequirements =
            self.tables
                .contracts
                .type_requirements
                .decode(index, &mut self.context, decode_value)?;

        if record.owner != self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.include_value(&record);
        self.records.type_requirements.insert(index, record);

        Ok(())
    }

    pub(super) fn include_trait_refinement(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let record: InterfaceTraitRefinement =
            self.tables
                .contracts
                .trait_refinements
                .decode(index, &mut self.context, decode_value)?;

        if record.owner != self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.include_value(&record);
        self.records.trait_refinements.insert(index, record);

        Ok(())
    }

    pub(super) fn include_generic_needs(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let record: InterfaceGenericNeeds =
            self.tables
                .contracts
                .generic_needs
                .decode(index, &mut self.context, decode_value)?;

        if record.owner != self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.include_value(&record);
        self.records.generic_needs.insert(index, record);

        Ok(())
    }

    pub(super) fn include_declaration_template(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let table = self.tables.templates.as_ref().expect("selected templates have their table");
        let declaration: InterfaceDeclarationTemplate = table.decode(index, &mut self.context, decode_value)?;

        if declaration.owner() != &self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.include_value(&declaration);
        self.records.declaration_templates.insert(index, declaration);

        Ok(())
    }

    pub(super) fn include_callable_signature(
        &mut self,
        index: u32,
        owner: InterfaceSymbolId,
    ) -> Result<(), InterfaceValidationError> {
        let tables = self
            .tables
            .declarations
            .as_ref()
            .expect("selections that reach this record load its table");

        let signature: InterfaceCallableSignature =
            tables.callable_signatures.decode(index, &mut self.context, decode_value)?;

        if signature.owner != InterfaceSymbolReference::Local(owner) {
            return Err(directory_rule(
                Rule::DirectoryRecordOwner,
                &InterfaceSymbolReference::Local(owner),
            ));
        }

        self.include_value(&signature);
        self.records.callable_signatures.insert(index, signature);

        Ok(())
    }

    pub(super) fn include_generic_declaration(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self
            .tables
            .declarations
            .as_ref()
            .expect("selections that reach this record load its table");

        let declaration: InterfaceGenericDeclaration =
            tables.generic_declarations.decode(index, &mut self.context, decode_value)?;

        if declaration.owner != self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.records.generic_declarations.insert(index, declaration);

        Ok(())
    }

    pub(super) fn include_callable_parameter_default(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self
            .tables
            .declarations
            .as_ref()
            .expect("selections that reach this record load its table");

        let default: InterfaceCallableParameterDefault =
            tables
                .callable_parameter_defaults
                .decode(index, &mut self.context, decode_value)?;

        if default.parameter() != &self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.records.callable_parameter_defaults.insert(index, default);

        Ok(())
    }

    pub(super) fn include_predicate_definition(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self
            .tables
            .declarations
            .as_ref()
            .expect("selections that reach this record load its table");

        let definition: InterfacePredicateDefinition =
            tables.predicate_definitions.decode(index, &mut self.context, decode_value)?;

        if definition.signature().owner() != self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.include_value(&definition);
        self.records.predicate_definitions.insert(index, definition);

        Ok(())
    }

    pub(super) fn include_declared_type(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self
            .tables
            .declarations
            .as_ref()
            .expect("selections that reach this record load its table");

        let declared_type: InterfaceDeclaredType =
            tables.declared_types.decode(index, &mut self.context, decode_value)?;

        if declared_type.owner() != &self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.include_value(&declared_type);
        self.records.declared_types.insert(index, declared_type);

        Ok(())
    }

    pub(super) fn include_constraint(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let constraint: InterfaceConstraint =
            self.tables
                .contracts
                .constraints
                .decode(index, &mut self.context, decode_value)?;

        if constraint.owner != self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.include_value(&constraint);
        self.records.constraints.insert(index, constraint);

        Ok(())
    }

    pub(super) fn include_implementation(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self
            .tables
            .implementations
            .as_ref()
            .expect("selections that reach this record load its table");

        let decoded = tables.implementations.decode(index, &mut self.context, |reader, context| {
            surface::decode_implementation_record(reader, context.limits(), context)
        })?;

        if decoded.implementation.implementation != self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.include_value(&decoded.implementation);

        for coherence in decoded.coherence {
            self.enqueue(PendingRecord::Coherence(coherence));
        }

        self.records.implementations.insert(index, decoded.implementation);

        Ok(())
    }

    pub(super) fn include_coherence(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self
            .tables
            .implementations
            .as_ref()
            .expect("selections that reach this record load its table");

        let coherence: InterfaceCoherenceRecord = tables.coherence.decode(index, &mut self.context, decode_value)?;

        // The implementation record named this coherence record, which must list it in return.
        if !coherence.implementations.contains(&self.owner) {
            return Err(self.directory_rule(Rule::CoherenceOmitsImplementation));
        }

        self.include_value(&coherence);
        self.records.coherence.insert(index, coherence);

        Ok(())
    }

    pub(super) fn include_target(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self
            .tables
            .targets
            .as_ref()
            .expect("selections that reach this record load its table");

        let target: InterfaceTargetPropertyDependency =
            tables.targets.decode(index, &mut self.context, decode_value)?;

        if target.owner != self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.include_value(&target);
        self.records.target_dependencies.insert(index, target);

        Ok(())
    }

    pub(super) fn include_abi(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self
            .tables
            .targets
            .as_ref()
            .expect("selections that reach this record load its table");

        let abi: InterfaceAbiDependency = tables.abis.decode(index, &mut self.context, decode_value)?;

        if abi.symbol != self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.include_value(&abi);
        self.records.abi_dependencies.insert(index, abi);

        Ok(())
    }

    pub(super) fn include_runtime(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self
            .tables
            .targets
            .as_ref()
            .expect("selections that reach this record load its table");

        let runtime = tables.runtimes.decode(index, &mut self.context, |reader, context| {
            surface::decode_runtime_record(reader, context.limits(), context)
        })?;

        if runtime.owner != self.owner {
            return Err(self.directory_rule(Rule::DirectoryRecordOwner));
        }

        self.records.runtime_requirements.insert(index, runtime);

        Ok(())
    }

    pub(super) fn include_substitution(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let value = self.tables.types.substitutions.decode(index, &mut self.context, decode_value)?;

        self.include_value(&value);
        self.records.substitutions.insert(index, value);

        Ok(())
    }

    pub(super) fn include_trait_application(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let value = self
            .tables
            .types
            .trait_applications
            .decode(index, &mut self.context, decode_value)?;

        self.include_value(&value);
        self.records.trait_applications.insert(index, value);

        Ok(())
    }

    pub(super) fn include_callable_instance(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        if self.records.callable_instances.values().contains_key(&index) {
            return Ok(());
        }

        let value = self
            .tables
            .types
            .callable_instances
            .decode(index, &mut self.context, decode_value)?;

        self.include_value(&value);
        self.records.callable_instances.insert(index, value);

        Ok(())
    }

    pub(super) fn include_implementation_instance(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let value = self
            .tables
            .types
            .implementation_instances
            .decode(index, &mut self.context, decode_value)?;

        self.include_value(&value);
        self.records.implementation_instances.insert(index, value);

        Ok(())
    }

    pub(super) fn include_type(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let value = self.tables.types.types.decode(index, &mut self.context, decode_value)?;

        self.include_value(&value);
        self.records.types.insert(index, value);

        Ok(())
    }

    pub(super) fn include_type_representation(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self
            .tables
            .declarations
            .as_ref()
            .expect("selected representation has declaration tables");

        let representation = tables.type_representations.decode(index, &mut self.context, decode_value)?;

        self.include_value(&representation);
        self.records.type_representations.insert(index, representation);

        Ok(())
    }

    pub(super) fn include_constant_value(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let value = self.tables.constants.values.decode(index, &mut self.context, decode_value)?;

        self.include_value(&value);
        self.records.constant_values.insert(index, value);

        Ok(())
    }

    pub(super) fn include_constant_term(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let term = self.tables.constants.terms.decode(index, &mut self.context, decode_value)?;

        self.include_value(&term);
        self.records.constant_terms.insert(index, term);

        Ok(())
    }
}
