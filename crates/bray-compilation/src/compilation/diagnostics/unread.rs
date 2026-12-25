//! Variables and parameters whose value nothing reads.

use std::collections::BTreeSet;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{
    BoundAssignmentOperator, BoundExpression, BoundExpressionId, BoundReferenceTarget, BoundUnit, BoundUnitKind,
    PatternOperation, SemanticSelection,
};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticName,
    DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_source::SourceId;
use bray_symbols::{
    AnyLocalSymbolId, AnySymbolId, CallableSignatureQuery, CallableSymbolId, SymbolName, SymbolQueryRequest, TypeData,
    TypeExpressionTemplate,
};

use crate::compilation::Compilation;
use crate::compilation::binder::binding_query_error;
use crate::fact::{CancellationToken, FactQueryError, QueryPriority};

impl Compilation {
    /// Warns about each variable and parameter of a source whose value nothing reads.
    pub(in crate::compilation) fn unread_variable_diagnostics(
        &self,
        source: SourceId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let units = self.bound_units_for_source(source, cancellation, QueryPriority::Background)?;
        let mut read = BTreeSet::new();

        for unit in &units {
            read.extend(self.read_names(unit.value(), cancellation)?);
        }

        let mut diagnostics = DiagnosticBag::new();

        for unit in &units {
            cancellation.check()?;

            let unit = unit.value();

            self.add_unread_locals(unit, &read, cancellation, &mut diagnostics)?;

            if unit.key().kind() == BoundUnitKind::CallableBody {
                self.add_unread_parameters(unit, &read, cancellation, &mut diagnostics)?;
            }
        }

        Ok(diagnostics)
    }

    /// Returns the names whose value a unit reads. An assignment that replaces a value or a part of it reads nothing.
    fn read_names(
        &self,
        unit: &BoundUnit,
        cancellation: &CancellationToken,
    ) -> Result<Vec<BoundReferenceTarget>, FactQueryError> {
        let tree = unit.tree();
        let values = self.semantic_value_store()?;
        let mut replaced = BTreeSet::new();

        for (_, expression) in tree.expressions() {
            let BoundExpression::Assignment(assignment) = expression else {
                continue;
            };

            if assignment.operator() != BoundAssignmentOperator::Assign {
                continue;
            }

            let mut destination = assignment.operands()[0];

            while let Some(BoundExpression::MemberAccess(member)) = tree.expression(destination) {
                destination = member.receiver();

                let semantics = self.expression_semantics_with_cancellation(unit.key().clone(), cancellation)?;

                // What a reference leads to belongs to another variable, so finding it reads the reference.
                if semantics
                    .result()
                    .value()
                    .types()
                    .expression(destination)
                    .is_none_or(|receiver| matches!(values.type_data(receiver.ty()), TypeData::Borrow { .. }))
                {
                    break;
                }

                replaced.insert(destination);
            }

            // Such a binding names a part of the matched value, so an assignment changes that value.
            if let Some(BoundReferenceTarget::Local(AnyLocalSymbolId::Binding(binding))) =
                self.named_value(unit, destination, cancellation)?
                && self
                    .patterns_with_cancellation(unit.key().clone(), cancellation)?
                    .result()
                    .value()
                    .binding_type(binding)
                    .is_some_and(|binding| {
                        !matches!(binding.operation(), PatternOperation::Consume | PatternOperation::Copy)
                    })
            {
                replaced.remove(&destination);

                continue;
            }

            replaced.insert(assignment.operands()[0]);
        }

        let mut names = Vec::new();

        for (id, _) in tree.expressions().filter(|(id, _)| !replaced.contains(id)) {
            names.extend(self.named_value(unit, id, cancellation)?);
        }

        Ok(names)
    }

    /// Returns what an expression names, when it is a name.
    fn named_value(
        &self,
        unit: &BoundUnit,
        id: BoundExpressionId,
        cancellation: &CancellationToken,
    ) -> Result<Option<BoundReferenceTarget>, FactQueryError> {
        Ok(match unit.tree().expression(id) {
            Some(BoundExpression::Name(name)) => Some(name.target().declared()),
            // Only the type of the matched value tells whether a name in a pattern is a variable.
            Some(BoundExpression::PatternReference(_)) => {
                let semantics = self.expression_semantics_with_cancellation(unit.key().clone(), cancellation)?;

                match semantics.result().value().selections().expression(id) {
                    Some(SemanticSelection::Reference(target)) => Some(target.declared()),
                    _ => None,
                }
            }
            _ => None,
        })
    }

