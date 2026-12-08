use proc_macro2::{Group, Span, TokenStream, TokenTree};
use quote::{format_ident, quote};
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Fields, GenericArgument, GenericParam, Ident, PathArguments, Type};

/// The generic arguments of a type's semantic instantiation, by parameter name.
type Instance = Vec<(Ident, TokenStream)>;

/// The owning pointer around a nested value.
#[derive(Clone, Copy)]
enum Pointer {
    Arc,
    Box,
}

/// How the traversal reaches the IDs inside one field.
enum Shape {
    /// An ID, visited through the method of its kind.
    Id(TokenStream),
    Option(Box<Shape>),
    Tuple(Vec<Shape>),
    /// A shared or boxed value.
    Shared(Box<Shape>, Pointer),
    /// An ordered slice.
    Sequence(Box<Shape>),
    /// A sorted deduplicated slice of semantic values.
    Set,
    /// A nested semantic value.
    Value,
}

impl Shape {
    /// Whether a set marker already applies inside this shape, so the outer slice stays ordered.
    fn holds_set(&self) -> bool {
        match self {
            Self::Set => true,
            Self::Option(inner) | Self::Shared(inner, _) | Self::Sequence(inner) => inner.holds_set(),
            Self::Tuple(elements) => elements.iter().any(Self::holds_set),
            Self::Id(_) | Self::Value => false,
        }
    }
}

