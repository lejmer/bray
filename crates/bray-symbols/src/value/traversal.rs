use std::convert::Infallible;
use std::fmt::Debug;
use std::hash::Hash;
use std::num::{NonZeroU8, NonZeroU16};
use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;

use bray_diagnostics::DiagnosticSemanticValueDefect as Defect;
use bray_target::TargetIdentity;

use crate::{
    AnySymbolId, IntegerConstant, IntegerSign, RealConstantBits, SemanticSymbol, StaticReferenceSelection, SymbolName,
    SymbolOrdinal, TypeExpressionTemplate,
};

/// One identity of a semantic value inside an ID space.
pub trait SemanticId: Clone + Debug + Eq + Hash + Ord + Send + Sync {}

impl<T: Clone + Debug + Eq + Hash + Ord + Send + Sync> SemanticId for T {}

/// The identities a semantic value refers to.
///
/// A semantic value type is defined once, generic over its ID space. The compiler uses
/// [`SymbolIds`]. A package interface uses artifact-local identities.
pub trait SemanticIds: 'static + Copy + Debug + Eq + Hash + Ord + Send + Sync {
    /// A type.
    type Ty: SemanticId + Copy;
    /// A constant value.
    type ConstantValue: SemanticId + Copy;
    /// A constant term.
    type ConstantTerm: SemanticId + Copy;
    /// A generic substitution.
    type Substitution: SemanticId + Copy;
    /// A trait and its generic arguments.
    type TraitApplication: SemanticId + Copy;
    /// A dependency contract.
    type DependencyContract: SemanticId + Copy;
    /// A callable declaration and its generic arguments.
    type CallableInstance: SemanticId + Copy;
    /// A selected implementation and its generic arguments.
    type ImplementationInstance: SemanticId + Copy;
    /// A subject and trait application that select an implementation.
    type ImplementationRequirement: SemanticId;
    /// A declaration of one symbol category.
    type Symbol<S: SemanticSymbol>: SemanticId;
    /// One selected static specialization.
    type StaticReference: SemanticId;
    /// A declaration's written type. The compiler keeps it unevaluated.
    type DeclaredType: SemanticId;

    /// Returns a checked type as a declared type.
    fn declared_type(ty: Self::Ty) -> Self::DeclaredType;

    /// Returns a declared type that is already checked.
    fn checked_type(ty: &Self::DeclaredType) -> Option<Self::Ty>;

    /// Returns a declaration without its static category.
    fn any_symbol<S: SemanticSymbol>(id: &Self::Symbol<S>) -> Self::Symbol<AnySymbolId>;
}

/// Identities of values that are checked only when they are converted to [`SymbolIds`].
///
/// Only these spaces may build a value without validating it.
pub trait UncheckedIds: SemanticIds {}

/// The compiler's own semantic identities.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SymbolIds {}

impl SemanticIds for SymbolIds {
    type Ty = crate::TypeId;
    type ConstantValue = crate::ConstantValueId;
    type ConstantTerm = crate::ConstantTermId;
    type Substitution = crate::GenericSubstitutionId;
    type TraitApplication = crate::TraitApplicationId;
    type DependencyContract = crate::DependencyContractTemplateId;
    type CallableInstance = crate::CallableInstanceId;
    type ImplementationInstance = crate::ImplementationInstanceId;
    type ImplementationRequirement = crate::ImplementationRequirementKey;
    type Symbol<S: SemanticSymbol> = S;
    type StaticReference = crate::StaticReferenceId;
    type DeclaredType = TypeExpressionTemplate;

    fn declared_type(ty: crate::TypeId) -> TypeExpressionTemplate {
        TypeExpressionTemplate::Resolved(ty)
    }

    fn checked_type(ty: &TypeExpressionTemplate) -> Option<crate::TypeId> {
        match ty {
            TypeExpressionTemplate::Resolved(ty) => Some(*ty),
            _ => None,
        }
    }

    fn any_symbol<S: SemanticSymbol>(id: &S) -> AnySymbolId {
        id.symbol()
    }
}

