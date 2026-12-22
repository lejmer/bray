use bray_diagnostics::{
    DiagnosticArtifactDigest, DiagnosticArtifactDigestAlgorithm, DiagnosticArtifactKind, DiagnosticForeignText,
    DiagnosticIoErrorKind, DiagnosticModuleTrust, DiagnosticNameKind, DiagnosticOutputSink,
};
use bray_source::{SourceInputKind, SourceLocation, SourceOrigin, SourceSpan};
use std::fmt::{Display, Write as _};
use std::path::Path;

/// Separates the element type of an array type from its length, as in source.
const ARRAY_LENGTH_SEPARATOR: char = ';';

pub(super) fn format_english_type(ty: &bray_diagnostics::DiagnosticType) -> String {
    use bray_diagnostics::DiagnosticType;

    match ty {
        DiagnosticType::Error => "error type".to_owned(),
        DiagnosticType::Boolean => "bool".to_owned(),
        DiagnosticType::Character => "char".to_owned(),
        DiagnosticType::I8 => "i8".to_owned(),
        DiagnosticType::I16 => "i16".to_owned(),
        DiagnosticType::I32 => "i32".to_owned(),
        DiagnosticType::I64 => "i64".to_owned(),
        DiagnosticType::I128 => "i128".to_owned(),
        DiagnosticType::U8 => "u8".to_owned(),
        DiagnosticType::U16 => "u16".to_owned(),
        DiagnosticType::U32 => "u32".to_owned(),
        DiagnosticType::U64 => "u64".to_owned(),
        DiagnosticType::U128 => "u128".to_owned(),
        DiagnosticType::Isize => "isize".to_owned(),
        DiagnosticType::Usize => "usize".to_owned(),
        DiagnosticType::Unit => "unit".to_owned(),
        DiagnosticType::Never => "never".to_owned(),
        DiagnosticType::String => "string".to_owned(),
        DiagnosticType::R16 => "r16".to_owned(),
        DiagnosticType::R32 => "r32".to_owned(),
        DiagnosticType::R64 => "r64".to_owned(),
        DiagnosticType::R128 => "r128".to_owned(),
        DiagnosticType::C32 => "c32".to_owned(),
        DiagnosticType::C64 => "c64".to_owned(),
        DiagnosticType::C128 => "c128".to_owned(),
        DiagnosticType::C256 => "c256".to_owned(),
        DiagnosticType::Named(named) => format_named(named),
        DiagnosticType::Unknown => "unknown type".to_owned(),
        DiagnosticType::Elided => "...".to_owned(),
        DiagnosticType::TypeParameter(name) => name.to_string(),
        DiagnosticType::ContextualSelf => "Self".to_owned(),
        DiagnosticType::TypeValuedMember { subject, application, member } => {
            format!("{}({}).{member}", format_postfix_operand(subject), format_named(application))
        }
        DiagnosticType::Tuple(elements) => match elements.as_slice() {
            [element] => format!("({},)", format_english_type(element)),
            elements => {
                let elements = elements.iter().map(format_english_type).collect::<Vec<_>>();

                format!("({})", elements.join(", "))
            }
        },
        DiagnosticType::Array { element, length } => {
            format!(
                "[{}{ARRAY_LENGTH_SEPARATOR} {}]",
                format_english_type(element),
                super::condition::format_condition(length)
            )
        }
        DiagnosticType::FlexibleArray(element) => {
            format!("[{}{ARRAY_LENGTH_SEPARATOR} ..]", format_english_type(element))
        }
        DiagnosticType::Slice(element) => format!("[{}]", format_english_type(element)),
        DiagnosticType::Generator(element) => format!("generator of {}", format_english_type(element)),
        DiagnosticType::Nullable(value) => format!("{}?", format_postfix_operand(value)),
        DiagnosticType::Borrow { kind, target } => match kind {
            bray_diagnostics::DiagnosticBorrowKind::Shared => format!("&{}", format_english_type(target)),
            bray_diagnostics::DiagnosticBorrowKind::Mutable => format!("&mut {}", format_english_type(target)),
        },
        DiagnosticType::TraitView(application) => format!("view {}", format_named(application)),
        DiagnosticType::OwnedIndirection { storage: Some(storage), target } => {
            format!("box[{}] {}", format_english_type(storage), format_english_type(target))
        }
        DiagnosticType::OwnedIndirection { storage: None, target } => {
            let target = format_english_type(target);

            // Source reads a bracket right after `box` as the storage.
            match target.starts_with('[') {
                true => format!("box ({target})"),
                false => format!("box {target}"),
            }
        }
        DiagnosticType::Callable {
            parameters,
            variadic,
            result,
            constness,
            execution,
            trust,
            abi,
        } => format_english_callable_type(parameters, *variadic, result, *constness, *execution, *trust, *abi),
    }
}

