//! An early check of ADR 0009's subset: the rules that can be seen in the
//! syntax alone, without types. The full checker (types, ownership, and
//! everything rustc would refuse) comes with the language track; this is
//! staging step 1's "simple checker", run over game crates by their tests.
//!
//! Refused:
//! - named lifetimes (`'a`); `'static` and the elided `'_` are fine
//! - `unsafe` (blocks, functions, impls, traits) and `static mut`
//! - shared ownership and interior mutability: `Rc`, `Arc`, `Weak`,
//!   `RefCell`, `Cell`, `UnsafeCell`, `Mutex`, `RwLock`, and raw pointers
//! - references stored or returned: in struct, enum, and union fields, in a
//!   function's return type, in a `let`'s type, or as what a `let` binds
//!   (`let x = &y;`)
//!
//! Allowed: `&` and `&mut` parameters (read and inout), including closure
//! parameters and `for x in &items` loop bindings, which act as parameters
//! of the loop body; references in expressions passed straight to a call;
//! and `const`/`static` items (`const NAME: &str`), which aren't variables.
//!
//! Items under `#[cfg(test)]` are skipped: tests aren't game code.

use proc_macro2::Span;
use std::fmt;
use syn::visit::{self, Visit};
use syn::{Attribute, Expr, Fields, Local, Pat, ReturnType, Type};

/// One broken rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub line: usize,
    /// 1-based, in characters.
    pub column: usize,
    pub rule: Rule,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    Lifetime,
    Unsafe,
    StaticMut,
    SharedOwnership,
    RawPointer,
    StoredReference,
    ReturnedReference,
    LocalReference,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.column, self.message)
    }
}

/// Source that doesn't parse as Rust.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.column, self.message)
    }
}

/// Checks one source file. An empty list means it keeps to the rules this
/// check knows.
pub fn check(source: &str) -> Result<Vec<Violation>, ParseError> {
    let file = syn::parse_file(source).map_err(|e| {
        let at = e.span().start();
        ParseError { line: at.line, column: at.column + 1, message: e.to_string() }
    })?;
    let mut checker = Checker { found: Vec::new() };
    checker.visit_file(&file);
    checker.found.sort_by_key(|v| (v.line, v.column));
    Ok(checker.found)
}

const SHARED: &[&str] = &["Rc", "Arc", "Weak", "RefCell", "Cell", "UnsafeCell", "Mutex", "RwLock"];

struct Checker {
    found: Vec<Violation>,
}

impl Checker {
    fn report(&mut self, span: Span, rule: Rule, message: impl Into<String>) {
        let at = span.start();
        self.found.push(Violation { line: at.line, column: at.column + 1, rule, message: message.into() });
    }

    /// Reports the first reference type inside `ty`, if any.
    fn reference_in(&mut self, ty: &Type, rule: Rule, what: &str) {
        let mut finder = FindReference(None);
        finder.visit_type(ty);
        if let Some(span) = finder.0 {
            self.report(span, rule, format!("{what} holds a reference; use an owned value or a handle"));
        }
    }
}

fn is_test_only(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg") && a.parse_args::<syn::Meta>().is_ok_and(|m| m.path().is_ident("test"))
    })
}