/// A group of semantic value types whose decoding failures report one field.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SemanticFamily {
    /// Dependency requirements and the contract outcomes that refer to them.
    Dependency,
    /// Constant values, terms and projections, wherever they appear.
    Constant,
    /// What a predicate's declaration says about it.
    Declaration,
    /// Types.
    Type,
    /// Generic arguments.
    Argument,
    /// A checked template.
    Template,
}

/// A semantic value with one traversal over the IDs it refers to.
///
/// Derive it with `#[derive(SemanticValue)]`. Every conversion between ID spaces, every
/// encoding and every structural identity goes through this one traversal, so a new
/// variant needs no hand-written arm in any of them.
pub trait SemanticValue<I: SemanticIds>: Clone + Debug + Eq + Hash + Ord {
    /// Whether the value nests values of its own type. A bounded decoder counts only
    /// these levels toward its nesting limit, the same way validation counts them.
    const RECURSIVE: bool = false;
    /// The family whose field reports a decoding failure inside this value. A value
    /// without one reports failures in the family of the value that contains it.
    const FAMILY: Option<SemanticFamily> = None;

    /// The same value in another ID space.
    type Mapped<J: SemanticIds>: SemanticValue<J>;

    /// Rebuilds the value with every ID mapped into another space.
    fn map_ids<J: SemanticIds, M: IdMap<I, J> + ?Sized>(&self, map: &mut M) -> Result<Self::Mapped<J>, M::Error>;

    /// Visits the value's structure and IDs in encoding order.
    fn visit<V: SemanticVisitor<I> + ?Sized>(&self, visitor: &mut V) -> Result<(), V::Error>;

    /// Reports every ID that the value refers to, in encoding order.
    fn references(&self, report: impl FnMut(SemanticReference<I>)) {
        let Ok(()) = self.visit(&mut References(report));
    }

    /// Reads a value in the order [`SemanticValue::visit`] produces.
    fn decode<D: SemanticDecoder<I> + ?Sized>(decoder: &mut D) -> Result<Self, D::Error>;
}

/// Maps IDs from one space into another.
pub trait IdMap<I: SemanticIds, J: SemanticIds> {
    /// The failure that stops the mapping.
    type Error;

    /// Maps a type.
    fn ty(&mut self, id: &I::Ty) -> Result<J::Ty, Self::Error>;
    /// Maps a constant value.
    fn constant_value(&mut self, id: &I::ConstantValue) -> Result<J::ConstantValue, Self::Error>;
    /// Maps a constant term.
    fn constant_term(&mut self, id: &I::ConstantTerm) -> Result<J::ConstantTerm, Self::Error>;
    /// Maps a generic substitution.
    fn substitution(&mut self, id: &I::Substitution) -> Result<J::Substitution, Self::Error>;
    /// Maps a trait application.
    fn trait_application(&mut self, id: &I::TraitApplication) -> Result<J::TraitApplication, Self::Error>;
    /// Maps a dependency contract.
    fn dependency_contract(&mut self, id: &I::DependencyContract) -> Result<J::DependencyContract, Self::Error>;
    /// Maps a callable instance.
    fn callable_instance(&mut self, id: &I::CallableInstance) -> Result<J::CallableInstance, Self::Error>;
    /// Maps an implementation instance.
    fn implementation_instance(
        &mut self,
        id: &I::ImplementationInstance,
    ) -> Result<J::ImplementationInstance, Self::Error>;
    /// Maps an implementation requirement.
    fn implementation_requirement(
        &mut self,
        id: &I::ImplementationRequirement,
    ) -> Result<J::ImplementationRequirement, Self::Error>;
    /// Maps a declaration.
    fn symbol<S: SemanticSymbol>(&mut self, id: &I::Symbol<S>) -> Result<J::Symbol<S>, Self::Error>;
    /// Maps a selected static reference.
    fn static_reference(&mut self, id: &I::StaticReference) -> Result<J::StaticReference, Self::Error>;
    /// Maps a static selection. Substitution closes it when its last open argument is known.
    fn static_selection(
        &mut self,
        selection: &StaticReferenceSelection<I>,
    ) -> Result<StaticReferenceSelection<J>, Self::Error> {
        selection.map_parts(self)
    }
    /// Maps a declared type. Only an export maps one that is not checked yet.
    fn declared_type(&mut self, ty: &I::DeclaredType) -> Result<J::DeclaredType, Self::Error> {
        let ty = I::checked_type(ty).expect("only an export maps an unchecked declared type");

        self.ty(&ty).map(J::declared_type)
    }

