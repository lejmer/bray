use bray_bound_tree::{
    BoundSourceAnchor, BoundUnit, BoundUnitKey, BoundUnitKeyData, BoundUnitKind, BoundUnitRoot,
};
use bray_symbols::{
    AnonymousCallableParameterSymbolId, AnonymousCallableSymbolId, AnySymbolId,
    CallableContractClauseKind, CallableExecution, PostconditionResultSymbolId, SymbolGraph,
    SymbolKey, SymbolKind,
};
use bray_syntax::SyntaxKind;

/// Declaration-owned inputs active in one bound semantic unit.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeclaredUnitContext {
    key: BoundUnitKey,
    owner: AnySymbolId,
    declaration: AnySymbolId,
}

impl DeclaredUnitContext {
    /// Creates semantic context for one declaration-owned bound unit.
    pub fn new(key: BoundUnitKey, owner: AnySymbolId, declaration: AnySymbolId) -> Self {
        Self {
            key,
            owner,
            declaration,
        }
    }

    /// Returns the stable semantic unit key.
    pub const fn key(&self) -> &BoundUnitKey {
        &self.key
    }

    /// Returns the declaration or synthesized declaration-surface owner.
    pub fn owner_key(&self) -> &SymbolKey {
        self.key.declared_owner()
    }

    /// Returns the exact symbol that owns the semantic unit.
    pub const fn owner(&self) -> AnySymbolId {
        self.owner
    }

    /// Returns the declaration whose semantic context is visible at entry.
    pub const fn declaration(&self) -> AnySymbolId {
        self.declaration
    }

    /// Returns the source construct that establishes this semantic context.
    pub fn source(&self) -> BoundSourceAnchor {
        self.key.source()
    }
}

/// Inputs that establish one nested anonymous callable boundary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AnonymousCallableContext {
    key: BoundUnitKey,
    callable: AnonymousCallableSymbolId,
    execution: CallableExecution,
    parameters: Box<[AnonymousCallableParameterSymbolId]>,
}

impl AnonymousCallableContext {
    /// Creates anonymous-callable context with parameters in declaration order.
    pub fn new(
        key: BoundUnitKey,
        callable: AnonymousCallableSymbolId,
        execution: CallableExecution,
        parameters: impl IntoIterator<Item = AnonymousCallableParameterSymbolId>,
    ) -> Self {
        Self {
            key,
            callable,
            execution,
            parameters: parameters.into_iter().collect(),
        }
    }

    /// Returns the stable anonymous-callable unit key.
    pub const fn key(&self) -> &BoundUnitKey {
        &self.key
    }

    /// Returns the local anonymous-callable symbol.
    pub const fn callable(&self) -> AnonymousCallableSymbolId {
        self.callable
    }

    /// Returns the callable's synchronous or asynchronous execution mode.
    pub const fn execution(&self) -> CallableExecution {
        self.execution
    }

    /// Returns anonymous parameters in declaration order.
    pub fn parameters(&self) -> &[AnonymousCallableParameterSymbolId] {
        &self.parameters
    }
}

/// Inputs that establish one callable contract-clause context.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractClauseContext {
    declaration: DeclaredUnitContext,
    kind: CallableContractClauseKind,
    result: Option<PostconditionResultSymbolId>,
}

impl ContractClauseContext {
    /// Creates callable contract-clause context.
    pub fn new(
        declaration: DeclaredUnitContext,
        kind: CallableContractClauseKind,
        result: Option<PostconditionResultSymbolId>,
    ) -> Self {
        Self {
            declaration,
            kind,
            result,
        }
    }

    /// Returns the declaration-owned entry data.
    pub const fn declaration(&self) -> &DeclaredUnitContext {
        &self.declaration
    }

    /// Returns the exact callable contract-clause category.
    pub const fn kind(&self) -> CallableContractClauseKind {
        self.kind
    }

    /// Returns the normal-result binding available to a value-producing postcondition.
    pub const fn result(&self) -> Option<PostconditionResultSymbolId> {
        self.result
    }
}

/// The category-specific semantic context active at one bound-unit entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SemanticUnitContext {
    /// A declared callable or lifecycle body.
    CallableBody(DeclaredUnitContext),
    /// An anonymous callable nested in another semantic unit.
    AnonymousCallable(AnonymousCallableContext),
    /// A parameter, field, or payload runtime default.
    RuntimeDefault(DeclaredUnitContext),
    /// A constant definition template.
    ConstantTemplate(DeclaredUnitContext),
    /// A constant expression embedded in a type-expression template.
    EmbeddedConstant(DeclaredUnitContext),
    /// A predicate definition.
    PredicateDefinition(DeclaredUnitContext),
    /// A declaration constraint expression.
    Constraint(DeclaredUnitContext),
    /// A callable contract clause.
    ContractClause(ContractClauseContext),
    /// A source module contribution target gate.
    TargetGate(DeclaredUnitContext),
}

impl SemanticUnitContext {
    /// Returns the semantic unit category selected by this context.
    pub const fn kind(&self) -> BoundUnitKind {
        match self {
            Self::CallableBody(_) => BoundUnitKind::CallableBody,
            Self::AnonymousCallable(_) => BoundUnitKind::AnonymousCallable,
            Self::RuntimeDefault(_) => BoundUnitKind::RuntimeDefault,
            Self::ConstantTemplate(_) => BoundUnitKind::ConstantTemplate,
            Self::EmbeddedConstant(_) => BoundUnitKind::EmbeddedConstant,
            Self::PredicateDefinition(_) => BoundUnitKind::PredicateDefinition,
            Self::Constraint(_) => BoundUnitKind::Constraint,
            Self::ContractClause(_) => BoundUnitKind::ContractClause,
            Self::TargetGate(_) => BoundUnitKind::TargetGate,
        }
    }

