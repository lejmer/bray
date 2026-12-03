use super::encoding::OrderKey;
use super::{
    encoding::{sequence, term},
    values::OrderEncoder,
};
use crate::compilation::CodegenPreparationError;
use bray_symbols::{
    CallableAbi, CallableConstness, CallableParameterMode, CallablePosition, CallableTrust,
    CallableTypeData,
};

impl OrderEncoder<'_, '_> {
    pub(super) fn callable(
        &self,
        callable: &CallableTypeData,
    ) -> Result<OrderKey, CodegenPreparationError> {
        let parameters = callable
            .parameters()
            .iter()
            .map(|parameter| {
                Ok(term(
                    "parameter",
                    [
                        parameter.name().as_str().as_bytes().to_vec().into(),
                        match parameter.position() {
                            CallablePosition::NamedOnly => b"named_only".to_vec().into(),
                            CallablePosition::PositionalOrNamed => {
                                b"positional_or_named".to_vec().into()
                            }
                        },
                        match parameter.mode() {
                            CallableParameterMode::Immutable => b"immutable".to_vec().into(),
                            CallableParameterMode::Mutable => b"mutable".to_vec().into(),
                        },
                        self.ty(parameter.ty())?,
                    ],
                ))
            })
            .collect::<Result<Vec<_>, CodegenPreparationError>>()?;

        Ok(term(
            "callable",
            [
                sequence(parameters),
                vec![u8::from(callable.is_variadic())].into(),
                self.ty(callable.result())?,
                match callable.constness() {
                    CallableConstness::Runtime => b"runtime".to_vec().into(),
                    CallableConstness::Constant => b"constant".to_vec().into(),
                },
                match callable.trust() {
                    CallableTrust::Safe => b"safe".to_vec().into(),
                    CallableTrust::Trusted => b"trusted".to_vec().into(),
                },
                match callable.abi() {
                    CallableAbi::Bray => b"bray".to_vec().into(),
                    CallableAbi::C => b"c".to_vec().into(),
                    CallableAbi::System => b"system".to_vec().into(),
                },
                self.value(callable.phase_behaviors())?,
            ],
        ))
    }
}
