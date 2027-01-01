//! Index public source declarations for the offline CLI.
// Cargo enables both serde_json entries when the importer is selected.
// Only the CLI build needs the JSON index in its build script.
#[cfg(all(feature = "import", not(feature = "cli")))]
use serde_json as _;

#[cfg(feature = "cli")]
mod catalog {
    use quote::ToTokens;
    use serde_json::{Value, json};
    use std::{
        collections::{BTreeMap, BTreeSet},
        env, fs,
        path::{Path, PathBuf},
    };
    use syn::{Attribute, Expr, ImplItem, Item, Lit, Meta, Type, UseTree, Visibility};
    fn docs(attrs: &[Attribute]) -> String {
        attrs
            .iter()
            .filter_map(|a| {
                if a.path().is_ident("doc")
                    && let Meta::NameValue(n) = &a.meta
                    && let Expr::Lit(l) = &n.value
                    && let Lit::Str(s) = &l.lit
                {
                    Some(s.value().trim().to_string())
                } else {
                    None
                }
            })
            .take_while(|s| !s.is_empty() && !s.starts_with("```"))
            .collect::<Vec<_>>()
            .join(" ")
    }
    fn signature(t: impl ToTokens) -> String {
        let mut s = t.to_token_stream().to_string();
        for (a, b) in [
            (" :: ", "::"),
            (" (", "("),
            (" ,", ","),
            (" : ", ": "),
            ("& ", "&"),
            (" < ", "<"),
            (" >", ">"),
            ("' ", "'"),
        ] {
            s = s.replace(a, b);
        }
        s
    }
    fn public(v: &Visibility) -> bool {
        matches!(v, Visibility::Public(_))
    }
    fn exports(tree: &UseTree, prefix: &str, names: &mut Vec<String>) {
        match tree {
            UseTree::Group(g) => {
                for t in &g.items {
                    exports(t, prefix, names);
                }
            }
            UseTree::Path(p) if p.ident == "self" => exports(&p.tree, prefix, names),
            UseTree::Path(p) => exports(&p.tree, &format!("{prefix}{}::", p.ident), names),
            UseTree::Name(n) => names.push(format!("{prefix}{}", n.ident)),
            _ => {}
        }
    }
    type Index = BTreeMap<String, Value>;
    #[derive(Default)]
    struct Api {
        entries: Index,
        exposed: BTreeSet<String>,
        methods: Vec<(String, String, Value)>,
        aliases: Vec<(String, String)>,
    }
    fn source(path: &Path) -> String {
        path.to_string_lossy().replace('\\', "/")
    }
    impl Api {
        fn visit(&mut self, file: &Path, module: &str, visible: bool) {
            let text =
                fs::read_to_string(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            let parsed =
                syn::parse_file(&text).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            let folder = match file.file_stem().and_then(|s| s.to_str()) {
                Some("lib" | "mod") => file.parent().unwrap().to_path_buf(),
                _ => file.with_extension(""),
            };
            let source = source(file);
            if visible {
                self.exposed.insert(module.into());
                self.entries.insert(
                    module.into(),
                    json!({"kind":"module","source":source,"summary":docs(&parsed.attrs)}),
                );
            }
            for item in parsed.items {
                let (ident, kind, summary, sig, members) = match item {
                    Item::Mod(m) => {
                        if m.content.is_some() || m.ident == "tests" || m.ident == "browser" {
                            continue;
                        }
                        let name = m.ident.to_string();
                        let path = folder.join(&name).with_extension("rs");
                        let path = if path.exists() {
                            path
                        } else {
                            folder.join(&name).join("mod.rs")
                        };
                        if path.exists() {
                            self.visit(
                                &path,
                                &format!("{module}::{name}"),
                                visible && public(&m.vis),
                            );
                        }
                        continue;
                    }
                    Item::Use(u) if public(&u.vis) => {
                        let mut names = vec![];
                        exports(&u.tree, "", &mut names);
                        for name in names {
                            let leaf = name.rsplit("::").next().unwrap();
                            self.aliases
                                .push((format!("{module}::{name}"), format!("{module}::{leaf}")));
                        }
                        continue;
                    }
                    Item::Impl(i) if i.trait_.is_none() => {
                        let Type::Path(path) = &*i.self_ty else {
                            continue;
                        };
                        let Some(owner) = path.path.segments.last() else {
                            continue;
                        };
                        for entry in i.items {
                            if let ImplItem::Fn(f) = entry
                                && public(&f.vis)
                            {
                                self.methods.push((format!("{module}::{}",owner.ident), f.sig.ident.to_string(),
                        json!({"kind":"method","signature":signature(&f.sig),"source":source,"summary":docs(&f.attrs)})));
                            }
                        }
                        continue;
                    }
                    Item::Struct(s) if public(&s.vis) => (
                        s.ident,
                        "struct",
                        docs(&s.attrs),
                        String::new(),
                        s.fields
                            .iter()
                            .filter(|f| public(&f.vis))
                            .filter_map(|f| {
                                f.ident
                                    .as_ref()
                                    .map(|id| format!("{id}: {}", signature(&f.ty)))
                            })
                            .collect::<Vec<_>>(),
                    ),
                    Item::Enum(e) if public(&e.vis) => (
                        e.ident,
                        "enum",
                        docs(&e.attrs),
                        String::new(),
                        e.variants.iter().map(|v| v.ident.to_string()).collect(),
                    ),
                    Item::Fn(f) if public(&f.vis) => (
                        f.sig.ident.clone(),
                        "function",
                        docs(&f.attrs),
                        signature(&f.sig),
                        vec![],
                    ),
                    Item::Trait(t) if public(&t.vis) => (
                        t.ident,
                        "trait",
                        docs(&t.attrs),
                        String::new(),
                        t.items
                            .iter()
                            .filter_map(|i| match i {
                                syn::TraitItem::Fn(f) => Some(signature(&f.sig)),
                                _ => None,
                            })
                            .collect(),
                    ),
                    Item::Type(t) if public(&t.vis) => {
                        (t.ident, "type", docs(&t.attrs), signature(t.ty), vec![])
                    }
                    Item::Const(c) if public(&c.vis) => {
                        (c.ident, "constant", docs(&c.attrs), signature(c.ty), vec![])
                    }
                    _ => continue,
                };
                self.entries.insert(format!("{module}::{ident}"),json!({"kind":kind,"source":source,"summary":summary,"signature":sig,"members":members}));
            }
        }
        fn finish(self) -> Index {
            let mut index = Index::new();
            let mut paths = BTreeMap::new();
            let mut by_type: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for (name, item) in &self.entries {
                let mut accessible = BTreeSet::from([name.clone()]);
                for (from, to) in &self.aliases {
                    if accessible.contains(from) {
                        accessible.insert(to.clone());
                    }
                }
                accessible.retain(|n| {
                    n.rsplit_once("::")
                        .is_none_or(|(m, _)| self.exposed.contains(m))
                });
                let Some(key) = accessible.iter().min_by_key(|s| s.len()).cloned() else {
                    continue;
                };
                accessible.remove(&key);
                let mut entry = item.clone();
                entry["aliases"] = json!(accessible);
                index.insert(key.clone(), entry);
                paths.insert(name.as_str(), key);
                by_type
                    .entry(name.rsplit("::").next().unwrap())
                    .or_default()
                    .push(name);
            }
            for (owner, method, item) in self.methods {
                // An inherent impl may live in a child module, e.g. trace/passes.
                let key = paths.get(owner.as_str()).or_else(|| {
                    let (m, t) = owner.rsplit_once("::")?;
                    let candidates = by_type.get(t)?;
                    let found = candidates.iter().max_by_key(|c| {
                        c.split("::")
                            .zip(m.split("::"))
                            .take_while(|(a, b)| a == b)
                            .count()
                    })?;
                    paths.get(*found)
                });
                if let Some(key) = key {
                    index.insert(format!("{key}::{method}"), item);
                }
            }
            index
        }
    }

