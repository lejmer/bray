use std::sync::Arc;

use super::super::{DiagnosticArg, DiagnosticArgName, DiagnosticArgValue};

/// Access retained by a borrow type or implementation-family subject.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticBorrowKind {
    /// Shared observation of the target.
    Shared,
    /// Mutable access to the target.
    Mutable,
}

impl DiagnosticBorrowKind {
    /// Returns the stable machine-readable capability name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Mutable => "mutable",
        }
    }
}

impl DiagnosticArg {
    /// Creates an expected semantic-type argument.
    pub const fn expected_type(ty: DiagnosticType) -> Self {
        Self::new(DiagnosticArgName::ExpectedType, DiagnosticArgValue::Type(ty))
    }

    /// Creates an actual semantic-type argument.
    pub const fn actual_type(ty: DiagnosticType) -> Self {
        Self::new(DiagnosticArgName::ActualType, DiagnosticArgValue::Type(ty))
    }

    /// Creates an argument for the type of the first of several values that need one type.
    pub const fn first_value_type(ty: DiagnosticType) -> Self {
        Self::new(DiagnosticArgName::FirstValueType, DiagnosticArgValue::Type(ty))
    }
}

/// One source-visible named type retained by structured diagnostics.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DiagnosticNamedType {
    path: Arc<[crate::DiagnosticName]>,
    arguments: Arc<[DiagnosticTypeArgument]>,
}

impl DiagnosticNamedType {
    /// Creates a named type from its qualified path and ordered generic arguments.
    pub fn new(
        path: impl IntoIterator<Item = crate::DiagnosticName>,
        arguments: impl IntoIterator<Item = DiagnosticTypeArgument>,
    ) -> Self {
        Self {
            path: path.into_iter().collect(),
            arguments: arguments.into_iter().collect(),
        }
    }

    /// Returns the qualified source path components.
    pub fn path(&self) -> &[crate::DiagnosticName] {
        &self.path
    }

    /// Returns the ordered generic arguments.
    pub fn arguments(&self) -> &[DiagnosticTypeArgument] {
        &self.arguments
    }
}

/// One generic argument retained by a diagnostic type.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticTypeArgument {
    /// A semantic type argument.
    Type(DiagnosticType),
    /// A constant argument.
    Constant(crate::DiagnosticCondition),
}

/// Locale-neutral semantic type categories used by structured diagnostics.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DiagnosticType {
    /// The canonical recovery type.
    Error,
    /// The Boolean scalar type.
    Boolean,
    /// The character scalar type.
    Character,
    /// The 8-bit signed integer type.
    I8,
    /// The 16-bit signed integer type.
    I16,
    /// The 32-bit signed integer type.
    I32,
    /// The 64-bit signed integer type.
    I64,
    /// The 128-bit signed integer type.
    I128,
    /// The 8-bit unsigned integer type.
    U8,
    /// The 16-bit unsigned integer type.
    U16,
    /// The 32-bit unsigned integer type.
    U32,
    /// The 64-bit unsigned integer type.
    U64,
    /// The 128-bit unsigned integer type.
    U128,
    /// The machine-sized signed integer type.
    Isize,
    /// The machine-sized unsigned integer type.
    Usize,
    /// The unit type.
    Unit,
    /// The uninhabited type.
    Never,
    /// The string type.
    String,
    /// The 16-bit real type.
    R16,
    /// The 32-bit real type.
    R32,
    /// The 64-bit real type.
    R64,
    /// The 128-bit real type.
    R128,
    /// The 32-bit complex type.
    C32,
    /// The 64-bit complex type.
    C64,
    /// The 128-bit complex type.
    C128,
    /// The 256-bit complex type.
    C256,
    /// A named type with its qualified identity and generic arguments.
    Named(DiagnosticNamedType),
    /// A type whose source-visible identity is unavailable.
    Unknown,
    /// A part that is left out because the whole type is too large to show.
    Elided,
    /// A generic type parameter.
    TypeParameter(crate::DiagnosticName),
    /// The contextual `Self` type.
    ContextualSelf,
    /// A type that the implementation of a trait names.
    TypeValuedMember {
        /// The type that implements the trait.
        subject: Box<Self>,
        /// The trait with its generic arguments.
        application: DiagnosticNamedType,
        /// The member that names the type.
        member: crate::DiagnosticName,
    },
    /// A tuple with its element types in order.
    Tuple(Vec<Self>),
    /// A fixed-size array.
    Array {
        /// The type of each element.
        element: Box<Self>,
        /// The number of elements.
        length: Box<crate::DiagnosticCondition>,
    },
    /// An array whose length its type does not say.
    FlexibleArray(Box<Self>),
    /// A dynamically sized slice.
    Slice(Box<Self>),
    /// A lazy homogeneous generator.
    Generator(Box<Self>),
    /// A nullable type.
    Nullable(Box<Self>),
    /// A borrowed type.
    Borrow {
        /// Shared or mutable access to the target.
        kind: DiagnosticBorrowKind,
        /// The type reached by this borrow.
        target: Box<Self>,
    },
    /// A dynamically dispatched trait view.
    TraitView(DiagnosticNamedType),
    /// An owned indirection type.
    OwnedIndirection {
        /// The storage, unless it is the default one.
        storage: Option<Box<Self>>,
        /// The type of the value inside.
        target: Box<Self>,
    },
    /// A callable type.
    Callable {
        /// Parameters in declaration order.
        parameters: Vec<super::callable::DiagnosticCallableParameter>,
        /// Whether promoted trailing arguments are accepted.
        variadic: bool,
        /// The completed result type.
        result: Box<Self>,
        /// Constant evaluation eligibility.
        constness: crate::DiagnosticCallableConstness,
        /// Synchronous invocation or deferred async execution.
        execution: crate::DiagnosticCallableExecution,
        /// The callable's trust boundary.
        trust: crate::DiagnosticCallableTrust,
        /// The callable's native or Bray calling convention.
        abi: super::callable::DiagnosticCallableAbi,
    },
}

impl DiagnosticType {
    /// The most parts that diagnostic converters describe of one type. Two uses of one part can double a type at each
    /// level, so the depth alone does not bound its size.
    pub const PART_LIMIT: usize = 256;
}
