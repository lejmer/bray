//! Types that contain a `total` function value that takes the same type.
//!
//! Such a function value can call itself through its own input. No declaration shows that cycle, so the type is rejected.
//! Every cycle leads through a struct, a union or a trait, because only a declaration can name itself. The check
//! therefore looks at each declaration alone.

use bray_binder::SymbolQueryProvider;
use bray_diagnostics::{
    Diagnostic, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableConstness, CallableTypeData, ExecutionProperty, GenericArgument,
    GenericDeclarationTemplateQuery, GenericOwnerId, GenericSubstitutionId, NamedTypeSymbolId, SymbolQueryRequest,
    TraitApplicationData, TraitApplicationId, TraitSymbolId, TypeData, TypeId, TypeWalk,
};

use super::Compilation;
use super::binder::binding_query_error;
use super::operation::trait_declaration;
use super::substitution::{identity_substitution, open_named_type};
use crate::fact::{CancellationToken, FactQueryError};

/// How many smaller versions of itself a type can lie in before its parts say nothing new. The second larger version has
/// the same function values as the first, with inputs that lead to the same declarations.
const TELLING_VERSIONS: usize = 2;

/// A function value that a type contains.
struct FunctionValue {
    /// The types of what it takes, without the receiver of a method.
    inputs: Vec<TypeId>,
    result: TypeId,
    is_total: bool,
}

impl FunctionValue {
    fn new(callable: &CallableTypeData) -> Self {
        Self {
            inputs: callable.parameters().iter().map(|parameter| parameter.ty()).collect(),
            result: callable.result(),
            is_total: promises_total(callable),
        }
    }
}

/// Whether a function value promises to end normally, for all of its inputs or for some.
fn promises_total(callable: &CallableTypeData) -> bool {
    let body = callable.phase_behaviors().body();

    callable.constness() == CallableConstness::Constant
        || body.promises(ExecutionProperty::Total)
        || body
            .execution_promises()
            .iter()
            .flat_map(|promise| promise.properties())
            .any(|property| property.implies(ExecutionProperty::Total))
}

impl Compilation {
    /// Returns the errors for the members of a struct or union that contain a `total` function value that takes the type
    /// itself.
    pub(in crate::compilation) fn total_value_diagnostics(
        &self,
        definition: NamedTypeSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let ty = open_named_type(&self.binding_context(cancellation)?, definition)?;

        let TypeData::Named { substitution, .. } = self.semantic_value_store()?.type_data(ty) else {
            panic!("an open named type is named");
        };

        let mut diagnostics = DiagnosticBag::new();

        for part in self.type_fields(definition, *substitution, cancellation)?.unwrap_or_default() {
            if self.has_function_taking(definition.into_any(), part.ty, cancellation)? {
                self.add_total_value(part.field.unwrap_or(definition.into_any()), &mut diagnostics)?;
            }
        }

        Ok(diagnostics)
    }

    /// Returns the errors for the methods of a trait that are such function values in a view of the trait, or whose
    /// results contain one.
    pub(in crate::compilation) fn total_method_diagnostics(
        &self,
        definition: TraitSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let values = self.semantic_value_store()?;
        let owner = GenericOwnerId::try_new(definition.into()).expect("a trait owns generic parameters");

        let declaration = context
            .resolve_symbol_query(SymbolQueryRequest::<GenericDeclarationTemplateQuery>::new(owner))
            .map_err(binding_query_error)?;

        let application = values.intern_trait_application(TraitApplicationData::new(
            definition,
            identity_substitution(values, owner, declaration.value().parameters())?,
        ))?;

        let mut diagnostics = DiagnosticBag::new();

        for (method, function) in self.view_functions(application, cancellation)? {
            if self.takes(definition.into(), &function, cancellation)?
                || self.has_function_taking(definition.into(), function.result, cancellation)?
            {
                self.add_total_value(method, &mut diagnostics)?;
            }
        }

        Ok(diagnostics)
    }

