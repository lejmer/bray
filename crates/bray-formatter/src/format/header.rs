use bray_syntax::{LambdaExpressionSyntax, SyntaxKind, SyntaxNodeView, TypeExpressionSyntax};

use super::context::is_callable_declaration;
use super::writer::FormatWriter;

/// Header layout of the constructs that own contract clauses.
///
/// A header runs from its owner's start to the owner's body or terminator.
/// Contract clauses and a callable's parameter group belong to the innermost
/// header, so a callable type or lambda nested in another header cannot open
/// or close the enclosing header's layout.
///
/// Directives that start a lambda or a callable alias's right-hand side are in
/// value position. Each goes on its own line, and the construct follows at the
/// same indentation. Directives of other callable types belong to a type
/// annotation and stay inline.
pub(super) struct Headers {
    indentation: bool,
    directive_line_breaks: bool,
    headers: Vec<Header>,
}

struct Header {
    depth: usize,
    callable: bool,
    result_type: bool,
    open: bool,
    parameter_group: ParameterGroup,
    clause_indent: bool,
    directives: DirectiveLayout,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum DirectiveLayout {
    Inline,
    OwnLines { indented: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ParameterGroup {
    Closed,
    Parameters,
    Result { indented: bool },
}

impl Headers {
    pub(super) const fn new(indentation: bool, directive_line_breaks: bool) -> Self {
        Self {
            indentation,
            directive_line_breaks,
            headers: Vec::new(),
        }
    }

    pub(super) fn enter_node(
        &mut self,
        node: SyntaxNodeView<'_>,
        parent: Option<SyntaxKind>,
        depth: usize,
        starts_line: bool,
        writer: &mut FormatWriter,
    ) {
        let kind = node.kind();

        if is_header_body(kind)
            && self
                .innermost_depth()
                .is_some_and(|owner| owner + 1 == depth)
        {
            self.close_innermost(writer);
        }

        if !owns_header(node) {
            return;
        }

        let result_type = parent == Some(SyntaxKind::CallableResultClause)
            && self
                .headers
                .last()
                .is_some_and(|header| header.callable && header.depth + 2 == depth);

        let directives = if self.directive_line_breaks && has_value_directives(node, parent) {
            // A construct that starts a statement or a list entry keeps that
            // line's indentation for its directives.
            let indented = self.indentation && !starts_line;

            if indented {
                writer.increase_indent();
            }

            writer.request_newlines(1);

            DirectiveLayout::OwnLines { indented }
        } else {
            DirectiveLayout::Inline
        };

        self.headers.push(Header {
            depth,
            callable: is_callable_form(node),
            result_type,
            open: true,
            parameter_group: ParameterGroup::Closed,
            clause_indent: false,
            directives,
        });
    }

    pub(super) fn leave_node(&mut self, depth: usize, writer: &mut FormatWriter) {
        if self.innermost_depth() != Some(depth) {
            return;
        }

        self.close_innermost(writer);

        let header = self.headers.pop();

        if header
            .is_some_and(|header| header.directives == DirectiveLayout::OwnLines { indented: true })
        {
            writer.decrease_indent();
        }
    }

    /// Returns whether the innermost header's directives each take their own line.
    pub(super) fn separates_directives(&self) -> bool {
        self.headers
            .last()
            .is_some_and(|header| matches!(header.directives, DirectiveLayout::OwnLines { .. }))
    }

    /// Closes the innermost header at a terminator token that its owner holds directly.
    pub(super) fn terminate(&mut self, parent_depth: usize, writer: &mut FormatWriter) {
        if self.innermost_depth() == Some(parent_depth) {
            self.close_innermost(writer);
        }
    }

    /// Returns whether a token whose parent sits at `parent_depth` belongs to
    /// the parameter list of the innermost header's callable.
    pub(super) fn is_callable_parameter_list(&self, parent_depth: usize) -> bool {
        self.headers.last().is_some_and(|header| {
            header.callable && header.open && header.depth + 1 == parent_depth
        })
    }

    /// Keeps a callable's parameter list and result clause in one group.
    pub(super) fn open_parameter_group(&mut self, writer: &mut FormatWriter) {
        let header = self.innermost_mut();

        assert_eq!(
            header.parameter_group,
            ParameterGroup::Closed,
            "a callable header must open one parameter group"
        );

        writer.begin_group();
        header.parameter_group = ParameterGroup::Parameters;
    }

    /// Continues a callable's parameter group into its indented result clause.
    pub(super) fn finish_parameters(&mut self, writer: &mut FormatWriter) {
        let indented = self.indentation;

        if indented {
            writer.increase_indent();
        }

        self.innermost_mut().parameter_group = ParameterGroup::Result { indented };
    }

    /// Starts a contract clause on its own continuation line of the innermost header.
    pub(super) fn begin_clause(&mut self, writer: &mut FormatWriter) {
        let indentation = self.indentation;

        let Some((header, enclosing)) = self
            .headers
            .split_last_mut()
            .filter(|(header, _)| header.open)
        else {
            return;
        };

        close_parameter_group(header, writer);

        // A clause of a callable result type also ends the enclosing callable's
        // parameter group, which would otherwise have to break its parameters.
        if header.result_type
            && let Some(enclosing) = enclosing.last_mut()
        {
            close_parameter_group(enclosing, writer);
        }

        if !header.clause_indent && indentation {
            writer.increase_indent();
            header.clause_indent = true;
        }
    }

    fn innermost_depth(&self) -> Option<usize> {
        self.headers.last().map(|header| header.depth)
    }

    fn innermost_mut(&mut self) -> &mut Header {
        self.headers
            .last_mut()
            .expect("formatter header layout requires an enclosing header")
    }

    fn close_innermost(&mut self, writer: &mut FormatWriter) {
        let header = self.innermost_mut();

        close_parameter_group(header, writer);

        if header.clause_indent {
            writer.decrease_indent();
            header.clause_indent = false;
        }

        header.open = false;
    }
}

fn close_parameter_group(header: &mut Header, writer: &mut FormatWriter) {
    match header.parameter_group {
        ParameterGroup::Closed => return,
        ParameterGroup::Result { indented: true } => writer.decrease_indent(),
        ParameterGroup::Parameters | ParameterGroup::Result { indented: false } => {}
    }

    writer.end_group();
    header.parameter_group = ParameterGroup::Closed;
}

fn owns_header(node: SyntaxNodeView<'_>) -> bool {
    is_callable_form(node)
        || matches!(
            node.kind(),
            SyntaxKind::StructDeclaration
                | SyntaxKind::UnionDeclaration
                | SyntaxKind::StaticDeclaration
                | SyntaxKind::CallableContractDeclaration
                | SyntaxKind::TraitDeclaration
                | SyntaxKind::InherentImplementationDeclaration
                | SyntaxKind::UnnamedTraitImplementationDeclaration
                | SyntaxKind::NamedTraitImplementationDeclaration
        )
}

fn is_callable_form(node: SyntaxNodeView<'_>) -> bool {
    match node.kind() {
        SyntaxKind::TypeExpression => node
            .cast::<TypeExpressionSyntax>()
            .is_some_and(|type_expression| type_expression.func_keyword().is_some()),
        kind => kind == SyntaxKind::LambdaExpression || is_callable_declaration(kind),
    }
}

fn has_value_directives(node: SyntaxNodeView<'_>, parent: Option<SyntaxKind>) -> bool {
    match node.kind() {
        SyntaxKind::LambdaExpression => node
            .cast::<LambdaExpressionSyntax>()
            .is_some_and(|lambda| lambda.callable_directives().abi_directives().next().is_some()),
        SyntaxKind::TypeExpression if parent == Some(SyntaxKind::CallableContractDeclaration) => {
            node.cast::<TypeExpressionSyntax>().is_some_and(|callable| {
                callable
                    .callable_directives()
                    .any(|directives| directives.abi_directives().next().is_some())
            })
        }
        _ => false,
    }
}

const fn is_header_body(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::CallableBodyBlockExpression
            | SyntaxKind::StructBody
            | SyntaxKind::UnionBody
            | SyntaxKind::TraitBody
            | SyntaxKind::ImplementationBody
    )
}
