use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bray_checker::{CheckerRequestContext as _, declaration_path, diagnostic_type};
use bray_codegen::{CodegenFieldLayout, CodegenTarget, CodegenTypeKind, CodegenTypeMapping, CodegenUnionVariantLayout};
use bray_diagnostics::{DiagnosticName, DiagnosticType};
use bray_ir::MirFieldReference;
use bray_messages::RunReportMessageRenderer;
use bray_package_interface::InterfaceSymbolReference;
use bray_runtime_abi::NativeReportFormat;
use bray_source::SourceSnapshot;
use bray_symbols::{AnySymbolId, CallableDefinitionId, IntegerConstant, IntegerSign, TypeData, TypeId};

use super::support::codegen_checker_error;
use super::types::CodegenTypeRealization;
use crate::compilation::binder::binding_query_error;
use crate::compilation::checker::CompilationCheckerContext;
use crate::compilation::{CodegenPreparationError, Compilation};
use crate::fact::{CancellationToken, FactQueryError};

/// Array elements that a report shows.
const ELEMENT_LIMIT: u64 = 16;

/// Scalars that a report shows. The rest of a larger value is left out.
const SCALAR_LIMIT: usize = 256;

impl Compilation {
    /// Composes the format of the report that a cleanup failure gets when no code receives it: the error value, its
    /// type, the finalizer or `exit` body that failed, and where that is declared.
    pub(super) fn cleanup_report_format(
        &self,
        error: TypeId,
        declaration: CallableDefinitionId,
        target: &CodegenTarget,
        cancellation: &CancellationToken,
    ) -> Result<NativeReportFormat, CodegenPreparationError> {
        let mut mappings = BTreeMap::new();

        self.codegen_type(error, &mut CodegenTypeRealization::new(target, cancellation, &mut mappings))?;

        let context = self.checker_context(cancellation)?;
        let messages = RunReportMessageRenderer::english();
        let path = declaration_path(&context, declaration.symbol()).map_err(codegen_checker_error)?;
        let location = self.cleanup_declaration_location(declaration.symbol(), cancellation)?;

        let (before, after) = messages.cleanup_failure(
            &diagnostic_type(&context, error).map_err(codegen_checker_error)?,
            &DiagnosticName::qualified(&path),
            location.as_ref().map(|(file, line)| (file.as_str(), *line)),
        );

        let mut composer = ReportComposer {
            context: &context,
            mappings: &mappings,
            target,
            messages,
            remaining: SCALAR_LIMIT,
        };

        let mut format = NativeReportFormat::new();

        format.text(&before);
        composer.value(error, 0, &mut format)?;
        format.text(&after);

        Ok(format)
    }

    /// Returns the file and the line of a finalizer or an `exit` body of this package or of a compiled dependency.
    pub(in crate::compilation) fn cleanup_declaration_location(
        &self,
        declaration: AnySymbolId,
        cancellation: &CancellationToken,
    ) -> Result<Option<(String, u32)>, CodegenPreparationError> {
        let binding = self.binding_context(cancellation)?;

        let Some(address) = binding.imported_semantic_address(declaration).map_err(binding_query_error)? else {
            return Ok(self.source_declaration_location(declaration)?);
        };

        let provenance = self.imported_source_provenance(address.interface(), cancellation)?;

        Ok(provenance
            .iter()
            .find(|provenance| *provenance.symbol() == InterfaceSymbolReference::Local(address.symbol()))
            .map(|provenance| (provenance.document().to_owned(), provenance.line())))
    }

    /// Returns the file and the line of a declaration in this package. A generated declaration has neither.
    pub(in crate::compilation) fn source_declaration_location(
        &self,
        declaration: AnySymbolId,
    ) -> Result<Option<(String, u32)>, FactQueryError> {
        let Some(anchor) = self.symbol_graph()?.declaration_syntax_anchor(declaration) else {
            return Ok(None);
        };

        let Some(source) = self.source(anchor.source_id()) else {
            return Ok(None);
        };

        let position = source
            .line_index()
            .line_column(anchor.text_range(source).start())
            .expect("a declaration starts inside its source");

        Ok(Some((self.package_source_name(source), position.line())))
    }

    /// Names a source file by its path beneath the directory that holds all source files of the package, so that the
    /// name doesn't depend on where the package is built.
    fn package_source_name(&self, source: &SourceSnapshot) -> String {
        let origin = source.origin();

        let Some(path) = origin.file_path() else {
            return origin
                .virtual_name()
                .or_else(|| origin.generated_name())
                .or_else(|| origin.test_fixture_name())
                .or_else(|| origin.lsp_uri())
                .map_or_else(|| format!("source-{}.bray", source.identity().raw()), str::to_owned);
        };

        let root = common_directory(self.sources().iter().filter_map(|source| source.origin().file_path()));

        path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
    }
}

