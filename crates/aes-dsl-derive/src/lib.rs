//! `#[dsl]`: puts an `aes-ir` type into the language.
//!
//! The IR has two faces: JSON (serde) and Python (the prelude). This macro is
//! the one place that decides how a Rust shape maps to both:
//! - it adds the serde derives and attributes, so the JSON shape follows from
//!   the Rust shape and no type carries hand-written serde attributes;
//! - it names every enum variant once (snake_case), for serde and Python alike;
//! - it implements `aes_ir::schema::Dsl`: a neutral description of the type
//!   that `aes-dsl` renders into Python. No Python text is produced here.
//!
//! | Rust                         | JSON                         | schema           |
//! |------------------------------|------------------------------|------------------|
//! | struct with named fields     | object, unknown keys refused | `Shape::Record`  |
//! | one-field tuple struct       | the inner value              | `Shape::Newtype` |
//! | enum of unit variants        | `"snake_name"`               | `Shape::Choice`  |
//! | enum with struct variants    | object with a `"kind"` tag   | `Shape::Union`   |
//!
//! A missing optional field reads as null and a missing list as empty.
//!
//! Only `aes-ir` uses this macro: the expansion names `crate::schema`.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as Ts;
use quote::quote;
use syn::{
    Attribute, Data, DeriveInput, Error, Expr, ExprLit, Fields, GenericArgument, Lit, Meta, PathArguments, Type,
    parse_macro_input, parse_quote, punctuated::Punctuated, token::Comma,
};

/// The JSON key naming a Union's variant; the schema carries it to the prelude.
const TAG: &str = "kind";

#[proc_macro_attribute]
pub fn dsl(attr: TokenStream, item: TokenStream) -> TokenStream {
    if !attr.is_empty() {
        return Error::new(proc_macro2::Span::call_site(), "#[dsl] takes no arguments").into_compile_error().into();
    }
    let mut input = parse_macro_input!(item as DeriveInput);
    expand(&mut input).unwrap_or_else(Error::into_compile_error).into()
}

fn expand(input: &mut DeriveInput) -> syn::Result<Ts> {
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(&input.generics, "#[dsl] types cannot be generic"));
    }
    let name = input.ident.to_string();
    let doc = docs(&input.attrs);
    let span = input.ident.clone();
    let (serde, shape) = match &mut input.data {
        Data::Struct(s) => match &mut s.fields {
            Fields::Named(f) => {
                let fs = fields(&mut f.named)?;
                (quote!(#[serde(deny_unknown_fields)]), quote!(crate::schema::Shape::Record(&[#(#fs),*])))
            }
            Fields::Unnamed(f) if f.unnamed.len() == 1 => {
                let t = ty(&f.unnamed[0].ty)?;
                (quote!(#[serde(transparent)]), quote!(crate::schema::Shape::Newtype(#t)))
            }
            _ => return Err(Error::new_spanned(span, "#[dsl] structs need named fields or one tuple field")),
        },
        Data::Enum(e) => {
            let all_unit = e.variants.iter().all(|v| matches!(v.fields, Fields::Unit));
            let mut vs = vec![];
            for v in e.variants.iter_mut() {
                let vname = v.ident.to_string();
                let tag = snake(&vname);
                let vdoc = docs(&v.attrs);
                let fs = match &mut v.fields {
                    Fields::Named(f) => fields(&mut f.named)?,
                    Fields::Unit => vec![],
                    Fields::Unnamed(_) => {
                        return Err(Error::new_spanned(&v.ident, "#[dsl] variants must be unit or struct-like"));
                    }
                };
                v.attrs.push(parse_quote!(#[serde(rename = #tag)]));
                vs.push(quote!(crate::schema::Variant { name: #vname, tag: #tag, doc: #vdoc, fields: &[#(#fs),*] }));
            }
            if all_unit {
                (quote!(), quote!(crate::schema::Shape::Choice(&[#(#vs),*])))
            } else {
                (
                    quote!(#[serde(tag = #TAG, deny_unknown_fields)]),
                    quote!(crate::schema::Shape::Union { tag: #TAG, variants: &[#(#vs),*] }),
                )
            }
        }
        Data::Union(_) => return Err(Error::new_spanned(span, "#[dsl] does not support unions")),
    };
    let ident = &input.ident;
    Ok(quote! {
        #[derive(::serde::Serialize, ::serde::Deserialize)]
        #serde
        #input
        impl crate::schema::Dsl for #ident {
            fn def() -> &'static crate::schema::TypeDef {
                static DEF: crate::schema::TypeDef =
                    crate::schema::TypeDef { name: #name, doc: #doc, shape: #shape };
                &DEF
            }
        }
    })
}

fn fields(named: &mut Punctuated<syn::Field, Comma>) -> syn::Result<Vec<Ts>> {
    named
        .iter_mut()
        .map(|f| {
            let name = f.ident.as_ref().expect("named field").to_string();
            let (t, doc) = (ty(&f.ty)?, docs(&f.attrs));
            // A missing `Option` reads as None without being told to.
            if matches!(&f.ty, Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "Vec")) {
                f.attrs.push(parse_quote!(#[serde(default)]));
            }
            Ok(quote!(crate::schema::Field { name: #name, ty: #t, doc: #doc }))
        })
        .collect()
}

fn ty(t: &Type) -> syn::Result<Ts> {
    let bad = || Error::new_spanned(t, "type has no #[dsl] mapping");
    match t {
        Type::Array(a) => {
            let Expr::Lit(ExprLit { lit: Lit::Int(n), .. }) = &a.len else { return Err(bad()) };
            let (inner, n) = (ty(&a.elem)?, n.base10_parse::<usize>()?);
            Ok(quote!(crate::schema::Ty::Array(&#inner, #n)))
        }
        Type::Path(p) if p.qself.is_none() => {
            let seg = p.path.segments.last().ok_or_else(bad)?;
            let arg = || match &seg.arguments {
                PathArguments::AngleBracketed(a) => match a.args.first() {
                    Some(GenericArgument::Type(t)) => ty(t),
                    _ => Err(bad()),
                },
                _ => Err(bad()),
            };
            Ok(match seg.ident.to_string().as_str() {
                "f32" | "f64" => quote!(crate::schema::Ty::Float),
                "u8" | "u16" | "u32" | "u64" | "usize" | "i8" | "i16" | "i32" | "i64" | "isize" => {
                    quote!(crate::schema::Ty::Int)
                }
                "bool" => quote!(crate::schema::Ty::Bool),
                "String" => quote!(crate::schema::Ty::Str),
                "Option" => {
                    let a = arg()?;
                    quote!(crate::schema::Ty::Option(&#a))
                }
                "Vec" => {
                    let a = arg()?;
                    quote!(crate::schema::Ty::List(&#a))
                }
                "Box" => arg()?,
                _ if matches!(seg.arguments, PathArguments::None) => {
                    quote!(crate::schema::Ty::Named(<#p as crate::schema::Dsl>::def))
                }
                _ => return Err(bad()),
            })
        }
        _ => Err(bad()),
    }
}

fn docs(attrs: &[Attribute]) -> String {
    let lines: Vec<String> = attrs
        .iter()
        .filter_map(|a| match &a.meta {
            Meta::NameValue(nv) if nv.path.is_ident("doc") => match &nv.value {
                Expr::Lit(ExprLit { lit: Lit::Str(s), .. }) => Some(s.value()),
                _ => None,
            },
            _ => None,
        })
        .map(|l| l.strip_prefix(' ').unwrap_or(&l).trim_end().to_string())
        .collect();
    lines.join("\n").trim().to_string()
}

fn snake(s: &str) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}
