//! Syntax-aware ownership guards and controls that must defeat textual bypasses.
use super::*;
use i_slint_compiler::{
    diagnostics::BuildDiagnostics,
    parser::{self, SyntaxKind, SyntaxNode},
};
use syn::visit::Visit;

fn readable(value: &str) -> bool {
    let text: String = value
        .split(['{', '}'])
        .enumerate()
        .filter(|(index, _)| index % 2 == 0)
        .map(|(_, part)| part)
        .collect();
    // Native identifiers and filename components are technical, not interface words.
    let technical = [
        "C",
        "MacOS",
        "Contents",
        "app",
        "eml",
        "jsonl",
        "EMLAttachmentRemover",
        "NSObject",
        "WinitApplicationDelegate",
    ];
    !technical.contains(&text.as_str())
        && (text
            .split_whitespace()
            .filter(|word| word.chars().any(char::is_alphabetic))
            .count()
            > 1
            || (!text.is_empty() && text.chars().all(|c| c.is_alphabetic() || c == '…')))
}

#[derive(Default)]
struct RustWords(Vec<String>);
impl RustWords {
    fn metadata(&mut self, meta: &syn::Meta) {
        // Compiler conditions/documentation and actual lint reasons are not UI text.
        if ["cfg", "doc", "expect"]
            .iter()
            .any(|name| meta.path().is_ident(name))
        {
            return;
        }
        match meta {
            syn::Meta::List(list) if list.path.is_ident("cfg_attr") => {
                use syn::parse::Parser;
                let attributes =
                    syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
                        .parse2(list.tokens.clone())
                        .expect("valid cfg_attr metadata");
                for attribute in attributes.iter().skip(1) {
                    self.metadata(attribute);
                }
            }
            syn::Meta::List(list) => self.tokens(list.tokens.clone()),
            syn::Meta::NameValue(value) => self.visit_expr(&value.value),
            syn::Meta::Path(_) => {}
        }
    }
    fn tokens(&mut self, stream: proc_macro2::TokenStream) {
        for token in stream {
            match token {
                proc_macro2::TokenTree::Group(group) => self.tokens(group.stream()),
                proc_macro2::TokenTree::Literal(literal) => {
                    if let Ok(syn::Lit::Str(value)) = syn::parse_str(&literal.to_string()) {
                        self.visit_lit_str(&value);
                    }
                }
                _ => {}
            }
        }
    }
}
impl<'ast> Visit<'ast> for RustWords {
    fn visit_lit_str(&mut self, value: &'ast syn::LitStr) {
        if readable(&value.value()) {
            self.0.push(value.value());
        }
    }
    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        self.metadata(&attribute.meta);
    }
    fn visit_macro(&mut self, value: &'ast syn::Macro) {
        if !value.path.is_ident("cfg") {
            self.tokens(value.tokens.clone());
        }
    }
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.visit_expr(&call.receiver);
        for (index, argument) in call.args.iter().enumerate() {
            // org.freedesktop.FileManager1's method name is an external D-Bus ABI.
            let file_manager_method = index == 0
                && call.method == "call"
                && matches!(argument, syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(name), .. }) if name.value() == "ShowItems");
            if !file_manager_method {
                self.visit_expr(argument);
            }
        }
    }
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if !item.attrs.iter().any(|attr| {
            attr.path().is_ident("cfg")
                && attr
                    .parse_args::<syn::Path>()
                    .is_ok_and(|path| path.is_ident("test"))
        }) {
            syn::visit::visit_item_mod(self, item);
        }
    }
}
fn rust_words(source: &str) -> Vec<String> {
    let mut words = RustWords::default();
    words.visit_file(&syn::parse_file(source).expect("valid Rust source"));
    words.0
}
fn inspect_rust(directory: &Path) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if path.file_name().unwrap() != "tests" {
                inspect_rust(&path);
            }
        } else if path.extension().is_some_and(|ext| ext == "rs")
            && !["wording.rs", "tests.rs"].contains(&path.file_name().unwrap().to_str().unwrap())
        {
            let words = rust_words(&fs::read_to_string(&path).unwrap());
            assert!(
                words.is_empty(),
                "Readable Rust literal in {}: {words:?}",
                path.display()
            );
        }
    }
}
fn slint(source: &str) -> SyntaxNode {
    let mut diagnostics = BuildDiagnostics::default();
    let node = parser::parse(source.to_owned(), None, &mut diagnostics);
    assert!(
        !diagnostics.has_errors(),
        "invalid Slint fixture/source: {source}"
    );
    node
}
fn slint_words(node: &SyntaxNode) -> Vec<String> {
    node.node
        .descendants_with_tokens()
        .filter_map(|item| item.into_token())
        .filter(|token| {
            token.kind() == SyntaxKind::StringLiteral
                && token.text().chars().any(char::is_alphabetic)
                && !token.parent_ancestors().any(|parent| {
                    matches!(
                        parent.kind(),
                        SyntaxKind::ImportSpecifier
                            | SyntaxKind::ExportModule
                            | SyntaxKind::AtImageUrl
                            | SyntaxKind::AtKeys
                    )
                })
        })
        .map(|token| token.text().to_owned())
        .collect()
}
fn visual_literals(node: &SyntaxNode) -> Vec<String> {
    let mut found = Vec::new();
    for item in node
        .node
        .descendants_with_tokens()
        .filter_map(|item| item.into_token())
    {
        let colour = item.kind() == SyntaxKind::ColorLiteral
            || (item.kind() == SyntaxKind::Identifier
                && i_slint_compiler::lookup::named_colors().contains_key(item.text())
                && item.parent().is_some_and(|parent| {
                    parent.kind() == SyntaxKind::QualifiedName && parent.text() == item.text()
                }));
        let size = item.kind() == SyntaxKind::NumberLiteral
            && ((item.text().ends_with("px") && !matches!(item.text(), "0px" | "1px"))
                || item.parent_ancestors().any(|parent| {
                    parent.kind() == SyntaxKind::Binding
                        && parent.first_token().is_some_and(|name| {
                            matches!(name.text(), "font-size" | "border-radius")
                        })
                }));
        if colour || size {
            found.push(item.text().to_owned());
        }
    }
    found
}
fn references(node: &SyntaxNode) -> Vec<String> {
    node.descendants()
        .filter(|node| node.kind() == SyntaxKind::QualifiedName)
        .map(|node| {
            node.children_with_tokens()
                .filter_map(|item| item.into_token())
                .filter(|token| {
                    token.kind() != SyntaxKind::Whitespace && token.kind() != SyntaxKind::Comment
                })
                .map(|token| token.text().to_owned())
                .collect()
        })
        .collect()
}
fn unused_tokens(theme: &SyntaxNode, sources: &[SyntaxNode]) -> Vec<String> {
    let external: Vec<_> = sources.iter().flat_map(references).collect();
    let internal = references(theme);
    theme
        .descendants()
        .filter(|node| {
            node.kind() == SyntaxKind::PropertyDeclaration
                && node
                    .children_with_tokens()
                    .filter_map(|item| item.into_token())
                    .any(|token| token.text() == "out")
        })
        .map(|node| {
            node.child_node(SyntaxKind::DeclaredIdentifier)
                .unwrap()
                .text()
                .to_string()
        })
        .filter(|name| {
            !external
                .iter()
                .any(|reference| reference == &format!("Theme.{name}"))
                && !internal
                    .iter()
                    .any(|reference| reference == name || reference == &format!("root.{name}"))
        })
        .collect()
}
fn ui_sources() -> Vec<(PathBuf, SyntaxNode)> {
    fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "slint"))
        .map(|path| {
            let node = slint(&fs::read_to_string(&path).unwrap());
            (path, node)
        })
        .collect()
}
#[test]
fn rust_words_have_one_owner() {
    inspect_rust(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
}
#[test]
fn slint_has_no_readable_literals() {
    for (path, node) in ui_sources() {
        assert!(
            slint_words(&node).is_empty(),
            "Readable Slint literal: {}",
            path.display()
        );
    }
}
#[test]
fn visual_literals_are_rejected() {
    for (path, node) in ui_sources() {
        assert!(
            !node
                .node
                .descendants_with_tokens()
                .filter_map(|item| item.into_token())
                .any(|token| token.kind() == SyntaxKind::Identifier
                    && matches!(token.text(), "ui-size" | "UiMetrics"))
        );
        if path.file_name().unwrap() != "theme.slint" {
            assert!(
                visual_literals(&node).is_empty(),
                "Visual literal: {}: {:?}",
                path.display(),
                visual_literals(&node)
            );
        }
    }
}
#[test]
fn unused_tokens_are_rejected() {
    let sources: Vec<_> = ui_sources().into_iter().map(|(_, node)| node).collect();
    let theme = slint(
        &fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/theme.slint")).unwrap(),
    );
    assert_eq!(unused_tokens(&theme, &sources), Vec::<String>::new());
}
#[test]
fn controls_reject_comment_raw_multiline_and_macro_bypasses() {
    for source in [
        r#"const S: &str = "Copy created"; // reason = bypass"#,
        "const S: &str = \"copy\ncreated\";",
        r##"const S: &str = r#"retry"#;"##,
        r#"fn show() { display!("Copy created"); }"#,
        r#"#[cfg_attr(feature = "native", message("Copy created"))] fn show() {}"#,
        r#"fn show() { proxy.call("Copy created", ()); }"#,
    ] {
        assert!(!rust_words(source).is_empty(), "accepted {source}");
    }
    assert!(
        rust_words(
            r#"#[expect(dead_code, reason = "Not user wording")] const N: u8 = 0;
        #[cfg(test)] mod tests { const S: &str = "Test wording"; }
        #[cfg_attr(feature = "native", expect(dead_code, reason = "Not UI wording"))] fn cfg_reason() {}
        fn technical() { let _ = cfg!(feature = "native"); proxy.call("ShowItems", ()); }"#
        )
        .is_empty()
    );
    assert!(
        !slint_words(&slint(
            r#"export component X inherits Text { text: "Show all"; }"#
        ))
        .is_empty()
    );
    assert!(slint_words(&slint(r#"import { TextEdit } from "std-widgets.slint"; export component X inherits Text { text: "⚠"; }"#)).is_empty());
}
#[test]
fn controls_reject_expression_colours_and_comment_only_references() {
    for binding in [
        "width: 175px;",
        "font-size: 12px;",
        "font-size: (12px);",
        "border-radius: 1px + 2px;",
        "background: #fff;",
        "background: red;",
    ] {
        assert!(
            !visual_literals(&slint(&format!(
                "export component X inherits Rectangle {{ {binding} }}"
            )))
            .is_empty(),
            "accepted {binding}"
        );
    }
    let theme = slint("export global Theme { out property <length> unused: 12px; }");
    let comments = slint("// Theme.unused\nexport component X inherits Rectangle {}");
    assert_eq!(
        unused_tokens(&theme, &[theme.clone(), comments]),
        ["unused"]
    );
    let unrelated = slint(
        "export component X inherits Rectangle { property <length> unused: 1px; height: unused; }",
    );
    assert_eq!(unused_tokens(&theme, &[unrelated]), ["unused"]);
    let used = slint("export component X inherits Rectangle { height: Theme.unused; }");
    assert!(unused_tokens(&theme, &[theme.clone(), used]).is_empty());
}

#[test]
fn cargo_patches_are_absent() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![root.join("Cargo.toml"), root.join("fuzz/Cargo.toml")];
    find_cargo_configs(&root, &mut files);
    files.sort();
    for path in files {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => panic!("Cannot inspect {}: {error}", path.display()),
        };
        if metadata.is_file() {
            let text = fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("Cannot read {}: {error}", path.display()));
            assert!(
                !has_patch(&text),
                "Unsupported top-level Cargo patch key in {}",
                path.display()
            );
        }
    }
    for entry in fs::read_dir(root.join("crates")).unwrap() {
        assert!(
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("slint-")
        );
    }
}

fn find_cargo_configs(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        let name = entry.file_name();
        if kind.is_dir() && name != ".git" && name != "target" {
            find_cargo_configs(&entry.path(), files);
        } else if kind.is_file()
            && directory.ends_with(".cargo")
            && (name == "config.toml" || name == "config")
        {
            files.push(entry.path());
        }
    }
}

