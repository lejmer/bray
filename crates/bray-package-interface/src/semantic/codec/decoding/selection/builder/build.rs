// rust-style: allow(module-too-large, reason = "selective decoding shares one recursive dependency traversal and remapping state")

use std::collections::BTreeSet;

use bray_symbols::{CallableExecutionTarget, SemanticReference, SemanticValue};

use bray_symbols::InterfaceSymbolId;

use super::tables::SelectedTables;
use crate::semantic::codec::common::SemanticDecodeContext;
use crate::semantic::codec::decoding::selection::model::SelectedRecords;
use crate::semantic::codec::decoding::selection::remap::{remap_selected_records, remap_selected_template_values};
use crate::semantic::codec::decoding::{bundle, directory, surface};
use crate::semantic::codec::traversal::decode_value;
use crate::semantic::model::{
    InterfaceCallableContract, InterfaceCallableSignature, InterfaceCoherenceRecord, InterfaceConstraint,
    InterfaceDeclarationTemplate, InterfaceDeclaredType, InterfaceGenericDeclaration, InterfaceSemanticRecord,
    InterfaceSemanticRecordKind, InterfaceSemantics, InterfaceTargetPropertyDependency, InterfaceType,
};
use crate::{
    InterfaceIds, InterfaceSectionTag, InterfaceSymbolReference, InterfaceValidationError, PackageInterfaceSurface,
    ValidatedInterfaceSection,
};

