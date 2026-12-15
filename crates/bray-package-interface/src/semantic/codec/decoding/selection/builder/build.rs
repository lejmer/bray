use bray_diagnostics::{DiagnosticInterfaceDeclarationRule as Rule, DiagnosticInterfaceSemanticSubject as Subject};
use std::collections::BTreeSet;

use bray_symbols::{SemanticReference, SemanticValue};

use bray_symbols::InterfaceSymbolId;

use super::tables::SelectedTables;
use crate::semantic::codec::common::SemanticDecodeContext;
use crate::semantic::codec::decoding::selection::model::SelectedRecords;
use crate::semantic::codec::decoding::selection::remap::{remap_selected_records, remap_selected_template_values};
use crate::semantic::codec::decoding::{bundle, directory};
use crate::semantic::model::{InterfaceSemanticRecord, InterfaceSemanticRecordKind, InterfaceSemantics, InterfaceType};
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
pub(super) enum PendingRecord {
    Constraint(u32),
    CallableSignature(u32, InterfaceSymbolId),
    CallableContract(u32, InterfaceSymbolId),
    CallFacts(u32),
    TypeRequirements(u32),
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

pub(super) struct SelectionBuilder<'bytes, 'records> {
    pub(super) tables: SelectedTables<'bytes>,
    pub(super) context: SemanticDecodeContext,
    pub(super) owner: InterfaceSymbolReference,
    pending: Vec<PendingRecord>,
    scheduled: BTreeSet<PendingRecord>,
    pub(super) records: SelectedRecords,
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

        if kind == InterfaceSemanticRecordKind::CallFacts
            && let Some(index) = self.optional_record_index(directory, kind, InterfaceSectionTag::Contracts)?
        {
            self.enqueue(PendingRecord::CallFacts(index));
        }

        if kind == InterfaceSemanticRecordKind::TypeRequirements
            && let Some(index) = self.optional_record_index(directory, kind, InterfaceSectionTag::Contracts)?
        {
            self.enqueue(PendingRecord::TypeRequirements(index));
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

            let index = match indexes.as_slice() {
                [index] => *index,
                [] => return Err(self.directory_rule(Rule::DirectoryRecordMissing)),
                _ => return Err(self.directory_rule(Rule::DirectoryRecordDuplicate)),
            };

            self.enqueue(PendingRecord::Implementation(index));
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
                    return Err(directory_rule(Rule::DirectoryRecordSection, record.owner()));
                }

                self.enqueue(PendingRecord::TypeRepresentation(record.record()));
            }

            if self.pending.is_empty() {
                return Ok(());
            }

            self.include_pending_records()?;
        }
    }

    pub(super) fn enqueue(&mut self, record: PendingRecord) {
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
                PendingRecord::CallFacts(index) => self.include_call_facts(index)?,
                PendingRecord::TypeRequirements(index) => self.include_type_requirements(index)?,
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
                return Err(self.directory_rule(Rule::DirectoryRecordSection));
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

        match indexes.as_slice() {
            [index] => Ok(*index),
            [] => Err(self.directory_rule(Rule::DirectoryRecordMissing)),
            _ => Err(self.directory_rule(Rule::DirectoryRecordDuplicate)),
        }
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
            _ => Err(self.directory_rule(Rule::DirectoryRecordDuplicate)),
        }
    }

    /// Schedules the single signature or contract record owned by a local callable.
    pub(super) fn enqueue_owned_record(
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

        let owner_reference = InterfaceSymbolReference::Local(owner);

        let entry = match directory::records_for_owner(self.directory, &owner_reference, kind) {
            [entry] => entry,
            [] => return Err(directory_rule(Rule::DirectoryRecordMissing, &owner_reference)),
            _ => return Err(directory_rule(Rule::DirectoryRecordDuplicate, &owner_reference)),
        };

        if entry.section() != section {
            return Err(directory_rule(Rule::DirectoryRecordSection, &owner_reference));
        }

        self.enqueue(record(entry.record(), owner));

        Ok(())
    }

    /// Reports a broken directory rule for the selected owner.
    pub(super) fn directory_rule(&self, rule: Rule) -> InterfaceValidationError {
        directory_rule(rule, &self.owner)
    }

    /// Schedules every record that a semantic value refers to.
    pub(super) fn include_value(&mut self, value: &impl SemanticValue<InterfaceIds>) {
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

/// Reports a broken directory rule that concerns one owner.
pub(in crate::semantic::codec::decoding::selection) fn directory_rule(
    rule: Rule,
    owner: &InterfaceSymbolReference,
) -> InterfaceValidationError {
    let subject = match owner {
        InterfaceSymbolReference::Local(symbol) => Some(Subject::Declaration(symbol.raw())),
        InterfaceSymbolReference::Dependency { .. } | InterfaceSymbolReference::CompilerKnown(_) => None,
    };

    crate::semantic::codec::broken_declaration_rule(rule, subject)
}