    fn add_examples(index: &mut Index) {
        let mut sites: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
        for path in fs::read_dir("examples")
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "rs"))
        {
            let name = path.file_stem().unwrap().to_string_lossy();
            let text = fs::read_to_string(&path).unwrap();
            let source = source(&path);
            let summary = text
                .lines()
                .take_while(|l| l.starts_with("//!"))
                .map(|l| l[3..].trim())
                .collect::<Vec<_>>()
                .join(" ");
            index.insert(
                format!("example::{name}"),
                json!({"kind":"example","source":source,"summary":summary,
            "command": format!("cargo run --release --all-features --example {name}")}),
            );
            for (i, line) in text.lines().enumerate() {
                let line = line.trim();
                if line.starts_with("//") || line.starts_with("use ") || line.len() > 180 {
                    continue;
                }
                for token in line
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .filter(|s| s.len() > 3)
                {
                    sites
                        .entry(token.into())
                        .or_default()
                        .entry(source.clone())
                        .or_insert_with(|| json!({"source":source,"line":i+1,"code":line}));
                }
            }
        }
        for (name, item) in index {
            let leaf = name.rsplit("::").next().unwrap();
            if let Some(hits) = sites.get(leaf) {
                let sites = hits
                    .values()
                    .filter(|hit| {
                        item["kind"] != "method"
                            || hit["code"].as_str().unwrap().contains(&format!("{leaf}("))
                    })
                    .take(3)
                    .collect::<Vec<_>>();
                if !sites.is_empty() {
                    item["examples"] = json!(sites);
                }
            }
        }
    }
    pub fn generate() {
        println!("cargo:rerun-if-changed=src");
        println!("cargo:rerun-if-changed=examples");
        println!("cargo:rerun-if-changed=docs");
        let mut api = Api::default();
        api.visit(Path::new("src/lib.rs"), "ironshot", true);
        let mut index = api.finish();
        add_examples(&mut index);
        for file in fs::read_dir("docs").unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_none_or(|e| e != "md") {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap();
            let summary = text.lines().next().unwrap_or("").trim_start_matches("# ");
            let commands = text
                .lines()
                .filter(|s| {
                    s.starts_with("ironshot ")
                        || s.starts_with("cargo run ")
                        || s.starts_with(".\\ironshot.exe ")
                })
                .collect::<Vec<_>>();
            let name = path.file_stem().unwrap().to_string_lossy();
            index.insert(format!("guide::{name}"), json!({"kind":"guide","source":source(&path),"summary":summary,"commands":commands}));
        }
        let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("catalog.json");
        fs::write(out, serde_json::to_vec(&index).unwrap()).unwrap();
    }
}
fn main() {
    #[cfg(feature = "cli")]
    catalog::generate();
    #[cfg(not(feature = "cli"))]
    println!("cargo:rerun-if-changed=build.rs");
}
