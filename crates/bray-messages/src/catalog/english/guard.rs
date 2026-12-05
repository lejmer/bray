/// Compiler implementation vocabulary that no user-facing message may contain.
const INTERNAL_TERMS: &[&str] = &[
    "fact",
    "facts",
    "witness",
    "query",
    "queries",
    "skeleton",
    "interned",
    "compiler coordination",
    "belongs to store",
    "semantic store",
    "value-store",
];

/// Compiler phase and representation vocabulary that ordinary diagnostics must not contain.
///
/// Inspection diagnostics report on these compiler representations by request, so only
/// [`INTERNAL_TERMS`] applies to them.
const IMPLEMENTATION_TERMS: &[&str] = &[
    "hir",
    "mir",
    "bound node",
    "bound nodes",
    "checked node",
    "checked nodes",
    "lowering",
    "lowered",
    "terminator",
    "terminators",
    "frame descriptor",
    "frame descriptors",
    "storage identity",
    "storage identities",
    "semantic selection",
    "control-flow edge",
    "control-flow edges",
    "semantic unit",
    "semantic context",
    "codegen",
    "code generation unit",
    "code generation instance",
    "emission plan",
    "artifact contribution",
    "realization mapping",
    "backend",
    "partition",
    "demanded type",
];

/// Predicates that leave a primary message vague unless an argument names the affected construct.
const VAGUE_PREDICATES: &[&str] = &[
    "invalid",
    "inconsistent",
    "unavailable",
    "missing",
    "unsupported",
];

pub(crate) fn forbidden_internal_term(message: &str) -> Option<&'static str> {
    let normalized = message.to_ascii_lowercase();

    if normalized == "query" {
        // Compiler-profile descriptor vocabulary is documented by the opt-in profiling report
        // and is the only ordinary-catalog exception.
        return None;
    }

    find_term(&normalized, INTERNAL_TERMS)
}

pub(super) fn forbidden_profile_term(message: &str) -> Option<&'static str> {
    forbidden_internal_term(message).filter(|term| !matches!(*term, "query" | "queries"))
}

pub(crate) fn forbidden_ordinary_diagnostic_term(message: &str) -> Option<&'static str> {
    forbidden_internal_term(message)
        .or_else(|| find_term(&message.to_ascii_lowercase(), IMPLEMENTATION_TERMS))
}

pub(crate) fn vague_predicate(message: &str) -> Option<&'static str> {
    find_term(&message.to_ascii_lowercase(), VAGUE_PREDICATES)
}

fn find_term(normalized: &str, terms: &[&'static str]) -> Option<&'static str> {
    terms
        .iter()
        .copied()
        .find(|term| contains_word_or_phrase(normalized, term))
}

fn contains_word_or_phrase(message: &str, term: &str) -> bool {
    message.match_indices(term).any(|(start, matched)| {
        let end = start + matched.len();

        let before_is_word = message[..start]
            .chars()
            .next_back()
            .is_some_and(is_word_character);

        let after_is_word = message[end..].chars().next().is_some_and(is_word_character);

        !before_is_word && !after_is_word
    })
}

const fn is_word_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}