impl<'ast> Visit<'ast> for Checker {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        let attrs = match item {
            syn::Item::Mod(m) => &m.attrs,
            syn::Item::Fn(f) => &f.attrs,
            syn::Item::Impl(i) => &i.attrs,
            syn::Item::Struct(s) => &s.attrs,
            syn::Item::Enum(e) => &e.attrs,
            syn::Item::Use(u) => &u.attrs,
            syn::Item::Const(c) => &c.attrs,
            _ => return visit::visit_item(self, item),
        };
        if !is_test_only(attrs) {
            visit::visit_item(self, item);
        }
    }

    fn visit_lifetime(&mut self, lifetime: &'ast syn::Lifetime) {
        let name = lifetime.ident.to_string();
        if name != "static" && name != "_" {
            self.report(
                lifetime.apostrophe,
                Rule::Lifetime,
                format!(
                    "lifetime '{name}: game code takes references only as parameters, so it never names one"
                ),
            );
        }
    }

    fn visit_signature(&mut self, sig: &'ast syn::Signature) {
        if let Some(u) = &sig.unsafety {
            self.report(u.span, Rule::Unsafe, "`unsafe fn` isn't allowed in game code");
        }
        if let ReturnType::Type(_, ty) = &sig.output {
            self.reference_in(ty, Rule::ReturnedReference, "the return type");
        }
        visit::visit_signature(self, sig);
    }

    fn visit_expr_unsafe(&mut self, e: &'ast syn::ExprUnsafe) {
        self.report(e.unsafe_token.span, Rule::Unsafe, "`unsafe` blocks aren't allowed in game code");
        visit::visit_expr_unsafe(self, e);
    }

    fn visit_item_impl(&mut self, i: &'ast syn::ItemImpl) {
        if let Some(u) = &i.unsafety {
            self.report(u.span, Rule::Unsafe, "`unsafe impl` isn't allowed in game code");
        }
        visit::visit_item_impl(self, i);
    }

    fn visit_item_trait(&mut self, t: &'ast syn::ItemTrait) {
        if let Some(u) = &t.unsafety {
            self.report(u.span, Rule::Unsafe, "`unsafe trait` isn't allowed in game code");
        }
        visit::visit_item_trait(self, t);
    }

    fn visit_item_static(&mut self, s: &'ast syn::ItemStatic) {
        if let syn::StaticMutability::Mut(m) = &s.mutability {
            self.report(
                m.span,
                Rule::StaticMut,
                "`static mut` is shared mutable state; keep it in the game's value",
            );
        }
        // A static's own type may hold `'static` references: it's not a variable.
        visit::visit_expr(self, &s.expr);
    }

    fn visit_item_const(&mut self, c: &'ast syn::ItemConst) {
        // `const NAME: &str` is fine; check only what it's built from.
        visit::visit_expr(self, &c.expr);
    }

    fn visit_path_segment(&mut self, segment: &'ast syn::PathSegment) {
        let name = segment.ident.to_string();
        if SHARED.contains(&name.as_str()) {
            self.report(
                segment.ident.span(),
                Rule::SharedOwnership,
                format!("`{name}` shares or hides mutation; reach shared things through a handle"),
            );
        }
        visit::visit_path_segment(self, segment);
    }

    fn visit_use_name(&mut self, u: &'ast syn::UseName) {
        let name = u.ident.to_string();
        if SHARED.contains(&name.as_str()) {
            self.report(
                u.ident.span(),
                Rule::SharedOwnership,
                format!("`{name}` isn't allowed in game code"),
            );
        }
    }

    fn visit_type_ptr(&mut self, p: &'ast syn::TypePtr) {
        self.report(p.star_token.span, Rule::RawPointer, "raw pointers aren't allowed in game code");
        visit::visit_type_ptr(self, p);
    }

    fn visit_fields(&mut self, fields: &'ast Fields) {
        for field in fields {
            self.reference_in(&field.ty, Rule::StoredReference, "a field");
        }
        visit::visit_fields(self, fields);
    }

    fn visit_local(&mut self, local: &'ast Local) {
        if let Pat::Type(t) = &local.pat {
            self.reference_in(&t.ty, Rule::LocalReference, "a `let`'s type");
        }
        if let Some(init) = &local.init
            && let Expr::Reference(r) = &*init.expr
        {
            self.report(
                r.and_token.span,
                Rule::LocalReference,
                "a `let` keeps a reference; pass it straight to a call, or clone the value",
            );
        }
        visit::visit_local(self, local);
    }
}

/// Finds the first reference type (`&T`, `&mut T`) inside a type.
struct FindReference(Option<Span>);

