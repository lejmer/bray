use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_symbols::{
    DependencyContractTemplateData, DependencyEffectInvocation, DependencyMutationKind, DependencyProjection,
    DependencyStorageEffect as Effect, DependencySubject,
};

use super::parameters::ResultKey;
use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

type InvocationInputs = [(DependencySubject, Arc<[Effect]>)];

/// Replaces each pending invocation whose member the substituted types select by that
/// member's effects, bound to the routes that reach its inputs.
///
/// A recursive callee's summary is still being approximated. Its pending invocations
/// remain opaque there, so repeated substitution cannot grow the approximation.
pub(super) fn resolve<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    template: DependencyContractTemplateData,
    recursive: bool,
) -> Result<DependencyContractTemplateData, CheckerQueryError<C::UpstreamError>> {
    if !template.effects().iter().any(|effect| matches!(effect, Effect::Invocation(_))) {
        return Ok(template);
    }

    let mut resolver = Resolver {
        request,
        active: BTreeSet::new(),
        resolved: BTreeMap::new(),
    };

    template.try_flat_map_effects(|effect| {
        let resolved = resolver.effect(effect)?;

        Ok(if recursive {
            resolved
                .into_iter()
                .flat_map(|effect| match effect {
                    Effect::Invocation(_) => Effect::opaque_call().to_vec(),
                    effect => vec![effect],
                })
                .collect()
        } else {
            resolved
        })
    })
}

struct Resolver<'a, C: CheckerRequestContext + ?Sized> {
    request: CheckerUnitView<'a, C>,
    active: BTreeSet<ResultKey>,
    resolved: BTreeMap<Effect, Vec<Effect>>,
}

impl<C: CheckerRequestContext + ?Sized> Resolver<'_, C> {
    fn effect(&mut self, effect: &Effect) -> Result<Vec<Effect>, CheckerQueryError<C::UpstreamError>> {
        let Effect::Invocation(invocation) = effect else {
            return Ok(vec![effect.clone()]);
        };

        if let Some(resolved) = self.resolved.get(effect) {
            return Ok(resolved.clone());
        }

        let request = self.request;

        let Some((selected, context, _)) =
            request
                .context()
                .witness_callable(invocation.callable, invocation.requirement, &[])?
        else {
            return Ok(if super::witness::is_built_in_conversion(request, invocation.requirement) {
                // A built-in conversion only reads its operand.
                Vec::new()
            } else {
                // The enclosing contract retains the unresolved selection.
                vec![effect.clone()]
            });
        };

        let key = ResultKey {
            callable: selected,
            contextual_self: Some((context, invocation.requirement.subject())),
            output: bray_symbols::DependencyCallOutput::Value,
        };

        if !self.active.insert(key) {
            // A member that reaches itself through pending selections has no finite
            // summary here. Its execution remains opaque.
            return Ok(Effect::opaque_call().into());
        }

        let summary = request.callable_result_dependencies(selected.definition().callable_symbol())?;
        let summary = super::witness::instantiate_template(request, summary, key)?;

        let mut effects = Vec::new();

        for callee in summary.effects() {
            for resolved in self.effect(callee)? {
                effects.extend(bind(&resolved, &invocation.inputs));
            }
        }

        self.active.remove(&key);

        // A result computed inside a recursive selection used its opaque approximation.
        if self.active.is_empty() {
            self.resolved.insert(effect.clone(), effects.clone());
        }

        Ok(effects)
    }
}

