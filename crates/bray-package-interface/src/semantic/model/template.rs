use super::InterfaceIds;

macro_rules! define_interface_templates {
    ($($name:ident = $template:ident),+ $(,)?) => {
        $(
            #[doc = concat!("[`", stringify!($template), "`](bray_bound_tree::", stringify!($template), ") in a package interface.")]
            pub type $name = bray_bound_tree::$template<InterfaceIds>;
        )+
    };
}

define_interface_templates! {
    InterfaceCheckedTemplate = CheckedTemplate,
    InterfaceCheckedTemplateBehavior = CheckedTemplateBehavior,
    InterfaceCheckedTemplateDispatch = CheckedTemplateDispatch,
    InterfaceCheckedTemplateInputKind = CheckedTemplateInputKind,
    InterfaceCheckedTemplateNode = CheckedTemplateNode,
    InterfaceCheckedTemplateOperation = CheckedTemplateOperation,
}
