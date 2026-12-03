use bray_symbols::{AnySymbolId, SemanticIds, SemanticValue, SymbolIds};

/// The exact checked witness source selected for a callable operation.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub enum CheckedTemplateDispatch<I: SemanticIds = SymbolIds> {
    /// A concrete implementation and its checked generic application.
    #[semantic(tag = 1)]
    Implementation(I::Symbol<AnySymbolId>, I::Substitution),
    /// A surrounding declaration constraint in declaration order.
    #[semantic(tag = 2)]
    Constraint {
        /// The generic declaration supplying the witness.
        owner: I::Symbol<AnySymbolId>,
        /// The selected constraint's ordinal.
        ordinal: bray_symbols::SymbolOrdinal,
    },
    /// The witness realizing the selected trait member's default body.
    #[semantic(tag = 3)]
    TraitDefault {
        /// The reached subject requiring the default witness.
        subject: I::Ty,
        /// The trait-owned substitution of the exact requirement.
        substitution: I::Substitution,
    },
}

impl CheckedTemplateDispatch {
    /// Resolves the retained trait route without selecting or rechecking an implementation.
    pub fn trait_dispatch(
        &self,
        values: &bray_symbols::SemanticValueStore,
    ) -> Result<Option<bray_symbols::TraitConstraintDispatch>, bray_symbols::SemanticValueStoreError> {
        Ok(match self {
            Self::Implementation(..) => None,
            Self::Constraint { owner, ordinal } => {
                Some(bray_symbols::TraitConstraintDispatch::Constraint {
                    owner: bray_symbols::GenericOwnerId::try_new(*owner)
                        .expect("checked callable constraint retains its generic owner"),
                    ordinal: *ordinal,
                })
            }
            Self::TraitDefault {
                subject,
                substitution,
            } => {
                let owner = values.generic_substitution_data(*substitution).owner();

                let AnySymbolId::Trait(definition) = owner.symbol() else {
                    panic!("checked default dispatch retains its trait");
                };

                let application = values.intern_trait_application(
                    bray_symbols::TraitApplicationData::new(definition, *substitution),
                )?;

                Some(bray_symbols::TraitConstraintDispatch::TraitDefault(
                    bray_symbols::ImplementationRequirementKey::new(*subject, application),
                ))
            }
        })
    }
}