fn format_named(named: &bray_diagnostics::DiagnosticNamedType) -> String {
    format!(
        "{}{}",
        join_text(named.path(), "."),
        format_english_type_arguments(named.arguments())
    )
}

/// Formats generic arguments with their angle brackets, or nothing when there are none.
pub(super) fn format_english_type_arguments(arguments: &[bray_diagnostics::DiagnosticTypeArgument]) -> String {
    use bray_diagnostics::DiagnosticTypeArgument;

    if arguments.is_empty() {
        return String::new();
    }

    let arguments = arguments
        .iter()
        .map(|argument| match argument {
            DiagnosticTypeArgument::Type(ty) => format_english_type(ty),
            DiagnosticTypeArgument::Constant(value) => super::condition::format_condition(value),
        })
        .collect::<Vec<_>>();

    format!("<{}>", arguments.join(", "))
}

/// Formats a type that a suffix such as `?` follows. The suffix would belong to the last part of a type that starts
/// with a keyword or `&`, so parentheses group such a type.
pub(super) fn format_postfix_operand(ty: &bray_diagnostics::DiagnosticType) -> String {
    use bray_diagnostics::DiagnosticType;

    let text = format_english_type(ty);

    match ty {
        DiagnosticType::Borrow { .. }
        | DiagnosticType::TraitView(_)
        | DiagnosticType::OwnedIndirection { .. }
        | DiagnosticType::Generator(_)
        | DiagnosticType::Callable { .. } => format!("({text})"),
        _ => text,
    }
}

fn format_english_callable_type(
    parameters: &[bray_diagnostics::DiagnosticCallableParameter],
    variadic: bool,
    result: &bray_diagnostics::DiagnosticType,
    constness: bray_diagnostics::DiagnosticCallableConstness,
    execution: bray_diagnostics::DiagnosticCallableExecution,
    trust: bray_diagnostics::DiagnosticCallableTrust,
    abi: bray_diagnostics::DiagnosticCallableAbi,
) -> String {
    use bray_diagnostics::{
        DiagnosticCallableAbi, DiagnosticCallableConstness, DiagnosticCallableExecution,
        DiagnosticCallableParameterMode, DiagnosticCallablePosition, DiagnosticCallableTrust,
    };

    let mut signature = String::new();

    // Bray is the default ABI, which source spells by omitting the directive.
    match abi {
        DiagnosticCallableAbi::Bray => {}
        DiagnosticCallableAbi::C => signature.push_str("@abi(c) "),
        DiagnosticCallableAbi::System => signature.push_str("@abi(system) "),
    }

    if trust == DiagnosticCallableTrust::Trusted {
        signature.push_str("trusted ");
    }

    if constness == DiagnosticCallableConstness::Constant {
        signature.push_str("const ");
    }

    if execution == DiagnosticCallableExecution::Asynchronous {
        signature.push_str("async ");
    }

    signature.push_str("func(");

    for (index, parameter) in parameters.iter().enumerate() {
        if index != 0 {
            signature.push_str(", ");
        }

        if parameter.position == DiagnosticCallablePosition::PositionalOrNamed {
            signature.push_str("pos ");
        }

        if parameter.mode == DiagnosticCallableParameterMode::Mutable {
            signature.push_str("mut ");
        }

        write!(signature, "{}: {}", parameter.name, format_english_type(&parameter.ty))
            .expect("writing a string cannot fail");
    }

    if variadic {
        if !parameters.is_empty() {
            signature.push_str(", ");
        }

        signature.push_str("...");
    }

    write!(signature, ") -> {}", format_english_type(result)).expect("writing a string cannot fail");

    signature
}

pub(super) fn format_english_artifact_digest(digest: &DiagnosticArtifactDigest) -> String {
    let algorithm = match digest.algorithm() {
        DiagnosticArtifactDigestAlgorithm::Blake3 => "BLAKE3",
        DiagnosticArtifactDigestAlgorithm::Sha256 => "SHA-256",
    };

    let mut formatted = String::with_capacity(algorithm.len() + 1 + digest.bytes().len() * 2);

    formatted.push_str(algorithm);
    formatted.push(' ');

    for byte in digest.bytes() {
        let _ = write!(formatted, "{byte:02x}");
    }

    formatted
}

