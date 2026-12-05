use bray_syntax::{SyntaxKind, SyntaxNodeView, TypeExpressionSyntax};

use super::context::is_callable_declaration;
use super::writer::FormatWriter;

/// Header layout of the constructs that own contract clauses.
///
/// A header runs from its owner's start to the owner's body or terminator.
/// Contract clauses and a callable declaration's parameter group belong to the
/// innermost header, so a callable type or lambda nested in another header
/// cannot open or close the enclosing header's layout.
pub(super) struct Headers {
    indentation: bool,
    headers: Vec<Header>,
}

struct Header {
    depth: usize,
    declaration: bool,
    open: bool,
    parameter_group: ParameterGroup,
    clause_indent: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ParameterGroup {
    Closed,
    Parameters,
    Result { indented: bool },
}

impl Headers {
    pub(super) const fn new(indentation: bool) -> Self {
        Self {
            indentation,
            headers: Vec::new(),
        }
    }

    pub(super) fn enter_node(
        &mut self,
        node: SyntaxNodeView<'_>,
        parent: Option<SyntaxKind>,
        depth: usize,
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

        // A callable result type lays out its own lists and clauses, so the
        // declaration's parameter group ends where that type starts.
        if parent == Some(SyntaxKind::CallableResultClause)
            && let Some(header) = self.headers.last_mut()
            && header.declaration
            && header.depth + 2 == depth
        {
            close_parameter_group(header, writer);
        }

        self.headers.push(Header {
            depth,
            declaration: is_callable_declaration(kind),
            open: true,
            parameter_group: ParameterGroup::Closed,
            clause_indent: false,
        });
    }

    pub(super) fn leave_node(&mut self, depth: usize, writer: &mut FormatWriter) {
        if self.innermost_depth() != Some(depth) {
            return;
        }

        self.close_innermost(writer);
        self.headers.pop();
    }

    /// Closes the innermost header at a terminator token that its owner holds directly.
    pub(super) fn terminate(&mut self, parent_depth: usize, writer: &mut FormatWriter) {
        if self.innermost_depth() == Some(parent_depth) {
            self.close_innermost(writer);
        }
    }

    /// Returns whether a token whose parent sits at `parent_depth` belongs to
    /// the parameter list of the innermost header's callable declaration.
    pub(super) fn is_declaration_parameter_list(&self, parent_depth: usize) -> bool {
        self.headers.last().is_some_and(|header| {
            header.declaration && header.open && header.depth + 1 == parent_depth
        })
    }

    /// Keeps a declaration's parameter list and result clause in one group.
    pub(super) fn open_parameter_group(&mut self, writer: &mut FormatWriter) {
        let header = self.innermost_mut();

        assert_eq!(
            header.parameter_group,
            ParameterGroup::Closed,
            "a callable declaration header must open one parameter group"
        );

        writer.begin_group();
        header.parameter_group = ParameterGroup::Parameters;
    }

    /// Continues a declaration's parameter group into its indented result clause.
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

        let Some(header) = self.headers.last_mut().filter(|header| header.open) else {
            return;
        };

        close_parameter_group(header, writer);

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
    match node.kind() {
        SyntaxKind::TypeExpression => node
            .cast::<TypeExpressionSyntax>()
            .is_some_and(|type_expression| type_expression.func_keyword().is_some()),
        kind => {
            is_callable_declaration(kind)
                || matches!(
                    kind,
                    SyntaxKind::LambdaExpression
                        | SyntaxKind::StructDeclaration
                        | SyntaxKind::UnionDeclaration
                        | SyntaxKind::StaticDeclaration
                        | SyntaxKind::CallableContractDeclaration
                        | SyntaxKind::TraitDeclaration
                        | SyntaxKind::InherentImplementationDeclaration
                        | SyntaxKind::UnnamedTraitImplementationDeclaration
                        | SyntaxKind::NamedTraitImplementationDeclaration
                )
        }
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
