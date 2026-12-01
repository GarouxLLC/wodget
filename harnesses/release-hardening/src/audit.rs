//! Structured source audit complements Verus --no-cheating. It is not a proof
//! of Verus, rustc, macros or vstd; their exact identities remain trusted.
use std::collections::BTreeSet;
use verus_syn::{
    parse::{Parse, ParseStream, Parser},
    punctuated::Punctuated,
    visit::{self, Visit},
    Expr, Item, Pat, Token,
};

struct MatchesArgs {
    value: Expr,
    pattern: Pat,
    guard: Option<Expr>,
}
impl Parse for MatchesArgs {
    fn parse(input: ParseStream<'_>) -> verus_syn::Result<Self> {
        let value = input.parse()?;
        input.parse::<Token![,]>()?;
        let pattern = Pat::parse_multi_with_leading_vert(input)?;
        let guard = if input.peek(Token![if]) {
            input.parse::<Token![if]>()?;
            Some(input.parse()?)
        } else {
            None
        };
        if input.peek(Token![,]) {
            input.parse::<Token![,]>()?;
        }
        Ok(Self {
            value,
            pattern,
            guard,
        })
    }
}

#[derive(Default)]
pub struct Audit {
    pub functions: BTreeSet<String>,
    errors: Vec<String>,
    in_verus: bool,
    block_depth: usize,
}

impl Audit {
    pub fn source(&mut self, source: &str) -> Result<(), String> {
        let file = verus_syn::parse_file(source).map_err(|e| e.to_string())?;
        self.visit_file(&file);
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(self.errors.join("; "))
        }
    }
    fn deny(&mut self, reason: &str) {
        self.errors.push(reason.to_owned());
    }
}