    fn add_unread_locals(
        &self,
        unit: &BoundUnit,
        read: &BTreeSet<BoundReferenceTarget>,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(), FactQueryError> {
        let symbols = unit.local_symbols();

        // The names of the inputs of a callable type only describe them.
        let inputs = symbols
            .contract_inputs()
            .iter()
            .map(|input| input.id())
            .collect::<BTreeSet<_>>();

        for binding in symbols.bindings() {
            if binding.is_recovered()
                || inputs.contains(&binding.id())
                || read.contains(&BoundReferenceTarget::Local(binding.id().into()))
            {
                continue;
            }

            let patterns = self.patterns_with_cancellation(unit.key().clone(), cancellation)?;

            let Some(ty) = patterns.result().value().binding_type(binding.id()) else {
                continue;
            };

            if self.has_declared_end(ty.ty(), cancellation)? {
                continue;
            }

            let anchor = binding
                .key()
                .anchors()
                .first()
                .copied()
                .expect("a local binding has a source anchor");

            diagnostics.add(unread_variable(binding.name(), anchor));
        }

        Ok(())
    }

    fn add_unread_parameters(
        &self,
        unit: &BoundUnit,
        read: &BTreeSet<BoundReferenceTarget>,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(), FactQueryError> {
        let symbols = self.symbol_graph()?;

        let callable = symbols
            .symbol_for_key(unit.key().declared_owner())
            .and_then(CallableSymbolId::try_from_any)
            .expect("a callable body has a callable owner");

        // A trait decides the parameters of its members and their implementations, and scoped use the one of its exit.
        if matches!(
            callable,
            CallableSymbolId::TraitMember(_)
                | CallableSymbolId::TraitScopeEnter(_)
                | CallableSymbolId::TraitScopeExit(_)
                | CallableSymbolId::TraitFulfillment(_)
                | CallableSymbolId::TraitScopeEnterFulfillment(_)
                | CallableSymbolId::TraitScopeExitFulfillment(_)
                | CallableSymbolId::ScopeExit(_)
        ) {
            return Ok(());
        }

        let (parameters, _) = symbols
            .callable_parameters_and_receiver(callable)
            .expect("a callable with a body is declared in this product");

        for (index, parameter) in parameters.iter().enumerate() {
            if read.contains(&BoundReferenceTarget::Surface(AnySymbolId::from(*parameter))) {
                continue;
            }

            let context = self.binding_context(cancellation)?;

            let signature = context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
                .map_err(binding_query_error)?;

            let has_declared_end = match signature.value().callable_type() {
                TypeExpressionTemplate::Resolved(ty) => match self.semantic_value_store()?.type_data(*ty) {
                    TypeData::Callable(callable) => {
                        self.has_declared_end(callable.parameters()[index].ty(), cancellation)?
                    }
                    ty => panic!("a callable signature has a callable type: {ty:?}"),
                },
                TypeExpressionTemplate::Callable(callable) => {
                    self.declares_ending_value(callable.parameters()[index].ty(), cancellation)?
                }
                ty => panic!("a callable signature has a callable type: {ty:?}"),
            };

            if has_declared_end {
                continue;
            }

            let parameter = AnySymbolId::from(*parameter);
            let name = symbols.member_name(parameter).expect("a declared parameter has a name");

            let anchor = symbols
                .declaration_syntax_anchor(parameter)
                .expect("a declared parameter has a source anchor");

            diagnostics.add(unread_variable(name, anchor));
        }

        Ok(())
    }
}

fn unread_variable(name: &SymbolName, anchor: SyntaxAnchor) -> Diagnostic {
    let span = anchor.span();

    Diagnostic::new(DiagnosticKind::BindingUnreadVariable, SeverityKind::Warning)
        .with_primary_span(span)
        .with_arg(DiagnosticArg::referenced_name(DiagnosticName::of(name)))
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnreadVariable, span))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::DiscardUnreadVariable))
}