pub(crate) const fn format_english_artifact_kind(kind: DiagnosticArtifactKind) -> &'static str {
    match kind {
        DiagnosticArtifactKind::Assembly => "assembly",
        DiagnosticArtifactKind::BackendIr => "backend IR",
        DiagnosticArtifactKind::UnoptimizedBackendIr => "unoptimized backend IR",
        DiagnosticArtifactKind::BackendBitcode => "bitcode",
        DiagnosticArtifactKind::RelocatableObject => "relocatable object",
        DiagnosticArtifactKind::ExecutableModule => "executable module",
        DiagnosticArtifactKind::DebugCompanion => "debug companion",
        DiagnosticArtifactKind::PackageInterface => "package interface",
        DiagnosticArtifactKind::PackageImplementation => "package implementation",
        DiagnosticArtifactKind::PackageNativeImplementation => "library native implementation",
        DiagnosticArtifactKind::DependencyMetadata => "dependency metadata",
        DiagnosticArtifactKind::TestCatalog => "test catalog",
        DiagnosticArtifactKind::Executable => "executable",
        DiagnosticArtifactKind::StaticLibrary => "static library",
        DiagnosticArtifactKind::SharedLibrary => "shared library",
        DiagnosticArtifactKind::LinkedCompanion => "linked companion",
    }
}

pub(super) fn format_english_output_sink(sink: &DiagnosticOutputSink) -> String {
    match sink {
        DiagnosticOutputSink::Filesystem(path) => path.display().to_string(),
        DiagnosticOutputSink::Memory(identity) => {
            format!("memory collector {}", format_english_quoted_text(identity.bounded()))
        }
        DiagnosticOutputSink::Stream(identity) => {
            format!("stream {}", format_english_quoted_text(identity.bounded()))
        }
    }
}

pub(super) const fn format_english_name_kind(kind: DiagnosticNameKind) -> &'static str {
    match kind {
        DiagnosticNameKind::Symbol => "symbol",
        DiagnosticNameKind::Module => "module",
        DiagnosticNameKind::Type => "type",
        DiagnosticNameKind::Trait => "trait",
        DiagnosticNameKind::Value => "value",
        DiagnosticNameKind::Pattern => "pattern",
        DiagnosticNameKind::CallableOverload => "callable overload",
        DiagnosticNameKind::Member => "member",
        DiagnosticNameKind::TrustedCapability => "trusted capability",
    }
}

pub(super) fn format_english_character(character: char) -> String {
    if character.is_control() {
        return format!("U+{:04X}", u32::from(character));
    }

    format!("'{}'", character.escape_default())
}

pub(super) fn format_english_quoted_text(text: &str) -> String {
    format!("'{}'", text.escape_default())
}

/// Presents text reported by an external tool as quoted output rather than message prose.
pub(super) fn format_english_foreign_text(text: &DiagnosticForeignText) -> String {
    format!("\"{}\"", text.as_str().escape_debug())
}

/// Presents multi-line output from an external tool as a quoted block, one `> ` line per line.
pub(super) fn format_english_foreign_block(text: &DiagnosticForeignText) -> String {
    text.as_str()
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn format_english_quoted_code(text: &str) -> String {
    let escaped = bray_diagnostics::bounded_snippet(text).escape_debug().to_string();

    format!("'{}'", bray_diagnostics::bounded_snippet(&escaped))
}

/// Joins typed names or snippets with `separator`.
pub(super) fn join_text(values: &[impl Display], separator: &str) -> String {
    values.iter().map(ToString::to_string).collect::<Vec<_>>().join(separator)
}

pub(super) fn format_english_path(path: &Path) -> String {
    path.display().to_string()
}

pub(super) const fn format_english_module_trust(trust: DiagnosticModuleTrust) -> &'static str {
    match trust {
        DiagnosticModuleTrust::Trusted => "trusted",
        DiagnosticModuleTrust::Ordinary => "non-trusted",
    }
}

pub(super) const fn format_english_io_error_kind(kind: DiagnosticIoErrorKind) -> &'static str {
    match kind {
        DiagnosticIoErrorKind::AlreadyExists => "already exists",
        DiagnosticIoErrorKind::IsDirectory => "is a directory",
        DiagnosticIoErrorKind::InvalidData => "invalid data",
        DiagnosticIoErrorKind::InvalidInput => "invalid input",
        DiagnosticIoErrorKind::Interrupted => "interrupted",
        DiagnosticIoErrorKind::NotDirectory => "not a directory",
        DiagnosticIoErrorKind::NotFound => "not found",
        DiagnosticIoErrorKind::StorageFull => "storage is full",
        DiagnosticIoErrorKind::QuotaExceeded => "storage quota exceeded",
        DiagnosticIoErrorKind::FileTooLarge => "file exceeds the supported size",
        DiagnosticIoErrorKind::ReadOnlyFilesystem => "filesystem is read-only",
        DiagnosticIoErrorKind::ResourceBusy => "resource is busy",
        DiagnosticIoErrorKind::ExecutableFileBusy => "executable file is in use",
        DiagnosticIoErrorKind::CrossesDevices => "operation crosses filesystem devices",
        DiagnosticIoErrorKind::TooManyLinks => "file has too many hard links",
        DiagnosticIoErrorKind::InvalidFilename => "filename violates filesystem requirements",
        DiagnosticIoErrorKind::WriteZero => "the write made no progress",
        DiagnosticIoErrorKind::OutOfMemory => "host memory is exhausted",
        DiagnosticIoErrorKind::NotSeekable => "resource does not support seeking",
        DiagnosticIoErrorKind::DirectoryNotEmpty => "directory is not empty",
        DiagnosticIoErrorKind::Unsupported => "filesystem does not support the operation",
        DiagnosticIoErrorKind::Other => "other I/O error",
        DiagnosticIoErrorKind::PermissionDenied => "permission denied",
        DiagnosticIoErrorKind::TimedOut => "timed out",
        DiagnosticIoErrorKind::UnexpectedEof => "unexpected end of file",
        DiagnosticIoErrorKind::WouldBlock => "would block",
    }
}

