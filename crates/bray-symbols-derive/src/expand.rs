use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Fields, GenericArgument, GenericParam, Ident, PathArguments, Type};

/// How the traversal reaches the IDs inside one field.
enum Shape {
    /// An ID of the named kind, visited through the kind's method.
    Id(Ident),
    Option(Box<Shape>),
    Tuple(Vec<Shape>),
    /// An ordered slice.
    Sequence(Box<Shape>),
    /// A sorted deduplicated slice of semantic values.
    Set,
    /// A nested semantic value.
    Value,
}

pub(crate) fn semantic_value(input: &DeriveInput) -> syn::Result<TokenStream> {
    let name = &input.ident;
    let ids = id_space(input)?;
    let space = ids.clone().unwrap_or_else(|| Ident::new("I", Span::call_site()));
    let mut fresh = 0;

    let (map, visit, decode) = match &input.data {
        Data::Enum(data) => {
            let count = u32::try_from(data.variants.len())
                .map_err(|_| syn::Error::new(input.span(), "too many variants"))?;

            let mut map = Vec::new();
            let mut visit = Vec::new();
            let mut decode = Vec::new();

            for (index, variant) in (0_u32..).zip(&data.variants) {
                let variant_name = &variant.ident;
                let target = quote!(#name::<J>::#variant_name);
                let fields = fields(&variant.fields, ids.as_ref())?;
                let pattern = pattern(&variant.fields, quote!(Self::#variant_name));

                let mapped = construct(&variant.fields, &target, fields.iter().map(|(binding, shape)| {
                    map_expression(shape, &quote!(#binding), &space, &mut fresh)
                }));

                let visits = fields.iter().map(|(binding, shape)| visit_statement(shape, &quote!(#binding), &space, &mut fresh))
                    .collect::<Vec<_>>();

                let decoded = construct(&variant.fields, &quote!(Self::#variant_name),
                    fields.iter().map(|(_, shape)| decode_expression(shape)));

                map.push(quote!(#pattern => #mapped,));
                visit.push(quote!(#pattern => { visitor.variant(#index)?; #(#visits)* }));
                decode.push(quote!(#index => #decoded,));
            }

            (
                quote!(::core::result::Result::Ok(match self { #(#map)* })),
                quote!(match self { #(#visit)* }),
                quote!(::core::result::Result::Ok(match decoder.variant(#count)? {
                    #(#decode)*
                    index => ::core::panic!("semantic decoder accepted variant {index} of {}", #count),
                })),
            )
        }
        Data::Struct(data) => {
            let fields = fields(&data.fields, ids.as_ref())?;
            let pattern = pattern(&data.fields, quote!(Self));

            let mapped = construct(&data.fields, &quote!(#name::<J>), fields.iter().map(|(binding, shape)| {
                map_expression(shape, &quote!(#binding), &space, &mut fresh)
            }));

            let visits = fields.iter().map(|(binding, shape)| visit_statement(shape, &quote!(#binding), &space, &mut fresh))
                .collect::<Vec<_>>();

            let decoded = construct(&data.fields, &quote!(Self), fields.iter().map(|(_, shape)| decode_expression(shape)));

            (
                quote!({ let #pattern = self; ::core::result::Result::Ok(#mapped) }),
                quote!({ let #pattern = self; #(#visits)* }),
                quote!(::core::result::Result::Ok(#decoded)),
            )
        }
        Data::Union(_) => return Err(syn::Error::new(input.span(), "semantic values cannot be unions")),
    };

    let (self_type, mapped_type, map) = match &ids {
        Some(ids) => (quote!(#name<#ids>), quote!(#name<J>), map),
        None => (quote!(#name), quote!(#name), quote!(::core::result::Result::Ok(::core::clone::Clone::clone(self)))),
    };

    Ok(quote! {
        impl<#space: crate::SemanticIds> crate::SemanticValue<#space> for #self_type {
            type Mapped<J: crate::SemanticIds> = #mapped_type;

            #[allow(unused_variables)]
            fn map_ids<J: crate::SemanticIds, M: crate::IdMap<#space, J> + ?Sized>(
                &self,
                map: &mut M,
            ) -> ::core::result::Result<#mapped_type, M::Error> {
                #map
            }

            #[allow(unused_variables)]
            fn visit<V: crate::SemanticVisitor<#space> + ?Sized>(
                &self,
                visitor: &mut V,
            ) -> ::core::result::Result<(), V::Error> {
                #visit

                ::core::result::Result::Ok(())
            }

            fn decode<D: crate::SemanticDecoder<#space> + ?Sized>(
                decoder: &mut D,
            ) -> ::core::result::Result<Self, D::Error> {
                #decode
            }
        }
    })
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
        return Err(syn::Error::new(parameter.span(), "a semantic value has at most one ID-space parameter"));
    }

    Ok(space)
}

fn fields(fields: &Fields, ids: Option<&Ident>) -> syn::Result<Vec<(Ident, Shape)>> {
    (0..).zip(fields).map(|(index, field)| {
        let binding = field.ident.clone().unwrap_or_else(|| format_ident!("field_{index}"));

        Ok((binding, shape(&field.ty, ids, is_set(field)?)?))
    }).collect()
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
        Type::Tuple(tuple) if !tuple.elems.is_empty() => {
            Ok(Shape::Tuple(tuple.elems.iter().map(|element| shape(element, ids, set)).collect::<syn::Result<_>>()?))
        }
        Type::Path(path) if path.qself.is_none() => {
            let segments = &path.path.segments;

            if let (Some(ids), 2) = (ids, segments.len())
                && segments[0].ident == *ids
            {
                return Ok(Shape::Id(Ident::new(&snake_case(&segments[1].ident.to_string()), segments[1].ident.span())));
            }

            let last = segments.last().expect("a type path has a segment");

            match (last.ident.to_string().as_str(), single_argument(&last.arguments)) {
                ("Option", Some(inner)) => Ok(Shape::Option(Box::new(shape(inner, ids, set)?))),
                ("Arc", Some(Type::Slice(slice))) => {
                    let element = shape(&slice.elem, ids, set)?;

                    match element {
                        Shape::Value if set => Ok(Shape::Set),
                        Shape::Sequence(_) | Shape::Set | Shape::Value => Ok(Shape::Sequence(Box::new(element))),
                        Shape::Id(_) | Shape::Option(_) | Shape::Tuple(_) if set => {
                            Err(syn::Error::new(slice.span(), "a set holds semantic values"))
                        }
                        Shape::Id(_) | Shape::Option(_) | Shape::Tuple(_) => Ok(Shape::Sequence(Box::new(element))),
                    }
                }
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
        Shape::Id(kind) => quote!(map.#kind(#value)?),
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

            let mapped = elements.iter().zip(&bindings)
                .map(|(element, binding)| map_expression(element, &quote!(#binding), space, fresh)).collect::<Vec<_>>();

            quote!({ let (#(#bindings),*) = #value; (#(#mapped),*) })
        }
        Shape::Sequence(inner) => {
            let binding = fresh_binding(fresh);
            let inner = map_expression(inner, &quote!(#binding), space, fresh);

            quote!(#value.iter().map(|#binding| ::core::result::Result::Ok(#inner))
                .collect::<::core::result::Result<::std::sync::Arc<[_]>, M::Error>>()?)
        }
        Shape::Set => quote!(map.set(&#value[..])?),
        Shape::Value => quote!(crate::SemanticValue::<#space>::map_ids(#value, map)?),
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

            let visits = elements.iter().zip(&bindings)
                .map(|(element, binding)| visit_statement(element, &quote!(#binding), space, fresh)).collect::<Vec<_>>();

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
        Shape::Set => quote!(visitor.set(&#value[..])?;),
        Shape::Value => quote!(crate::SemanticValue::<#space>::visit(#value, visitor)?;),
    }
}

/// An expression decoding one field value in encoding order.
fn decode_expression(shape: &Shape) -> TokenStream {
    match shape {
        Shape::Id(kind) => quote!(decoder.#kind()?),
        Shape::Option(inner) => {
            let inner = decode_expression(inner);

            quote!(match decoder.word()? {
                0 => ::core::option::Option::None,
                1 => ::core::option::Option::Some(#inner),
                _ => return ::core::result::Result::Err(decoder.invalid()),
            })
        }
        Shape::Tuple(elements) => {
            let elements = elements.iter().map(decode_expression);

            quote!((#(#elements),*))
        }
        Shape::Sequence(inner) => {
            let inner = decode_expression(inner);

            quote!(::std::sync::Arc::<[_]>::from(decoder.sequence(|decoder| ::core::result::Result::Ok(#inner))?))
        }
        Shape::Set => quote!(::bray_base::sorted_unique_shared_slice(decoder.sequence(|decoder| decoder.value())?)),
        Shape::Value => quote!(decoder.value()?),
    }
}