    /// Maps a sorted deduplicated set. The result is sorted again in the target space.
    fn set<T: SemanticValue<I>>(&mut self, items: &[T]) -> Result<Arc<[T::Mapped<J>]>, Self::Error> {
        let mapped = items.iter().map(|item| item.map_ids(self)).collect::<Result<Vec<_>, _>>()?;

        Ok(sorted_unique_shared_slice(mapped))
    }
}

/// Visits the structure and IDs of semantic values.
pub trait SemanticVisitor<I: SemanticIds> {
    /// The failure that stops the visit.
    type Error;

    /// Visits a variant's explicit wire tag.
    fn variant(&mut self, tag: u32) -> Result<(), Self::Error>;
    /// Visits plain data or an optional value's presence.
    fn word(&mut self, value: u32) -> Result<(), Self::Error>;
    /// Visits the length of a sequence before its items.
    fn count(&mut self, count: usize) -> Result<(), Self::Error>;
    /// Visits text or other raw data.
    fn bytes(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        self.count(bytes.len())?;

        bytes.iter().try_for_each(|byte| self.word((*byte).into()))
    }
    /// Visits an integer. An ordering visitor compares it by value.
    fn integer(&mut self, value: &IntegerConstant) -> Result<(), Self::Error> {
        self.word(u32::from(value.sign() == IntegerSign::Negative))?;

        self.bytes(value.magnitude())
    }
    /// Visits a real number's bits. An ordering visitor compares them by IEEE `totalOrder`.
    fn real(&mut self, value: RealConstantBits) -> Result<(), Self::Error> {
        self.bytes(&value.to_be_bytes())
    }

    /// Visits a type.
    fn ty(&mut self, id: &I::Ty) -> Result<(), Self::Error>;
    /// Visits a constant value.
    fn constant_value(&mut self, id: &I::ConstantValue) -> Result<(), Self::Error>;
    /// Visits a constant term.
    fn constant_term(&mut self, id: &I::ConstantTerm) -> Result<(), Self::Error>;
    /// Visits a generic substitution.
    fn substitution(&mut self, id: &I::Substitution) -> Result<(), Self::Error>;
    /// Visits a trait application.
    fn trait_application(&mut self, id: &I::TraitApplication) -> Result<(), Self::Error>;
    /// Visits a dependency contract.
    fn dependency_contract(&mut self, id: &I::DependencyContract) -> Result<(), Self::Error>;
    /// Visits a callable instance.
    fn callable_instance(&mut self, id: &I::CallableInstance) -> Result<(), Self::Error>;
    /// Visits an implementation instance.
    fn implementation_instance(&mut self, id: &I::ImplementationInstance) -> Result<(), Self::Error>;
    /// Visits an implementation requirement.
    fn implementation_requirement(&mut self, id: &I::ImplementationRequirement) -> Result<(), Self::Error>;
    /// Visits a declaration.
    fn symbol<S: SemanticSymbol>(&mut self, id: &I::Symbol<S>) -> Result<(), Self::Error>;
    /// Visits a selected static reference.
    fn static_reference(&mut self, id: &I::StaticReference) -> Result<(), Self::Error>;
    /// Visits a declared type. Structural visitors see only checked types.
    fn declared_type(&mut self, ty: &I::DeclaredType) -> Result<(), Self::Error> {
        self.ty(&I::checked_type(ty).expect("a structural visitor sees only checked types"))
    }

