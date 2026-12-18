//! Tree-sitter grammars for Boo's editor, with their highlight queries.
//!
//! Each grammar package is a cargo feature. The editor builds the small,
//! common ones in. The large ones ship as release assets built by
//! `boo-grammar-dylib`: Boo downloads one when a file first needs it and loads
//! it with [`load`] (feature `dynamic`). Only C types cross that boundary, see
//! [`abi`].

use std::borrow::Cow;

pub use tree_sitter_language::LanguageFn;

pub mod abi;
#[cfg(feature = "dynamic")]
mod dynamic;
#[cfg(feature = "dynamic")]
pub use dynamic::load;

/// One grammar with the queries the highlighter needs.
pub struct Grammar {
    /// The name the editor and injections use: `rust`, `tsx`, `markdown_inline`.
    pub name: &'static str,
    pub language: LanguageFn,
    pub highlights: Cow<'static, str>,
    pub injections: &'static str,
}

/// A unit Boo builds in or downloads: one or more grammars.
#[derive(Debug, PartialEq)]
pub struct Package {
    /// The cargo feature and the asset name part: `sql` in
    /// `boo-grammar-sql-<version>-<target>.dylib`.
    pub id: &'static str,
    /// The name shown to people.
    pub label: &'static str,
    pub grammars: &'static [&'static str],
    /// About how large the package is in a release build, in MB.
    pub size_mb: f32,
    /// A release asset Boo downloads on first use, not built into the app
    /// (outside the `common` feature).
    pub downloadable: bool,
}

const fn entry(
    id: &'static str,
    label: &'static str,
    grammars: &'static [&'static str],
    size_mb: f32,
    downloadable: bool,
) -> Package {
    Package { id, label, grammars, size_mb, downloadable }
}

/// Every grammar package Boo knows, built in or not.
pub static PACKAGES: &[Package] = &[
    entry("rust", "Rust", &["rust"], 1.1, false),
    entry("javascript", "JavaScript", &["javascript"], 0.4, false),
    entry("typescript", "TypeScript", &["typescript", "tsx"], 2.9, false),
    entry("python", "Python", &["python"], 0.5, false),
    entry("json", "JSON", &["json"], 0.1, false),
    entry("toml", "TOML", &["toml"], 0.1, false),
    entry("markdown", "Markdown", &["markdown", "markdown_inline"], 0.8, false),
    entry("bash", "Shell", &["bash"], 1.4, false),
    entry("go", "Go", &["go"], 0.2, false),
    entry("css", "CSS", &["css"], 0.1, false),
    entry("html", "HTML", &["html"], 0.1, false),
    entry("yaml", "YAML", &["yaml"], 0.2, false),
    entry("c", "C", &["c"], 0.6, false),
    entry("cpp", "C++", &["cpp"], 3.4, true),
    entry("java", "Java", &["java"], 0.4, false),
    entry("ruby", "Ruby", &["ruby"], 2.1, true),
    entry("lua", "Lua", &["lua"], 0.1, false),
    entry("php", "PHP", &["php"], 2.1, true),
    entry("swift", "Swift", &["swift"], 4.2, true),
    entry("kotlin", "Kotlin", &["kotlin"], 5.8, true),
    entry("sql", "SQL", &["sql"], 13.4, true),
    entry("dockerfile", "Dockerfile", &["dockerfile"], 0.1, false),
];

/// The package that holds the grammar `name`.
pub fn package_of(name: &str) -> Option<&'static Package> {
    PACKAGES.iter().find(|p| p.grammars.contains(&name))
}

#[allow(dead_code)]
fn grammar(name: &'static str, language: LanguageFn, highlights: &'static str, injections: &'static str) -> Grammar {
    Grammar { name, language, highlights: Cow::Borrowed(highlights), injections }
}

/// Two queries where the second only adds to the first.
#[allow(dead_code)]
fn joined(base: &str, extra: &str) -> Cow<'static, str> {
    Cow::Owned(format!("{base}\n{extra}"))
}

