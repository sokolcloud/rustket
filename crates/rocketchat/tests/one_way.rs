//! Every address is reached the way `rocketchat::proxy` says: a scan of the sources of the apps'
//! crates for whatever opens a connection past it. The push gateway stands alone and goes
//! direct by itself.
//!
//! Not seen: a connection opened by another crate that is named in none of these words.
#![allow(clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use syn::visit::Visit;

const CRATES: &[&str] = &[
    "meteor-ddp",
    "rocketchat",
    "rustket-core",
    "rustket",
    "rustket-ffi",
    "rustket-ui",
];

/// What sends, or makes what sends, and the files that may name it.
const MAY: &[(&str, &[&str])] = &[
    // The sending client itself.
    (
        "reqwest::Client",
        &["rocketchat/src/proxy/client.rs", "rocketchat/src/tls.rs"],
    ),
    (
        "reqwest::RequestBuilder",
        &["rocketchat/src/proxy/client.rs"],
    ),
    // Settings of a client that `proxy::Client::build` makes.
    (
        "reqwest::ClientBuilder",
        &[
            "rocketchat/src/proxy/client.rs",
            "rocketchat/src/rest/destination.rs",
            "rocketchat/src/tls.rs",
        ],
    ),
    // To an address of the entry `Direct`, and to a proxy.
    (
        "TcpStream::connect",
        &["meteor-ddp/src/driver.rs", "meteor-ddp/src/tunnel.rs"],
    ),
];
const NEVER: &[&str] = &[
    "reqwest::get",
    "reqwest::blocking",
    "reqwest::Request",
    // What such a name brings in stands nowhere.
    "reqwest::*",
    "tokio_tungstenite::*",
    "tokio_tungstenite::connect_async",
];

/// The paths of a file, and what its imports call others.
#[derive(Default)]
struct Named {
    paths: BTreeSet<Vec<String>>,
    /// By the short name, wherever in the file it holds.
    short: BTreeMap<String, BTreeSet<Vec<String>>>,
}

impl Named {
    fn import(&mut self, path: &[String], name: String) {
        self.paths.insert(path.to_vec());
        if path != [name.as_str()] {
            self.short.entry(name).or_default().insert(path.to_vec());
        }
    }

    /// Two names in a row of every path, also of what its first name stands for.
    fn pairs(mut self) -> BTreeSet<String> {
        let mut pairs = BTreeSet::new();
        let mut open: Vec<_> = self.paths.iter().cloned().collect();
        while let Some(path) = open.pop() {
            pairs.extend(path.windows(2).map(|pair| pair.join("::")));
            for long in self.short.get(&path[0]).into_iter().flatten() {
                let whole: Vec<_> = long.iter().chain(&path[1..]).cloned().collect();
                // `use a::b as a` leads back to itself.
                if whole.len() < 20 && self.paths.insert(whole.clone()) {
                    open.push(whole);
                }
            }
        }
        pairs
    }

    fn tree(&mut self, tree: &syn::UseTree, path: &mut Vec<String>) {
        let (last, name) = match tree {
            syn::UseTree::Path(p) => {
                path.push(p.ident.to_string());
                self.tree(&p.tree, path);
                path.pop();
                return;
            }
            syn::UseTree::Group(g) => {
                return g.items.iter().for_each(|t| self.tree(t, path));
            }
            syn::UseTree::Name(n) => (n.ident.to_string(), None),
            syn::UseTree::Rename(r) => (r.ident.to_string(), Some(r.rename.to_string())),
            syn::UseTree::Glob(_) => ("*".into(), None),
        };
        // `a::{self}` is `a`.
        let whole: Vec<_> = path
            .iter()
            .chain(Some(&last).filter(|l| *l != "self" || path.is_empty()))
            .cloned()
            .collect();
        let name = name.unwrap_or_else(|| whole[whole.len() - 1].clone());
        self.import(&whole, name);
    }
}

fn of_tests(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg")
            && matches!(&a.meta, syn::Meta::List(l) if l.tokens.to_string().starts_with("test"))
    })
}