    fn add_total_value(&self, member: AnySymbolId, diagnostics: &mut DiagnosticBag) -> Result<(), FactQueryError> {
        let anchor = self
            .symbol_graph()?
            .declaration_syntax_anchor(member)
            .expect("a source member keeps its declaration syntax");

        let span = SourceSpan::new(anchor.source_id(), anchor.range());

        diagnostics.add(
            Diagnostic::new(
                DiagnosticId::from_index(diagnostics.len()),
                DiagnosticKind::CheckingSelfTakingTotalFunction,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::SelfTakingTotalFunction, span))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::DropTotalOrTakeAnotherType)),
        );

        Ok(())
    }

    /// Whether a type contains a `total` function value that takes a type with a part of the type `declaration`.
    fn has_function_taking(
        &self,
        declaration: AnySymbolId,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut walk = TypeWalk::new(values, [ty]);

        while let Some(ty) = walk.next_type() {
            cancellation.check()?;

            for function in self.function_values(ty, cancellation)? {
                if self.takes(declaration, &function, cancellation)? {
                    return Ok(true);
                }
            }

            if !walk.repeats(TELLING_VERSIONS) {
                walk.add_parts(self.contained_types(ty, cancellation)?);
            }
        }

        Ok(false)
    }

    /// Whether a function value is `total` and takes a type that is or contains one of a declaration.
    fn takes(
        &self,
        declaration: AnySymbolId,
        function: &FunctionValue,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        if !function.is_total {
            return Ok(false);
        }

        let values = self.semantic_value_store()?;
        let mut walk = TypeWalk::new(values, function.inputs.iter().copied());

        while let Some(ty) = walk.next_type() {
            cancellation.check()?;

            let definition = match values.type_data(ty) {
                TypeData::Named { definition, .. } => Some(definition.into_any()),
                TypeData::TraitView(application) => {
                    Some(values.trait_application_data(*application).definition().into())
                }
                _ => None,
            };

            if definition == Some(declaration) {
                return Ok(true);
            }

            if !walk.repeats(TELLING_VERSIONS) {
                walk.add_parts(self.contained_types(ty, cancellation)?);
            }
        }

        Ok(false)
    }

    /// Returns the function values that a type is made of, without those in its parts.
    fn function_values(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<FunctionValue>, FactQueryError> {
        Ok(match self.semantic_value_store()?.type_data(ty) {
            TypeData::Callable(callable) => vec![FunctionValue::new(callable)],
            TypeData::TraitView(application) => self
                .view_functions(*application, cancellation)?
                .into_iter()
                .map(|(_, function)| function)
                .collect(),
            _ => Vec::new(),
        })
    }

    /// Returns the methods that a trait view can call, each as a function value.
    fn view_functions(
        &self,
        application: TraitApplicationId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(AnySymbolId, FunctionValue)>, FactQueryError> {
        let context = self.binding_context(cancellation)?;
        let values = self.semantic_value_store()?;
        let view = values.intern_type(TypeData::TraitView(application))?;
        let declaration = trait_declaration(&context, values.trait_application_data(application).definition())?;
        let mut functions = Vec::new();

        for &member in declaration.callable_members() {
            // A declaration with errors was reported where it is written.
            let mut reported = DiagnosticBag::new();

            if let Some((instance, signature)) =
                self.trait_view_signature(&context, member, application, view, &mut reported)?
                && let TypeData::Callable(callable) = values.type_data(signature.callable_type())
            {
                let mut function = FunctionValue::new(callable);

                // The signature leaves out what the method promises only in a `when(...)` group.
                function.is_total |= self
                    .declared_execution_contract(instance, cancellation)?
                    .domains
                    .iter()
                    .flat_map(|domain| domain.properties.iter())
                    .any(|property| property.implies(ExecutionProperty::Total));

                functions.push((member.into(), function));
            }
        }

        Ok(functions)
    }

    /// Returns the types that a type contains: those of its parts, what its borrows and pointers lead to, and the results
    /// of its function values.
    fn contained_types(&self, ty: TypeId, cancellation: &CancellationToken) -> Result<Vec<TypeId>, FactQueryError> {
        let values = self.semantic_value_store()?;

        Ok(match values.type_data(ty) {
            // Only the types that a declaration gives an open type decide what it contains.
            TypeData::Error
            | TypeData::ExactInteger { .. }
            | TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(_)
            | TypeData::TypeValuedMemberProjection { .. } => Vec::new(),
            TypeData::Tuple(elements) => elements.to_vec(),
            TypeData::Array { element, .. }
            | TypeData::FlexibleArray(element)
            | TypeData::Slice(element)
            | TypeData::Generator(element)
            | TypeData::Nullable(element)
            | TypeData::Borrow { target: element, .. } => vec![*element],
            TypeData::OwnedIndirection { storage, target } => vec![*storage, *target],
            TypeData::Callable(_) | TypeData::TraitView(_) => self
                .function_values(ty, cancellation)?
                .into_iter()
                .map(|function| function.result)
                .collect(),
            TypeData::Named { definition, substitution } => {
                let is_built_in = self
                    .available_compiler_known_symbols()
                    .type_representation(values, ty)
                    .is_some()
                    || self.memory_field_kind(*definition).is_some();

                let fields = if is_built_in {
                    None
                } else {
                    self.type_fields(*definition, *substitution, cancellation)?
                };

                match fields {
                    Some(fields) => fields.into_iter().map(|part| part.ty).collect(),
                    // The arguments of a type that doesn't show its parts say what it can lead to.
                    None => self.type_arguments(*substitution)?,
                }
            }
        })
    }

    fn type_arguments(&self, substitution: GenericSubstitutionId) -> Result<Vec<TypeId>, FactQueryError> {
        Ok(self
            .semantic_value_store()?
            .generic_substitution_data(substitution)
            .bindings()
            .iter()
            .filter_map(|binding| match binding.argument() {
                GenericArgument::Type(ty) => Some(ty),
                GenericArgument::Constant(_) => None,
            })
            .collect())
    }
}
