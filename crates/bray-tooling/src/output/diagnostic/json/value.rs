use bray_diagnostics::DiagnosticLinkRequirement;
use bray_source::SourceSpan;
use serde::Serialize;

use crate::output::diagnostic::json::contract::ConditionJson;
use crate::output::diagnostic::source_map::DiagnosticSourceMap;
use crate::output::{SourceLocationOutput, SourceOriginOutput, path_to_output_string};

#[cfg(test)]
mod tests {
    use bray_diagnostics::{DiagnosticBorrowKind, DiagnosticType};

    #[test]
    fn callable_type_json_keeps_parameter_authority_and_signature() {
        use bray_diagnostics::{
            DiagnosticCallableAbi, DiagnosticCallableConstness, DiagnosticCallableExecution,
            DiagnosticCallableParameter, DiagnosticCallableParameterMode, DiagnosticCallablePosition,
            DiagnosticCallableTrust,
        };

        let ty = DiagnosticType::Callable {
            parameters: vec![DiagnosticCallableParameter {
                name: bray_testing::diagnostic_name("value"),
                position: DiagnosticCallablePosition::NamedOnly,
                mode: DiagnosticCallableParameterMode::Mutable,
                ty: DiagnosticType::Borrow {
                    kind: DiagnosticBorrowKind::Mutable,
                    target: Box::new(DiagnosticType::U32),
                },
            }],
            variadic: false,
            result: Box::new(DiagnosticType::Boolean),
            constness: DiagnosticCallableConstness::Constant,
            execution: DiagnosticCallableExecution::Synchronous,
            trust: DiagnosticCallableTrust::Trusted,
            abi: DiagnosticCallableAbi::Bray,
        };

        let json =
            serde_json::to_value(super::DiagnosticTypeJson::from_type(&ty)).expect("callable type JSON serializes");

        let signature = &json["callable"];

        assert_eq!(json["kind"], "callable");
        assert_eq!(signature["abi"], "bray");
        assert_eq!(signature["execution"], "synchronous");
        assert_eq!(signature["constness"], "constant");
        assert_eq!(signature["trust"], "trusted");
        assert_eq!(signature["variadic"], false);
        assert_eq!(signature["result"]["kind"], "boolean");
        assert_eq!(signature["parameters"][0]["name"], "value");
        assert_eq!(signature["parameters"][0]["position"], "named_only");
        assert_eq!(signature["parameters"][0]["mode"], "mutable");
        assert_eq!(signature["parameters"][0]["type"]["borrow_kind"], "mutable");
        assert_eq!(signature["parameters"][0]["type"]["target"]["kind"], "u32");
    }

    #[test]
    fn borrowed_type_json_keeps_nested_capabilities_and_targets() {
        let ty = DiagnosticType::Borrow {
            kind: DiagnosticBorrowKind::Mutable,
            target: Box::new(DiagnosticType::Borrow {
                kind: DiagnosticBorrowKind::Shared,
                target: Box::new(DiagnosticType::U32),
            }),
        };

        let json =
            serde_json::to_value(super::DiagnosticTypeJson::from_type(&ty)).expect("borrow type JSON serializes");

        assert_eq!(json["kind"], "borrow");
        assert_eq!(json["borrow_kind"], "mutable");
        assert_eq!(json["target"]["borrow_kind"], "shared");
        assert_eq!(json["target"]["target"]["kind"], "u32");
    }
}

#[derive(Serialize)]
pub(in crate::output::diagnostic::json) struct DiagnosticLinkRequirementJson {
    kind: &'static str,
    value: String,
}

impl DiagnosticLinkRequirementJson {
    pub(in crate::output::diagnostic::json) fn from_requirement(requirement: &DiagnosticLinkRequirement) -> Self {
        Self {
            kind: requirement.kind().as_str(),
            value: requirement.value().to_owned(),
        }
    }
}

#[derive(Serialize)]
pub(in crate::output::diagnostic::json) struct DiagnosticRuntimeAbiVersionJson {
    major: u16,
    minor: u16,
}

impl DiagnosticRuntimeAbiVersionJson {
    pub(in crate::output::diagnostic::json) fn from_version(
        version: &bray_diagnostics::DiagnosticRuntimeAbiVersion,
    ) -> Self {
        Self { major: version.major(), minor: version.minor() }
    }
}

#[derive(Serialize)]
pub(in crate::output::diagnostic::json) struct DiagnosticTypeJson {
    kind: &'static str,
    #[serde(flatten)]
    parts: Option<Box<DiagnosticTypePartsJson>>,
}

#[derive(Default, Serialize)]
struct DiagnosticTypePartsJson {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    arguments: Option<Vec<DiagnosticTypeArgumentJson>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    borrow_kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    storage: Option<DiagnosticTypeJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<DiagnosticTypeJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    elements: Option<Vec<DiagnosticTypeJson>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    length: Option<Box<ConditionJson>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    callable: Option<DiagnosticCallableTypeJson>,
}