    /// Visits a sorted deduplicated set. Its order follows this space's IDs, so a structural
    /// visitor whose result must not depend on ID allocation orders the items itself.
    fn set<T: SemanticValue<I>>(&mut self, items: &[T]) -> Result<(), Self::Error> {
        self.count(items.len())?;

        items.iter().try_for_each(|item| item.visit(self))
    }
}

/// One ID that a semantic value refers to.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum SemanticReference<I: SemanticIds = SymbolIds> {
    /// A type.
    Type(I::Ty),
    /// A constant value.
    ConstantValue(I::ConstantValue),
    /// A constant term.
    ConstantTerm(I::ConstantTerm),
    /// A generic substitution.
    Substitution(I::Substitution),
    /// A trait and its generic arguments.
    TraitApplication(I::TraitApplication),
    /// A dependency contract.
    DependencyContract(I::DependencyContract),
    /// A callable declaration and its generic arguments.
    CallableInstance(I::CallableInstance),
    /// A selected implementation and its generic arguments.
    ImplementationInstance(I::ImplementationInstance),
    /// A subject and trait application that select an implementation.
    ImplementationRequirement(I::ImplementationRequirement),
    /// One selected static specialization.
    StaticReference(I::StaticReference),
    /// A declaration.
    Symbol(I::Symbol<AnySymbolId>),
}

/// Reports the IDs of a semantic value and ignores its other contents.
struct References<F>(F);

impl<I: SemanticIds, F: FnMut(SemanticReference<I>)> SemanticVisitor<I> for References<F> {
    type Error = Infallible;

    fn variant(&mut self, _tag: u32) -> Result<(), Infallible> {
        Ok(())
    }

    fn word(&mut self, _value: u32) -> Result<(), Infallible> {
        Ok(())
    }

    fn count(&mut self, _count: usize) -> Result<(), Infallible> {
        Ok(())
    }

    fn ty(&mut self, id: &I::Ty) -> Result<(), Infallible> {
        (self.0)(SemanticReference::Type(*id));

        Ok(())
    }

    fn constant_value(&mut self, id: &I::ConstantValue) -> Result<(), Infallible> {
        (self.0)(SemanticReference::ConstantValue(*id));

        Ok(())
    }

    fn constant_term(&mut self, id: &I::ConstantTerm) -> Result<(), Infallible> {
        (self.0)(SemanticReference::ConstantTerm(*id));

        Ok(())
    }

    fn substitution(&mut self, id: &I::Substitution) -> Result<(), Infallible> {
        (self.0)(SemanticReference::Substitution(*id));

        Ok(())
    }

    fn trait_application(&mut self, id: &I::TraitApplication) -> Result<(), Infallible> {
        (self.0)(SemanticReference::TraitApplication(*id));

        Ok(())
    }

    fn dependency_contract(&mut self, id: &I::DependencyContract) -> Result<(), Infallible> {
        (self.0)(SemanticReference::DependencyContract(*id));

        Ok(())
    }

    fn callable_instance(&mut self, id: &I::CallableInstance) -> Result<(), Infallible> {
        (self.0)(SemanticReference::CallableInstance(*id));

        Ok(())
    }

    fn implementation_instance(&mut self, id: &I::ImplementationInstance) -> Result<(), Infallible> {
        (self.0)(SemanticReference::ImplementationInstance(*id));

        Ok(())
    }

    fn implementation_requirement(&mut self, id: &I::ImplementationRequirement) -> Result<(), Infallible> {
        (self.0)(SemanticReference::ImplementationRequirement(id.clone()));

        Ok(())
    }

    fn static_reference(&mut self, id: &I::StaticReference) -> Result<(), Infallible> {
        (self.0)(SemanticReference::StaticReference(id.clone()));

        Ok(())
    }

    fn symbol<S: SemanticSymbol>(&mut self, id: &I::Symbol<S>) -> Result<(), Infallible> {
        (self.0)(SemanticReference::Symbol(I::any_symbol(id)));

        Ok(())
    }
}

