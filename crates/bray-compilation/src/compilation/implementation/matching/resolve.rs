use bray_checker::{TypeNormalizer, representation_type_for_context};
use bray_compiler_known::RepresentationRole;
use bray_symbols::{
    GenericParameterSymbolId, GenericSubstitutionId, ImplementationSymbolId, TraitApplicationId, TypeId,
};

use super::super::ImplementationHeader;
use super::error::implementation_match_query_error;
use super::header::{HeaderMatch, HeaderTypes, match_header};
use crate::compilation::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the substitution under which an implementation header gives the subject and the trait application, or
    /// nothing when the implementation is for other types.
    pub(in crate::compilation::implementation) fn match_implementation_header(
        &self,
        header: &ImplementationHeader,
        subject: TypeId,
        trait_application: TraitApplicationId,
        cancellation: &CancellationToken,
    ) -> Result<Option<GenericSubstitutionId>, FactQueryError> {
        let matched = self.match_header_types(
            header.implementation(),
            header.parameters(),
            HeaderTypes {
                subject: header.subject(),
                trait_application: Some(header.trait_application()),
            },
            HeaderTypes {
                subject,
                trait_application: Some(trait_application),
            },
            cancellation,
        )?;

        Ok(matched.substitution())
    }

    /// Returns the substitution under which the subject of an implementation is the actual type, or nothing when the
    /// implementation is for other types.
    pub(in crate::compilation) fn match_implementation_subject(
        &self,
        implementation: ImplementationSymbolId,
        parameters: &[GenericParameterSymbolId],
        pattern: TypeId,
        actual: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Option<GenericSubstitutionId>, FactQueryError> {
        let matched = self.match_header_types(
            implementation,
            parameters,
            HeaderTypes { subject: pattern, trait_application: None },
            HeaderTypes { subject: actual, trait_application: None },
            cancellation,
        )?;

        Ok(matched.substitution())
    }

    /// Whether a constant without a value leaves open if the subject of an implementation is the actual type. The source
    /// of that constant reports why it has none.
    pub(in crate::compilation) fn implementation_subject_is_unknown(
        &self,
        implementation: ImplementationSymbolId,
        parameters: &[GenericParameterSymbolId],
        pattern: TypeId,
        actual: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let matched = self.match_header_types(
            implementation,
            parameters,
            HeaderTypes { subject: pattern, trait_application: None },
            HeaderTypes { subject: actual, trait_application: None },
            cancellation,
        )?;

        Ok(matched == HeaderMatch::NeedsValues)
    }

    fn match_header_types(
        &self,
        implementation: ImplementationSymbolId,
        parameters: &[GenericParameterSymbolId],
        pattern: HeaderTypes,
        actual: HeaderTypes,
        cancellation: &CancellationToken,
    ) -> Result<HeaderMatch, FactQueryError> {
        let values = self.semantic_value_store()?;

        let usize =
            representation_type_for_context(&self.checker_context(cancellation)?, RepresentationRole::ScalarUsize);

        let matched = |pattern, actual| {
            match_header(implementation, parameters, pattern, actual, values, usize)
                .map_err(|error| implementation_match_query_error(implementation, error))
        };

        let unevaluated = matched(pattern, actual)?;

        if unevaluated != HeaderMatch::NeedsValues {
            return Ok(unevaluated);
        }

        // Evaluation can itself look for implementations, so it waits until only the values can decide.
        let (Some(pattern), Some(actual)) = (
            self.evaluated_header_types(pattern, cancellation)?,
            self.evaluated_header_types(actual, cancellation)?,
        ) else {
            return Ok(HeaderMatch::NeedsValues);
        };

        matched(pattern, actual)
    }

    /// Returns a header whose constants have their values. A header with a constant that can't be evaluated stays as it
    /// is, because the declaration reports that.
    pub(in crate::compilation::implementation) fn evaluated_implementation_header(
        &self,
        header: &ImplementationHeader,
        cancellation: &CancellationToken,
    ) -> Result<ImplementationHeader, FactQueryError> {
        let types = HeaderTypes {
            subject: header.subject(),
            trait_application: Some(header.trait_application()),
        };

        let types = self.evaluated_header_types(types, cancellation)?.unwrap_or(types);

        Ok(header.with_application(types.subject, types.trait_application.unwrap_or(header.trait_application())))
    }

    /// Returns the types with the values of their constants, or nothing when a constant has none.
    fn evaluated_header_types(
        &self,
        types: HeaderTypes,
        cancellation: &CancellationToken,
    ) -> Result<Option<HeaderTypes>, FactQueryError> {
        let context = self.checker_context(cancellation)?;
        let mut normalizer = TypeNormalizer::new(&context, None);

        let subject = normalizer.normalize_type(types.subject).map_err(FactQueryError::from)?;

        let trait_application = types
            .trait_application
            .map(|application| normalizer.normalize_trait_application(application))
            .transpose()
            .map_err(FactQueryError::from)?;

        let has_errors = normalizer.take_diagnostics().has_errors();

        Ok((!has_errors).then_some(HeaderTypes { subject, trait_application }))
    }
}
