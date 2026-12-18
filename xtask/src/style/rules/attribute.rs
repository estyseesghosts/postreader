//! Shared helpers for the style rules.

use proc_macro2::TokenStream;
use proc_macro2::TokenTree;
use syn::Attribute;
use syn::Meta;
use syn::MetaList;

/// Returns the argument list of `attribute`, as in the `(...)` of
/// `#[allow(...)]`, or `None` for a bare path or a name-value pair.
pub fn attribute_arguments(attribute: &Attribute) -> Option<&MetaList> {
    match &attribute.meta {
        Meta::List(list) => Some(list),
        Meta::Path(_) | Meta::NameValue(_) => None,
    }
}

/// Whether the attribute's arguments contain a name-value entry with the
/// given key, such as `reason = "..."` inside `#[allow(...)]`.
pub fn has_name_value(attribute: &Attribute, key: &str) -> bool {
    let Some(list) = attribute_arguments(attribute) else {
        return false;
    };
    find_name_value(list.tokens.clone(), key)
}

/// Whether the attribute's arguments mention `ident`, as `#[cfg(test)]`
/// mentions `test`.
pub fn mentions_ident(attribute: &Attribute, ident: &str) -> bool {
    let Some(list) = attribute_arguments(attribute) else {
        return false;
    };
    list.tokens
        .clone()
        .into_iter()
        .any(|token| matches!(token, TokenTree::Ident(found) if found == ident))
}

/// Finds a name-value pair with the given key anywhere in `tokens`.
fn find_name_value(tokens: TokenStream, key: &str) -> bool {
    let mut tokens = tokens.into_iter().peekable();
    while let Some(token) = tokens.next() {
        let TokenTree::Ident(ident) = token else {
            continue;
        };
        if ident != key {
            continue;
        }
        if let Some(TokenTree::Punct(punct)) = tokens.peek() {
            if punct.as_char() == '=' {
                return true;
            }
        }
    }
    false
}