/// Reads semantic values in the order [`SemanticVisitor`] visits them.
pub trait SemanticDecoder<I: SemanticIds> {
    /// The failure that stops decoding.
    type Error;

    /// Reads a variant's wire tag.
    fn variant(&mut self) -> Result<u32, Self::Error>;
    /// Reports a wire tag that names no variant of the value being read, or no option state.
    fn unknown_variant(&mut self, tag: u32) -> Self::Error;
    /// Reads plain data or an optional value's presence.
    fn word(&mut self) -> Result<u32, Self::Error>;
    /// Reads text.
    fn text(&mut self) -> Result<Arc<str>, Self::Error>;
    /// Reads raw data.
    fn bytes(&mut self) -> Result<Arc<[u8]>, Self::Error>;
    /// Reads a sequence length, then each item. A bounded decoder limits the length here.
    fn sequence<T>(&mut self, item: impl FnMut(&mut Self) -> Result<T, Self::Error>) -> Result<Vec<T>, Self::Error>;
    /// Accounts for a value about to be moved to the heap.
    fn allocate(&mut self, bytes: usize) -> Result<(), Self::Error>;
    /// Reports plain data that is not a valid value, with the exact defect.
    fn invalid(&mut self, defect: Defect) -> Self::Error;

    /// Reads a type.
    fn ty(&mut self) -> Result<I::Ty, Self::Error>;
    /// Reads a constant value.
    fn constant_value(&mut self) -> Result<I::ConstantValue, Self::Error>;
    /// Reads a constant term.
    fn constant_term(&mut self) -> Result<I::ConstantTerm, Self::Error>;
    /// Reads a generic substitution.
    fn substitution(&mut self) -> Result<I::Substitution, Self::Error>;
    /// Reads a trait application.
    fn trait_application(&mut self) -> Result<I::TraitApplication, Self::Error>;
    /// Reads a dependency contract.
    fn dependency_contract(&mut self) -> Result<I::DependencyContract, Self::Error>;
    /// Reads a callable instance.
    fn callable_instance(&mut self) -> Result<I::CallableInstance, Self::Error>;
    /// Reads an implementation instance.
    fn implementation_instance(&mut self) -> Result<I::ImplementationInstance, Self::Error>;
    /// Reads an implementation requirement.
    fn implementation_requirement(&mut self) -> Result<I::ImplementationRequirement, Self::Error>;
    /// Reads a declaration.
    fn symbol<S: SemanticSymbol>(&mut self) -> Result<I::Symbol<S>, Self::Error>;
    /// Reads a selected static reference.
    fn static_reference(&mut self) -> Result<I::StaticReference, Self::Error>;
    /// Reads a declared type.
    fn declared_type(&mut self) -> Result<I::DeclaredType, Self::Error> {
        self.ty().map(I::declared_type)
    }

    /// Reads a sorted deduplicated set. A decoder that reads IDs in their encoded space can
    /// reject any other order. Others sort the set in their own space.
    fn set<T: SemanticValue<I>>(&mut self) -> Result<Arc<[T]>, Self::Error> {
        self.sequence(|decoder| decoder.value()).map(sorted_unique_shared_slice)
    }

    /// Reads one nested semantic value. A bounded decoder limits nesting here.
    fn value<T: SemanticValue<I>>(&mut self) -> Result<T, Self::Error> {
        T::decode(self)
    }
}

impl<I: SemanticIds, A: SemanticValue<I>, B: SemanticValue<I>> SemanticValue<I> for (A, B) {
    type Mapped<J: SemanticIds> = (A::Mapped<J>, B::Mapped<J>);

    fn map_ids<J: SemanticIds, M: IdMap<I, J> + ?Sized>(&self, map: &mut M) -> Result<Self::Mapped<J>, M::Error> {
        Ok((self.0.map_ids(map)?, self.1.map_ids(map)?))
    }

    fn visit<V: SemanticVisitor<I> + ?Sized>(&self, visitor: &mut V) -> Result<(), V::Error> {
        self.0.visit(visitor)?;

        self.1.visit(visitor)
    }

