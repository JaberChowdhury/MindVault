//! The grammars this crate links in, each behind the feature of its name.
//!
//! [`install`] puts every row this build carries into the registry. Nothing
//! registers itself — an app calls `install` once, and may register more from
//! anywhere else before or after.

use crate::{
    lang::Lang,
    registry::{self, Entry},
};

/// Register every grammar this build carries. Calling it twice replaces the
/// same rows rather than duplicating them.
pub fn install() {
    for lang in LANGS {
        registry::register(Entry {
            name: lang.name,
            aliases: lang.aliases,
            files: files_for(lang.name),
            lang: Some(lang),
        });
    }
}

fn files_for(name: &str) -> &'static [&'static str] {
    FILES
        .iter()
        .find(|(held, _)| *held == name)
        .map(|(_, files)| *files)
        .unwrap_or(&[])
}

/// File names and extensions for the grammars here. Fence aliases live on each
/// [`Lang`]; these are what a path is matched against.
#[rustfmt::skip]
const FILES: &[(&str, &[&str])] = &[
    ("asm", &["asm", "s", "S"]),
    ("bash", &[".bash_profile", ".bashrc", ".profile", ".zshrc", "bash", "sh", "zsh"]),
    ("c", &["c", "h"]),
    ("cpp", &["cc", "cpp", "cxx", "hpp", "hh", "hxx"]),
    ("csharp", &["cs", "csx"]),
    ("css", &["css", "scss"]),
    ("go", &["go"]),
    ("html", &["htm", "html"]),
    ("java", &["java"]),
    ("json", &["json", "jsonc"]),
    ("lua", &["lua"]),
    ("mermaid", &["mermaid", "mmd"]),
    ("php", &["php"]),
    ("python", &["py", "pyi"]),
    ("ruby", &["Gemfile", "Rakefile", "erb", "rb"]),
    ("rust", &["rs"]),
    ("sql", &["sql"]),
    ("toml", &["toml"]),
    ("tsx", &["cjs", "jsx", "mjs", "tsx"]),
    ("typescript", &["cts", "mts", "ts"]),
    ("xml", &["xml", "svg", "xsl", "plist"]),
    ("yaml", &["yaml", "yml"]),
];

#[cfg(feature = "rust")]
static RUST: Lang = Lang::new(
    "rust",
    &["rust", "rs"],
    crate::lang::Grammar::Native(tree_sitter_rust::LANGUAGE),
    include_str!("../queries/rust.scm"),
);
#[cfg(feature = "python")]
static PYTHON: Lang = Lang::new(
    "python",
    &["python", "py"],
    crate::lang::Grammar::Native(tree_sitter_python::LANGUAGE),
    include_str!("../queries/python.scm"),
);
#[cfg(feature = "typescript")]
static TYPESCRIPT: Lang = Lang::new(
    "typescript",
    &["typescript", "ts"],
    crate::lang::Grammar::Native(tree_sitter_typescript::LANGUAGE_TYPESCRIPT),
    include_str!("../queries/typescript.scm"),
);
/// JavaScript rides the TSX grammar: TSX parses JS, and a separate grammar plus
/// query would buy only the `<`-ambiguity edge cases that JSX and type
/// assertions disagree on — which a highlighted sample does not hinge on.
#[cfg(feature = "typescript")]
static TSX: Lang = Lang::new(
    "tsx",
    &["tsx", "jsx", "javascript", "js"],
    crate::lang::Grammar::Native(tree_sitter_typescript::LANGUAGE_TSX),
    include_str!("../queries/tsx.scm"),
);
#[cfg(feature = "json")]
static JSON: Lang = Lang::new(
    "json",
    &["json", "jsonc"],
    crate::lang::Grammar::Native(tree_sitter_json::LANGUAGE),
    include_str!("../queries/json.scm"),
);
#[cfg(feature = "go")]
static GO: Lang = Lang::new(
    "go",
    &["go", "golang"],
    crate::lang::Grammar::Native(tree_sitter_go::LANGUAGE),
    include_str!("../queries/go.scm"),
);
#[cfg(feature = "bash")]
static BASH: Lang = Lang::new(
    "bash",
    &["bash", "sh", "shell", "zsh", "console"],
    crate::lang::Grammar::Native(tree_sitter_bash::LANGUAGE),
    include_str!("../queries/bash.scm"),
);
#[cfg(feature = "toml")]
static TOML: Lang = Lang::new(
    "toml",
    &["toml"],
    crate::lang::Grammar::Native(tree_sitter_toml_ng::LANGUAGE),
    include_str!("../queries/toml.scm"),
);

#[cfg(feature = "sql")]
static SQL: Lang = Lang::new(
    "sql",
    &["sql"],
    crate::lang::Grammar::Native(tree_sitter_sequel::LANGUAGE),
    include_str!("../queries/sql.scm"),
);

