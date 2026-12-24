use bray_diagnostics::{
    DiagnosticCondition as Condition, DiagnosticConditionProjection as Projection, DiagnosticContractObligation,
    DiagnosticContractObligationKind, DiagnosticExecutionProofFailure,
};
use serde::Serialize;

use super::value::{DiagnosticTypeArgumentJson, DiagnosticTypeJson};

#[derive(Serialize)]
pub(super) struct WitnessTransferJson {
    operation: &'static str,
    carrier: ConditionJson,
    guarantee: ConditionJson,
}

impl WitnessTransferJson {
    pub(super) fn from_failure(value: &bray_diagnostics::DiagnosticWitnessTransfer) -> Self {
        Self {
            operation: match value.kind {
                bray_diagnostics::DiagnosticWitnessTransferKind::Copy => "copy",
                bray_diagnostics::DiagnosticWitnessTransferKind::Separation => "separation",
            },
            carrier: ConditionJson::from_condition(&value.carrier),
            guarantee: ConditionJson::from_condition(&value.guarantee),
        }
    }
}

#[derive(Serialize)]
pub(super) struct ContractObligationJson {
    boundary: &'static str,
    required: ConditionJson,
    actual: ConditionJson,
}

impl ContractObligationJson {
    pub(super) fn from_obligation(value: &DiagnosticContractObligation) -> Self {
        Self {
            boundary: match value.kind {
                DiagnosticContractObligationKind::CallRequirement => "call_requirement",
                DiagnosticContractObligationKind::CleanupRequirement => "cleanup_requirement",
                DiagnosticContractObligationKind::OwnRequirement => "own_requirement",
                DiagnosticContractObligationKind::Postcondition => "postcondition",
                DiagnosticContractObligationKind::TypeRequirement => "type_requirement",
                DiagnosticContractObligationKind::ExecutionRequirement => "execution_requirement",
                DiagnosticContractObligationKind::ElementAccess => "element_access",
            },
            required: ConditionJson::from_condition(&value.required),
            actual: ConditionJson::from_condition(&value.actual),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(super) enum ExecutionProofFailureJson {
    Unproven,
    UnboundedLoop,
    UnboundedRecursion,
    Panic,
    MissingElement,
    Cancellation,
    NonReturningPath,
    Recovery,
    InputMutation,
    DependencyErrors,
    MissingEvidence,
    ContractMismatch,
    Circular,
    DepthLimit {
        depth: u64,
        limit: u64,
    },
}

impl ExecutionProofFailureJson {
    pub(super) const fn from_failure(value: DiagnosticExecutionProofFailure) -> Self {
        match value {
            DiagnosticExecutionProofFailure::Unproven => Self::Unproven,
            DiagnosticExecutionProofFailure::UnboundedLoop => Self::UnboundedLoop,
            DiagnosticExecutionProofFailure::UnboundedRecursion => Self::UnboundedRecursion,
            DiagnosticExecutionProofFailure::Panic => Self::Panic,
            DiagnosticExecutionProofFailure::MissingElement => Self::MissingElement,
            DiagnosticExecutionProofFailure::Cancellation => Self::Cancellation,
            DiagnosticExecutionProofFailure::NonReturningPath => Self::NonReturningPath,
            DiagnosticExecutionProofFailure::Recovery => Self::Recovery,
            DiagnosticExecutionProofFailure::InputMutation => Self::InputMutation,
            DiagnosticExecutionProofFailure::DependencyErrors => Self::DependencyErrors,
            DiagnosticExecutionProofFailure::MissingEvidence => Self::MissingEvidence,
            DiagnosticExecutionProofFailure::ContractMismatch => Self::ContractMismatch,
            DiagnosticExecutionProofFailure::Circular => Self::Circular,
            DiagnosticExecutionProofFailure::DepthLimit { depth, limit } => Self::DepthLimit { depth, limit },
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub(super) enum ConditionJson {
    Source(String),
    Named(Vec<String>),
    Literal(String),
    Boolean(bool),
    Result,
    Argument(u32),
    GenericArgument(u32),
    Application {
        #[serde(skip_serializing_if = "Option::is_none")]
        subject: Option<DiagnosticTypeJson>,
        path: Vec<String>,
        types: Vec<DiagnosticTypeArgumentJson>,
        arguments: Vec<Self>,
    },
    Operation {
        operation: &'static str,
        operands: Vec<Self>,
    },
    Projection {
        value: Box<Self>,
        projection: ProjectionJson,
    },
    Present(Box<Self>),
    Unknown,
    Absent,
    Unit,
    String(String),
    Character(char),
    VariantTest {
        value: Box<Self>,
        variant: String,
    },
    StaticAddress(Vec<String>),
    NullPointer,
    Every {
        position: u32,
        start: Box<Self>,
        end: Box<Self>,
        condition: Box<Self>,
    },
    Position(u32),
    Elided,
}

impl ConditionJson {
    pub(super) fn from_condition(value: &Condition) -> Self {
        match value {
            Condition::Source(value) => Self::Source(value.structured_output_source().to_owned()),
            Condition::Named(path) => Self::Named(path.iter().map(String::from).collect()),
            Condition::Literal(value) => Self::Literal(value.structured_output_source().to_owned()),
            Condition::Boolean(value) => Self::Boolean(*value),
            Condition::Result => Self::Result,
            Condition::Argument(value) => Self::Argument(*value),
            Condition::GenericArgument(value) => Self::GenericArgument(*value),
            Condition::Application { subject, path, types, arguments } => Self::Application {
                subject: subject.as_ref().map(DiagnosticTypeJson::from_type),
                path: path.iter().map(String::from).collect(),
                types: types.iter().map(DiagnosticTypeArgumentJson::from_argument).collect(),
                arguments: arguments.iter().map(Self::from_condition).collect(),
            },
            Condition::Operation { operation, operands } => Self::Operation {
                operation: operation.as_str(),
                operands: operands.iter().map(Self::from_condition).collect(),
            },
            Condition::Projection { value, projection } => Self::Projection {
                value: Self::boxed(value),
                projection: ProjectionJson::from_projection(projection),
            },
            Condition::Present(value) => Self::Present(Self::boxed(value)),
            Condition::Unknown => Self::Unknown,
            Condition::Absent => Self::Absent,
            Condition::Unit => Self::Unit,
            Condition::String(value) => Self::String(value.structured_output_source().to_owned()),
            Condition::Character(value) => Self::Character(*value),
            Condition::VariantTest { value, variant } => Self::VariantTest {
                value: Self::boxed(value),
                variant: variant.as_str().to_owned(),
            },
            Condition::StaticAddress(path) => Self::StaticAddress(path.iter().map(String::from).collect()),
            Condition::NullPointer => Self::NullPointer,
            Condition::Every { position, start, end, condition } => Self::Every {
                position: *position,
                start: Self::boxed(start),
                end: Self::boxed(end),
                condition: Self::boxed(condition),
            },
            Condition::Position(position) => Self::Position(*position),
            Condition::Elided => Self::Elided,
        }
    }

    fn boxed(value: &Condition) -> Box<Self> {
        Box::new(Self::from_condition(value))
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub(super) enum ProjectionJson {
    Field(String),
    TupleElement(u32),
    Element(Box<ConditionJson>),
    Slice {
        start: Option<Box<ConditionJson>>,
        end: Option<Box<ConditionJson>>,
    },
    NullableValue,
}

impl ProjectionJson {
    fn from_projection(value: &Projection) -> Self {
        match value {
            Projection::Field(value) => Self::Field(value.as_str().to_owned()),
            Projection::TupleElement(value) => Self::TupleElement(*value),
            Projection::Element(index) => Self::Element(ConditionJson::boxed(index)),
            Projection::Slice { start, end } => Self::Slice {
                start: start.as_deref().map(ConditionJson::boxed),
                end: end.as_deref().map(ConditionJson::boxed),
            },
            Projection::NullableValue => Self::NullableValue,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ContractObligationJson, ExecutionProofFailureJson, WitnessTransferJson};
    use bray_diagnostics::{
        DiagnosticCondition as Condition, DiagnosticConditionProjection as Projection, DiagnosticContractObligation,
        DiagnosticContractObligationKind, DiagnosticExecutionProofFailure,
    };

    #[test]
    fn json_preserves_the_transfer_operation_carrier_and_complete_guarantee() {
        use bray_diagnostics::{DiagnosticWitnessTransfer, DiagnosticWitnessTransferKind};

        for (kind, operation) in [
            (DiagnosticWitnessTransferKind::Copy, "copy"),
            (DiagnosticWitnessTransferKind::Separation, "separation"),
        ] {
            let source = format!("inline {{\n{}\n}}", "statement;".repeat(20));

            let failure = DiagnosticWitnessTransfer {
                kind,
                carrier: Condition::Source(bray_testing::diagnostic_snippet(&source)),
                guarantee: Condition::Application {
                    subject: None,
                    path: vec![
                        bray_testing::diagnostic_name("app"),
                        bray_testing::diagnostic_name("live"),
                    ],
                    types: vec![],
                    arguments: vec![Condition::Source(bray_testing::diagnostic_snippet(&source))],
                },
            };

            let json = serde_json::to_value(WitnessTransferJson::from_failure(&failure))
                .expect("witness transfer JSON serializes");

            assert_eq!(json["operation"], operation);
            assert_eq!(json["carrier"]["value"], source);
            assert_eq!(json["guarantee"]["value"]["path"][1], "live");
            assert_eq!(json["guarantee"]["value"]["arguments"][0]["value"], source);
        }
    }

    #[test]
    fn json_preserves_contract_boundaries_and_nested_actual_arguments() {
        let actual = Condition::Application {
            subject: None,
            path: vec![
                bray_testing::diagnostic_name("api"),
                bray_testing::diagnostic_name("live"),
            ],
            types: vec![],
            arguments: vec![
                Condition::Projection {
                    value: Box::new(Condition::Source(bray_testing::diagnostic_snippet("owner"))),
                    projection: Projection::Field(bray_testing::diagnostic_name("token")),
                },
                Condition::Literal(bray_testing::diagnostic_snippet("42")),
            ],
        };

        let obligation = DiagnosticContractObligation {
            kind: DiagnosticContractObligationKind::CleanupRequirement,
            required: Condition::Argument(0),
            actual,
        };

        let json = serde_json::to_value(ContractObligationJson::from_obligation(&obligation))
            .expect("contract JSON serializes");

        assert_eq!(json["boundary"], "cleanup_requirement");
        assert_eq!(json["required"]["kind"], "argument");
        assert_eq!(json["actual"]["value"]["path"][1], "live");
        assert_eq!(json["actual"]["value"]["arguments"][0]["value"]["projection"]["value"], "token");
        assert_eq!(json["actual"]["value"]["arguments"][1]["value"], "42");
    }

    #[test]
    fn json_keeps_operational_proof_limits_typed() {
        let json = serde_json::to_value(ExecutionProofFailureJson::from_failure(
            DiagnosticExecutionProofFailure::DepthLimit { depth: 129, limit: 128 },
        ))
        .expect("proof failure JSON serializes");

        assert_eq!(json["reason"], "depth_limit");
        assert_eq!(json["depth"], 129);
        assert_eq!(json["limit"], 128);

        let json = serde_json::to_value(ExecutionProofFailureJson::from_failure(
            DiagnosticExecutionProofFailure::UnboundedLoop,
        ))
        .expect("termination failure JSON serializes");

        assert_eq!(json["reason"], "unbounded_loop");
    }
}