#[derive(Serialize)]
struct DiagnosticCallableTypeJson {
    parameters: Vec<DiagnosticCallableParameterJson>,
    variadic: bool,
    result: DiagnosticTypeJson,
    constness: &'static str,
    execution: &'static str,
    trust: &'static str,
    abi: &'static str,
}

#[derive(Serialize)]
struct DiagnosticCallableParameterJson {
    name: String,
    position: &'static str,
    mode: &'static str,
    r#type: DiagnosticTypeJson,
}

impl DiagnosticTypeJson {
    pub(in crate::output::diagnostic::json) fn from_type(ty: &bray_diagnostics::DiagnosticType) -> Self {
        use bray_diagnostics::DiagnosticType;

        match ty {
            DiagnosticType::Error => Self::of("error"),
            DiagnosticType::Boolean => Self::of("boolean"),
            DiagnosticType::Character => Self::of("character"),
            DiagnosticType::I8 => Self::of("i8"),
            DiagnosticType::I16 => Self::of("i16"),
            DiagnosticType::I32 => Self::of("i32"),
            DiagnosticType::I64 => Self::of("i64"),
            DiagnosticType::I128 => Self::of("i128"),
            DiagnosticType::U8 => Self::of("u8"),
            DiagnosticType::U16 => Self::of("u16"),
            DiagnosticType::U32 => Self::of("u32"),
            DiagnosticType::U64 => Self::of("u64"),
            DiagnosticType::U128 => Self::of("u128"),
            DiagnosticType::Isize => Self::of("isize"),
            DiagnosticType::Usize => Self::of("usize"),
            DiagnosticType::Unit => Self::of("unit"),
            DiagnosticType::Never => Self::of("never"),
            DiagnosticType::String => Self::of("string"),
            DiagnosticType::R16 => Self::of("r16"),
            DiagnosticType::R32 => Self::of("r32"),
            DiagnosticType::R64 => Self::of("r64"),
            DiagnosticType::R128 => Self::of("r128"),
            DiagnosticType::C32 => Self::of("c32"),
            DiagnosticType::C64 => Self::of("c64"),
            DiagnosticType::C128 => Self::of("c128"),
            DiagnosticType::C256 => Self::of("c256"),
            DiagnosticType::Unknown => Self::of("unknown"),
            DiagnosticType::Elided => Self::of("elided"),
            DiagnosticType::ContextualSelf => Self::of("contextual_self"),
            DiagnosticType::Named(named) => Self::with_parts("named", applied(named)),
            DiagnosticType::TypeParameter(name) => Self::with_parts(
                "type_parameter",
                DiagnosticTypePartsJson {
                    name: Some(name.as_str().to_owned()),
                    ..DiagnosticTypePartsJson::default()
                },
            ),
            DiagnosticType::TypeValuedMember { subject, application, member } => Self::with_parts(
                "type_valued_member",
                DiagnosticTypePartsJson {
                    name: Some(member.as_str().to_owned()),
                    target: Some(Self::from_type(subject)),
                    ..applied(application)
                },
            ),
            DiagnosticType::Tuple(elements) => Self::with_parts(
                "tuple",
                DiagnosticTypePartsJson {
                    elements: Some(elements.iter().map(Self::from_type).collect()),
                    ..DiagnosticTypePartsJson::default()
                },
            ),
            DiagnosticType::Array { element, length } => Self::with_parts(
                "array",
                DiagnosticTypePartsJson {
                    length: Some(Box::new(ConditionJson::from_condition(length))),
                    ..containing(element)
                },
            ),
            DiagnosticType::FlexibleArray(element) => Self::with_parts("flexible_array", containing(element)),
            DiagnosticType::Slice(element) => Self::with_parts("slice", containing(element)),
            DiagnosticType::Generator(element) => Self::with_parts("generator", containing(element)),
            DiagnosticType::Nullable(value) => Self::with_parts("nullable", containing(value)),
            DiagnosticType::Borrow { kind, target } => Self::with_parts(
                "borrow",
                DiagnosticTypePartsJson {
                    borrow_kind: Some(kind.as_str()),
                    ..containing(target)
                },
            ),
            DiagnosticType::TraitView(application) => Self::with_parts("trait_view", applied(application)),
            DiagnosticType::OwnedIndirection { storage, target } => Self::with_parts(
                "owned_indirection",
                DiagnosticTypePartsJson {
                    storage: storage.as_deref().map(Self::from_type),
                    ..containing(target)
                },
            ),
            DiagnosticType::Callable {
                parameters,
                variadic,
                result,
                constness,
                execution,
                trust,
                abi,
            } => Self::with_parts(
                "callable",
                DiagnosticTypePartsJson {
                    callable: Some(DiagnosticCallableTypeJson {
                        parameters: parameters
                            .iter()
                            .map(|parameter| DiagnosticCallableParameterJson {
                                name: parameter.name.as_str().to_owned(),
                                position: parameter.position.as_str(),
                                mode: parameter.mode.as_str(),
                                r#type: Self::from_type(&parameter.ty),
                            })
                            .collect(),
                        variadic: *variadic,
                        result: Self::from_type(result),
                        constness: constness.as_str(),
                        execution: execution.as_str(),
                        trust: trust.as_str(),
                        abi: abi.as_str(),
                    }),
                    ..DiagnosticTypePartsJson::default()
                },
            ),
        }
    }