/// The grammars this build carries.
pub fn built_in() -> Vec<Grammar> {
    #[allow(unused_mut)]
    let mut all = Vec::new();
    #[cfg(feature = "rust")]
    all.push(grammar("rust", tree_sitter_rust::LANGUAGE, tree_sitter_rust::HIGHLIGHTS_QUERY, ""));
    #[cfg(feature = "javascript")]
    all.push(Grammar {
        name: "javascript",
        language: tree_sitter_javascript::LANGUAGE,
        highlights: joined(tree_sitter_javascript::HIGHLIGHT_QUERY, tree_sitter_javascript::JSX_HIGHLIGHT_QUERY),
        injections: "",
    });
    #[cfg(feature = "typescript")]
    {
        let highlights = joined(tree_sitter_javascript::HIGHLIGHT_QUERY, tree_sitter_typescript::HIGHLIGHTS_QUERY);
        all.push(Grammar {
            name: "typescript",
            language: tree_sitter_typescript::LANGUAGE_TYPESCRIPT,
            highlights: highlights.clone(),
            injections: "",
        });
        all.push(Grammar { name: "tsx", language: tree_sitter_typescript::LANGUAGE_TSX, highlights, injections: "" });
    }
    #[cfg(feature = "python")]
    all.push(grammar("python", tree_sitter_python::LANGUAGE, tree_sitter_python::HIGHLIGHTS_QUERY, ""));
    #[cfg(feature = "json")]
    all.push(grammar("json", tree_sitter_json::LANGUAGE, tree_sitter_json::HIGHLIGHTS_QUERY, ""));
    #[cfg(feature = "toml")]
    all.push(grammar("toml", tree_sitter_toml_ng::LANGUAGE, tree_sitter_toml_ng::HIGHLIGHTS_QUERY, ""));
    #[cfg(feature = "markdown")]
    {
        use tree_sitter_md as md;
        all.push(grammar("markdown", md::LANGUAGE, md::HIGHLIGHT_QUERY_BLOCK, md::INJECTION_QUERY_BLOCK));
        all.push(grammar(
            "markdown_inline",
            md::INLINE_LANGUAGE,
            md::HIGHLIGHT_QUERY_INLINE,
            md::INJECTION_QUERY_INLINE,
        ));
    }
    #[cfg(feature = "bash")]
    all.push(grammar("bash", tree_sitter_bash::LANGUAGE, tree_sitter_bash::HIGHLIGHT_QUERY, ""));
    #[cfg(feature = "go")]
    all.push(grammar("go", tree_sitter_go::LANGUAGE, tree_sitter_go::HIGHLIGHTS_QUERY, ""));
    #[cfg(feature = "css")]
    all.push(grammar("css", tree_sitter_css::LANGUAGE, tree_sitter_css::HIGHLIGHTS_QUERY, ""));
    #[cfg(feature = "html")]
    all.push(grammar(
        "html",
        tree_sitter_html::LANGUAGE,
        tree_sitter_html::HIGHLIGHTS_QUERY,
        tree_sitter_html::INJECTIONS_QUERY,
    ));
    #[cfg(feature = "yaml")]
    all.push(grammar("yaml", tree_sitter_yaml::LANGUAGE, tree_sitter_yaml::HIGHLIGHTS_QUERY, ""));
    #[cfg(feature = "c")]
    all.push(grammar("c", tree_sitter_c::LANGUAGE, tree_sitter_c::HIGHLIGHT_QUERY, ""));
    #[cfg(feature = "cpp")]
    all.push(Grammar {
        name: "cpp",
        language: tree_sitter_cpp::LANGUAGE,
        highlights: joined(tree_sitter_c::HIGHLIGHT_QUERY, tree_sitter_cpp::HIGHLIGHT_QUERY),
        injections: "",
    });
    #[cfg(feature = "java")]
    all.push(grammar("java", tree_sitter_java::LANGUAGE, tree_sitter_java::HIGHLIGHTS_QUERY, ""));
    #[cfg(feature = "ruby")]
    all.push(grammar("ruby", tree_sitter_ruby::LANGUAGE, tree_sitter_ruby::HIGHLIGHTS_QUERY, ""));
    #[cfg(feature = "lua")]
    all.push(grammar(
        "lua",
        tree_sitter_lua::LANGUAGE,
        tree_sitter_lua::HIGHLIGHTS_QUERY,
        tree_sitter_lua::INJECTIONS_QUERY,
    ));
    #[cfg(feature = "php")]
    all.push(grammar(
        "php",
        tree_sitter_php::LANGUAGE_PHP,
        tree_sitter_php::HIGHLIGHTS_QUERY,
        tree_sitter_php::INJECTIONS_QUERY,
    ));
    #[cfg(feature = "swift")]
    all.push(grammar(
        "swift",
        tree_sitter_swift::LANGUAGE,
        tree_sitter_swift::HIGHLIGHTS_QUERY,
        tree_sitter_swift::INJECTIONS_QUERY,
    ));
    #[cfg(feature = "kotlin")]
    all.push(grammar("kotlin", tree_sitter_kotlin_sg::LANGUAGE, tree_sitter_kotlin_sg::HIGHLIGHTS_QUERY, ""));
    #[cfg(feature = "sql")]
    all.push(grammar("sql", tree_sitter_sequel::LANGUAGE, tree_sitter_sequel::HIGHLIGHTS_QUERY, ""));
    #[cfg(feature = "dockerfile")]
    all.push(grammar(
        "dockerfile",
        tree_sitter_containerfile::LANGUAGE,
        tree_sitter_containerfile::HIGHLIGHTS_QUERY,
        tree_sitter_containerfile::INJECTIONS_QUERY,
    ));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_grammar_belongs_to_one_package() {
        let mut seen = Vec::new();
        for package in PACKAGES {
            for name in package.grammars {
                assert!(!seen.contains(name), "{name} is in two packages");
                seen.push(name);
            }
        }
        assert_eq!(package_of("tsx").map(|p| p.id), Some("typescript"));
        assert_eq!(package_of("markdown_inline").map(|p| p.id), Some("markdown"));
    }

    /// The `common` and `downloadable` feature groups split the packages as
    /// `Package::downloadable` does.
    #[test]
    fn feature_groups_match_the_packages() {
        let manifest = include_str!("../Cargo.toml");
        let group = |name: &str| -> Vec<&str> {
            let start = manifest.find(&format!("\n{name} = [")).expect(name);
            let list = &manifest[start..];
            list[..list.find(']').expect("list end")].split('"').skip(1).step_by(2).collect()
        };
        let (common, downloads) = (group("common"), group("downloadable"));
        for package in PACKAGES {
            let listed = if package.downloadable { &downloads } else { &common };
            assert!(listed.contains(&package.id), "{} is in the wrong feature group", package.id);
        }
        assert_eq!(common.len() + downloads.len(), PACKAGES.len());
    }
}
