//! Syntax forms of static constraints whose meaning needs no name resolution to recognize.

use crate::{
    ExpressionSyntax, PathSyntax, SourceSyntaxNode, SyntaxToken, TraitApplicationSyntax, TypeExpressionSyntax,
};

impl ExpressionSyntax {
    /// Returns the name and the type argument of an item that has the form of a type condition: a name with one
    /// generic argument, called with no arguments, such as `transferable<T>()`.
    pub fn type_condition_constraint(&self) -> Option<(PathSyntax, TypeExpressionSyntax)> {
        type_condition_syntax(self)
    }

    /// Returns the type expression that an expression in a static constraint spells, when its syntax can denote a
    /// type.
    pub fn static_type_expression(&self) -> Option<TypeExpressionSyntax> {
        static_type_expression_syntax(self)
    }
}

/// Returns the name and the type argument of an item that has the form of a type condition: a name with one generic
/// argument, called with no arguments.
fn type_condition_syntax(expression: &ExpressionSyntax) -> Option<(PathSyntax, TypeExpressionSyntax)> {
    let mut callees = expression.expressions();
    let callee = callees.next()?;

    if callees.next().is_some() || has_operation(expression) || has_operation(&callee) {
        return None;
    }

    if callee.expressions().next().is_some() || callee.call_operations().next().is_some() {
        return None;
    }

    let access = callee.primary_expression()?.access_expression()?;

    if access.access_expressions().next().is_some() || access.member_access_operations().next().is_some() {
        return None;
    }

    let mut calls = expression.call_operations();
    let call = calls.next()?;

    if calls.next().is_some() || call.argument_list().arguments().next().is_some() {
        return None;
    }

    let mut lists = call.generic_argument_lists();
    let list = lists.next()?;

    if lists.next().is_some() {
        return None;
    }

    let mut arguments = list.generic_arguments();
    let argument = arguments.next()?;

    if arguments.next().is_some() {
        return None;
    }

    let mut types = argument.type_expressions();
    let mut values = argument.expressions();

    let argument = match (types.next(), values.next()) {
        (Some(ty), None) => ty,
        (None, Some(value)) => static_type_expression_syntax(&value)?,
        _ => return None,
    };

    let mut builder = PathSyntax::builder(expression.source().clone());

    builder.push_identifier_token(access.identifier_token()?);

    Some((builder.build(), argument))
}

/// Returns whether an expression has an operator or a postfix operation other than a call.
fn has_operation(expression: &ExpressionSyntax) -> bool {
    expression.operator_token().is_some()
        || expression.member_access_operations().next().is_some()
        || expression.element_index_operations().next().is_some()
        || expression.slice_index_operations().next().is_some()
        || expression.nullable_propagation_operations().next().is_some()
        || expression.conversion_operations().next().is_some()
}

fn static_type_expression_syntax(expression: &ExpressionSyntax) -> Option<TypeExpressionSyntax> {
    if let Some(path) = static_type_path(expression) {
        let mut builder = TypeExpressionSyntax::builder(expression.source().clone(), expression.full_range().start());

        builder.push_path(path);

        return Some(builder.build());
    }

    let mut expressions = expression.expressions();
    let subject = expressions.next()?;

    if expressions.next().is_some() {
        return None;
    }

    if let Some(arguments) = expression.generic_argument_lists().next() {
        if expression.struct_construction_bodies().next().is_some() {
            return None;
        }

        let mut builder = TypeExpressionSyntax::builder(expression.source().clone(), expression.full_range().start());

        builder.push_type_expression(static_type_expression_syntax(&subject)?);
        builder.push_generic_argument_list(arguments);

        return Some(builder.build());
    }

    let mut members = expression.member_access_operations();
    let member = members.next()?;

    if members.next().is_some() {
        return None;
    }

    let call = subject.call_operations().next()?;
    let arguments = call.argument_list();
    let mut inputs = arguments.arguments();
    let input = inputs.next()?;

    if inputs.next().is_some() || input.identifier_token().is_some() || call.generic_argument_lists().next().is_some() {
        return None;
    }

    let application = static_trait_application_syntax(&input.expression())?;
    let subject = static_type_expression_syntax(&subject.expressions().next()?)?;

    let mut builder = TypeExpressionSyntax::builder(expression.source().clone(), expression.full_range().start());

    builder.push_type_expression(subject);
    builder.push_open_paren_token(arguments.open_paren_token());
    builder.push_trait_application(application);
    builder.push_close_paren_token(arguments.close_paren_token());
    builder.push_dot_token(member.dot_token());
    builder.push_identifier_token(member.identifier_token()?);

    Some(builder.build())
}

fn static_trait_application_syntax(expression: &ExpressionSyntax) -> Option<TraitApplicationSyntax> {
    let arguments = expression.generic_argument_lists().next();

    let path = match arguments {
        Some(_) => static_type_path(&expression.expressions().next()?)?,
        None => static_type_path(expression)?,
    };

    let mut builder = TraitApplicationSyntax::builder(expression.source().clone(), expression.full_range().start());

    builder.push_path(path);

    if let Some(arguments) = arguments {
        builder.push_generic_argument_list(arguments);
    }

    Some(builder.build())
}

fn static_type_path(expression: &ExpressionSyntax) -> Option<PathSyntax> {
    let mut identifiers = Vec::new();
    let mut dots = Vec::new();

    collect_static_type_path(expression, &mut identifiers, &mut dots)?;

    let mut builder = PathSyntax::builder(expression.source().clone());

    builder.push_identifier_token(identifiers.remove(0));

    for (dot, identifier) in dots.into_iter().zip(identifiers) {
        builder.push_dot_token(dot);
        builder.push_identifier_token(identifier);
    }

    Some(builder.build())
}

fn collect_static_type_path(
    expression: &ExpressionSyntax,
    identifiers: &mut Vec<SyntaxToken>,
    dots: &mut Vec<SyntaxToken>,
) -> Option<()> {
    if let Some(primary) = expression.primary_expression() {
        let access = primary.access_expression()?;

        if access.access_expressions().next().is_some()
            || access.member_access_operations().next().is_some()
            || access.element_index_operations().next().is_some()
            || access.slice_index_operations().next().is_some()
        {
            return None;
        }

        identifiers.push(access.identifier_token()?);

        return Some(());
    }

    let mut expressions = expression.expressions();
    let subject = expressions.next()?;

    if expressions.next().is_some() {
        return None;
    }

    let mut members = expression.member_access_operations();
    let member = members.next()?;

    if members.next().is_some() {
        return None;
    }

    collect_static_type_path(&subject, identifiers, dots)?;

    dots.push(member.dot_token());
    identifiers.push(member.identifier_token()?);

    Some(())
}
