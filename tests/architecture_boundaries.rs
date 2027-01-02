//! Guard the source-level boundaries that Rust visibility alone cannot express.
use std::{fs, path::Path};
use syn::{Attribute, ItemUse, Path as RustPath, UseTree, visit::Visit};

const INDEPENDENT_FEATURES: &[&str] = &[
    "ai",
    "annotations",
    "build",
    "canvas",
    "cards",
    "database",
    "files",
    "graph",
    "latex",
    "math",
    "model",
    "rag",
    "scholar",
    "storage",
    "tags",
    "translate",
];

#[derive(Default, Debug, PartialEq, Eq)]
struct Violations {
    workspace_dependency: bool,
    redirected_module: bool,
}

fn workspace_path(parts: &[&str]) -> bool {
    match parts {
        ["workspace", ..] => true,
        ["crate" | "super", rest @ ..] => {
            rest.iter().copied().find(|part| *part != "super") == Some("workspace")
        }
        _ => false,
    }
}

fn workspace_import(tree: &UseTree, prefix: &mut Vec<String>) -> bool {
    match tree {
        UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            let found = workspace_import(&path.tree, prefix);
            prefix.pop();
            found
        }
        UseTree::Group(group) => group
            .items
            .iter()
            .any(|item| workspace_import(item, prefix)),
        leaf => {
            let name = match leaf {
                UseTree::Name(name) => Some(name.ident.to_string()),
                UseTree::Rename(rename) => Some(rename.ident.to_string()),
                _ => None,
            };
            let parts: Vec<_> = prefix
                .iter()
                .map(String::as_str)
                .chain(name.as_deref())
                .collect();
            workspace_path(&parts)
        }
    }
}

impl<'ast> Visit<'ast> for Violations {
    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        self.workspace_dependency |= workspace_import(&item.tree, &mut Vec::new());
        syn::visit::visit_item_use(self, item);
    }

    fn visit_path(&mut self, path: &'ast RustPath) {
        let names: Vec<_> = path
            .segments
            .iter()
            .map(|part| part.ident.to_string())
            .collect();
        self.workspace_dependency |=
            workspace_path(&names.iter().map(String::as_str).collect::<Vec<_>>());
        syn::visit::visit_path(self, path);
    }

    fn visit_attribute(&mut self, attribute: &'ast Attribute) {
        self.redirected_module |= attribute.path().is_ident("path");
        if attribute.path().is_ident("cfg_attr") {
            if let syn::Meta::List(list) = &attribute.meta {
                self.redirected_module |= cfg_redirects_module(list);
            }
        }
        syn::visit::visit_attribute(self, attribute);
    }
}

fn cfg_redirects_module(list: &syn::MetaList) -> bool {
    use syn::{Meta, Token, punctuated::Punctuated};
    list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
        .is_ok_and(|items| items.iter().skip(1).any(|item| {
            item.path().is_ident("path")
                || matches!(item, Meta::List(list) if list.path.is_ident("cfg_attr") && cfg_redirects_module(list))
        }))
}

fn inspect(code: &str) -> syn::Result<Violations> {
    let mut violations = Violations::default();
    violations.visit_file(&syn::parse_file(code)?);
    Ok(violations)
}

fn check_directory(src: &Path, dir: &Path, errors: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            check_directory(src, &path, errors);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let relative = path.strip_prefix(src).unwrap();
            let owner = relative
                .components()
                .next()
                .unwrap()
                .as_os_str()
                .to_string_lossy();
            let owner = owner.strip_suffix(".rs").unwrap_or(&owner);
            let code = fs::read_to_string(&path).unwrap();
            let violations =
                inspect(&code).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            if violations.workspace_dependency && INDEPENDENT_FEATURES.contains(&owner) {
                errors.push(format!(
                    "{}: feature code must not depend on the Workspace coordinator",
                    relative.display()
                ));
            }
            if violations.redirected_module {
                errors.push(format!(
                    "{}: module ownership must match its filesystem path",
                    relative.display()
                ));
            }
        }
    }
}

#[test]
fn folio_source_preserves_module_ownership() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut errors = Vec::new();
    check_directory(&src, &src, &mut errors);
    errors.sort();
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn boundary_check_rejects_grouped_imports_and_conditional_module_redirection() {
    for code in [
        "use crate::{files, workspace::{self as window, Workspace}};",
        "use super::super::workspace as ui;",
        "fn leaked(_: Option<crate::workspace::Workspace>) {}",
    ] {
        assert!(inspect(code).unwrap().workspace_dependency, "{code}");
    }
    for code in [
        r#"#[path = "../database/tool.rs"] mod database;"#,
        r#"#[cfg_attr(windows, cfg_attr(test, path = "elsewhere.rs"))] mod tool;"#,
    ] {
        assert!(inspect(code).unwrap().redirected_module, "{code}");
    }
    assert_eq!(
        inspect(
            r#"
        use crate::{files, i18n::workspace::ERR_OUTSIDE_PROJECT};
        use crate::i18n::{self, workspace as text};
        const NOTE: &str = "crate::workspace and #[path = another.rs]";
        // use crate::workspace;
    "#
        )
        .unwrap(),
        Violations::default()
    );
}