    /// Returns the exact bound-unit key selected by this context.
    pub const fn key(&self) -> &BoundUnitKey {
        match self {
            Self::CallableBody(entry)
            | Self::RuntimeDefault(entry)
            | Self::ConstantTemplate(entry)
            | Self::EmbeddedConstant(entry)
            | Self::PredicateDefinition(entry)
            | Self::Constraint(entry)
            | Self::TargetGate(entry) => entry.key(),
            Self::AnonymousCallable(entry) => entry.key(),
            Self::ContractClause(entry) => entry.declaration().key(),
        }
    }
}

/// Constructs the category-specific semantic context for one bound unit.
///
/// The symbol graph must own the unit's declared identities. Broken producer contracts panic.
pub fn semantic_unit_context(symbols: &SymbolGraph, unit: &BoundUnit) -> SemanticUnitContext {
    match (unit.key().data(), unit.root()) {
        (BoundUnitKeyData::CallableBody(_), BoundUnitRoot::CallableBody { .. }) => {
            SemanticUnitContext::CallableBody(declared_entry(symbols, unit))
        }
        (
            BoundUnitKeyData::AnonymousCallable(_),
            BoundUnitRoot::AnonymousCallable {
                callable,
                execution,
                ..
            },
        ) => {
            let Some(callable) = unit.local_symbols().anonymous_callable(callable) else {
                panic!(
                    "anonymous callable {callable:?} must belong to bound unit {:?}",
                    unit.key()
                );
            };

            // The context and bound unit share the same immutable key identity.
            let key = unit.key().clone();

            SemanticUnitContext::AnonymousCallable(AnonymousCallableContext::new(
                key,
                callable.id(),
                execution,
                callable.parameters().iter().copied(),
            ))
        }
        (BoundUnitKeyData::RuntimeDefault(_), BoundUnitRoot::Expression(_)) => {
            SemanticUnitContext::RuntimeDefault(declared_entry(symbols, unit))
        }
        (BoundUnitKeyData::ConstantTemplate(_), BoundUnitRoot::Expression(_)) => {
            SemanticUnitContext::ConstantTemplate(declared_entry(symbols, unit))
        }
        (BoundUnitKeyData::EmbeddedConstant(_), BoundUnitRoot::Expression(_)) => {
            SemanticUnitContext::EmbeddedConstant(declared_entry(symbols, unit))
        }
        (BoundUnitKeyData::PredicateDefinition(_), BoundUnitRoot::Expression(_)) => {
            SemanticUnitContext::PredicateDefinition(declared_entry(symbols, unit))
        }
        (BoundUnitKeyData::Constraint(_), BoundUnitRoot::ExpressionSequence(_)) => {
            SemanticUnitContext::Constraint(declared_entry(symbols, unit))
        }
        (
            BoundUnitKeyData::ContractClause(_) | BoundUnitKeyData::CallableTypeClause { .. },
            BoundUnitRoot::ExpressionSequence(_),
        ) => {
            let kind = contract_clause_kind(unit);

            let result = unit
                .local_symbols()
                .scopes()
                .iter()
                .find_map(bray_symbols::LocalScope::postcondition_result);

            SemanticUnitContext::ContractClause(ContractClauseContext::new(
                declared_entry(symbols, unit),
                kind,
                result,
            ))
        }
        (BoundUnitKeyData::TargetGate(_), BoundUnitRoot::Expression(_)) => {
            SemanticUnitContext::TargetGate(declared_entry(symbols, unit))
        }
        _ => panic!(
            "bound root {:?} must match semantic unit {:?}",
            unit.root(),
            unit.key()
        ),
    }
}

fn contract_clause_kind(unit: &BoundUnit) -> CallableContractClauseKind {
    let actual = unit.key().source().syntax().syntax_kind();

    match actual {
        SyntaxKind::RequiresClause | SyntaxKind::WhenClause => CallableContractClauseKind::Requires,
        SyntaxKind::EnsuresClause => CallableContractClauseKind::Ensures,
        SyntaxKind::WithClause => CallableContractClauseKind::Static,
        _ => panic!(
            "contract clause unit {:?} must carry a clause syntax kind, found {actual:?}",
            unit.key()
        ),
    }
}

fn declared_entry(symbols: &SymbolGraph, unit: &BoundUnit) -> DeclaredUnitContext {
    let Some(owner) = symbols.symbol_for_key(unit.key().declared_owner()) else {
        panic!(
            "semantic unit {:?} must have an owner in its symbol graph",
            unit.key()
        );
    };

    let declaration = if is_runtime_default_provider(owner.kind()) {
        let Some(declaration) = symbols.containing_symbol(owner) else {
            panic!(
                "default provider {owner:?} for unit {:?} must have a containing declaration",
                unit.key()
            );
        };

        declaration
    } else {
        owner
    };

    // The context and bound unit share the same immutable key identity.
    DeclaredUnitContext::new(unit.key().clone(), owner, declaration)
}

const fn is_runtime_default_provider(kind: SymbolKind) -> bool {
    matches!(
        kind,
        SymbolKind::CallableParameterDefaultProvider
            | SymbolKind::StructFieldDefaultProvider
            | SymbolKind::UnionPayloadDefaultProvider
    )
}