    fn of(kind: &'static str) -> Self {
        Self { kind, parts: None }
    }

    fn with_parts(kind: &'static str, parts: DiagnosticTypePartsJson) -> Self {
        Self { kind, parts: Some(Box::new(parts)) }
    }
}

fn containing(target: &bray_diagnostics::DiagnosticType) -> DiagnosticTypePartsJson {
    DiagnosticTypePartsJson {
        target: Some(DiagnosticTypeJson::from_type(target)),
        ..DiagnosticTypePartsJson::default()
    }
}

fn applied(named: &bray_diagnostics::DiagnosticNamedType) -> DiagnosticTypePartsJson {
    DiagnosticTypePartsJson {
        path: Some(named.path().iter().map(String::from).collect()),
        arguments: Some(
            named
                .arguments()
                .iter()
                .map(DiagnosticTypeArgumentJson::from_argument)
                .collect(),
        ),
        ..DiagnosticTypePartsJson::default()
    }
}

#[derive(Serialize)]
pub(in crate::output::diagnostic::json) struct DiagnosticTypeArgumentJson {
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    r#type: Option<DiagnosticTypeJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<ConditionJson>,
}

impl DiagnosticTypeArgumentJson {
    pub(in crate::output::diagnostic::json) fn from_argument(
        argument: &bray_diagnostics::DiagnosticTypeArgument,
    ) -> Self {
        match argument {
            bray_diagnostics::DiagnosticTypeArgument::Type(ty) => Self {
                kind: "type",
                r#type: Some(DiagnosticTypeJson::from_type(ty)),
                value: None,
            },
            bray_diagnostics::DiagnosticTypeArgument::Constant(value) => Self {
                kind: "constant",
                r#type: None,
                value: Some(ConditionJson::from_condition(value)),
            },
        }
    }
}

#[derive(Serialize)]
pub(in crate::output::diagnostic::json) struct DiagnosticArtifactDigestJson {
    algorithm: &'static str,
    bytes: Vec<u8>,
}

impl DiagnosticArtifactDigestJson {
    pub(in crate::output::diagnostic::json) fn from_digest(
        digest: &bray_diagnostics::DiagnosticArtifactDigest,
    ) -> Self {
        Self {
            algorithm: digest.algorithm().as_str(),
            // JSON output owns its DTO independently of the diagnostic bag.
            bytes: digest.bytes().to_vec(),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub(in crate::output::diagnostic::json) enum DiagnosticOutputSinkJson {
    Filesystem(String),
    Memory(String),
    Stream(String),
}

impl DiagnosticOutputSinkJson {
    pub(in crate::output::diagnostic::json) fn from_sink(sink: &bray_diagnostics::DiagnosticOutputSink) -> Self {
        match sink {
            bray_diagnostics::DiagnosticOutputSink::Filesystem(path) => Self::Filesystem(path_to_output_string(path)),
            bray_diagnostics::DiagnosticOutputSink::Memory(identity) => {
                Self::Memory(identity.structured_output_source().to_owned())
            }
            bray_diagnostics::DiagnosticOutputSink::Stream(identity) => {
                Self::Stream(identity.structured_output_source().to_owned())
            }
        }
    }
}

#[derive(Serialize)]
pub(crate) struct SourceSpanJson {
    source_id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_origin: Option<SourceOriginOutput>,
    start: u32,
    end: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    location: Option<SourceLocationOutput>,
}

impl SourceSpanJson {
    pub(in crate::output::diagnostic::json) fn from_span(
        span: SourceSpan,
        source_map: &DiagnosticSourceMap<'_>,
    ) -> Self {
        let text = source_map.text_span(span);

        Self {
            source_id: span.source_id().raw(),
            source_origin: source_map.source_origin(span),
            start: text.start().bytes(),
            end: text.end().bytes(),
            location: source_map.resolve(span).map(SourceLocationOutput::from_location),
        }
    }

    #[cfg(feature = "analysis")]
    pub(crate) const fn start(&self) -> u32 {
        self.start
    }

    #[cfg(feature = "analysis")]
    pub(crate) const fn end(&self) -> u32 {
        self.end
    }

    #[cfg(feature = "analysis")]
    pub(crate) const fn location(&self) -> Option<SourceLocationOutput> {
        self.location
    }
}