impl<'ast> Visit<'ast> for Audit {
    fn visit_item(&mut self, item: &'ast Item) {
        if self.block_depth != 0 {
            self.deny("nested item can change executable erasure or trait selection");
            return;
        }
        match item {
            Item::ForeignMod(_) | Item::ExternCrate(_) => {
                self.deny("foreign/external declarations are not admitted")
            }
            Item::Trait(_) => {
                self.deny("project-defined trait authority needs a separate trust review")
            }
            _ => visit::visit_item(self, item),
        }
    }
    fn visit_block(&mut self, block: &'ast verus_syn::Block) {
        self.block_depth += 1;
        visit::visit_block(self, block);
        self.block_depth -= 1;
    }
    fn visit_item_impl(&mut self, item: &'ast verus_syn::ItemImpl) {
        if item.unsafety.is_some()
            || !item.generics.params.is_empty()
            || item
                .trait_
                .as_ref()
                .is_some_and(|(_, path, _)| !path.is_ident("View"))
        {
            self.deny("unreviewed trait implementation or generic executable behavior");
        }
        visit::visit_item_impl(self, item);
    }
    fn visit_item_fn(&mut self, f: &'ast verus_syn::ItemFn) {
        if !self.in_verus {
            self.deny("function outside verified macro scope");
        }
        if f.semi_token.is_some() {
            self.deny("function declaration without checked body");
        }
        if f.sig.unsafety.is_some() || f.sig.abi.is_some() {
            self.deny("unsafe/foreign function");
        }
        self.functions.insert(f.sig.ident.to_string());
        visit::visit_item_fn(self, f);
    }
    fn visit_impl_item_fn(&mut self, f: &'ast verus_syn::ImplItemFn) {
        if !self.in_verus {
            self.deny("method outside verified macro scope");
        }
        if f.sig.unsafety.is_some() || f.sig.abi.is_some() {
            self.deny("unsafe/foreign method");
        }
        self.functions.insert(f.sig.ident.to_string());
        visit::visit_impl_item_fn(self, f);
    }
    fn visit_attribute(&mut self, attr: &'ast verus_syn::Attribute) {
        let path = attr
            .path()
            .segments
            .iter()
            .map(|s| s.ident.to_string())
            .collect::<Vec<_>>()
            .join("::");
        if !matches!(
            path.as_str(),
            "derive" | "allow" | "forbid" | "doc" | "trigger"
        ) {
            self.deny(&format!("unreviewed attribute {path}"));
        }
        if path == "derive" {
            if let Err(error) = attr.parse_nested_meta(|meta| {
                if meta.path.segments.len() != 1
                    || !matches!(
                        meta.path.segments[0].ident.to_string().as_str(),
                        "Structural" | "PartialEq" | "Eq" | "Clone" | "Copy" | "Debug"
                    )
                {
                    return Err(meta.error("unreviewed derive macro"));
                }
                Ok(())
            }) {
                self.deny(&error.to_string());
            }
        }
        visit::visit_attribute(self, attr);
    }
    fn visit_assume(&mut self, _: &'ast verus_syn::Assume) {
        self.deny("project assumption");
    }
    fn visit_assume_specification(&mut self, _: &'ast verus_syn::AssumeSpecification) {
        self.deny("project assumed specification");
    }
    fn visit_expr_call(&mut self, call: &'ast verus_syn::ExprCall) {
        if let verus_syn::Expr::Path(p) = &*call.func {
            if p.path.segments.iter().any(|s| {
                matches!(
                    s.ident.to_string().as_str(),
                    "assume" | "admit" | "axiom" | "assume_specification"
                )
            }) {
                self.deny("project trust escape call");
            }
        }
        visit::visit_expr_call(self, call);
    }
    fn visit_item_macro(&mut self, item: &'ast verus_syn::ItemMacro) {
        for attr in &item.attrs {
            self.visit_attribute(attr);
        }
        if item.ident.is_some() || !item.mac.path.is_ident("verus") {
            self.deny("unreviewed item macro");
            return;
        }
        match verus_syn::parse2::<verus_syn::File>(item.mac.tokens.clone()) {
            Ok(file) => {
                let previous = self.in_verus;
                self.in_verus = true;
                self.visit_file(&file);
                self.in_verus = previous;
            }
            Err(error) => self.deny(&format!("cannot audit Verus body: {error}")),
        }
    }
    fn visit_expr_macro(&mut self, item: &'ast verus_syn::ExprMacro) {
        for attr in &item.attrs {
            self.visit_attribute(attr);
        }
        if item.mac.path.is_ident("seq") {
            match Punctuated::<Expr, Token![,]>::parse_terminated.parse2(item.mac.tokens.clone()) {
                Ok(expressions) => {
                    for expr in &expressions {
                        self.visit_expr(expr);
                    }
                }
                Err(error) => self.deny(&format!("cannot audit seq arguments: {error}")),
            }
        } else if item.mac.path.is_ident("matches") {
            match verus_syn::parse2::<MatchesArgs>(item.mac.tokens.clone()) {
                Ok(arguments) => {
                    self.visit_expr(&arguments.value);
                    self.visit_pat(&arguments.pattern);
                    if let Some(guard) = &arguments.guard {
                        self.visit_expr(guard);
                    }
                }
                Err(error) => self.deny(&format!("cannot audit matches arguments: {error}")),
            }
        } else {
            self.deny("unreviewed expression macro");
        }
    }
    fn visit_macro(&mut self, _: &'ast verus_syn::Macro) {
        // All other macro positions (pattern, statement, type, etc.) reject.
        // The admitted item/expr implementations parse their payload explicitly.
        self.deny("unreviewed macro position");
    }
    fn visit_expr_unsafe(&mut self, _: &'ast verus_syn::ExprUnsafe) {
        self.deny("unsafe executable block");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trust_escapes_and_executable_feature_divergence_reject() {
        for source in [
            "verus! { proof fn bad() { assume(false); } }",
            "verus! { #[verifier::external_body] proof fn bad() {} }",
            "#[cfg(verus_keep_ghost)] fn divergent() {}",
            "include!(\"unchecked.rs\");",
            "extern \"C\" { fn unchecked(); }",
            "verus! { proof fn bodyless(); }",
            "fn silently_unverified() {}",
            "#[derive(Unchecked)] struct Hidden;",
            "verus! { pub fn divergent() -> (r: bool) ensures r, { matches!(cfg!(verus_keep_ghost), true) } }",
            "verus! { proof fn nested() { let x = seq![matches!(cfg!(verus_keep_ghost), true)]; } }",
            "#[cfg(verus_keep_ghost)] verus! { fn hidden() {} }",
            "verus! { fn pattern() { match true { hidden!() => () } } }",
            "verus! { proof fn hidden() { impl S { fn f() {} } } }",
            "verus! { impl Drop for S { fn drop(&mut self) {} } }",
        ] {
            assert!(Audit::default().source(source).is_err(), "{source}");
        }
    }
    #[test]
    fn allowed_macro_payloads_are_recursively_parsed() {
        assert!(Audit::default().source("verus! { fn a(x: bool) -> bool { matches!(x, true | false if matches!(x, true)) } }").is_ok());
        assert!(Audit::default()
            .source("verus! { proof fn a() { let a = seq![1, 2]; } }")
            .is_ok());
    }
    #[test]
    fn actual_bodies_and_nonsemantic_comments_are_distinguished() {
        let mut audit = Audit::default();
        audit.source("// assume(false) is not a call\nverus! { pub fn yes() -> (r: bool) ensures r, { true } }").unwrap();
        assert!(audit.functions.contains("yes"));
    }
}