pub(super) const fn format_english_source_input_kind(kind: SourceInputKind) -> &'static str {
    match kind {
        SourceInputKind::File => "file",
        SourceInputKind::VirtualText => "virtual text",
        SourceInputKind::GeneratedText => "generated text",
        SourceInputKind::LspOpenDocument => "LSP open document",
    }
}

pub(crate) fn format_source_span(span: SourceSpan) -> String {
    format!(
        "source {}:{}..{}",
        span.source_id().raw(),
        span.start().bytes(),
        span.end().bytes()
    )
}

pub(crate) fn format_source_location(location: SourceLocation<'_>) -> String {
    let start = location.start();
    let end = location.end();

    format!(
        "{}:{}:{}..{}:{}",
        format_english_source_origin(location.source_id().raw(), location.origin()),
        start.line(),
        start.column(),
        end.line(),
        end.column()
    )
}

fn format_english_source_origin(source_id: u32, origin: &SourceOrigin) -> String {
    match origin {
        SourceOrigin::File { path } => path.display().to_string(),
        SourceOrigin::Virtual { name } | SourceOrigin::Generated { name } | SourceOrigin::TestFixture { name } => {
            name.clone()
        }
        SourceOrigin::LspDocument { uri } => uri.clone(),
        SourceOrigin::Stdin => format!("source {source_id}"),
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{DiagnosticBorrowKind, DiagnosticNamedType, DiagnosticType, DiagnosticTypeArgument};

    #[test]
    fn callable_types_render_their_signature_and_execution_mode() {
        use bray_diagnostics::{
            DiagnosticCallableAbi, DiagnosticCallableConstness, DiagnosticCallableExecution,
            DiagnosticCallableParameter, DiagnosticCallableParameterMode, DiagnosticCallablePosition,
            DiagnosticCallableTrust,
        };

        let mut ty = DiagnosticType::Callable {
            parameters: vec![DiagnosticCallableParameter {
                name: crate::test_support::name("value"),
                position: DiagnosticCallablePosition::PositionalOrNamed,
                mode: DiagnosticCallableParameterMode::Mutable,
                ty: DiagnosticType::U32,
            }],
            variadic: false,
            result: Box::new(DiagnosticType::Boolean),
            constness: DiagnosticCallableConstness::Runtime,
            execution: DiagnosticCallableExecution::Asynchronous,
            trust: DiagnosticCallableTrust::Trusted,
            abi: DiagnosticCallableAbi::Bray,
        };

        assert_eq!(
            super::format_english_type(&ty),
            "trusted async func(pos mut value: u32) -> bool"
        );

        let DiagnosticType::Callable { execution, abi, variadic, .. } = &mut ty else {
            unreachable!()
        };

        *execution = DiagnosticCallableExecution::Synchronous;
        *abi = DiagnosticCallableAbi::C;
        *variadic = true;

        assert_eq!(
            super::format_english_type(&ty),
            "@abi(c) trusted func(pos mut value: u32, ...) -> bool"
        );
    }

    #[test]
    fn borrowed_types_render_their_target_and_mutability() {
        for (kind, expected) in [
            (DiagnosticBorrowKind::Shared, "&std.memory.Uninit<i32>"),
            (DiagnosticBorrowKind::Mutable, "&mut std.memory.Uninit<i32>"),
        ] {
            let target = DiagnosticType::Named(DiagnosticNamedType::new(
                [
                    crate::test_support::name("std"),
                    crate::test_support::name("memory"),
                    crate::test_support::name("Uninit"),
                ],
                [DiagnosticTypeArgument::Type(DiagnosticType::I32)],
            ));

            assert_eq!(
                super::format_english_type(&DiagnosticType::Borrow { kind, target: Box::new(target) }),
                expected
            );
        }
    }
}
