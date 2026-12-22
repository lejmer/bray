//! Syntax forms of static constraints whose meaning needs no name resolution to recognize.

use crate::{
    AccessExpressionSyntax, ArgumentListSyntax, ArgumentSyntax, CallOperationSyntax, ExpressionSyntax,
    ExpressionSyntaxBuilder, GroupedExpressionSyntax, MemberAccessOperationSyntax, PathSyntax, PrimaryExpressionSyntax,
    SeparatedSyntaxNode, SourceSyntaxNode, SyntaxToken, TraitApplicationSyntax, TypeExpressionSyntax,
};

impl TypeExpressionSyntax {
    /// Returns the expression that this syntax spells where a constant is expected, such as `limit`, `Buffer<4>.SIZE` or
    /// `T(Sized).SIZE`. Other types, such as `&u8` or `[u8; 4]`, spell none.
    pub fn constant_expression(&self) -> Option<ExpressionSyntax> {
        // `Buffer<4>` alone is a type. It only leads to a constant when a member follows.
        if self.dot_token().is_none() && self.generic_argument_lists().next().is_some() {
            return None;
        }

        match self.grouped_type() {
            Some(inner) => inner.constant_expression(),
            None => self.constant_or_qualifier(),
        }
    }

    /// Returns the type in `(Type)`.
    fn grouped_type(&self) -> Option<TypeExpressionSyntax> {
        let mut types = self.type_expressions();
        let inner = types.next()?;

        let is_grouped = self.open_paren_token().is_some()
            && self.dot_token().is_none()
            && self.func_keyword().is_none()
            && self.comma_token().is_none()
            && types.next().is_none();

        is_grouped.then_some(inner)
    }

    fn constant_or_qualifier(&self) -> Option<ExpressionSyntax> {
        let mut builder = self.expression_builder();
        let mut parts = self.type_expressions();

        if let Some(dot) = self.dot_token() {
            let mut subject = parts.next()?.constant_or_qualifier()?;

            if let Some(application) = self.trait_applications().next() {
                subject = self.qualified_by(subject, &application)?;
            }

            builder.push_expression(subject);

            builder.push_member_access_operation(member_access(self, dot, self.identifier_token()?));
        } else if let Some(arguments) = self.generic_argument_lists().next() {
            builder.push_expression(parts.next()?.constant_or_qualifier()?);
            builder.push_generic_argument_list(arguments);
        } else if let Some(path) = self.path() {
            return self.path_expression(&path);
        } else {
            let inner = self.grouped_type()?.constant_or_qualifier()?;
            let mut group = GroupedExpressionSyntax::builder(self.source().clone(), self.full_range().start());

            group.push_open_paren_token(self.open_paren_token()?);
            group.push_expression(inner);
            group.push_close_paren_token(self.close_paren_token()?);

            let mut primary = PrimaryExpressionSyntax::builder(self.source().clone(), self.full_range().start());

            primary.push_grouped_expression(group.build());
            builder.push_primary_expression(primary.build());
        }

        Some(builder.build())
    }

    fn expression_builder(&self) -> ExpressionSyntaxBuilder {
        ExpressionSyntax::builder(self.source().clone(), self.full_range().start())
    }

    /// Returns `subject(application)`, which selects a member of the trait.
    fn qualified_by(
        &self,
        subject: ExpressionSyntax,
        application: &TraitApplicationSyntax,
    ) -> Option<ExpressionSyntax> {
        let start = application.full_range().start();
        let mut name = self.path_expression(&application.path())?;

        if let Some(arguments) = application.generic_argument_lists().next() {
            let mut applied = ExpressionSyntax::builder(self.source().clone(), start);

            applied.push_expression(name);
            applied.push_generic_argument_list(arguments);

            name = applied.build();
        }

        let mut argument = ArgumentSyntax::builder(self.source().clone(), start);

        argument.push_expression(name);

        let open = self.open_paren_token()?;
        let start = open.full_range().start();
        let mut arguments = ArgumentListSyntax::builder(self.source().clone(), start);

        arguments.push_open_paren_token(open);
        arguments.push_argument(argument.build());
        arguments.push_close_paren_token(self.close_paren_token()?);

        let mut call = CallOperationSyntax::builder(self.source().clone(), start);

        call.push_argument_list(arguments.build());

        let mut builder = self.expression_builder();

        builder.push_expression(subject);
        builder.push_call_operation(call.build());

        Some(builder.build())
    }

    fn path_expression(&self, path: &PathSyntax) -> Option<ExpressionSyntax> {
        let start = path.full_range().start();
        let mut identifiers = path.identifier_tokens();

        let mut access = AccessExpressionSyntax::builder(self.source().clone(), start);

        access.push_identifier_token(identifiers.next()?);

        let mut primary = PrimaryExpressionSyntax::builder(self.source().clone(), start);

        primary.push_access_expression(access.build());

        let mut root = ExpressionSyntax::builder(self.source().clone(), start);

        root.push_primary_expression(primary.build());

        let mut expression = root.build();

        for (dot, identifier) in path.dot_tokens().zip(identifiers) {
            let mut builder = ExpressionSyntax::builder(self.source().clone(), start);

            builder.push_expression(expression);
            builder.push_member_access_operation(member_access(self, dot, identifier));

            expression = builder.build();
        }

        Some(expression)
    }
}

fn member_access(syntax: &TypeExpressionSyntax, dot: SyntaxToken, member: SyntaxToken) -> MemberAccessOperationSyntax {
    let mut builder = MemberAccessOperationSyntax::builder(syntax.source().clone(), dot.full_range().start());

    builder.push_dot_token(dot);
    builder.push_identifier_token(member);

    builder.build()
}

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
    if let Some(form) = static_type_form(expression) {
        return Some(form);
    }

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

/// Returns the borrow, nullable, tuple, array or slice type that an expression such as `[u8; 8]` spells.
fn static_type_form(expression: &ExpressionSyntax) -> Option<TypeExpressionSyntax> {
    let mut builder = TypeExpressionSyntax::builder(expression.source().clone(), expression.full_range().start());

    if let Some(operation) = expression.nullable_propagation_operations().next() {
        builder.push_type_expression(static_type_expression_syntax(&expression.expressions().next()?)?);
        builder.push_question_token(operation.question_token());

        return Some(builder.build());
    }

    let primary = expression.primary_expression()?;

    if let Some(borrow) = primary.borrow_expressions().next() {
        builder.push_ampersand_token(borrow.ampersand_token());

        if let Some(mutable) = borrow.mut_keyword() {
            builder.push_mut_token(mutable);
        }

        builder.push_type_expression(static_type_expression_syntax(&borrow.expression())?);
    } else if let Some(tuple) = primary.tuple_expressions().next() {
        let mut separators = tuple.separator_tokens();

        builder.push_open_paren_token(tuple.open_paren_token());

        for element in tuple.expressions() {
            builder.push_type_expression(static_type_expression_syntax(&element)?);

            if let Some(separator) = separators.next() {
                builder.push_separator_token(separator);
            }
        }

        builder.push_close_paren_token(tuple.close_paren_token());
    } else {
        let array = primary.array_expressions().next()?;
        let mut parts = array.expressions();

        builder.push_open_bracket_token(array.open_bracket_token());
        builder.push_type_expression(static_type_expression_syntax(&parts.next()?)?);

        if let Some(semicolon) = array.semicolon_token() {
            builder.push_semicolon_token(semicolon);
            builder.push_expression(parts.next()?);
        }

        if parts.next().is_some() {
            return None;
        }

        builder.push_close_bracket_token(array.close_bracket_token());
    }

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