fn has_patch(text: &str) -> bool {
    toml::from_str::<toml::Table>(text)
        .expect("valid Cargo TOML")
        .contains_key("patch")
}

#[test]
fn workspace_patch_table_is_rejected() {
    let manifest = "[patch.crates-io]\nspin_on = { path = \"x\" }";
    assert!(has_patch(manifest));
}

#[test]
fn workspace_dotted_patch_key_is_rejected() {
    let manifest = "patch.crates-io.sampledep.path = \"local\"\n[workspace]";
    assert!(has_patch(manifest));
}

#[test]
fn workspace_patch_heading_in_inert_text_is_allowed() {
    let manifest = "[workspace]\n# [patch.crates-io]\n[workspace.metadata]\nnotes = '''\n[patch.crates-io]\n'''";
    assert!(!has_patch(manifest));
}

#[test]
fn nested_cargo_config_patch_is_discovered() {
    let root = tempfile::tempdir().unwrap();
    let config = write(
        root.path(),
        "sub/.cargo/config.toml",
        b"[patch.crates-io]\nspin_on = { path = \"x\" }",
    );
    let mut files = Vec::new();
    find_cargo_configs(root.path(), &mut files);
    assert_eq!(files, [config]);
    assert!(has_patch(&fs::read_to_string(&files[0]).unwrap()));
}

