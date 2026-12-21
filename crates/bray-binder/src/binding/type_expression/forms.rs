use std::sync::Arc;

use bray_diagnostics::DiagnosticNameKind;
use bray_symbols::{MemberLookupResult, TypeData, TypeExpressionTemplate};
use bray_syntax::{SourceSyntaxNode, TypeExpressionSyntax};

use super::core::{TypeExpressionBinder, token_text};
use crate::lookup::{NameReference, lookup_diagnostic};
use crate::{BindingError, BindingQueryError, BindingQueryResult};

impl<Upstream> TypeExpressionBinder<'_, Upstream> {
    pub(super) fn bind_type_valued_member_projection(
        &mut self,
        syntax: &TypeExpressionSyntax,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let mut subjects = syntax.type_expressions();

        let Some(subject) = subjects.next() else {
            return self.error_type_template();
        };

        if subjects.next().is_some() {
            return self.error_type_template();
        }

        let mut applications = syntax.trait_applications();

        let Some(application) = applications.next() else {
            return self.error_type_template();
        };

        if applications.next().is_some() {
            return self.error_type_template();
        }

        let subject = self.bind_type(&subject)?;

        let Some(application) = self.bind_trait(&application)? else {
            return self.error_type_template();
        };

        let member = self.bind_trait_type_member(application.definition(), syntax)?;

        let MemberLookupResult::Found(member) = member else {
            return self.error_type_template();
        };

        if let (Some(subject), Some(application)) =
            (subject.resolved_type(), self.resolve_trait_application_template(&application)?)
        {
            return self
                .intern_type(TypeData::TypeValuedMemberProjection { subject, application, member })
                .map(TypeExpressionTemplate::Resolved);
        }

        Ok(TypeExpressionTemplate::TypeValuedMemberProjection { subject: Arc::new(subject), application, member })
    }

    /// Binds a type member that is reached through its type, such as `Buffer<u8>.Cursor`.
    pub(super) fn bind_inherent_type_member(
        &mut self,
        syntax: &TypeExpressionSyntax,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let subject = self.bind_only_nested_type(syntax)?;

        let Some(token) = syntax.identifier_token() else {
            return self.error_type_template();
        };

        let Some(name) = token_text(syntax.source(), &token) else {
            return self.error_type_template();
        };

        // The subject's own error says what is wrong.
        if let Some(subject) = subject.resolved_type()
            && matches!(self.semantic_values.type_data(subject), TypeData::Error)
        {
            return self.error_type_template();
        }

        let reference = NameReference::new(name, syntax.source(), token.range());

        let Some(member) = self.imports.inherent_type_member(&subject, name, reference.span())? else {
            self.diagnostics.add(super::diagnostic::cyclic_type_definition_diagnostic(
                syntax.source(),
                token.range(),
            ));

            return self.error_type_template();
        };

        let (member, diagnostics) = member.into_parts();

        self.diagnostics.add_range(diagnostics);

        if let Some(diagnostic) = lookup_diagnostic(&reference, DiagnosticNameKind::Type, &member) {
            self.diagnostics.add(diagnostic);
        }

        match member {
            MemberLookupResult::Found(member) => Ok(member),
            _ => self.error_type_template(),
        }
    }

    pub(super) fn bind_box_type(
        &mut self,
        syntax: &TypeExpressionSyntax,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let target = self.bind_only_nested_type(syntax)?;

        let storage = match box_storage_policy(syntax.type_form_argument_lists().next()) {
            Ok(Some(storage)) => self.bind_type(&storage)?,
            Ok(None) => self.bind_heap_storage_type()?,
            Err(diagnostic) => {
                self.diagnostics.add(*diagnostic);

                return self.error_type_template();
            }
        };

        if let (Some(storage), Some(target)) = (storage.resolved_type(), target.resolved_type()) {
            return self
                .intern_type(TypeData::OwnedIndirection { storage, target })
                .map(TypeExpressionTemplate::Resolved);
        }

        Ok(TypeExpressionTemplate::OwnedIndirection {
            storage: Arc::new(storage),
            target: Arc::new(target),
        })
    }

    pub(super) fn bind_view_type(
        &mut self,
        syntax: &TypeExpressionSyntax,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let mut applications = syntax.trait_applications();

        let Some(application) = applications.next() else {
            return self.error_type_template();
        };

        if applications.next().is_some() {
            return self.error_type_template();
        }

        let Some(application) = self.bind_trait(&application)? else {
            return self.error_type_template();
        };

        match self.resolve_trait_application_template(&application)? {
            Some(application) => self
                .intern_type(TypeData::TraitView(application))
                .map(TypeExpressionTemplate::Resolved),
            None => Ok(TypeExpressionTemplate::TraitView(application)),
        }
    }

    pub(super) fn bind_grouped_or_tuple_type(
        &mut self,
        syntax: &TypeExpressionSyntax,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let mut elements = syntax
            .type_expressions()
            .map(|element| self.bind_type(&element))
            .collect::<Result<Vec<_>, _>>()?;

        if elements.len() == 1 && syntax.comma_token().is_none() {
            let Some(element) = elements.pop() else {
                return self.error_type_template();
            };

            return Ok(element);
        }

        let resolved = elements
            .iter()
            .map(TypeExpressionTemplate::resolved_type)
            .collect::<Option<Vec<_>>>();

        match resolved {
            Some(elements) => self
                .intern_type(TypeData::tuple(elements))
                .map(TypeExpressionTemplate::Resolved),
            None => Ok(TypeExpressionTemplate::Tuple(Arc::from(elements))),
        }
    }

    pub(super) fn bind_array_type(
        &mut self,
        syntax: &TypeExpressionSyntax,
    ) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let mut elements = syntax.type_expressions();

        let Some(element) = elements.next() else {
            return self.error_type_template();
        };

        if elements.next().is_some() {
            return self.error_type_template();
        }

        let element = self.bind_type(&element)?;

        if syntax.dot_dot_token().is_some() {
            return Ok(TypeExpressionTemplate::FlexibleArray(Arc::new(element)));
        }

        let mut lengths = syntax.expressions();

        let Some(length) = lengths.next() else {
            return self.error_type_template();
        };

        if lengths.next().is_some() {
            return self.error_type_template();
        }

        let length = self.bind_array_length(&length)?;

        Ok(TypeExpressionTemplate::Array { element: Arc::new(element), length })
    }

    fn bind_heap_storage_type(&mut self) -> BindingQueryResult<TypeExpressionTemplate, Upstream> {
        let definition =
            self.symbols
                .compiler_known_provider()
                .heap_storage_policy()
                .ok_or(BindingQueryError::Binding(
                    BindingError::CompilerKnownHeapStoragePolicyUnavailable,
                ))?;

        self.bind_named_type(definition.into(), None)
    }
}

