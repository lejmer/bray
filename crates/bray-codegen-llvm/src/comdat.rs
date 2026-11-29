use inkwell::comdat::ComdatSelectionKind;
use inkwell::module::Module;
use inkwell::values::GlobalValue;

pub(crate) fn attach(
    module: &Module<'_>,
    value: GlobalValue<'_>,
    name: &str,
    object_format: bray_target::ObjectFormat,
) {
    let selection = match object_format {
        bray_target::ObjectFormat::Coff => Some(ComdatSelectionKind::ExactMatch),
        bray_target::ObjectFormat::Elf | bray_target::ObjectFormat::WebAssembly => {
            Some(ComdatSelectionKind::Any)
        }
        bray_target::ObjectFormat::MachO | bray_target::ObjectFormat::Xcoff => None,
    };

    attach_with_selection(module, value, name, selection);
}

pub(crate) fn attach_any(
    module: &Module<'_>,
    value: GlobalValue<'_>,
    name: &str,
    object_format: bray_target::ObjectFormat,
) {
    let selection = match object_format {
        bray_target::ObjectFormat::Coff
        | bray_target::ObjectFormat::Elf
        | bray_target::ObjectFormat::WebAssembly => Some(ComdatSelectionKind::Any),
        bray_target::ObjectFormat::MachO | bray_target::ObjectFormat::Xcoff => None,
    };

    attach_with_selection(module, value, name, selection);
}

/// Places one defined internal function in its own section. The linker can then fold it with
/// identical functions and discard it independently, while a second definition stays an error.
pub(crate) fn attach_unique(
    module: &Module<'_>,
    value: GlobalValue<'_>,
    name: &str,
    object_format: bray_target::ObjectFormat,
) {
    let selection = match object_format {
        bray_target::ObjectFormat::Coff => Some(ComdatSelectionKind::NoDuplicates),
        // Only COFF linking folds identical COMDAT sections by default.
        bray_target::ObjectFormat::Elf
        | bray_target::ObjectFormat::MachO
        | bray_target::ObjectFormat::WebAssembly
        | bray_target::ObjectFormat::Xcoff => None,
    };

    attach_with_selection(module, value, name, selection);
}

fn attach_with_selection(
    module: &Module<'_>,
    value: GlobalValue<'_>,
    name: &str,
    selection: Option<ComdatSelectionKind>,
) {
    if let Some(selection) = selection {
        let comdat = module.get_or_insert_comdat(name);

        comdat.set_selection_kind(selection);
        value.set_comdat(comdat);
    }
}
