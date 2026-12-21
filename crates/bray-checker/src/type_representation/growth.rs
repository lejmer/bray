//! Finds types that contain ever larger versions of themselves.
//!
//! A type such as `Node<T>` that owns a `Node<(T,)>` never ends, because each value holds a larger type than the one
//! around it. The check follows the type parameters instead of the types: a parameter leads to each parameter that
//! receives it as an argument. The parts of a type never end exactly when a parameter leads back to itself and one of the
//! arguments on the way is larger than the parameter that it is written with.

use std::collections::{BTreeMap, BTreeSet};

use bray_compiler_known::RepresentationRole;
use bray_source::SourceSpan;
use bray_symbols::{
    GenericArgument, GenericArgumentTemplate, GenericParameterSymbolId, NamedTypeSymbolId, TypeData,
    TypeExpressionTemplate, TypeId,
};

use super::model::{DeclaredStorageMember, DeclaredTypeDefinition, DeclaredUnionVariant, StoredParts};
use super::representation::named_representation_role;
use super::{TypeRepresentationContext, check::RepresentationQueryResult};
use crate::CheckerQueryError;

/// Returns the members through which a type contains a larger version of itself.
///
/// A cycle through several types belongs to the declaration that writes the larger argument, so each cycle is reported
/// where it can be fixed.
pub(super) fn growing_members<C>(
    context: &C,
    definition: &DeclaredTypeDefinition,
) -> RepresentationQueryResult<C, Vec<SourceSpan>>
where
    C: TypeRepresentationContext + ?Sized,
{
    let members = || {
        definition
            .fields()
            .iter()
            .chain(definition.variants().iter().flat_map(DeclaredUnionVariant::payload))
    };

    let mut growth = Growth {
        context,
        types: BTreeMap::new(),
        held: BTreeSet::new(),
    };

    // Most types pass no larger argument on, and then the types of their members don't matter.
    if !members().any(|member| growth.writes_larger_argument(member)) {
        return Ok(Vec::new());
    }

    growth.load(definition.subject())?;
    growth.find_held_parameters();

    let steps = growth.steps();

    let growing = members()
        .filter(|member| {
            growth
                .steps_of(definition.subject(), Written::Template(member.ty()))
                .into_iter()
                .any(|step| step.larger && leads_to(&steps, step.to, step.from))
        })
        .map(DeclaredStorageMember::span)
        .collect();

    Ok(growing)
}

/// Whether a parameter reaches another one through any number of steps, also none.
fn leads_to(steps: &[Step], from: GenericParameterSymbolId, to: GenericParameterSymbolId) -> bool {
    let mut reached = BTreeSet::from([from]);
    let mut pending = vec![from];

    while let Some(parameter) = pending.pop() {
        if parameter == to {
            return true;
        }

        for step in steps.iter().filter(|step| step.from == parameter) {
            if reached.insert(step.to) {
                pending.push(step.to);
            }
        }
    }

    false
}

/// A type passes its parameter `from` on to the parameter `to` of a type that it contains.
#[derive(Clone, Copy)]
struct Step {
    from: GenericParameterSymbolId,
    to: GenericParameterSymbolId,
    /// Whether the argument is larger than the parameter that it is written with.
    larger: bool,
}

/// A type as a declaration writes it, or after its constants were evaluated.
#[derive(Clone, Copy)]
enum Written<'types> {
    Type(TypeId),
    Template(&'types TypeExpressionTemplate),
}

