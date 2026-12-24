use bray_declarations::SyntaxAnchor;
use bray_diagnostics::DiagnosticWitnessTransferKind;
use bray_ir::{MirOperationId, MirRequiredProof};
use bray_symbols::{AnySymbolId, CallableInstanceData, ConstantTermId, PredicateDomain};

use super::filled_arrays::SourceElements;
use super::known::UnprovenIsolation;
use super::loans::DeclaredIsolation;
use crate::ExecutionCondition;

/// A requirement of a call that nothing known where the call starts proves.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnprovenRequirement {
    /// The call.
    pub operation: MirOperationId,
    /// The source of the call, in a body that has source.
    pub source: Option<SyntaxAnchor>,
    /// The declaration that states the requirement. A callable value has none.
    pub callable: Option<CallableInstanceData>,
    /// Whether the call cleans up, so no expression makes it.
    pub cleanup: bool,
    /// Whether a memory operation keeps the declaration's contract, as an access to a raw place does, which the source
    /// can write as a place instead of a call.
    pub memory: bool,
    /// What the requirement speaks of: values, storage, trusted conditions that only trusted evidence establishes, or the
    /// thread that runs the code.
    pub domain: PredicateDomain,
    /// The condition of the callee's clause, over the callee's inputs. `None` when it has no form that another body can
    /// read, so nothing proves it.
    pub condition: Option<ConstantTermId>,
    /// The part of the condition that nothing proves, when the condition joins several with `&&`.
    pub missing: Option<ConstantTermId>,
    /// The source of the operations that ended trusted evidence for the requirement before the call.
    pub evidence_ends: Vec<SyntaxAnchor>,
}

/// A promise of a body's own declaration that nothing known where the body completes proves.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnprovenPostcondition {
    /// The position of the promise in [`BodyClauses::ensures`](super::obligations::BodyClauses::ensures).
    pub clause: usize,
    /// The source of the completion, in a body that has source.
    pub source: Option<SyntaxAnchor>,
    /// Where the evidence for a trusted condition ended on the way to the completion.
    pub evidence_ends: Vec<SyntaxAnchor>,
}

/// A trusted condition that a body's own declaration requires and that the body ends, although the declaration doesn't
/// say so.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EndedRequirement {
    /// The position of the condition in [`BodyClauses::requires`](super::obligations::BodyClauses::requires).
    pub clause: usize,
    /// Where the condition has to hold again, in a body that has source.
    pub at: Option<RequirementPoint>,
    /// The source of the operations that ended it.
    pub evidence_ends: Vec<SyntaxAnchor>,
}

/// Something that a body must prove at the end of a block and doesn't.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MissingProof {
    /// The source that requires the proof.
    pub source: SyntaxAnchor,
    /// What the body has to prove.
    pub required: MirRequiredProof,
    /// What is known about how many elements the source of an array generator has, when that is what is missing.
    pub elements: SourceElements,
}

/// Where a condition that a body may have broken has to hold again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequirementPoint {
    /// The body uses the whole value or completes.
    Use(SyntaxAnchor),
    /// The body can panic or be cancelled while something can still rely on the condition afterwards.
    Failure(SyntaxAnchor),
}

impl RequirementPoint {
    pub(super) const fn source(self) -> SyntaxAnchor {
        match self {
            Self::Use(source) | Self::Failure(source) => source,
        }
    }
}

/// Something that a type requires of every value, when a body creates or changes a value and nothing proves it again
/// before the value is used next.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnprovenValue {
    /// The last change of the value that it depends on, in a body that has source.
    pub change: Option<SyntaxAnchor>,
    pub required_at: Option<RequirementPoint>,
    /// The declaration of the type.
    pub declaration: AnySymbolId,
    /// The condition over the value. `None` when it has no form that a body can read, so nothing proves it.
    pub condition: Option<ConstantTermId>,
    /// Whether only trusted evidence can prove it.
    pub trusted: bool,
    /// Whether the body left the value itself alone and changed memory that the value may lead to.
    pub is_only_reached: bool,
}

impl UnprovenValue {
    /// Whether one of several others already says that the same change breaks the same requirement. That one then names the
    /// use of the value or the failure that tells more.
    pub(super) fn adds_to(&self, others: &mut [Self]) -> bool {
        let is_same = |other: &&mut Self| {
            (self.change, self.declaration, self.condition) == (other.change, other.declaration, other.condition)
        };

        let Some(other) = others.iter_mut().find(is_same) else {
            return false;
        };

        // Of two uses or two failures, the first stays.
        let is_use = matches!(self.required_at, Some(RequirementPoint::Use(_)));

        if other.required_at.is_none() || is_use && matches!(other.required_at, Some(RequirementPoint::Failure(_)))
        {
            other.required_at = self.required_at;
        }

        true
    }
}

/// What a body doesn't prove of the contracts that it has to keep.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct UnprovenClauses {
    /// The requirements of the body's calls.
    pub requirements: Vec<UnprovenRequirement>,
    /// What the body's own declaration promises, once for each completion that lacks it.
    pub postconditions: Vec<UnprovenPostcondition>,
    /// The trusted requirements of the body's own declaration that the body ends without saying so, once for each end of
    /// the body.
    pub ended_requirements: Vec<EndedRequirement>,
    /// What the types of the values that the body creates or changes require.
    pub values: Vec<UnprovenValue>,
    /// The `isolated(...)` conditions that the body's calls require.
    pub isolations: Vec<UnprovenIsolation>,
    /// The `isolated(...)` postconditions of the body's own declaration that nothing proves.
    pub isolation_promises: Vec<DeclaredIsolation>,
    /// The copies and partial moves of values whose trusted guarantees still stand.
    pub transferred_witnesses: Vec<TransferredWitness>,
}

/// A copy of a value that carries a trusted guarantee, which the copy would duplicate, or a move of a part of such a
/// value, which would separate the part from the guarantee.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferredWitness {
    pub kind: DiagnosticWitnessTransferKind,
    /// The source of the copy or move, in a body that has source.
    pub source: Option<SyntaxAnchor>,
    /// The guarantee that the value carries.
    pub guarantee: ExecutionCondition,
}