pub(in crate::semantic::codec::decoding) fn decode_selected_record_graph(
    sections: &[ValidatedInterfaceSection<'_>],
    surface: &PackageInterfaceSurface,
    owner: InterfaceSymbolId,
    kind: InterfaceSemanticRecordKind,
    mut context: SemanticDecodeContext,
) -> Result<Option<InterfaceSemantics>, InterfaceValidationError> {
    let limits = context.limits();

    let directory = bundle::required_section(sections, InterfaceSectionTag::SemanticRecordDirectory)?;

    let directory = directory::decode_semantic_directory(directory, limits, &mut context)?;

    if kind == InterfaceSemanticRecordKind::CallableParameterDefault {
        return crate::semantic::codec::decoding::selection::declaration::decode_callable_parameter_default(
            sections, surface, owner, limits, context, &directory,
        )
        .map(Some);
    }

    if kind == InterfaceSemanticRecordKind::PredicateDefinition {
        return crate::semantic::codec::decoding::selection::declaration::decode_predicate_definition(
            sections, surface, owner, context, &directory,
        );
    }

    let tables = SelectedTables::read(sections, kind, &mut context)?;
    let mut builder = SelectionBuilder::new(tables, context, owner, &directory);

    builder.include_requested_semantics(&directory, kind)?;

    // Predicate templates pair with their definitions, which can reach the complete graph.
    if builder
        .records
        .declaration_templates
        .values()
        .values()
        .any(|declaration| declaration.kind() == bray_bound_tree::CheckedTemplateKind::PredicateDefinition)
    {
        return Ok(None);
    }

    let semantics = remap_selected_records(builder.records)?;

    semantics.validate(surface, limits)?;

    Ok(Some(semantics))
}

/// Decodes the closure of the interface values that one executable template references.
pub(in crate::semantic::codec::decoding) fn decode_selected_template_values(
    sections: &[ValidatedInterfaceSection<'_>],
    surface: &PackageInterfaceSurface,
    owner: InterfaceSymbolId,
    references: &crate::ExecutableTemplateReferences,
    mut context: SemanticDecodeContext,
) -> Result<(InterfaceSemantics, crate::ExecutableTemplateSlots), InterfaceValidationError> {
    use crate::implementation::TemplateTable;

    let limits = context.limits();

    let directory = bundle::required_section(sections, InterfaceSectionTag::SemanticRecordDirectory)?;

    let directory = directory::decode_semantic_directory(directory, limits, &mut context)?;

    // Template values need only the value tables, which every selection reads.
    let tables = SelectedTables::read(sections, InterfaceSemanticRecordKind::GenericConstraint, &mut context)?;

    let mut builder = SelectionBuilder::new(tables, context, owner, &directory);

    for (table, record) in [
        (TemplateTable::Type, PendingRecord::Type as fn(u32) -> PendingRecord),
        (TemplateTable::ConstantValue, PendingRecord::ConstantValue),
        (TemplateTable::ConstantTerm, PendingRecord::ConstantTerm),
        (TemplateTable::Substitution, PendingRecord::Substitution),
        (TemplateTable::TraitApplication, PendingRecord::TraitApplication),
        (TemplateTable::ImplementationInstance, PendingRecord::ImplementationInstance),
        (TemplateTable::DependencyContract, PendingRecord::DependencyContract),
    ] {
        for &slot in references.slots(table) {
            builder.enqueue(record(slot));
        }
    }

    builder.include_pending_records()?;

    let (semantics, slots) = remap_selected_template_values(builder.records)?;

    semantics.validate(surface, limits)?;

    Ok((semantics, slots))
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum PendingRecord {
    Constraint(u32),
    CallableSignature(u32, InterfaceSymbolId),
    CallableContract(u32, InterfaceSymbolId),
    // A callable instance named by execution evidence. A local target's
    // contract and signature join the proof graph that validation checks.
    ExecutionTarget(u32),
    GenericDeclaration(u32),
    DeclaredType(u32),
    TypeRepresentation(u32),
    Implementation(u32),
    Coherence(u32),
    Target(u32),
    Runtime(u32),
    Substitution(u32),
    TraitApplication(u32),
    CallableInstance(u32),
    ImplementationInstance(u32),
    Type(u32),
    ConstantValue(u32),
    ConstantTerm(u32),
    DependencyContract(u32),
    DeclarationTemplate(u32),
}

struct SelectionBuilder<'bytes, 'records> {
    tables: SelectedTables<'bytes>,
    context: SemanticDecodeContext,
    owner: InterfaceSymbolReference,
    pending: Vec<PendingRecord>,
    scheduled: BTreeSet<PendingRecord>,
    records: SelectedRecords,
    directory: &'records [InterfaceSemanticRecord],
}

impl<'bytes, 'records> SelectionBuilder<'bytes, 'records> {
    fn new(
        tables: SelectedTables<'bytes>,
        context: SemanticDecodeContext,
        owner: InterfaceSymbolId,
        directory: &'records [InterfaceSemanticRecord],
    ) -> Self {
        Self {
            tables,
            context,
            owner: InterfaceSymbolReference::Local(owner),
            pending: Vec::new(),
            scheduled: BTreeSet::new(),
            records: SelectedRecords::new(),
            directory,
        }
    }

    fn include_requested_semantics(
        &mut self,
        directory: &[InterfaceSemanticRecord],
        kind: InterfaceSemanticRecordKind,
    ) -> Result<(), InterfaceValidationError> {
        let InterfaceSymbolReference::Local(owner) = self.owner else {
            unreachable!("selected semantics belong to a local interface symbol");
        };

        if matches!(
            kind,
            InterfaceSemanticRecordKind::GenericConstraint
                | InterfaceSemanticRecordKind::GenericDeclaration
                | InterfaceSemanticRecordKind::Implementation
        ) {
            for index in self.record_indexes(
                directory,
                InterfaceSemanticRecordKind::GenericConstraint,
                InterfaceSectionTag::Contracts,
            )? {
                self.enqueue(PendingRecord::Constraint(index));
            }
        }

        if kind == InterfaceSemanticRecordKind::CallableSignature {
            let index = self.one_record_index(
                directory,
                InterfaceSemanticRecordKind::CallableSignature,
                InterfaceSectionTag::DeclarationSemantics,
            )?;

            self.enqueue(PendingRecord::CallableSignature(index, owner));
        }

        if kind == InterfaceSemanticRecordKind::CallableContracts {
            let index = self.one_record_index(directory, kind, InterfaceSectionTag::Contracts)?;

            self.enqueue(PendingRecord::CallableContract(index, owner));
        }

        if kind == InterfaceSemanticRecordKind::GenericDeclaration {
            let index = self.optional_record_index(
                directory,
                InterfaceSemanticRecordKind::GenericDeclaration,
                InterfaceSectionTag::DeclarationSemantics,
            )?;

            if let Some(index) = index {
                self.enqueue(PendingRecord::GenericDeclaration(index));
            }
        }

        if kind == InterfaceSemanticRecordKind::DeclaredType {
            let index = self.one_record_index(
                directory,
                InterfaceSemanticRecordKind::DeclaredType,
                InterfaceSectionTag::DeclarationSemantics,
            )?;

            self.enqueue(PendingRecord::DeclaredType(index));
        }

        if kind == InterfaceSemanticRecordKind::DeclarationTemplate {
            for index in self.record_indexes(
                directory,
                InterfaceSemanticRecordKind::DeclarationTemplate,
                InterfaceSectionTag::DeclarationTemplates,
            )? {
                self.enqueue(PendingRecord::DeclarationTemplate(index));
            }
        }

        if kind == InterfaceSemanticRecordKind::TypeRepresentation {
            for index in self.record_indexes(
                directory,
                InterfaceSemanticRecordKind::TypeRepresentation,
                InterfaceSectionTag::DeclarationSemantics,
            )? {
                self.enqueue(PendingRecord::TypeRepresentation(index));
            }
        }

        if kind == InterfaceSemanticRecordKind::Implementation {
            let indexes = self.record_indexes(
                directory,
                InterfaceSemanticRecordKind::Implementation,
                InterfaceSectionTag::Implementations,
            )?;

            let [index] = indexes.as_slice() else {
                return Err(crate::semantic::codec::invalid_value(
                    crate::InterfaceValidationField::Reference,
                ));
            };

            self.enqueue(PendingRecord::Implementation(*index));
        }

        if matches!(
            kind,
            InterfaceSemanticRecordKind::Implementation | InterfaceSemanticRecordKind::TargetProperty
        ) {
            for index in self.record_indexes(
                directory,
                InterfaceSemanticRecordKind::TargetProperty,
                InterfaceSectionTag::TargetDependencies,
            )? {
                self.enqueue(PendingRecord::Target(index));
            }
        }

        if kind == InterfaceSemanticRecordKind::Runtime {
            let index = self.one_record_index(
                directory,
                InterfaceSemanticRecordKind::Runtime,
                InterfaceSectionTag::TargetDependencies,
            )?;

            self.enqueue(PendingRecord::Runtime(index));
        }

        self.include_pending_records()?;
        self.include_execution_signature_contracts()?;

        if !self.records.callable_signatures.values().is_empty()
            && self.records.dependency_contracts.values().values().any(|contract| {
                contract
                    .captured_values()
                    .iter()
                    .flat_map(|row| row.ownership.transfers())
                    .any(|transfer| !transfer.preservation().children().is_empty())
            })
        {
            self.include_preservation_representations()?;
        }

        Ok(())
    }

    /// Execution validation pairs a signature whose callable type carries execution
    /// behavior with its owner's contract, which can reach further proof targets.
    fn include_execution_signature_contracts(&mut self) -> Result<(), InterfaceValidationError> {
        loop {
            let owners = self
                .records
                .callable_signatures
                .values()
                .values()
                .filter_map(|signature| {
                    let InterfaceSymbolReference::Local(owner) = signature.owner else {
                        return None;
                    };

                    let Some(InterfaceType::Callable(callable)) =
                        self.records.types.values().get(&signature.signature.callable_type().raw())
                    else {
                        return None;
                    };

                    callable.phase_behaviors().promises_execution().then_some(owner)
                })
                .collect::<Vec<_>>();

            for owner in owners {
                self.enqueue_owned_record(owner, InterfaceSemanticRecordKind::CallableContracts)?;
            }

            if self.pending.is_empty() {
                return Ok(());
            }

            self.include_pending_records()?;
        }
    }

    fn include_preservation_representations(&mut self) -> Result<(), InterfaceValidationError> {
        loop {
            let representations = self
                .records
                .types
                .values()
                .values()
                .filter_map(|ty| {
                    let InterfaceType::Named { definition, .. } = ty else {
                        return None;
                    };

                    Some(directory::records_for_owner(
                        self.directory,
                        definition,
                        InterfaceSemanticRecordKind::TypeRepresentation,
                    ))
                })
                .flatten()
                .cloned()
                .collect::<Vec<_>>();

            for record in representations {
                if record.section() != InterfaceSectionTag::DeclarationSemantics {
                    return Err(crate::semantic::codec::invalid_value(
                        crate::InterfaceValidationField::Reference,
                    ));
                }

                self.enqueue(PendingRecord::TypeRepresentation(record.record()));
            }

            if self.pending.is_empty() {
                return Ok(());
            }

            self.include_pending_records()?;
        }
    }

    fn enqueue(&mut self, record: PendingRecord) {
        if self.scheduled.insert(record) {
            self.pending.push(record);
        }
    }

    fn include_pending_records(&mut self) -> Result<(), InterfaceValidationError> {
        while let Some(record) = self.pending.pop() {
            match record {
                PendingRecord::Constraint(index) => self.include_constraint(index)?,
                PendingRecord::CallableSignature(index, owner) => {
                    self.include_callable_signature(index, owner)?;
                }
                PendingRecord::CallableContract(index, owner) => {
                    self.include_callable_contract(index, owner)?;
                }
                PendingRecord::ExecutionTarget(index) => self.include_execution_target(index)?,
                PendingRecord::GenericDeclaration(index) => {
                    self.include_generic_declaration(index)?;
                }
                PendingRecord::DeclaredType(index) => self.include_declared_type(index)?,
                PendingRecord::TypeRepresentation(index) => self.include_type_representation(index)?,
                PendingRecord::Implementation(index) => self.include_implementation(index)?,
                PendingRecord::Coherence(index) => self.include_coherence(index)?,
                PendingRecord::Target(index) => self.include_target(index)?,
                PendingRecord::Runtime(index) => self.include_runtime(index)?,
                PendingRecord::Substitution(index) => self.include_substitution(index)?,
                PendingRecord::TraitApplication(index) => self.include_trait_application(index)?,
                PendingRecord::CallableInstance(index) => self.include_callable_instance(index)?,
                PendingRecord::ImplementationInstance(index) => {
                    self.include_implementation_instance(index)?;
                }
                PendingRecord::Type(index) => self.include_type(index)?,
                PendingRecord::ConstantValue(index) => self.include_constant_value(index)?,
                PendingRecord::ConstantTerm(index) => self.include_constant_term(index)?,
                PendingRecord::DependencyContract(index) => {
                    self.include_dependency_contract(index)?;
                }
                PendingRecord::DeclarationTemplate(index) => self.include_declaration_template(index)?,
            }
        }

        Ok(())
    }

    fn record_indexes(
        &self,
        directory: &[InterfaceSemanticRecord],
        kind: InterfaceSemanticRecordKind,
        section: InterfaceSectionTag,
    ) -> Result<Vec<u32>, InterfaceValidationError> {
        let entries = directory::records_for_owner(directory, &self.owner, kind);

        let mut indexes = Vec::new();

        for entry in entries {
            if entry.section() != section {
                return Err(crate::semantic::codec::invalid_value(
                    crate::InterfaceValidationField::Reference,
                ));
            }

            indexes.push(entry.record());
        }

        Ok(indexes)
    }

    fn one_record_index(
        &self,
        directory: &[InterfaceSemanticRecord],
        kind: InterfaceSemanticRecordKind,
        section: InterfaceSectionTag,
    ) -> Result<u32, InterfaceValidationError> {
        let indexes = self.record_indexes(directory, kind, section)?;

        let [index] = indexes.as_slice() else {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        };

        Ok(*index)
    }

    fn optional_record_index(
        &self,
        directory: &[InterfaceSemanticRecord],
        kind: InterfaceSemanticRecordKind,
        section: InterfaceSectionTag,
    ) -> Result<Option<u32>, InterfaceValidationError> {
        let indexes = self.record_indexes(directory, kind, section)?;

        match indexes.as_slice() {
            [] => Ok(None),
            [index] => Ok(Some(*index)),
            _ => Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            )),
        }
    }

    fn include_callable_contract(
        &mut self,
        index: u32,
        owner: InterfaceSymbolId,
    ) -> Result<(), InterfaceValidationError> {
        let contract: InterfaceCallableContract =
            self.tables.contracts.callables.decode(index, &mut self.context, decode_value)?;

        if contract.owner != InterfaceSymbolReference::Local(owner) {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        self.include_value(&contract);

        if contract.has_execution_semantics() {
            // Execution validation reads the owner's signature.
            self.enqueue_owned_record(owner, InterfaceSemanticRecordKind::CallableSignature)?;

            for (target, _) in contract
                .contract
                .execution_contract()
                .evidence
                .iter()
                .flat_map(|evidence| evidence.dependencies.iter())
            {
                if let CallableExecutionTarget::Callable(callable) = target {
                    self.enqueue(PendingRecord::ExecutionTarget(callable.raw()));
                }
            }
        }

        self.records.callable_contracts.insert(index, contract);

        Ok(())
    }

    fn include_execution_target(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        self.include_callable_instance(index)?;

        let InterfaceSymbolReference::Local(target) = self.records.callable_instances.values()[&index].definition()
        else {
            // The consumer validates provider evidence against its exact loaded dependency.
            return Ok(());
        };

        self.enqueue_owned_record(target, InterfaceSemanticRecordKind::CallableContracts)
    }

    /// Schedules the single signature or contract record owned by a local callable.
    fn enqueue_owned_record(
        &mut self,
        owner: InterfaceSymbolId,
        kind: InterfaceSemanticRecordKind,
    ) -> Result<(), InterfaceValidationError> {
        let (section, record): (_, fn(u32, InterfaceSymbolId) -> PendingRecord) = match kind {
            InterfaceSemanticRecordKind::CallableSignature => {
                (InterfaceSectionTag::DeclarationSemantics, PendingRecord::CallableSignature)
            }
            InterfaceSemanticRecordKind::CallableContracts => {
                (InterfaceSectionTag::Contracts, PendingRecord::CallableContract)
            }
            _ => unreachable!("only callable signatures and contracts join an execution proof graph"),
        };

        let [entry] = directory::records_for_owner(self.directory, &InterfaceSymbolReference::Local(owner), kind)
        else {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        };

        if entry.section() != section {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        self.enqueue(record(entry.record(), owner));

        Ok(())
    }

    fn include_declaration_template(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let table = self.tables.templates.as_ref().expect("selected templates have their table");
        let declaration: InterfaceDeclarationTemplate = table.decode(index, &mut self.context, decode_value)?;

        if declaration.owner() != &self.owner {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        self.include_value(&declaration);
        self.records.declaration_templates.insert(index, declaration);

        Ok(())
    }

    fn include_callable_signature(
        &mut self,
        index: u32,
        owner: InterfaceSymbolId,
    ) -> Result<(), InterfaceValidationError> {
        let tables = self.tables.declarations.as_ref().ok_or(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Reference,
        ))?;

        let signature: InterfaceCallableSignature =
            tables.callable_signatures.decode(index, &mut self.context, decode_value)?;

        if signature.owner != InterfaceSymbolReference::Local(owner) {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        self.include_value(&signature);
        self.records.callable_signatures.insert(index, signature);

        Ok(())
    }

    fn include_generic_declaration(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self.tables.declarations.as_ref().ok_or(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Reference,
        ))?;

        let declaration: InterfaceGenericDeclaration =
            tables.generic_declarations.decode(index, &mut self.context, decode_value)?;

        if declaration.owner != self.owner {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        self.records.generic_declarations.insert(index, declaration);

        Ok(())
    }

    fn include_declared_type(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self.tables.declarations.as_ref().ok_or(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Reference,
        ))?;

        let declared_type: InterfaceDeclaredType =
            tables.declared_types.decode(index, &mut self.context, decode_value)?;

        if declared_type.owner() != &self.owner {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        self.include_value(&declared_type);
        self.records.declared_types.insert(index, declared_type);

        Ok(())
    }

    fn include_constraint(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let constraint: InterfaceConstraint =
            self.tables
                .contracts
                .constraints
                .decode(index, &mut self.context, decode_value)?;

        if constraint.owner != self.owner {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        self.include_value(&constraint);
        self.records.constraints.insert(index, constraint);

        Ok(())
    }

    fn include_implementation(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self
            .tables
            .implementations
            .as_ref()
            .ok_or(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ))?;

        let decoded = tables.implementations.decode(index, &mut self.context, |reader, context| {
            surface::decode_implementation_record(reader, context.limits(), context)
        })?;

        if decoded.implementation.implementation != self.owner {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        self.include_value(&decoded.implementation);

        for coherence in decoded.coherence {
            self.enqueue(PendingRecord::Coherence(coherence));
        }

        self.records.implementations.insert(index, decoded.implementation);

        Ok(())
    }

    fn include_coherence(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self
            .tables
            .implementations
            .as_ref()
            .ok_or(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ))?;

        let coherence: InterfaceCoherenceRecord = tables.coherence.decode(index, &mut self.context, decode_value)?;

        if !coherence.implementations.contains(&self.owner) {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        self.include_value(&coherence);
        self.records.coherence.insert(index, coherence);

        Ok(())
    }

    fn include_target(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self.tables.targets.as_ref().ok_or(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Reference,
        ))?;

        let target: InterfaceTargetPropertyDependency =
            tables.targets.decode(index, &mut self.context, decode_value)?;

        if target.owner != self.owner {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        self.include_value(&target);
        self.records.target_dependencies.insert(index, target);

        Ok(())
    }

    fn include_runtime(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let tables = self.tables.targets.as_ref().ok_or(crate::semantic::codec::invalid_value(
            crate::InterfaceValidationField::Reference,
        ))?;

        let runtime = tables.runtimes.decode(index, &mut self.context, |reader, context| {
            surface::decode_runtime_record(reader, context.limits(), context)
        })?;

        if runtime.owner != self.owner {
            return Err(crate::semantic::codec::invalid_value(
                crate::InterfaceValidationField::Reference,
            ));
        }

        self.records.runtime_requirements.insert(index, runtime);

        Ok(())
    }

    fn include_substitution(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let value = self.tables.types.substitutions.decode(index, &mut self.context, decode_value)?;

        self.include_value(&value);
        self.records.substitutions.insert(index, value);

        Ok(())
    }

    fn include_trait_application(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let value = self
            .tables
            .types
            .trait_applications
            .decode(index, &mut self.context, decode_value)?;

        self.include_value(&value);
        self.records.trait_applications.insert(index, value);

        Ok(())
    }

    fn include_callable_instance(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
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

    fn include_implementation_instance(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let value = self
            .tables
            .types
            .implementation_instances
            .decode(index, &mut self.context, decode_value)?;

        self.include_value(&value);
        self.records.implementation_instances.insert(index, value);

        Ok(())
    }

    fn include_type(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let value = self.tables.types.types.decode(index, &mut self.context, decode_value)?;

        self.include_value(&value);
        self.records.types.insert(index, value);

        Ok(())
    }

    fn include_type_representation(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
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

    fn include_constant_value(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let value = self.tables.constants.values.decode(index, &mut self.context, decode_value)?;

        self.include_value(&value);
        self.records.constant_values.insert(index, value);

        Ok(())
    }

    fn include_constant_term(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let term = self.tables.constants.terms.decode(index, &mut self.context, decode_value)?;

        self.include_value(&term);
        self.records.constant_terms.insert(index, term);

        Ok(())
    }

    fn include_dependency_contract(&mut self, index: u32) -> Result<(), InterfaceValidationError> {
        let contract = self
            .tables
            .contracts
            .dependencies
            .decode(index, &mut self.context, decode_value)?;

        self.include_value(&contract);

        self.records.dependency_contracts.insert(index, contract);

        Ok(())
    }

    /// Schedules every record that a semantic value refers to.
    fn include_value(&mut self, value: &impl SemanticValue<InterfaceIds>) {
        value.references(|reference| {
            let record = match reference {
                SemanticReference::Type(id) => PendingRecord::Type(id.raw()),
                SemanticReference::ConstantValue(id) => PendingRecord::ConstantValue(id.raw()),
                SemanticReference::ConstantTerm(id) => PendingRecord::ConstantTerm(id.raw()),
                SemanticReference::Substitution(id) => PendingRecord::Substitution(id.raw()),
                SemanticReference::TraitApplication(id) => PendingRecord::TraitApplication(id.raw()),
                SemanticReference::DependencyContract(id) => PendingRecord::DependencyContract(id.raw()),
                SemanticReference::CallableInstance(id) => PendingRecord::CallableInstance(id.raw()),
                SemanticReference::ImplementationInstance(id) => PendingRecord::ImplementationInstance(id.raw()),
                SemanticReference::ImplementationRequirement((subject, application)) => {
                    self.enqueue(PendingRecord::Type(subject.raw()));

                    PendingRecord::TraitApplication(application.raw())
                }
                SemanticReference::StaticReference(selection) => return self.include_value(&selection),
                SemanticReference::Symbol(_) => return,
            };

            self.enqueue(record);
        });
    }
}