/// Expresses one callee effect over the caller entry values that reach the callee inputs.
/// Transitions without a bound route remain possible on every caller input.
fn bind(effect: &Effect, inputs: &InvocationInputs) -> Vec<Effect> {
    let opaque = |kind: DependencyMutationKind| {
        let mut effects = vec![Effect::Unknown];

        if kind == DependencyMutationKind::Escape {
            effects.push(Effect::Escape);
        }

        effects
    };

    match effect {
        Effect::Atomic | Effect::Ambient | Effect::Unknown | Effect::Escape | Effect::UnboundedMutation { .. } => {
            vec![effect.clone()]
        }
        // Discharge facts describe cells of the callee's admitted inputs, not the caller's.
        Effect::OrderedRetirement { retirement, .. } => {
            bind(retirement, inputs).into_iter().map(Effect::into_region).collect()
        }
        Effect::Direct { subject, .. } | Effect::Indirect { reference: subject, .. }
            if subject.subject_root().is_static() =>
        {
            vec![effect.clone()]
        }
        Effect::Direct { kind, .. } => opaque(*kind),
        Effect::Indirect {
            addressed,
            reference,
            reads,
            projections,
            kind,
            access_type,
        } => {
            let Some(routes) = routes(reference, inputs) else {
                return opaque(*kind);
            };

            // A callee selector can name a callee argument, which the caller cannot bind.
            let exact = !projections
                .iter()
                .any(|projection| matches!(projection, DependencyProjection::Element(_)));

            let projections = projections.iter().map(|projection| match projection {
                DependencyProjection::Element(_) => DependencyProjection::AnyElement,
                projection => *projection,
            });

            routes
                .iter()
                .map(|route| {
                    let Effect::Indirect {
                        addressed: reached,
                        reference: source,
                        reads: prefix_reads,
                        projections: prefix,
                        ..
                    } = route
                    else {
                        panic!("a pending invocation binds its inputs through indirect routes: {route:?}");
                    };

                    let offset =
                        u32::try_from(prefix.len()).expect("a checked projection path fits its read positions");

                    let bound = Effect::Indirect {
                        addressed: *addressed && *reached && exact,
                        reference: source.clone(),
                        reads: prefix_reads
                            .iter()
                            .copied()
                            .chain(reads.iter().map(|read| read + offset))
                            .collect(),
                        projections: prefix.iter().copied().chain(projections.clone()).collect(),
                        kind: *kind,
                        access_type: *access_type,
                    };

                    if *addressed && *reached && exact {
                        bound
                    } else {
                        bound.into_region()
                    }
                })
                .collect()
        }
        Effect::Invocation(nested) => {
            let mut rebound = Vec::with_capacity(nested.inputs.len());

            for (root, nested_routes) in nested.inputs.iter() {
                let mut bound = Vec::new();

                for route in nested_routes.iter() {
                    let Effect::Indirect { reference, .. } = route else {
                        panic!("a pending invocation binds its inputs through indirect routes: {route:?}");
                    };

                    if !reference.subject_root().is_static() && routes(reference, inputs).is_none() {
                        return opaque(DependencyMutationKind::Escape);
                    }

                    bound.extend(bind(route, inputs));
                }

                rebound.push((root.clone(), bound.into()));
            }

            vec![Effect::Invocation(Arc::new(DependencyEffectInvocation {
                callable: nested.callable,
                requirement: nested.requirement,
                inputs: rebound.into(),
            }))]
        }
    }
}

/// The caller routes that reach the whole referent of one callee input.
fn routes<'a>(reference: &DependencySubject, inputs: &'a InvocationInputs) -> Option<&'a [Effect]> {
    if !reference.projections().is_empty() {
        return None;
    }

    inputs
        .iter()
        .find(|(root, _)| root == reference)
        .map(|(_, routes)| routes.as_ref())
        .filter(|routes| !routes.is_empty())
}

#[cfg(test)]
mod tests {
    use super::bind;
    use bray_symbols::{
        DependencyMutationKind, DependencyProjection, DependencyStorageEffect as Effect, DependencySubject,
        DependencySubjectRoot, SymbolOrdinal,
    };

    fn indirect(
        reference: DependencySubject,
        reads: &[u32],
        projections: &[DependencyProjection],
        kind: DependencyMutationKind,
    ) -> Effect {
        Effect::Indirect {
            addressed: true,
            reference,
            reads: reads.into(),
            projections: projections.into(),
            kind,
            access_type: None,
        }
    }

    #[test]
    fn bound_effects_follow_the_caller_route_of_each_callee_input() {
        let receiver = DependencySubject::root(DependencySubjectRoot::Receiver);
        let parameter = DependencySubject::root(DependencySubjectRoot::Parameter(SymbolOrdinal::new(0)));

        let route = indirect(
            parameter.clone(),
            &[],
            &[DependencyProjection::AnyElement],
            DependencyMutationKind::Write,
        )
        .into_region();

        let inputs = [(receiver.clone(), [route].into())];

        let escape = indirect(
            receiver.clone(),
            &[0],
            &[DependencyProjection::OwnedTarget],
            DependencyMutationKind::Escape,
        );

        assert_eq!(
            bind(&escape, &inputs),
            [Effect::Indirect {
                addressed: false,
                reference: parameter,
                reads: [1].into(),
                projections: [
                    DependencyProjection::AnyElement,
                    DependencyProjection::OwnedTarget
                ]
                .into(),
                kind: DependencyMutationKind::Escape,
                access_type: None,
            }]
        );

        let unbound = indirect(
            receiver,
            &[],
            &[DependencyProjection::OwnedTarget],
            DependencyMutationKind::Escape,
        );

        let other = [(
            DependencySubject::root(DependencySubjectRoot::Parameter(SymbolOrdinal::new(1))),
            [].into(),
        )];

        assert_eq!(bind(&unbound, &other), [Effect::Unknown, Effect::Escape]);
    }
}