/// What a written type consists of.
enum Shape<'types> {
    Parameter(GenericParameterSymbolId),
    /// `Self` in a member of a type.
    Itself,
    Named(NamedTypeSymbolId, Vec<(GenericParameterSymbolId, Written<'types>)>),
    Other {
        /// The types whose values a value of this type contains.
        held: Vec<Written<'types>>,
        /// The other types that the type is written with, such as the target of a borrow.
        mentioned: Vec<Written<'types>>,
    },
}

impl<'types> Shape<'types> {
    fn holding(held: impl IntoIterator<Item = Written<'types>>) -> Self {
        Self::Other {
            held: held.into_iter().collect(),
            mentioned: Vec::new(),
        }
    }

    fn mentioning(mentioned: impl IntoIterator<Item = Written<'types>>) -> Self {
        Self::Other {
            held: Vec::new(),
            mentioned: mentioned.into_iter().collect(),
        }
    }
}

struct Growth<'context, C: ?Sized> {
    context: &'context C,
    types: BTreeMap<NamedTypeSymbolId, StoredParts>,
    /// The parameters of declared types whose values a value of the type contains.
    held: BTreeSet<GenericParameterSymbolId>,
}

impl<C> Growth<'_, C>
where
    C: TypeRepresentationContext + ?Sized,
{
    fn writes_larger_argument(&self, member: &DeclaredStorageMember) -> bool {
        let mut pending = vec![Written::Template(member.ty())];

        while let Some(written) = pending.pop() {
            match self.shape(written) {
                Shape::Parameter(_) | Shape::Itself => {}
                Shape::Named(_, arguments) => {
                    if arguments
                        .iter()
                        .any(|(_, argument)| self.is_larger(*argument) && self.is_open(*argument))
                    {
                        return true;
                    }

                    pending.extend(arguments.into_iter().map(|(_, argument)| argument));
                }
                Shape::Other { held, .. } => pending.extend(held),
            }
        }

        false
    }

    /// Reads the parts of a type and of every type that its members are written with.
    fn load(&mut self, subject: NamedTypeSymbolId) -> RepresentationQueryResult<C, ()> {
        let mut pending = vec![subject];

        while let Some(subject) = pending.pop() {
            if self.context.cancellation().is_cancelled() {
                return Err(CheckerQueryError::Cancelled);
            }

            if self.types.contains_key(&subject) {
                continue;
            }

            let parts = match named_representation_role(self.context.available_compiler_known_symbols(), subject) {
                Some(role) => StoredParts::Arguments {
                    held: !matches!(
                        role,
                        RepresentationRole::RawPointer
                            | RepresentationRole::DevicePointer
                            | RepresentationRole::FunctionPointer
                    ),
                },
                None => self.context.stored_parts(subject)?,
            };

            if let StoredParts::Members { types, .. } = &parts {
                for ty in types {
                    self.visit_written(Written::Template(ty), |shape| {
                        if let Shape::Named(definition, _) = shape {
                            pending.push(*definition);
                        }
                    });
                }
            }

            self.types.insert(subject, parts);
        }

        Ok(())
    }

    /// Finds the parameters that types hold. A type can hold a parameter through another type that holds it, so this
    /// repeats until it finds nothing more.
    fn find_held_parameters(&mut self) {
        loop {
            let mut found = BTreeSet::new();

            for (_, ty) in self.members() {
                self.visit_held(Written::Template(ty), |shape| {
                    if let Shape::Parameter(parameter) = shape {
                        found.insert(*parameter);
                    }
                });
            }

            let known = self.held.len();

            self.held.extend(found);

            if self.held.len() == known {
                return;
            }
        }
    }

    fn members(&self) -> impl Iterator<Item = (NamedTypeSymbolId, &TypeExpressionTemplate)> {
        self.types.iter().flat_map(|(subject, parts)| {
            let types = match parts {
                StoredParts::Members { types, .. } => types.as_slice(),
                StoredParts::Arguments { .. } => &[],
            };

            types.iter().map(|ty| (*subject, ty))
        })
    }

    fn steps(&self) -> Vec<Step> {
        self.members()
            .flat_map(|(subject, ty)| self.steps_of(subject, Written::Template(ty)))
            .collect()
    }

    /// Returns the steps to the types that one member of `subject` contains.
    fn steps_of(&self, subject: NamedTypeSymbolId, member: Written<'_>) -> Vec<Step> {
        let mut steps = Vec::new();

        self.visit_held(member, |shape| {
            let Shape::Named(_, arguments) = shape else {
                return;
            };

            for (to, argument) in arguments {
                let larger = self.is_larger(*argument);

                steps.extend(self.written_parameters(subject, *argument).into_iter().map(|from| Step {
                    from,
                    to: *to,
                    larger,
                }));
            }
        });

        steps
    }

    /// Whether a type is more than a parameter by itself.
    fn is_larger(&self, written: Written<'_>) -> bool {
        !matches!(self.shape(written), Shape::Parameter(_))
    }

    /// Whether a type is written with a parameter.
    fn is_open(&self, written: Written<'_>) -> bool {
        let mut open = false;

        self.visit_written(written, |shape| {
            open |= matches!(shape, Shape::Parameter(_) | Shape::Itself);
        });

        open
    }

    /// Returns the parameters of `subject` that a type is written with.
    fn written_parameters(
        &self,
        subject: NamedTypeSymbolId,
        written: Written<'_>,
    ) -> BTreeSet<GenericParameterSymbolId> {
        let mut parameters = BTreeSet::new();

        self.visit_written(written, |shape| match shape {
            Shape::Parameter(parameter) => {
                parameters.insert(*parameter);
            }
            Shape::Itself => {
                if let Some(StoredParts::Members { parameters: own, .. }) = self.types.get(&subject) {
                    parameters.extend(own);
                }
            }
            Shape::Named(..) | Shape::Other { .. } => {}
        });

        parameters
    }

    /// Visits a type and every type that it is written with.
    fn visit_written(&self, written: Written<'_>, mut visit: impl FnMut(&Shape<'_>)) {
        let mut pending = vec![written];

        while let Some(written) = pending.pop() {
            let shape = self.shape(written);

            visit(&shape);

            match shape {
                Shape::Parameter(_) | Shape::Itself => {}
                Shape::Named(_, arguments) => pending.extend(arguments.into_iter().map(|(_, argument)| argument)),
                Shape::Other { held, mentioned } => pending.extend(held.into_iter().chain(mentioned)),
            }
        }
    }

    /// Visits a type and every type whose values it contains, as far as its own spelling shows them.
    fn visit_held(&self, written: Written<'_>, mut visit: impl FnMut(&Shape<'_>)) {
        let mut pending = vec![written];

        while let Some(written) = pending.pop() {
            let shape = self.shape(written);

            visit(&shape);

            match shape {
                Shape::Parameter(_) | Shape::Itself => {}
                Shape::Named(definition, arguments) => pending.extend(
                    arguments
                        .into_iter()
                        .filter(|(parameter, _)| self.holds(definition, *parameter))
                        .map(|(_, argument)| argument),
                ),
                Shape::Other { held, .. } => pending.extend(held),
            }
        }
    }

    fn holds(&self, definition: NamedTypeSymbolId, parameter: GenericParameterSymbolId) -> bool {
        match self.types.get(&definition) {
            Some(StoredParts::Arguments { held }) => *held,
            Some(StoredParts::Members { .. }) => self.held.contains(&parameter),
            None => panic!("the parts of {definition:?} must be loaded before they are followed"),
        }
    }

    fn shape<'types>(&self, written: Written<'types>) -> Shape<'types> {
        match written {
            Written::Type(ty) => self.type_shape(ty),
            Written::Template(template) => self.template_shape(template),
        }
    }

    fn type_shape<'types>(&self, ty: TypeId) -> Shape<'types> {
        let values = self.context.semantic_values();

        match values.type_data(ty) {
            TypeData::TypeParameter(parameter) => Shape::Parameter((*parameter).into()),
            TypeData::ContextualSelf(_) => Shape::Itself,
            TypeData::Named { definition, substitution } => Shape::Named(
                *definition,
                values
                    .generic_substitution_data(*substitution)
                    .bindings()
                    .iter()
                    .filter_map(|binding| match binding.argument() {
                        GenericArgument::Type(ty) => Some((binding.parameter(), Written::Type(ty))),
                        GenericArgument::Constant(_) => None,
                    })
                    .collect(),
            ),
            TypeData::Tuple(elements) => Shape::holding(elements.iter().copied().map(Written::Type)),
            TypeData::Array { element, .. }
            | TypeData::FlexibleArray(element)
            | TypeData::Slice(element)
            | TypeData::Nullable(element)
            | TypeData::Generator(element) => Shape::holding([Written::Type(*element)]),
            TypeData::OwnedIndirection { storage, target } => Shape::Other {
                held: vec![Written::Type(*target)],
                mentioned: vec![Written::Type(*storage)],
            },
            TypeData::Borrow { target, .. } => Shape::mentioning([Written::Type(*target)]),
            TypeData::Callable(callable) => Shape::mentioning(
                callable
                    .parameters()
                    .iter()
                    .map(|parameter| parameter.ty())
                    .chain([callable.result()])
                    .map(Written::Type),
            ),
            TypeData::TraitView(application) => {
                let substitution = values.trait_application_data(*application).substitution();

                Shape::mentioning(values.generic_substitution_data(substitution).bindings().iter().filter_map(
                    |binding| match binding.argument() {
                        GenericArgument::Type(ty) => Some(Written::Type(ty)),
                        GenericArgument::Constant(_) => None,
                    },
                ))
            }
            // An implementation chooses the type of a projection, and it can be smaller than the projected type.
            TypeData::TypeValuedMemberProjection { .. } | TypeData::Error | TypeData::ExactInteger { .. } => {
                Shape::holding([])
            }
        }
    }

    fn template_shape<'types>(&self, template: &'types TypeExpressionTemplate) -> Shape<'types> {
        match template {
            TypeExpressionTemplate::Resolved(ty) | TypeExpressionTemplate::InherentTypeMember { ty, .. } => {
                self.type_shape(*ty)
            }
            TypeExpressionTemplate::Named { definition, parameters, arguments } => Shape::Named(
                *definition,
                parameters
                    .iter()
                    .copied()
                    .zip(arguments.iter())
                    .filter_map(|(parameter, argument)| Some((parameter, type_argument(argument)?)))
                    .collect(),
            ),
            TypeExpressionTemplate::Tuple(elements) => Shape::holding(elements.iter().map(Written::Template)),
            TypeExpressionTemplate::Array { element, .. }
            | TypeExpressionTemplate::FlexibleArray(element)
            | TypeExpressionTemplate::Slice(element)
            | TypeExpressionTemplate::Nullable(element) => Shape::holding([Written::Template(element)]),
            TypeExpressionTemplate::OwnedIndirection { storage, target } => Shape::Other {
                held: vec![Written::Template(target)],
                mentioned: vec![Written::Template(storage)],
            },
            TypeExpressionTemplate::Borrow { target, .. } => Shape::mentioning([Written::Template(target)]),
            TypeExpressionTemplate::CallableContract { arguments, .. } => {
                Shape::mentioning(arguments.iter().filter_map(type_argument))
            }
            TypeExpressionTemplate::Callable(callable) => Shape::mentioning(
                callable
                    .parameters()
                    .iter()
                    .map(|parameter| parameter.ty())
                    .chain([callable.result()])
                    .map(Written::Template),
            ),
            TypeExpressionTemplate::TraitView(application) => {
                Shape::mentioning(application.arguments().iter().filter_map(type_argument))
            }
            TypeExpressionTemplate::TypeValuedMemberProjection { .. } => Shape::holding([]),
        }
    }
}

fn type_argument(argument: &GenericArgumentTemplate) -> Option<Written<'_>> {
    match argument {
        GenericArgumentTemplate::Resolved(GenericArgument::Type(ty)) => Some(Written::Type(*ty)),
        GenericArgumentTemplate::Type(template) => Some(Written::Template(template)),
        GenericArgumentTemplate::Resolved(GenericArgument::Constant(_)) | GenericArgumentTemplate::Constant(_) => None,
    }
}
