use bray_ir::{MirUnit, MirValueOrigin};
use bray_symbols::{SemanticValueStore, SymbolGraph};
use serde::Serialize;

use super::operation::inspection_operation;
use super::source::{inspection_source_anchor, inspection_source_origin, inspection_unit_key};
use super::terminator::inspection_terminator;
use super::text::{block_kind, compact_id, digest_text, format_abi, mir_unit_kind, storage_kind};
use crate::inspection::{
    InspectionSources, InspectionSymbolIdentity, InspectionSyntaxAnchor, InspectionType, TypeInspectionError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MirInspectionModelError {
    Type(TypeInspectionError),
}

impl From<TypeInspectionError> for MirInspectionModelError {
    fn from(error: TypeInspectionError) -> Self {
        Self::Type(error)
    }
}

#[derive(Serialize)]
pub(crate) struct InspectionMirUnit {
    pub(crate) unit_kind: &'static str,
    pub(crate) unit_id: u32,
    pub(crate) key: InspectionMirUnitKey,
    pub(crate) source: InspectionMirSource,
    pub(crate) target: String,
    pub(crate) runtime_abi: String,
    pub(crate) entry: u32,
    pub(crate) frame: Option<InspectionMirFrame>,
    pub(crate) storages: Vec<InspectionMirStorage>,
    pub(crate) values: Vec<InspectionMirValue>,
    pub(crate) blocks: Vec<InspectionMirBlock>,
}

impl InspectionMirUnit {
    pub(crate) fn from_mir(
        mir: &MirUnit,
        symbols: &SymbolGraph,
        semantic_values: &SemanticValueStore,
        sources: &InspectionSources<'_>,
    ) -> Result<Self, MirInspectionModelError> {
        let key = inspection_unit_key(mir.key(), symbols, sources);
        let source = inspection_source_origin(mir.source(), symbols, sources);
        let unit_kind = mir_unit_kind(mir.kind());
        let runtime_abi = mir.target().runtime_abi();

        let storages = mir
            .storages()
            .iter()
            .enumerate()
            .map(|(slot, storage)| {
                Ok(InspectionMirStorage {
                    id: compact_id(slot),
                    storage_kind: storage_kind(storage.kind()),
                    r#type: InspectionType::from_type(semantic_values, symbols, storage.ty())?,
                    source: inspection_source_anchor(storage.source(), symbols, sources),
                })
            })
            .collect::<Result<_, MirInspectionModelError>>()?;

        let values = mir
            .values()
            .iter()
            .enumerate()
            .map(|(slot, value)| {
                let origin = match value.origin() {
                    MirValueOrigin::BlockParameter(block) => {
                        InspectionMirValueOrigin { kind: "block_parameter", id: block.slot() }
                    }
                    MirValueOrigin::Operation(operation) => {
                        InspectionMirValueOrigin { kind: "operation", id: operation.slot() }
                    }
                };

                Ok(InspectionMirValue {
                    id: compact_id(slot),
                    r#type: InspectionType::from_type(semantic_values, symbols, value.ty())?,
                    source: inspection_source_anchor(value.source(), symbols, sources),
                    origin,
                })
            })
            .collect::<Result<_, MirInspectionModelError>>()?;

        let blocks = mir
            .blocks()
            .iter()
            .enumerate()
            .map(|(slot, block)| {
                let operations = block
                    .operations()
                    .iter()
                    .map(|id| {
                        let operation = mir
                            .operation(*id)
                            .expect("retained lowered/model/data.rs relationships must provide MissingOperation");

                        inspection_operation(id.slot(), operation, symbols, semantic_values, sources)
                    })
                    .collect::<Result<_, MirInspectionModelError>>()?;

                Ok(InspectionMirBlock {
                    id: compact_id(slot),
                    block_kind: block_kind(block.kind()),
                    source: inspection_source_anchor(block.source(), symbols, sources),
                    parameters: block.parameters().iter().map(|id| id.slot()).collect(),
                    operations,
                    terminator: inspection_terminator(
                        block.terminator().kind(),
                        block.terminator().source(),
                        symbols,
                        semantic_values,
                        sources,
                    )?,
                })
            })
            .collect::<Result<_, MirInspectionModelError>>()?;

        let frame = mir
            .frame_descriptor()
            .map(|frame| {
                let states = frame
                    .states()
                    .iter()
                    .map(|state| InspectionMirFrameState {
                        id: state.state().raw(),
                        entry: state.entry().slot(),
                        broadcast: state.retention().broadcast().slot(),
                        completion_cleanup: state.retention().is_completion_cleanup(),
                        initialized_storages: state
                            .retention()
                            .initialized_storages()
                            .iter()
                            .map(|storage| storage.slot())
                            .collect(),
                    })
                    .collect();

                Ok::<_, MirInspectionModelError>(InspectionMirFrame {
                    id: digest_text(frame.frame().digest()),
                    abi: format_abi(frame.abi_version().major(), frame.abi_version().minor()),
                    result_type: InspectionType::from_type(semantic_values, symbols, frame.result_type())?,
                    completion_state: frame.completion_state().map(|state| state.raw()),
                    states,
                })
            })
            .transpose()?;

        Ok(Self {
            unit_kind,
            unit_id: mir.unit().raw(),
            key,
            source,
            target: mir.target().identity().as_str().to_owned(),
            runtime_abi: format_abi(runtime_abi.major(), runtime_abi.minor()),
            entry: mir.entry().slot(),
            frame,
            storages,
            values,
            blocks,
        })
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum InspectionMirUnitKey {
    CompilerProvidedCallable {
        callable: InspectionSymbolIdentity,
    },
    Bound {
        unit_kind: &'static str,
        owner: InspectionSymbolIdentity,
        source: InspectionSyntaxAnchor,
    },
    ExecutableHost {
        package: String,
        product: String,
    },
    Predicate {
        reference: InspectionPredicateReference,
    },
    GeneratedLifecycle {
        role: &'static str,
        type_identity: String,
        execution: &'static str,
    },
    ImportedExecutable {
        owner: InspectionSymbolIdentity,
        template: u32,
    },
    ExternalCallable {
        callable: InspectionSymbolIdentity,
    },
    ExternalRuntimeDefault {
        provider: InspectionSymbolIdentity,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum InspectionPredicateReference {
    Clause {
        callable: InspectionSymbolIdentity,
        substitution: u32,
        ordinal: u32,
    },
    Predicate {
        predicate: InspectionSymbolIdentity,
        substitution: u32,
    },
    Condition {
        term: u32,
        input_types: Vec<u32>,
    },
}

impl InspectionPredicateReference {
    pub(super) fn from_reference(reference: &bray_ir::MirPredicateReference, symbols: &SymbolGraph) -> Self {
        match reference {
            bray_ir::MirPredicateReference::Clause { callable, ordinal } => Self::Clause {
                callable: InspectionSymbolIdentity::from_symbol(symbols, callable.instance().definition().symbol()),
                substitution: callable.instance().substitution().slot(),
                ordinal: ordinal.raw(),
            },
            bray_ir::MirPredicateReference::Predicate(predicate) => Self::Predicate {
                predicate: InspectionSymbolIdentity::from_symbol(symbols, predicate.definition().into_any()),
                substitution: predicate.substitution().slot(),
            },
            bray_ir::MirPredicateReference::Condition { condition, input_types } => Self::Condition {
                term: condition.slot(),
                input_types: input_types.iter().map(|ty| ty.slot()).collect(),
            },
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum InspectionMirSource {
    CompilerProvidedCallable {
        callable: InspectionSymbolIdentity,
    },
    Source {
        syntax: InspectionSyntaxAnchor,
        synthesis: Option<InspectionMirSynthesis>,
    },
    ExecutableHost {
        package: String,
        product: String,
    },
    GeneratedLifecycle {
        role: &'static str,
    },
    ImportedExecutable {
        owner: InspectionSymbolIdentity,
        template: u32,
    },
    ImportedSource {
        owner: InspectionSymbolIdentity,
        template: u32,
        namespace: [u8; 32],
        source: u32,
        start: u32,
        end: u32,
        version: u64,
    },
}

#[derive(Serialize)]
pub(crate) struct InspectionMirSynthesis {
    pub(crate) role: &'static str,
    pub(crate) ordinal: u32,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirFrame {
    pub(crate) id: String,
    pub(crate) abi: String,
    pub(crate) result_type: InspectionType,
    pub(crate) states: Vec<InspectionMirFrameState>,
    completion_state: Option<u32>,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirFrameState {
    pub(crate) id: u32,
    pub(crate) entry: u32,
    pub(crate) broadcast: u32,
    pub(crate) completion_cleanup: bool,
    pub(crate) initialized_storages: Vec<u32>,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirStorage {
    pub(crate) id: u32,
    pub(crate) storage_kind: &'static str,
    pub(crate) r#type: InspectionType,
    pub(crate) source: InspectionMirSource,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirValue {
    pub(crate) id: u32,
    pub(crate) r#type: InspectionType,
    pub(crate) source: InspectionMirSource,
    pub(crate) origin: InspectionMirValueOrigin,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirValueOrigin {
    pub(crate) kind: &'static str,
    pub(crate) id: u32,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirBlock {
    pub(crate) id: u32,
    pub(crate) block_kind: &'static str,
    pub(crate) source: InspectionMirSource,
    pub(crate) parameters: Vec<u32>,
    pub(crate) operations: Vec<InspectionMirOperation>,
    pub(crate) terminator: InspectionMirTerminator,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirOperation {
    pub(crate) id: u32,
    pub(crate) operation_kind: &'static str,
    pub(crate) result: Option<u32>,
    pub(crate) source: InspectionMirSource,
    pub(crate) attributes: Vec<InspectionMirAttribute>,
    pub(crate) operands: Vec<InspectionMirNamedOperand>,
    pub(crate) places: Vec<InspectionMirNamedPlace>,
    pub(crate) symbols: Vec<InspectionMirNamedSymbol>,
    pub(crate) types: Vec<InspectionMirNamedType>,
    pub(crate) semantic_values: Vec<InspectionMirSemanticValue>,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirAttribute {
    pub(crate) name: String,
    pub(crate) value: InspectionMirAttributeValue,
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum InspectionMirAttributeValue {
    Text(String),
    Unsigned(u32),
    Boolean(bool),
}

impl InspectionMirAttributeValue {
    pub(crate) fn text(&self) -> String {
        match self {
            // Callers need one owned representation for both stored text and formatted scalars.
            Self::Text(value) => value.clone(),
            Self::Unsigned(value) => value.to_string(),
            Self::Boolean(value) => value.to_string(),
        }
    }
}

impl From<&str> for InspectionMirAttributeValue {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for InspectionMirAttributeValue {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<u32> for InspectionMirAttributeValue {
    fn from(value: u32) -> Self {
        Self::Unsigned(value)
    }
}

impl From<bool> for InspectionMirAttributeValue {
    fn from(value: bool) -> Self {
        Self::Boolean(value)
    }
}

#[derive(Serialize)]
pub(crate) struct InspectionMirNamedOperand {
    pub(crate) role: String,
    pub(crate) operand: InspectionMirOperand,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirNamedPlace {
    pub(crate) role: String,
    pub(crate) place: InspectionMirPlace,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirNamedSymbol {
    pub(crate) role: String,
    pub(crate) symbol: InspectionSymbolIdentity,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirNamedType {
    pub(crate) role: String,
    pub(crate) r#type: InspectionType,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirSemanticValue {
    pub(crate) role: String,
    pub(crate) value_kind: &'static str,
    pub(crate) id: u32,
    pub(crate) text: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum InspectionMirOperand {
    Value {
        value: u32,
    },
    Constant {
        value: String,
        r#type: InspectionType,
    },
    ConstantTerm {
        term: String,
        r#type: InspectionType,
    },
    Immediate {
        value: String,
        r#type: InspectionType,
    },
    Copy {
        place: InspectionMirPlace,
    },
    Move {
        place: InspectionMirPlace,
    },
}

#[derive(Serialize)]
pub(crate) struct InspectionMirPlace {
    pub(crate) storage: u32,
    pub(crate) r#type: InspectionType,
    pub(crate) projections: Vec<InspectionMirProjection>,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirProjection {
    pub(crate) projection_kind: &'static str,
    pub(crate) detail: Option<String>,
    pub(crate) source_type: InspectionType,
    pub(crate) result_type: InspectionType,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirTerminator {
    pub(crate) terminator_kind: &'static str,
    pub(crate) source: InspectionMirSource,
    pub(crate) operands: Vec<InspectionMirNamedOperand>,
    pub(crate) places: Vec<InspectionMirNamedPlace>,
    pub(crate) edges: Vec<InspectionMirEdge>,
    pub(crate) attributes: Vec<InspectionMirAttribute>,
    pub(crate) symbols: Vec<InspectionMirNamedSymbol>,
    pub(crate) types: Vec<InspectionMirNamedType>,
    pub(crate) semantic_values: Vec<InspectionMirSemanticValue>,
}

#[derive(Serialize)]
pub(crate) struct InspectionMirEdge {
    pub(crate) role: String,
    pub(crate) target: u32,
    pub(crate) arguments: Vec<InspectionMirOperand>,
    pub(crate) cleanup_phase: Option<&'static str>,
}