impl<'ast> Visit<'ast> for Named {
    fn visit_item_mod(&mut self, i: &'ast syn::ItemMod) {
        if !of_tests(&i.attrs) {
            syn::visit::visit_item_mod(self, i);
        }
    }

    fn visit_item_fn(&mut self, i: &'ast syn::ItemFn) {
        if !of_tests(&i.attrs) {
            syn::visit::visit_item_fn(self, i);
        }
    }

    fn visit_item_use(&mut self, i: &'ast syn::ItemUse) {
        self.tree(&i.tree, &mut Vec::new());
    }

    fn visit_item_extern_crate(&mut self, i: &'ast syn::ItemExternCrate) {
        if let Some((_, name)) = &i.rename {
            self.import(&[i.ident.to_string()], name.to_string());
        }
    }

    fn visit_path(&mut self, p: &'ast syn::Path) {
        let path = p.segments.iter().map(|s| s.ident.to_string()).collect();
        self.paths.insert(path);
        syn::visit::visit_path(self, p);
    }
}

fn named(source: &str) -> BTreeSet<String> {
    let mut named = Named::default();
    named.visit_file(&syn::parse_file(source).unwrap());
    named.pairs()
}

fn files(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        if stem.starts_with("tests") || stem.ends_with("_tests") {
            continue;
        }
        if path.is_dir() {
            files(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn nothing_connects_past_the_proxys_rules() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut found = Vec::new();
    for name in CRATES {
        files(&crates.join(name).join("src"), &mut found);
    }
    let mut seen = BTreeSet::new();
    for path in found {
        let file = path.strip_prefix(crates).unwrap().to_string_lossy();
        let file = file.replace('\\', "/");
        let names = named(&std::fs::read_to_string(&path).unwrap());
        for never in NEVER {
            assert!(!names.contains(*never), "{file}: {never}");
        }
        for (what, may) in MAY {
            if names.contains(*what) {
                assert!(
                    may.contains(&&*file),
                    "{file} names {what}: a request goes out through `rocketchat::proxy::Client`"
                );
                seen.insert((*what, file.clone()));
            }
        }
    }
    let listed: usize = MAY.iter().map(|(_, may)| may.len()).sum();
    assert_eq!(seen.len(), listed, "a file no longer names it: {seen:?}");
}

#[test]
fn the_scan_sees_each_way_of_naming() {
    for source in [
        "use reqwest::Client;",
        "use reqwest::{header, Client as Http};",
        "fn f() { reqwest::Client::new(); }",
        "fn f(c: &reqwest::Client) {}",
        "mod a { struct S { c: Option<reqwest::Client> } }",
        "use reqwest as r; fn f() { r::Client::new(); }",
        "use reqwest::{self as r}; fn f(c: r::Client) {}",
        "use ::reqwest as r; use r::Client;",
        "extern crate reqwest as r; fn f() { r::Client::new(); }",
        "use reqwest as a; use a as b; use b::{Client as C};",
    ] {
        assert!(named(source).contains("reqwest::Client"), "{source}");
    }
    for source in [
        "fn f() { tokio::net::TcpStream::connect(a); }",
        "use tokio::net::{self as n}; fn f() { n::TcpStream::connect(a); }",
        "use tokio::net::{self as n}; use n::TcpStream as T; fn f() { T::connect(a); }",
        "use tokio::net::TcpStream as T; fn f() { T::connect(a); }",
    ] {
        assert!(named(source).contains("TcpStream::connect"), "{source}");
    }
    for source in [
        "use reqwest::*;",
        "use reqwest::{header, *};",
        "use reqwest as r; use r::*;",
    ] {
        assert!(named(source).contains("reqwest::*"), "{source}");
    }
    let round = "use a::b as a; fn f() { a::c(); }";
    assert!(named(round).contains("b::c"));
    let tests = "#[cfg(test)] mod tests { use reqwest::Client; }";
    assert!(!named(tests).contains("reqwest::Client"));
}