fn common_directory<'a>(paths: impl Iterator<Item = &'a Path>) -> PathBuf {
    paths
        .map(|path| path.parent().unwrap_or(Path::new("")).to_path_buf())
        .reduce(|left, right| {
            left.components()
                .zip(right.components())
                .take_while(|(left, right)| left == right)
                .map(|(component, _)| component)
                .collect()
        })
        .unwrap_or_default()
}

struct ReportComposer<'a> {
    context: &'a CompilationCheckerContext<'a>,
    mappings: &'a BTreeMap<TypeId, CodegenTypeMapping>,
    target: &'a CodegenTarget,
    messages: RunReportMessageRenderer,
    remaining: usize,
}

impl ReportComposer<'_> {
    /// Writes the value of type `ty` that starts `offset` bytes into the reported error.
    fn value(
        &mut self,
        ty: TypeId,
        offset: u64,
        format: &mut NativeReportFormat,
    ) -> Result<(), CodegenPreparationError> {
        let Some(remaining) = self.remaining.checked_sub(1) else {
            format.text("...");

            return Ok(());
        };

        self.remaining = remaining;

        let mapping = &self.mappings[&ty];
        let described = diagnostic_type(self.context, ty).map_err(codegen_checker_error)?;
        let start = byte_offset(offset);

        match (&described, mapping.kind()) {
            (DiagnosticType::Unit, _) => format.text("unit"),
            (DiagnosticType::Boolean, _) => format.boolean(start),
            (DiagnosticType::Character, _) => format.character(start),
            (DiagnosticType::String, CodegenTypeKind::Aggregate(fields)) => {
                let [address, _, length] = &**fields else {
                    panic!("a string consists of its address, owner and length: {fields:?}");
                };

                let width = self
                    .width(length.ty())
                    .expect("a string's length has the width of a machine-sized integer");

                format.string(
                    byte_offset(offset + address.offset_bytes()),
                    byte_offset(offset + length.offset_bytes()),
                    width,
                );
            }
            (_, CodegenTypeKind::SignedInteger(_)) if self.width(ty).is_some() => {
                format.signed(start, self.width(ty).expect("the guard checked the width"));
            }
            (_, CodegenTypeKind::UnsignedInteger(_)) if self.width(ty).is_some() => {
                format.unsigned(start, self.width(ty).expect("the guard checked the width"));
            }
            (DiagnosticType::Nullable(_), CodegenTypeKind::Aggregate(fields)) => {
                let [present, element] = &**fields else {
                    panic!("a nullable consists of its presence and its element: {fields:?}");
                };

                let mut absent = NativeReportFormat::new();
                let mut value = NativeReportFormat::new();

                absent.text("none");
                self.value(element.ty(), offset + element.offset_bytes(), &mut value)?;

                format.choice(byte_offset(offset + present.offset_bytes()), 1, vec![(0, absent)], value);
            }
            (DiagnosticType::Nullable(_), CodegenTypeKind::Nullable { element, absent: pattern }) => {
                let mut absent = NativeReportFormat::new();
                let mut value = NativeReportFormat::new();

                absent.text("none");
                self.value(*element, offset, &mut value)?;

                format.choice(
                    byte_offset(offset + pattern.offset_bytes()),
                    pattern.size_bytes(self.target),
                    vec![(pattern.value(), absent)],
                    value,
                );
            }
            (DiagnosticType::Tuple(_), CodegenTypeKind::Aggregate(fields)) => {
                format.text("(");
                self.fields(fields, offset, format)?;

                format.text(if fields.len() == 1 {
                    ",)"
                } else {
                    ")"
                });
            }
            (DiagnosticType::Named(_), CodegenTypeKind::Aggregate(fields)) if self.is_structure(ty, fields) => {
                format.text("{ ");
                self.fields(fields, offset, format)?;

                format.text(if fields.is_empty() {
                    "}"
                } else {
                    " }"
                });
            }
            (_, CodegenTypeKind::Array { element, length }) => self.array(*element, *length, offset, format)?,
            (_, CodegenTypeKind::Union { tag: Some(tag), variants }) if self.width(*tag).is_some() => {
                let width = self.width(*tag).expect("the guard checked the width");

                let alternatives = variants
                    .iter()
                    .map(|variant| self.variant(variant, width, offset))
                    .collect::<Result<_, _>>()?;

                format.choice(start, width, alternatives, NativeReportFormat::new());
            }
            _ => format.text(&self.messages.unreadable_value(&described)),
        }

        Ok(())
    }

    fn array(
        &mut self,
        element: TypeId,
        length: u64,
        offset: u64,
        format: &mut NativeReportFormat,
    ) -> Result<(), CodegenPreparationError> {
        let stride = self.mappings[&element].layout().expect("an array element has a size").size();

        format.text("[");

        for index in 0..length.min(ELEMENT_LIMIT) {
            if index > 0 {
                format.text(", ");
            }

            self.value(element, offset + index * stride, format)?;
        }

        format.text(if length > ELEMENT_LIMIT {
            ", ...]"
        } else {
            "]"
        });

        Ok(())
    }

    fn variant(
        &mut self,
        variant: &CodegenUnionVariantLayout,
        width: u8,
        offset: u64,
    ) -> Result<(u64, NativeReportFormat), CodegenPreparationError> {
        let tag = variant.tag().expect("a variant of a tagged union has a tag");
        let mut format = NativeReportFormat::new();

        format.text(&self.name(variant.variant().into())?);

        if !variant.fields().is_empty() {
            format.text("(");
            self.fields(variant.fields(), offset, &mut format)?;
            format.text(")");
        }

        Ok((tag_bits(tag, width), format))
    }

    fn fields(
        &mut self,
        fields: &[CodegenFieldLayout],
        offset: u64,
        format: &mut NativeReportFormat,
    ) -> Result<(), CodegenPreparationError> {
        for (index, field) in fields.iter().enumerate() {
            if index > 0 {
                format.text(", ");
            }

            if let Some(reference) = field.reference() {
                let symbol = match reference {
                    MirFieldReference::Struct(field) => field.into(),
                    MirFieldReference::UnionPayload(field) => field.into(),
                };

                format.text(&format!("{} = ", self.name(symbol)?));
            }

            self.value(field.ty(), offset + field.offset_bytes(), format)?;
        }

        Ok(())
    }

    fn name(&self, symbol: AnySymbolId) -> Result<String, CodegenPreparationError> {
        let name = self.context.member_name(symbol).map_err(codegen_checker_error)?;

        Ok(name.map_or_else(String::new, |name| DiagnosticName::of(name).to_string()))
    }

    /// Whether the fields are those that the declaration of a struct names. Other types with an aggregate
    /// representation, such as a box or an atomic, have no fields to show.
    fn is_structure(&self, ty: TypeId, fields: &[CodegenFieldLayout]) -> bool {
        matches!(self.context.semantic_values().type_data(ty), TypeData::Named { .. })
            && fields.iter().all(|field| field.reference().is_some())
    }

    /// Returns the width in bytes of an integer that the runtime can write.
    fn width(&self, ty: TypeId) -> Option<u8> {
        let mapping = &self.mappings[&ty];

        let (CodegenTypeKind::SignedInteger(bits) | CodegenTypeKind::UnsignedInteger(bits)) = mapping.kind() else {
            return None;
        };

        match bits.get() {
            8 | 16 | 32 | 64 => u8::try_from(bits.get() / 8).ok(),
            _ => None,
        }
    }
}