/// Selects the one type argument shared by box types and box construction expressions.
pub(in crate::binding) fn box_storage_policy(
    syntax: Option<bray_syntax::TypeFormArgumentListSyntax>,
) -> Result<Option<bray_syntax::TypeExpressionSyntax>, Box<bray_diagnostics::Diagnostic>> {
    use bray_syntax::SourceSyntaxNode;

    let Some(syntax) = syntax else {
        return Ok(None);
    };

    let invalid = || {
        Box::new(
            super::diagnostic::source_diagnostic(
                &syntax,
                bray_diagnostics::DiagnosticKind::BindingInvalidBoxStoragePolicy,
            )
            .with_label(bray_diagnostics::DiagnosticLabel::primary(
                bray_diagnostics::DiagnosticLabelKind::BoxStoragePolicy,
                bray_source::SourceSpan::new(syntax.source().source_id(), syntax.range()),
            ))
            .with_arg(bray_diagnostics::DiagnosticArg::token_text(
                bray_diagnostics::DiagnosticSnippet::from_source(syntax.source(), syntax.range()),
            )),
        )
    };

    let mut arguments = syntax.type_form_arguments();
    let argument = arguments.next().ok_or_else(invalid)?;

    if arguments.next().is_some() || argument.expressions().next().is_some() {
        return Err(invalid());
    }

    let mut types = argument.type_expressions();
    let policy = types.next().ok_or_else(invalid)?;

    if types.next().is_some() {
        return Err(invalid());
    }

    Ok(Some(policy))
}