impl<'ast> Visit<'ast> for FindReference {
    fn visit_type_reference(&mut self, r: &'ast syn::TypeReference) {
        if self.0.is_none() {
            self.0 = Some(r.and_token.span);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(source: &str) -> Vec<Rule> {
        check(source).unwrap().into_iter().map(|v| v.rule).collect()
    }

    #[test]
    fn plain_value_code_passes() {
        let source = r#"
            use backstage_core::{Cx, Game, Handle};
            const NAME: &str = "ball";
            static SPEEDS: [f32; 2] = [1.0, 2.0];
            #[derive(Clone)]
            struct Ball { at: (f32, f32), handle: Option<Handle>, trail: Vec<(f32, f32)> }
            impl Game for Ball {
                fn tick(&mut self, cx: &mut Cx) {
                    let found = cx.find(&format!("{NAME}"));
                    for point in &self.trail { let _ = point.0 + SPEEDS[0]; }
                    self.trail.retain(|p: &(f32, f32)| p.0 > 0.0);
                    if let Some(&h) = found.as_ref() { self.handle = Some(h); }
                }
            }
            fn total(items: &[f32], out: &mut f32) -> f32 { *out = items.iter().sum(); *out }
            fn shown(f: &mut std::fmt::Formatter<'_>) {}
        "#;
        assert_eq!(check(source).unwrap(), vec![]);
    }

    #[test]
    fn each_rule_has_its_case() {
        let cases: &[(&str, Rule)] = &[
            ("struct S<'a> { x: u8, _p: std::marker::PhantomData<&'a u8> }", Rule::Lifetime),
            ("fn f() { unsafe { } }", Rule::Unsafe),
            ("unsafe fn f() {}", Rule::Unsafe),
            ("struct S; unsafe impl Send for S {}", Rule::Unsafe),
            ("unsafe trait T {}", Rule::Unsafe),
            ("static mut N: u32 = 0;", Rule::StaticMut),
            ("fn f() { let n = std::rc::Rc::new(1); }", Rule::SharedOwnership),
            ("use std::cell::RefCell;", Rule::SharedOwnership),
            ("struct S { n: std::sync::Arc<u8> }", Rule::SharedOwnership),
            ("struct S { n: std::cell::Cell<u8> }", Rule::SharedOwnership),
            ("fn f(p: *const u8) {}", Rule::RawPointer),
            ("struct S { name: &'static str }", Rule::StoredReference),
            ("enum E { A(Vec<&'static str>) }", Rule::StoredReference),
            ("fn f(v: &Vec<u8>) -> &u8 { &v[0] }", Rule::ReturnedReference),
            ("fn f(v: &[u8]) -> Option<&u8> { v.first() }", Rule::ReturnedReference),
            ("fn f(v: Vec<u8>) { let x = &v; }", Rule::LocalReference),
            ("fn f(mut v: Vec<u8>) { let x = &mut v; }", Rule::LocalReference),
            ("fn f(v: Vec<u8>) { let x: &[u8] = v.as_slice(); }", Rule::LocalReference),
        ];
        for (source, rule) in cases {
            assert!(rules(source).contains(rule), "{source}: {:?}", rules(source));
        }
    }

    #[test]
    fn near_misses_pass() {
        for source in [
            "struct S { name: String, cell_count: u32 }", // an ident containing "cell"
            "fn f(v: &Vec<u8>) -> u8 { v[0] }",           // a reference parameter
            "fn f(v: Vec<u8>) -> usize { let n = v.len(); n }", // an owned local
            "fn f(v: &[u8]) { let n = *v.first().unwrap(); }", // a copy out of a reference
            "const GREETING: &'static str = \"hi\";",     // 'static in a const
            "fn f(v: &mut Vec<u8>) { for x in v.iter_mut() { *x += 1; } }",
        ] {
            assert_eq!(check(source).unwrap(), vec![], "{source}");
        }
    }

    #[test]
    fn test_only_items_are_skipped() {
        let source = "#[cfg(test)] mod tests { fn name(s: &String) -> &str { s } }";
        assert_eq!(check(source).unwrap(), vec![]);
    }

    #[test]
    fn violations_say_where() {
        let found = check("fn ok() {}\nfn f(v: Vec<u8>) {\n    let x = &v;\n}\n").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].column, found[0].rule), (3, 13, Rule::LocalReference));
        assert!(found[0].to_string().starts_with("3:13: a `let` keeps a reference"));
    }

    #[test]
    fn unparsable_source_is_an_error() {
        let e = check("fn (").unwrap_err();
        assert_eq!(e.line, 1);
    }
}