fn byte_offset(offset: u64) -> u32 {
    u32::try_from(offset).expect("a reported error is smaller than 4 GiB")
}

/// Returns the stored bits of a tag that is `width` bytes wide.
fn tag_bits(tag: &IntegerConstant, width: u8) -> u64 {
    let magnitude = tag.magnitude().iter().fold(0_u64, |value, byte| value << 8 | u64::from(*byte));

    let bits = match tag.sign() {
        IntegerSign::NonNegative => magnitude,
        IntegerSign::Negative => magnitude.wrapping_neg(),
    };

    bits & (u64::MAX >> (64 - 8 * u32::from(width)))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use bray_symbols::{IntegerConstant, IntegerSign};

    #[test]
    fn source_names_start_at_the_directory_that_all_sources_share() {
        let shared = |paths: &[&str]| super::common_directory(paths.iter().map(Path::new));

        assert_eq!(shared(&["/work/app/src/main.bray"]), Path::new("/work/app/src"));

        assert_eq!(
            shared(&["/work/app/src/main.bray", "/work/app/src/util/text.bray"]),
            Path::new("/work/app/src")
        );

        assert_eq!(shared(&["/work/app/a/x.bray", "/work/app/b/y.bray"]), Path::new("/work/app"));
        assert_eq!(shared(&["main.bray"]), Path::new(""));
    }

    #[test]
    fn negative_tags_have_the_bits_of_their_stored_width() {
        let tag = IntegerConstant::new(IntegerSign::Negative, [2]);

        assert_eq!(super::tag_bits(&tag, 1), 0xFE);
        assert_eq!(super::tag_bits(&tag, 8), u64::MAX - 1);
        assert_eq!(super::tag_bits(&IntegerConstant::from_u64(300), 2), 300);
    }
}