    fn decode<D: SemanticDecoder<I> + ?Sized>(decoder: &mut D) -> Result<Self, D::Error> {
        Ok((decoder.value()?, decoder.value()?))
    }
}

/// Implements the traversal of values that hold no IDs.
macro_rules! plain_values {
    ($($ty:ty $(as $family:ident)?: |$value:ident, $visitor:ident| $visit:expr, |$decoder:ident| $decode:expr;)+) => {
        $(
            impl<I: SemanticIds> SemanticValue<I> for $ty {
                $(const FAMILY: Option<SemanticFamily> = Some(SemanticFamily::$family);)?

                type Mapped<J: SemanticIds> = Self;

                fn map_ids<J: SemanticIds, M: IdMap<I, J> + ?Sized>(&self, _map: &mut M) -> Result<Self, M::Error> {
                    Ok(Self::clone(self))
                }

                fn visit<V: SemanticVisitor<I> + ?Sized>(&self, $visitor: &mut V) -> Result<(), V::Error> {
                    let $value = self;

                    $visit
                }

                fn decode<D: SemanticDecoder<I> + ?Sized>($decoder: &mut D) -> Result<Self, D::Error> {
                    $decode
                }
            }
        )+
    };
}

plain_values! {
    u32: |value, visitor| visitor.word(*value), |decoder| decoder.word();

    bool: |value, visitor| visitor.word(u32::from(*value)), |decoder| match decoder.word()? {
        0 => Ok(false),
        1 => Ok(true),
        value => Err(decoder.unknown_variant(value)),
    };

    u64: |value, visitor| {
        let [a, b, c, d, e, f, g, h] = value.to_be_bytes();

        visitor.word(u32::from_be_bytes([a, b, c, d]))?;

        visitor.word(u32::from_be_bytes([e, f, g, h]))
    }, |decoder| Ok((Self::from(decoder.word()?) << 32) | Self::from(decoder.word()?));

    char: |value, visitor| visitor.word(u32::from(*value)), |decoder| {
        char::from_u32(decoder.word()?).ok_or_else(|| decoder.invalid(Defect::CharacterCodePoint))
    };

    NonZeroU8: |value, visitor| visitor.word(value.get().into()), |decoder| {
        let value = u8::try_from(decoder.word()?).map_err(|_| decoder.invalid(Defect::NonZeroIntegerRange))?;

        Self::new(value).ok_or_else(|| decoder.invalid(Defect::NonZeroIntegerZero))
    };

    NonZeroU16: |value, visitor| visitor.word(value.get().into()), |decoder| {
        let value = u16::try_from(decoder.word()?).map_err(|_| decoder.invalid(Defect::NonZeroIntegerRange))?;

        Self::new(value).ok_or_else(|| decoder.invalid(Defect::NonZeroIntegerZero))
    };

    Arc<str>: |value, visitor| visitor.bytes(value.as_bytes()), |decoder| decoder.text();

    IntegerConstant as Constant: |value, visitor| visitor.integer(value), |decoder| {
        let negative = decoder.value::<bool>()?;

        Self::from_canonical(negative, decoder.bytes()?).map_err(|defect| decoder.invalid(defect))
    };

    RealConstantBits as Constant: |value, visitor| visitor.real(*value), |decoder| {
        Self::from_be_bytes(&decoder.bytes()?).ok_or_else(|| decoder.invalid(Defect::RealConstantWidth))
    };

    SymbolName: |value, visitor| visitor.bytes(value.as_str().as_bytes()), |decoder| {
        Self::try_new(decoder.text()?).ok_or_else(|| decoder.invalid(Defect::EmptySymbolName))
    };

    TargetIdentity: |value, visitor| visitor.bytes(value.as_str().as_bytes()), |decoder| {
        Self::try_new(decoder.text()?).ok_or_else(|| decoder.invalid(Defect::EmptyTargetIdentity))
    };

    SymbolOrdinal: |value, visitor| visitor.word(value.raw()), |decoder| decoder.word().map(Self::new);
}