#[cfg(feature = "c")]
static C: Lang = Lang::new(
    "c",
    &["c"],
    crate::lang::Grammar::Native(tree_sitter_c::LANGUAGE),
    include_str!("../queries/c.scm"),
);

#[cfg(feature = "cpp")]
static CPP: Lang = Lang::new(
    "cpp",
    &["cpp", "c++"],
    crate::lang::Grammar::Native(tree_sitter_cpp::LANGUAGE),
    include_str!("../queries/cpp.scm"),
);

#[cfg(feature = "asm")]
static ASM: Lang = Lang::new(
    "asm",
    &["asm", "assembly", "nasm", "gas"],
    crate::lang::Grammar::Native(tree_sitter_asm::LANGUAGE),
    include_str!("../queries/asm.scm"),
);

#[cfg(feature = "mermaid")]
static MERMAID: Lang = Lang::new(
    "mermaid",
    &["mermaid", "mmd"],
    crate::lang::Grammar::Native(tree_sitter_mermaid::LANGUAGE),
    include_str!("../queries/mermaid.scm"),
);

#[cfg(feature = "yaml")]
static YAML: Lang = Lang::new(
    "yaml",
    &["yaml", "yml"],
    crate::lang::Grammar::Native(tree_sitter_yaml::LANGUAGE),
    include_str!("../queries/yaml.scm"),
);

#[cfg(feature = "html")]
static HTML: Lang = Lang::new(
    "html",
    &["html"],
    crate::lang::Grammar::Native(tree_sitter_html::LANGUAGE),
    include_str!("../queries/html.scm"),
);

#[cfg(feature = "css")]
static CSS: Lang = Lang::new(
    "css",
    &["css", "scss"],
    crate::lang::Grammar::Native(tree_sitter_css::LANGUAGE),
    include_str!("../queries/css.scm"),
);

#[cfg(feature = "xml")]
static XML: Lang = Lang::new(
    "xml",
    &["xml", "svg", "plist"],
    crate::lang::Grammar::Native(tree_sitter_xml::LANGUAGE_XML),
    include_str!("../queries/xml.scm"),
);

#[cfg(feature = "java")]
static JAVA: Lang = Lang::new(
    "java",
    &["java"],
    crate::lang::Grammar::Native(tree_sitter_java::LANGUAGE),
    include_str!("../queries/java.scm"),
);

#[cfg(feature = "csharp")]
static CSHARP: Lang = Lang::new(
    "csharp",
    &["csharp", "cs", "c#"],
    crate::lang::Grammar::Native(tree_sitter_c_sharp::LANGUAGE),
    include_str!("../queries/csharp.scm"),
);

#[cfg(feature = "lua")]
static LUA: Lang = Lang::new(
    "lua",
    &["lua"],
    crate::lang::Grammar::Native(tree_sitter_lua::LANGUAGE),
    include_str!("../queries/lua.scm"),
);

#[cfg(feature = "ruby")]
static RUBY: Lang = Lang::new(
    "ruby",
    &["ruby", "rb"],
    crate::lang::Grammar::Native(tree_sitter_ruby::LANGUAGE),
    include_str!("../queries/ruby.scm"),
);

#[cfg(feature = "php")]
static PHP: Lang = Lang::new(
    "php",
    &["php"],
    crate::lang::Grammar::Native(tree_sitter_php::LANGUAGE_PHP),
    include_str!("../queries/php.scm"),
);

/// A slice rather than an array: its length is whatever the enabled features
/// add up to, and an app that highlights one language compiles one grammar.
pub static LANGS: &[&Lang] = &[
    #[cfg(feature = "rust")]
    &RUST,
    #[cfg(feature = "python")]
    &PYTHON,
    #[cfg(feature = "typescript")]
    &TYPESCRIPT,
    #[cfg(feature = "typescript")]
    &TSX,
    #[cfg(feature = "json")]
    &JSON,
    #[cfg(feature = "go")]
    &GO,
    #[cfg(feature = "bash")]
    &BASH,
    #[cfg(feature = "toml")]
    &TOML,
    #[cfg(feature = "sql")]
    &SQL,
    #[cfg(feature = "c")]
    &C,
    #[cfg(feature = "cpp")]
    &CPP,
    #[cfg(feature = "asm")]
    &ASM,
    #[cfg(feature = "mermaid")]
    &MERMAID,
    #[cfg(feature = "yaml")]
    &YAML,
    #[cfg(feature = "html")]
    &HTML,
    #[cfg(feature = "css")]
    &CSS,
    #[cfg(feature = "xml")]
    &XML,
    #[cfg(feature = "java")]
    &JAVA,
    #[cfg(feature = "csharp")]
    &CSHARP,
    #[cfg(feature = "lua")]
    &LUA,
    #[cfg(feature = "ruby")]
    &RUBY,
    #[cfg(feature = "php")]
    &PHP,
];