pub(crate) fn semantic_value(input: &DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let TypeOptions { instance, family, recursive, check, finish } = type_options(input)?;

    let ids = match &instance {
        Some(_) => Some(Ident::new("I", Span::call_site())),
        None => id_space(input)?,
    };

    let space = ids.clone().unwrap_or_else(|| Ident::new("I", Span::call_site()));

    let target_type = match &instance {
        Some(_) => quote!(#name),
        None => quote!(#name::<J>),
    };

    let mut fresh = 0;

    let (map, visit, decode) = match &input.data {
        Data::Enum(data) => {
            let mut map = Vec::new();
            let mut visit = Vec::new();
            let mut decode = Vec::new();
            let mut tags = Vec::new();

            for variant in &data.variants {
                let tag = variant_tag(variant)?;

                if tags.contains(&tag) {
                    return Err(syn::Error::new(variant.span(), format!("wire tag {tag} is used twice")));
                }

                tags.push(tag);

                let variant_name = &variant.ident;
                let target = quote!(#target_type::#variant_name);
                let fields = fields(&variant.fields, ids.as_ref(), instance.as_ref())?;
                let pattern = pattern(&variant.fields, quote!(Self::#variant_name));

                let mapped = construct(
                    &variant.fields,
                    &target,
                    fields
                        .iter()
                        .map(|(binding, shape)| map_expression(shape, &quote!(#binding), &space, &mut fresh)),
                );

                let visits = fields
                    .iter()
                    .map(|(binding, shape)| visit_statement(shape, &quote!(#binding), &space, &mut fresh))
                    .collect::<Vec<_>>();

                let decoded = construct(
                    &variant.fields,
                    &quote!(Self::#variant_name),
                    fields.iter().map(|(_, shape)| decode_expression(shape)),
                );

                map.push(quote!(#pattern => #mapped,));
                visit.push(quote!(#pattern => { visitor.variant(#tag)?; #(#visits)* }));
                decode.push(quote!(#tag => #decoded,));
            }

            (
                quote!(::core::result::Result::Ok(match self { #(#map)* })),
                quote!(match self { #(#visit)* }),
                quote!(match decoder.variant()? {
                    #(#decode)*
                    tag => return ::core::result::Result::Err(decoder.unknown_variant(tag)),
                }),
            )
        }
        Data::Struct(data) => {
            let fields = fields(&data.fields, ids.as_ref(), instance.as_ref())?;
            let pattern = pattern(&data.fields, quote!(Self));

            let mapped = construct(
                &data.fields,
                &target_type,
                fields
                    .iter()
                    .map(|(binding, shape)| map_expression(shape, &quote!(#binding), &space, &mut fresh)),
            );

            let visits = fields
                .iter()
                .map(|(binding, shape)| visit_statement(shape, &quote!(#binding), &space, &mut fresh))
                .collect::<Vec<_>>();

            let decoded = construct(
                &data.fields,
                &quote!(Self),
                fields.iter().map(|(_, shape)| decode_expression(shape)),
            );

            (
                quote!({ let #pattern = self; ::core::result::Result::Ok(#mapped) }),
                quote!({ let #pattern = self; #(#visits)* }),
                quote!(#decoded),
            )
        }
        Data::Union(_) => return Err(syn::Error::new(input.span(), "semantic values cannot be unions")),
    };

    let (self_type, mapped_type, map) = match (&instance, &ids) {
        (Some(instance), _) => {
            let arguments = instance.iter().map(|(_, argument)| argument).collect::<Vec<_>>();
            let target = Ident::new("J", Span::call_site());

            let mapped = arguments
                .iter()
                .map(|argument| substitute((*argument).clone(), &[(space.clone(), quote!(#target))]))
                .collect::<Vec<_>>();

            (quote!(#name<#(#arguments),*>), quote!(#name<#(#mapped),*>), map)
        }
        (None, Some(ids)) => (quote!(#name<#ids>), quote!(#name<J>), map),
        (None, None) => (
            quote!(#name),
            quote!(#name),
            quote!(::core::result::Result::Ok(::core::clone::Clone::clone(self))),
        ),
    };

    let finish = finish.map(|method| quote!(.#method()));

    let map = match &finish {
        Some(finish) => quote!((#map).map(|value| value #finish)),
        None => map,
    };

    Ok(quote! {
        impl<#space: ::bray_symbols::SemanticIds> ::bray_symbols::SemanticValue<#space> for #self_type {
            const RECURSIVE: bool = #recursive;
            const FAMILY: ::core::option::Option<::bray_symbols::SemanticFamily> = #family;

            type Mapped<J: ::bray_symbols::SemanticIds> = #mapped_type;

            #[allow(unused_variables)]
            fn map_ids<J: ::bray_symbols::SemanticIds, M: ::bray_symbols::IdMap<#space, J> + ?Sized>(
                &self,
                map: &mut M,
            ) -> ::core::result::Result<#mapped_type, M::Error> {
                #map
            }

            #[allow(unused_variables)]
            fn visit<V: ::bray_symbols::SemanticVisitor<#space> + ?Sized>(
                &self,
                visitor: &mut V,
            ) -> ::core::result::Result<(), V::Error> {
                #visit

                ::core::result::Result::Ok(())
            }

            fn decode<D: ::bray_symbols::SemanticDecoder<#space> + ?Sized>(
                decoder: &mut D,
            ) -> ::core::result::Result<Self, D::Error> {
                let value = #decode;

                #check

                ::core::result::Result::Ok(value #finish)
            }
        }
    })
}

/// Returns a variant's explicit wire tag. Tags start at 1 and define the format, so
/// reordering or inserting variants does not change how existing values encode.
fn variant_tag(variant: &syn::Variant) -> syn::Result<u32> {
    let mut tag = None;

    for attribute in variant.attrs.iter().filter(|attribute| attribute.path().is_ident("semantic")) {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("tag") {
                tag = Some(meta.value()?.parse::<syn::LitInt>()?.base10_parse::<u32>()?);

                Ok(())
            } else {
                Err(meta.error("expected `tag`"))
            }
        })?;
    }

    match tag {
        Some(0) => Err(syn::Error::new(variant.span(), "wire tags start at 1")),
        Some(tag) => Ok(tag),
        None => Err(syn::Error::new(variant.span(), "each variant needs `#[semantic(tag = N)]`")),
    }
}

/// Returns the type's ID-space parameter, if it has one.
fn id_space(input: &DeriveInput) -> syn::Result<Option<Ident>> {
    let mut parameters = input.generics.params.iter();

    let space = match parameters.next() {
        None => None,
        Some(GenericParam::Type(parameter)) => Some(parameter.ident.clone()),
        Some(parameter) => return Err(syn::Error::new(parameter.span(), "expected an ID-space type parameter")),
    };

    if let Some(parameter) = parameters.next() {
        return Err(syn::Error::new(
            parameter.span(),
            "a semantic value has at most one ID-space parameter",
        ));
    }

    Ok(space)
}

/// The type-level options of `#[semantic(...)]`.
struct TypeOptions {
    /// The semantic instantiation of a type whose parameters are not one ID space.
    instance: Option<Instance>,
    /// The failure family decoding reports, as an `Option<SemanticFamily>` expression.
    family: TokenStream,
    /// Whether the type nests itself, so decoding counts its depth.
    recursive: bool,
    /// Rejects a decoded value whose named method returns false.
    check: TokenStream,
    /// Derives the fields a mapping or decoding does not produce, through the named method.
    finish: Option<Ident>,
}

/// Reads the type-level options.
///
/// `instance(Param = Type, ...)` names every type parameter in declaration order.
/// Arguments refer to the ID space as `I`. `family = Name` sets the failure family,
/// `recursive` marks a type that nests itself. `check = method` rejects a decoded value for
/// which the method returns false. `finish = method` completes a mapped or decoded value.
fn type_options(input: &DeriveInput) -> syn::Result<TypeOptions> {
    let mut options = TypeOptions {
        instance: None,
        family: quote!(::core::option::Option::None),
        recursive: false,
        check: TokenStream::new(),
        finish: None,
    };

    for attribute in input.attrs.iter().filter(|attribute| attribute.path().is_ident("semantic")) {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("recursive") {
                options.recursive = true;
            } else if meta.path.is_ident("family") {
                let name: Ident = meta.value()?.parse()?;

                options.family = quote!(::core::option::Option::Some(::bray_symbols::SemanticFamily::#name));
            } else if meta.path.is_ident("check") {
                let method: Ident = meta.value()?.parse()?;

                options.check = quote! {
                    if let ::core::result::Result::Err(defect) = value.#method() {
                        return ::core::result::Result::Err(decoder.invalid(defect));
                    }
                };
            } else if meta.path.is_ident("finish") {
                options.finish = Some(meta.value()?.parse()?);
            } else if meta.path.is_ident("instance") {
                let mut instance = Instance::new();

                meta.parse_nested_meta(|argument| {
                    let name = argument
                        .path
                        .get_ident()
                        .cloned()
                        .ok_or_else(|| argument.error("expected a parameter name"))?;

                    let ty: Type = argument.value()?.parse()?;

                    instance.push((name, quote!(#ty)));

                    Ok(())
                })?;

                options.instance = Some(instance);
            } else {
                return Err(meta.error("expected `instance`, `family`, `recursive`, `check` or `finish`"));
            }

            Ok(())
        })?;
    }

    if let Some(arguments) = &options.instance {
        let parameters = input
            .generics
            .params
            .iter()
            .map(|parameter| match parameter {
                GenericParam::Type(parameter) => Ok(&parameter.ident),
                parameter => Err(syn::Error::new(
                    parameter.span(),
                    "an instantiated semantic value has only type parameters",
                )),
            })
            .collect::<syn::Result<Vec<_>>>()?;

        if parameters.len() != arguments.len()
            || parameters
                .iter()
                .zip(arguments)
                .any(|(parameter, (name, _))| *parameter != name)
        {
            return Err(syn::Error::new(
                input.generics.span(),
                "`instance` names every type parameter in declaration order",
            ));
        }
    }

    Ok(options)
}

/// Replaces every identifier named in `replacements` throughout `tokens`.
fn substitute(tokens: TokenStream, replacements: &[(Ident, TokenStream)]) -> TokenStream {
    tokens
        .into_iter()
        .flat_map(|tree| match tree {
            TokenTree::Ident(ident) => match replacements.iter().find(|(name, _)| *name == ident) {
                Some((_, replacement)) => replacement.clone(),
                None => TokenTree::Ident(ident).into(),
            },
            TokenTree::Group(group) => {
                let mut replaced = Group::new(group.delimiter(), substitute(group.stream(), replacements));

                replaced.set_span(group.span());

                TokenTree::Group(replaced).into()
            }
            tree => tree.into(),
        })
        .collect()
}

fn fields(fields: &Fields, ids: Option<&Ident>, instance: Option<&Instance>) -> syn::Result<Vec<(Ident, Shape)>> {
    (0..)
        .zip(fields)
        .map(|(index, field)| {
            let binding = field.ident.clone().unwrap_or_else(|| format_ident!("field_{index}"));

            let original = &field.ty;

            let ty = match instance {
                Some(instance) => syn::parse2(substitute(quote!(#original), instance))?,
                None => field.ty.clone(),
            };

            Ok((binding, shape(&ty, ids, is_set(field)?)?))
        })
        .collect()
}

fn is_set(field: &syn::Field) -> syn::Result<bool> {
    let mut set = false;

    for attribute in field.attrs.iter().filter(|attribute| attribute.path().is_ident("semantic")) {
        attribute.parse_nested_meta(|meta| {
            if meta.path.is_ident("set") {
                set = true;

                Ok(())
            } else {
                Err(meta.error("expected `set`"))
            }
        })?;
    }

    Ok(set)
}

fn shape(ty: &Type, ids: Option<&Ident>, set: bool) -> syn::Result<Shape> {
    match ty {
        Type::Paren(inner) => shape(&inner.elem, ids, set),
        Type::Tuple(tuple) if !tuple.elems.is_empty() => Ok(Shape::Tuple(
            tuple
                .elems
                .iter()
                .map(|element| shape(element, ids, set))
                .collect::<syn::Result<_>>()?,
        )),
        Type::Path(path) if path.qself.is_none() => {
            let segments = &path.path.segments;

            if let (Some(ids), 2) = (ids, segments.len())
                && segments[0].ident == *ids
            {
                let method = Ident::new(&snake_case(&segments[1].ident.to_string()), segments[1].ident.span());

                // A kind with an argument, such as a symbol category, passes it to its method.
                return Ok(Shape::Id(match &segments[1].arguments {
                    PathArguments::AngleBracketed(arguments) => quote!(#method::#arguments),
                    PathArguments::None | PathArguments::Parenthesized(_) => quote!(#method),
                }));
            }

            let last = segments.last().expect("a type path has a segment");

            match (last.ident.to_string().as_str(), single_argument(&last.arguments)) {
                ("Option", Some(inner)) => Ok(Shape::Option(Box::new(shape(inner, ids, set)?))),
                ("Box", Some(inner)) => Ok(Shape::Shared(Box::new(shape(inner, ids, set)?), Pointer::Box)),
                ("Arc", Some(Type::Slice(slice))) => {
                    let element = shape(&slice.elem, ids, set)?;

                    match element {
                        Shape::Tuple(_) if element.holds_set() => Ok(Shape::Sequence(Box::new(element))),
                        Shape::Value | Shape::Tuple(_) if set => Ok(Shape::Set),
                        Shape::Sequence(_) | Shape::Set | Shape::Value => Ok(Shape::Sequence(Box::new(element))),
                        Shape::Id(_) | Shape::Option(_) | Shape::Shared(..) if set => {
                            Err(syn::Error::new(slice.span(), "a set holds semantic values"))
                        }
                        Shape::Id(_) | Shape::Option(_) | Shape::Tuple(_) | Shape::Shared(..) => {
                            Ok(Shape::Sequence(Box::new(element)))
                        }
                    }
                }
                ("Arc", Some(Type::Path(text))) if text.path.is_ident("str") => Ok(Shape::Value),
                ("Arc", Some(inner)) => Ok(Shape::Shared(Box::new(shape(inner, ids, set)?), Pointer::Arc)),
                _ => Ok(Shape::Value),
            }
        }
        _ => Ok(Shape::Value),
    }
}

fn single_argument(arguments: &PathArguments) -> Option<&Type> {
    let PathArguments::AngleBracketed(arguments) = arguments else {
        return None;
    };

    match arguments.args.first() {
        Some(GenericArgument::Type(ty)) if arguments.args.len() == 1 => Some(ty),
        _ => None,
    }
}

fn snake_case(name: &str) -> String {
    let mut snake = String::with_capacity(name.len() + 4);

    for (index, character) in name.char_indices() {
        if character.is_uppercase() && index > 0 {
            snake.push('_');
        }

        snake.extend(character.to_lowercase());
    }

    snake
}

fn pattern(fields: &Fields, path: TokenStream) -> TokenStream {
    match fields {
        Fields::Named(named) => {
            let names = named.named.iter().map(|field| &field.ident);

            quote!(#path { #(#names),* })
        }
        Fields::Unnamed(unnamed) => {
            let names = (0..unnamed.unnamed.len()).map(|index| format_ident!("field_{index}"));

            quote!(#path(#(#names),*))
        }
        Fields::Unit => path,
    }
}

fn construct(fields: &Fields, path: &TokenStream, values: impl Iterator<Item = TokenStream>) -> TokenStream {
    match fields {
        Fields::Named(named) => {
            let names = named.named.iter().map(|field| &field.ident);

            quote!(#path { #(#names: #values),* })
        }
        Fields::Unnamed(_) => quote!(#path(#(#values),*)),
        Fields::Unit => path.clone(),
    }
}

fn fresh_binding(fresh: &mut usize) -> Ident {
    *fresh += 1;

    format_ident!("item_{}", *fresh)
}

/// An expression mapping the borrowed field value `value` into the target ID space.
fn map_expression(shape: &Shape, value: &TokenStream, space: &Ident, fresh: &mut usize) -> TokenStream {
    match shape {
        Shape::Option(inner) => {
            let binding = fresh_binding(fresh);
            let inner = map_expression(inner, &quote!(#binding), space, fresh);

            quote!(match #value {
                ::core::option::Option::Some(#binding) => ::core::option::Option::Some(#inner),
                ::core::option::Option::None => ::core::option::Option::None,
            })
        }
        Shape::Tuple(elements) => {
            let bindings = elements.iter().map(|_| fresh_binding(fresh)).collect::<Vec<_>>();

            let mapped = elements
                .iter()
                .zip(&bindings)
                .map(|(element, binding)| map_expression(element, &quote!(#binding), space, fresh))
                .collect::<Vec<_>>();

            quote!({ let (#(#bindings),*) = #value; (#(#mapped),*) })
        }
        Shape::Shared(inner, pointer) => {
            let inner = map_expression(inner, &quote!(&**#value), space, fresh);
            let pointer = pointer_path(*pointer);

            quote!(#pointer::new(#inner))
        }
        Shape::Id(_) | Shape::Sequence(_) | Shape::Set | Shape::Value => {
            let mapped = try_map_expression(shape, value, space, fresh);

            quote!(#mapped?)
        }
    }
}

/// An expression of type `Result<_, M::Error>` mapping the borrowed field value `value` into the target ID space.
fn try_map_expression(shape: &Shape, value: &TokenStream, space: &Ident, fresh: &mut usize) -> TokenStream {
    match shape {
        Shape::Id(kind) => quote!(map.#kind(#value)),
        Shape::Sequence(inner) => {
            let binding = fresh_binding(fresh);
            let inner = try_map_expression(inner, &quote!(#binding), space, fresh);

            quote!(#value.iter().map(|#binding| #inner)
                .collect::<::core::result::Result<::std::sync::Arc<[_]>, M::Error>>())
        }
        Shape::Set => quote!(map.set(&#value[..])),
        Shape::Value => quote!(::bray_symbols::SemanticValue::<#space>::map_ids(#value, map)),
        Shape::Option(_) | Shape::Tuple(_) | Shape::Shared(..) => {
            let mapped = map_expression(shape, value, space, fresh);

            quote!(::core::result::Result::Ok(#mapped))
        }
    }
}

/// Statements visiting the borrowed field value `value` in encoding order.
fn visit_statement(shape: &Shape, value: &TokenStream, space: &Ident, fresh: &mut usize) -> TokenStream {
    match shape {
        Shape::Id(kind) => quote!(visitor.#kind(#value)?;),
        Shape::Option(inner) => {
            let binding = fresh_binding(fresh);
            let inner = visit_statement(inner, &quote!(#binding), space, fresh);

            quote!(match #value {
                ::core::option::Option::Some(#binding) => { visitor.word(1)?; #inner }
                ::core::option::Option::None => visitor.word(0)?,
            })
        }
        Shape::Tuple(elements) => {
            let bindings = elements.iter().map(|_| fresh_binding(fresh)).collect::<Vec<_>>();

            let visits = elements
                .iter()
                .zip(&bindings)
                .map(|(element, binding)| visit_statement(element, &quote!(#binding), space, fresh))
                .collect::<Vec<_>>();

            quote!({ let (#(#bindings),*) = #value; #(#visits)* })
        }
        Shape::Sequence(inner) => {
            let binding = fresh_binding(fresh);
            let inner = visit_statement(inner, &quote!(#binding), space, fresh);

            quote!({
                visitor.count(#value.len())?;

                for #binding in #value.iter() { #inner }
            })
        }
        Shape::Shared(inner, _) => visit_statement(inner, &quote!(&**#value), space, fresh),
        Shape::Set => quote!(visitor.set(&#value[..])?;),
        Shape::Value => quote!(::bray_symbols::SemanticValue::<#space>::visit(#value, visitor)?;),
    }
}

/// An expression decoding one field value in encoding order.
fn decode_expression(shape: &Shape) -> TokenStream {
    match shape {
        Shape::Id(_) | Shape::Set | Shape::Value => {
            let decoded = try_decode_expression(shape);

            quote!(#decoded?)
        }
        Shape::Option(inner) => {
            let inner = decode_expression(inner);

            quote!(match decoder.word()? {
                0 => ::core::option::Option::None,
                1 => ::core::option::Option::Some(#inner),
                tag => return ::core::result::Result::Err(decoder.unknown_variant(tag)),
            })
        }
        Shape::Tuple(elements) => {
            let elements = elements.iter().map(decode_expression);

            quote!((#(#elements),*))
        }
        Shape::Sequence(inner) => {
            let inner = try_decode_expression(inner);

            quote!(::std::sync::Arc::<[_]>::from(decoder.sequence(|decoder| #inner)?))
        }
        Shape::Shared(inner, pointer) => {
            let inner = decode_expression(inner);
            let pointer = pointer_path(*pointer);

            quote!({
                let value = #inner;

                decoder.allocate(::core::mem::size_of_val(&value))?;

                #pointer::new(value)
            })
        }
    }
}

/// An expression of type `Result<_, D::Error>` decoding one value of `shape`.
fn try_decode_expression(shape: &Shape) -> TokenStream {
    match shape {
        Shape::Id(kind) => quote!(decoder.#kind()),
        Shape::Set => quote!(decoder.set()),
        Shape::Value => quote!(decoder.value()),
        Shape::Option(_) | Shape::Tuple(_) | Shape::Sequence(_) | Shape::Shared(..) => {
            let decoded = decode_expression(shape);

            quote!(::core::result::Result::Ok(#decoded))
        }
    }
}

fn pointer_path(pointer: Pointer) -> TokenStream {
    match pointer {
        Pointer::Arc => quote!(::std::sync::Arc),
        Pointer::Box => quote!(::std::boxed::Box),
    }
}
