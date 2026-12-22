/// Declares a category enum together with the inventory of its variants.
///
/// The inventory is what lets a message catalog prove that it covers every category.
macro_rules! define_diagnostic_categories {
    ($(#[$documentation:meta])* $name:ident; $( $(#[$attribute:meta])* $category:ident, )+) => {
        $(#[$documentation])*
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum $name {
            $(
                $(#[$attribute])*
                $category,
            )+
        }

        impl $name {
            /// Every category in declaration order.
            pub const ALL: &'static [Self] = &[
                $(Self::$category,)+
            ];
        }
    };
}

pub(crate) use define_diagnostic_categories;