#[test]
fn front_ends_do_not_depend_on_each_other() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = std::process::Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(output.status.success());
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let packages = metadata["packages"].as_array().unwrap();
    assert!(
        packages.iter().all(|p| p["name"] != "eml-app"),
        "eml-app still exists"
    );
    let gui = packages.iter().find(|p| p["name"] == "eml-gui").unwrap();
    for dep in gui["dependencies"].as_array().unwrap() {
        if dep["kind"].is_null() || dep["kind"] == "build" {
            assert!(!["eml-cli", "emlattachmentremover"].contains(&dep["name"].as_str().unwrap()));
        }
    }
    for path in rust_sources(&root.join("crates/eml-gui/src")) {
        let text = fs::read_to_string(&path).unwrap();
        for line in text.lines().filter(|line| line.contains("Command::new")) {
            assert!(
                path.ends_with("native_dialogs.rs") && line.contains("\"/usr/bin/open\""),
                "Front end invokes a process: {}: {line}",
                path.display()
            );
        }
    }
    assert!(
        !fs::read_to_string(root.join("xtask/src/dist.rs"))
            .unwrap()
            .contains("Helpers"),
        "App still packages Helpers"
    );
}
fn rust_sources(root: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            paths.extend(rust_sources(&path));
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            paths.push(path);
        }
    }
    paths
}
#[test]
fn rows_do_not_decode_protocol_records() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for path in rust_sources(&root.join("src")) {
        if path.ends_with("preferences.rs") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("ItemRecord")
                && !text.contains("decode_record")
                && !text.contains("serde_json::from_"),
            "Rows still depend on protocol decoding: {}",
            path.display()
        );
    }
    let tests = fs::read_to_string(root.join("tests/desktop.rs")).unwrap();
    assert!(
        !tests.contains("eml-gui-cli-fixture") && !tests.contains("fn fixture("),
        "GUI tests still replay canned CLI JSON"
    );
}

#[test]
fn protocol_has_no_core_outcome_converter_or_wire_lookup() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    assert!(
        !root.join("crates/eml-protocol/src/observation.rs").exists(),
        "Protocol still owns core observation conversion"
    );
    assert!(
        !fs::read_to_string(root.join("crates/eml-core/src/diagnostic.rs"))
            .unwrap()
            .contains("fn from_wire_name"),
        "Core still exposes wire-name lookup"
    );
    for path in rust_sources(&root.join("crates/eml-protocol/src")) {
        let source = fs::read_to_string(path).unwrap();
        assert!(
            !source.contains("OutcomeFacts") && !source.contains("vocabulary::Outcome"),
            "Wire records still convert to core outcomes"
        );
    }
}
fn protocol_uses(tree: &syn::UseTree, prefix: &str, names: &mut Vec<String>) {
    match tree {
        syn::UseTree::Path(p) => protocol_uses(&p.tree, &format!("{prefix}{}::", p.ident), names),
        syn::UseTree::Group(g) => {
            for item in &g.items {
                protocol_uses(item, prefix, names);
            }
        }
        syn::UseTree::Name(n) => names.push(format!("{prefix}{}", n.ident)),
        syn::UseTree::Rename(n) => names.push(format!("{prefix}{}", n.ident)),
        syn::UseTree::Glob(_) => names.push(format!("{prefix}*")),
    }
}
#[derive(Default)]
struct ProtocolImports(Vec<String>);
impl<'ast> Visit<'ast> for ProtocolImports {
    fn visit_item_extern_crate(&mut self, item: &'ast syn::ItemExternCrate) {
        self.0.push(item.ident.to_string());
    }
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        protocol_uses(&item.tree, "", &mut self.0);
    }
    fn visit_path(&mut self, path: &'ast syn::Path) {
        if path
            .segments
            .first()
            .is_some_and(|p| p.ident == "eml_protocol")
        {
            self.0.push(
                path.segments
                    .iter()
                    .take(2)
                    .map(|p| p.ident.to_string())
                    .collect::<Vec<_>>()
                    .join("::"),
            );
        }
        syn::visit::visit_path(self, path);
    }
}
#[test]
fn gui_protocol_imports_are_only_report_output() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for path in rust_sources(&root.join("src")) {
        let mut imports = ProtocolImports::default();
        imports.visit_file(&syn::parse_file(&fs::read_to_string(&path).unwrap()).unwrap());
        for name in imports
            .0
            .iter()
            .filter(|n| n.as_str() == "eml_protocol" || n.starts_with("eml_protocol::"))
        {
            assert!(
                [
                    "eml_protocol::JsonSink",
                    "eml_protocol::BoundedEventBuffer",
                    "eml_protocol::MAX_RUN_BYTES"
                ]
                .contains(&name.as_str()),
                "GUI imports non-output protocol item in {}: {name}",
                path.display()
            );
        }
    }
}

#[test]
fn qualified_report_constructor_is_an_allowed_item() {
    let mut imports = ProtocolImports::default();
    imports.visit_file(&syn::parse_quote! {
        fn report() { let _ = eml_protocol::BoundedEventBuffer::new(1); }
    });
    assert_eq!(imports.0, ["eml_protocol::BoundedEventBuffer"]);
}
