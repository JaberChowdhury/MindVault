//! User theme files + CSS-snippet equivalents (Wave 12).
//!
//! Two file-based layers on top of the bundled families and the
//! Settings custom-theme editor (`themes.rs`):
//!
//! * **User themes** — one JSON file per theme in
//!   `<vault>/.mindvault/themes/` or `~/.config/mindvault/themes/`.
//!   The shape is the existing [`CustomTheme`] JSON (so Export JSON
//!   output installs as-is) plus optional `author` / `description` /
//!   `version` and a `tokens` map of exact Bezel theme-token colours
//!   (`"accent"`, `"surface_dialog"`, `"syntax.keyword"`, … — every
//!   name [`theme::Theme::tokens_mut`] knows, plus `text_muted` /
//!   `text_faint`). Enabling one copies its overrides into the live
//!   custom theme, pins its base family + glass, and layers its
//!   tokens over the built palette.
//! * **Snippets** — one `.css` file per snippet in the sibling
//!   `snippets/` folders, enabled/disabled individually (persisted,
//!   write-through). MindVault is GPUI, not a web view, so this is a
//!   documented CSS *subset* mapped onto theme tokens — variables
//!   (`--background-primary`, `--text-normal`, `--color-accent`,
//!   `--mv-<token>`, …), a handful of semantic selectors, colours,
//!   and the numeric knobs (radius / font size / line width / glass).
//!   Anything outside the subset is collected as a per-snippet
//!   warning and shown in Settings, never silently dropped. The full
//!   table lives in `docs/themes.md`.
//!
//! Vault files shadow global files of the same name. Both folders
//! are watched ([`StyleWatcher`]); editing a theme or an enabled
//! snippet on disk reloads it live. Files are size/count capped and
//! parsed defensively: a broken file is an error row in the browser,
//! never a crash and never a half-applied palette.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use theme::Appearance;

use crate::themes::CustomTheme;

/// Largest theme/snippet file that will be read.
pub(crate) const MAX_STYLE_FILE_BYTES: u64 = 256 * 1024;
/// Most themes (and, separately, snippets) loaded per scope.
pub(crate) const MAX_STYLE_FILES: usize = 128;
/// Warnings kept per snippet (the count keeps the true total).
const MAX_WARNINGS_KEPT: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Scope {
    Vault,
    Global,
}

impl Scope {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Vault => "vault",
            Self::Global => "global",
        }
    }
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Vault => "This vault",
            Self::Global => "All vaults",
        }
    }
}

/// `<vault>/.mindvault/themes` or `…/snippets`.
pub(crate) fn vault_style_dir(vault: &Path, kind: &str) -> PathBuf {
    vault.join(crate::vault_config::CONFIG_DIR_NAME).join(kind)
}

/// `~/.config/mindvault/themes` or `…/snippets`, when `$HOME` is set.
pub(crate) fn global_style_dir(kind: &str) -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| {
        PathBuf::from(home)
            .join(".config")
            .join("mindvault")
            .join(kind)
    })
}

fn style_id(scope: Scope, name: &str) -> String {
    format!("{}:{}", scope.id(), name.trim().to_lowercase())
}

// ---- user themes ------------------------------------------------------------

/// One parsed user-theme file.
#[derive(Clone, Debug)]
pub(crate) struct UserTheme {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) author: String,
    pub(crate) description: String,
    pub(crate) version: String,
    pub(crate) scope: Scope,
    pub(crate) path: PathBuf,
    /// A vault theme of the same name wins; this one is listed but
    /// cannot be enabled until the vault copy goes away.
    pub(crate) shadowed: bool,
    pub(crate) custom: CustomTheme,
    /// Exact token colours, in file order of the sorted map.
    pub(crate) tokens: Vec<(String, gpui::Hsla)>,
    pub(crate) warnings: Vec<String>,
}

#[derive(serde::Deserialize)]
struct UserThemeFile {
    #[serde(flatten)]
    custom: CustomTheme,
    #[serde(default)]
    author: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    tokens: BTreeMap<String, String>,
}

fn is_known_token(name: &str) -> bool {
    name == "text_muted"
        || name == "text_faint"
        || theme::Theme::dark()
            .tokens_mut()
            .iter()
            .any(|(known, _)| *known == name)
}

/// Parse one user-theme JSON document. `fallback_name` (the file
/// stem) names a theme whose JSON omits `name`.
pub(crate) fn parse_user_theme(
    text: &str,
    fallback_name: &str,
    scope: Scope,
    path: PathBuf,
) -> Result<UserTheme, String> {
    let mut file: UserThemeFile =
        serde_json::from_str(text).map_err(|e| format!("not a MindVault theme: {e}"))?;
    file.custom.sanitize();
    file.custom.base_theme = crate::themes::canonical_theme_name(&file.custom.base_theme);
    if file.custom.name.is_empty() {
        file.custom.name = fallback_name.trim().to_string();
    }
    if file.custom.name.is_empty() {
        return Err("theme has no name".to_string());
    }
    let mut warnings = Vec::new();
    if !file.custom.base_theme.is_empty()
        && crate::themes::find_def(&file.custom.base_theme).is_none()
    {
        warnings.push(format!(
            "unknown base_theme {:?}; the current family is kept",
            file.custom.base_theme
        ));
    }
    let mut tokens = Vec::new();
    for (name, value) in file.tokens.iter().take(256) {
        let name = name.trim().to_lowercase();
        if !is_known_token(&name) {
            warnings.push(format!("unknown token {name:?} ignored"));
            continue;
        }
        match parse_css_color(value) {
            Some(color) => tokens.push((name, color)),
            None => warnings.push(format!("token {name}: unparseable colour {value:?}")),
        }
    }
    if file.tokens.len() > 256 {
        warnings.push("only the first 256 tokens are applied".to_string());
    }
    let name = file.custom.name.clone();
    Ok(UserTheme {
        id: style_id(scope, &name),
        name,
        author: file.author.trim().chars().take(80).collect(),
        description: file.description.trim().chars().take(240).collect(),
        version: file.version.trim().chars().take(32).collect(),
        scope,
        path,
        shadowed: false,
        custom: file.custom,
        tokens,
        warnings,
    })
}

// ---- snippets ---------------------------------------------------------------

/// One declaration a snippet contributes, after selector/variable
/// mapping. Appearance-gated rules (`.theme-dark { … }`) carry their
/// condition; everything else applies in both appearances.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Decl {
    Token(String, gpui::Hsla),
    Radius(f32),
    FontSize(f32),
    LineWidth(f32),
    GlassOpacity(u8),
    FontSans(String),
    FontBody(String),
    FontMono(String),
}

#[derive(Clone, Debug)]
pub(crate) struct SnippetRule {
    pub(crate) only: Option<Appearance>,
    pub(crate) decls: Vec<Decl>,
}

/// One parsed `.css` snippet file.
#[derive(Clone, Debug)]
pub(crate) struct Snippet {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) scope: Scope,
    pub(crate) path: PathBuf,
    pub(crate) shadowed: bool,
    pub(crate) rules: Vec<SnippetRule>,
    pub(crate) warnings: Vec<String>,
    pub(crate) warning_count: usize,
}

impl Snippet {
    /// Declarations that apply in `appearance`, in file order.
    pub(crate) fn decls_for(&self, appearance: Appearance) -> impl Iterator<Item = &Decl> {
        self.rules
            .iter()
            .filter(move |rule| rule.only.is_none_or(|only| only == appearance))
            .flat_map(|rule| rule.decls.iter())
    }
}

/// Obsidian-style variable → Bezel token. `--mv-<token>` (hyphens for
/// underscores/dots) covers every token directly and is handled
/// separately in [`variable_token`].
const VARIABLE_TOKENS: &[(&str, &str)] = &[
    ("--background-primary", "bg"),
    ("--background-primary-alt", "surface_card"),
    ("--background-secondary", "surface"),
    ("--background-secondary-alt", "surface_raised"),
    ("--background-modifier-border", "border"),
    ("--background-modifier-border-hover", "border_strong"),
    ("--background-modifier-hover", "element_hover"),
    ("--background-modifier-active-hover", "element_active"),
    ("--background-modifier-form-field", "input_bg"),
    ("--background-modifier-error", "danger_muted"),
    ("--background-modifier-success", "success_muted"),
    ("--text-normal", "text"),
    ("--text-muted", "text_muted"),
    ("--text-faint", "text_faint"),
    ("--text-accent", "accent"),
    ("--text-accent-hover", "accent_strong"),
    ("--text-on-accent", "on_accent"),
    ("--text-error", "danger"),
    ("--text-success", "success"),
    ("--text-warning", "warning"),
    ("--text-selection", "selection"),
    ("--interactive-normal", "surface_raised"),
    ("--interactive-hover", "surface_raised_hover"),
    ("--interactive-accent", "accent_strong"),
    ("--interactive-accent-hover", "accent"),
    ("--color-accent", "accent"),
    ("--color-red", "danger"),
    ("--color-green", "success"),
    ("--color-yellow", "warning"),
    ("--color-orange", "warning"),
    ("--caret-color", "caret"),
    ("--code-background", "code_wash"),
    ("--code-normal", "code_text"),
    ("--titlebar-background", "surface"),
    ("--titlebar-background-focused", "surface"),
    ("--ribbon-background", "surface"),
    ("--tab-background-active", "bg"),
    ("--divider-color", "border"),
    ("--prompt-border-color", "border"),
    ("--modal-background", "surface_dialog"),
    ("--popover-background", "surface_overlay"),
    ("--input-background", "input_bg"),
    ("--button-background", "surface_raised"),
];

fn variable_token(var: &str) -> Option<String> {
    if let Some((_, token)) = VARIABLE_TOKENS.iter().find(|(name, _)| *name == var) {
        return Some((*token).to_string());
    }
    let rest = var.strip_prefix("--mv-")?;
    // --mv-syntax-keyword -> syntax.keyword,
    // --mv-terminal-ansi-bright-red -> terminal.ansi.bright_red,
    // --mv-terminal-bg -> terminal.bg, else hyphens are underscores.
    let token = if let Some(tail) = rest.strip_prefix("syntax-") {
        format!("syntax.{}", tail.replace('-', "_"))
    } else if let Some(tail) = rest.strip_prefix("terminal-ansi-") {
        format!("terminal.ansi.{}", tail.replace('-', "_"))
    } else if rest == "terminal-bg" {
        "terminal.bg".to_string()
    } else {
        rest.replace('-', "_")
    };
    is_known_token(&token).then_some(token)
}

/// Semantic selectors: `(background token, text token, border token)`.
/// `None` slots mean that property is not meaningful there and warns.
fn selector_tokens(
    selector: &str,
) -> Option<(
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
)> {
    let both = |bg, text, border| Some((Some(bg), Some(text), Some(border)));
    match selector {
        "body" | ".mindvault" | ".workspace" | ".app" | ".window" => both("bg", "text", "border"),
        ".sidebar"
        | ".workspace-sidedock"
        | ".nav-files-container"
        | ".titlebar"
        | ".workspace-ribbon" => both("surface", "text", "border"),
        ".editor"
        | ".markdown-source-view"
        | ".markdown-reading-view"
        | ".cm-editor"
        | ".workspace-leaf-content" => both("content_background", "text", "border"),
        ".modal" | ".dialog" | ".prompt" => both("surface_dialog", "text", "border"),
        ".popover" | ".menu" | ".suggestion-container" => both("surface_overlay", "text", "border"),
        ".input" | "input" | "textarea" | "select" => both("input_bg", "text", "border"),
        "button" | ".button" => both("surface_raised", "text", "border"),
        ".mod-cta" | "button.mod-cta" => both("accent_strong", "on_accent", "accent_strong"),
        "a" | ".link" | ".internal-link" | ".external-link" => Some((None, Some("accent"), None)),
        "code" | ".cm-inline-code" => both("code_wash", "code_text", "border_faint"),
        "::selection" | ".selection" => Some((Some("selection"), None, None)),
        ".caret" | ".cm-cursor" => Some((Some("caret"), Some("caret"), None)),
        ".status-bar" => both("surface", "text_muted", "border_faint"),
        ".tab" | ".workspace-tab-header" => both("surface", "text_muted", "border_faint"),
        ".tab.active" | ".workspace-tab-header.is-active" => both("bg", "text", "border"),
        _ => None,
    }
}

/// Parse a CSS colour in the supported subset: `#rgb[a]`,
/// `#rrggbb[aa]`, `rgb()`/`rgba()` (ints or %), `hsl()`/`hsla()`,
/// and a small named set. Anything else is `None` (a warning at the
/// call site, never a guess).
pub(crate) fn parse_css_color(value: &str) -> Option<gpui::Hsla> {
    let value = value.trim().trim_end_matches("!important").trim();
    if let Some(hex) = value.strip_prefix('#') {
        if !hex.is_ascii() || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |s: &str| u8::from_str_radix(s, 16).ok().map(|v| v as f32 / 255.0);
        let (r, g, b, a) = match hex.len() {
            3 | 4 => {
                let dup = |i: usize| {
                    let c = hex.get(i..i + 1)?;
                    byte(&format!("{c}{c}"))
                };
                (
                    dup(0)?,
                    dup(1)?,
                    dup(2)?,
                    if hex.len() == 4 { dup(3)? } else { 1.0 },
                )
            }
            6 | 8 => (
                byte(hex.get(0..2)?)?,
                byte(hex.get(2..4)?)?,
                byte(hex.get(4..6)?)?,
                if hex.len() == 8 {
                    byte(hex.get(6..8)?)?
                } else {
                    1.0
                },
            ),
            _ => return None,
        };
        return Some(gpui::Rgba { r, g, b, a }.into());
    }
    let lower = value.to_ascii_lowercase();
    let named = match lower.as_str() {
        "black" => Some((0.0, 0.0, 0.0, 1.0)),
        "white" => Some((1.0, 1.0, 1.0, 1.0)),
        "transparent" => Some((0.0, 0.0, 0.0, 0.0)),
        "red" => Some((1.0, 0.0, 0.0, 1.0)),
        "green" => Some((0.0, 128.0 / 255.0, 0.0, 1.0)),
        "blue" => Some((0.0, 0.0, 1.0, 1.0)),
        "yellow" => Some((1.0, 1.0, 0.0, 1.0)),
        "orange" => Some((1.0, 165.0 / 255.0, 0.0, 1.0)),
        "purple" => Some((128.0 / 255.0, 0.0, 128.0 / 255.0, 1.0)),
        "pink" => Some((1.0, 192.0 / 255.0, 203.0 / 255.0, 1.0)),
        "gray" | "grey" => Some((128.0 / 255.0, 128.0 / 255.0, 128.0 / 255.0, 1.0)),
        _ => None,
    };
    if let Some((r, g, b, a)) = named {
        return Some(gpui::Rgba { r, g, b, a }.into());
    }
    // Functional notations: rgb()/rgba()/hsl()/hsla(), comma or
    // space separated, optional `/ alpha`.
    let (func, args) = lower.split_once('(')?;
    let args = args.strip_suffix(')')?;
    let parts: Vec<&str> = args
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() < 3 || parts.len() > 4 {
        return None;
    }
    let alpha = match parts.get(3) {
        None => 1.0,
        Some(raw) => parse_css_fraction(raw)?,
    };
    match func.trim() {
        "rgb" | "rgba" => {
            let channel = |raw: &str| -> Option<f32> {
                if let Some(pct) = raw.strip_suffix('%') {
                    pct.parse::<f32>().ok().map(|v| (v / 100.0).clamp(0.0, 1.0))
                } else {
                    raw.parse::<f32>().ok().map(|v| (v / 255.0).clamp(0.0, 1.0))
                }
            };
            Some(
                gpui::Rgba {
                    r: channel(parts.first()?)?,
                    g: channel(parts.get(1)?)?,
                    b: channel(parts.get(2)?)?,
                    a: alpha,
                }
                .into(),
            )
        }
        "hsl" | "hsla" => {
            let hue_raw = parts.first()?.trim_end_matches("deg");
            let hue: f32 = hue_raw.parse().ok()?;
            let sat = parse_css_fraction(parts.get(1)?)?;
            let light = parse_css_fraction(parts.get(2)?)?;
            Some(gpui::hsla(hue.rem_euclid(360.0) / 360.0, sat, light, alpha))
        }
        _ => None,
    }
}

fn parse_css_fraction(raw: &str) -> Option<f32> {
    let raw = raw.trim();
    if let Some(pct) = raw.strip_suffix('%') {
        pct.parse::<f32>().ok().map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else {
        raw.parse::<f32>().ok().map(|v| v.clamp(0.0, 1.0))
    }
}

/// A CSS length in px/pt/rem/em (unitless = px), for the numeric knobs.
fn parse_css_length(raw: &str) -> Option<f32> {
    let raw = raw.trim().trim_end_matches("!important").trim();
    for (suffix, scale) in [("px", 1.0), ("pt", 1.0), ("rem", 16.0), ("em", 16.0)] {
        if let Some(number) = raw.strip_suffix(suffix) {
            return number.trim().parse::<f32>().ok().map(|v| v * scale);
        }
    }
    raw.parse::<f32>().ok()
}

struct Warn {
    kept: Vec<String>,
    count: usize,
}

impl Warn {
    fn push(&mut self, message: String) {
        self.count += 1;
        if self.kept.len() < MAX_WARNINGS_KEPT {
            self.kept.push(message);
        }
    }
}

/// Strip `/* … */` comments (unterminated comment eats the rest,
/// like CSS) without touching quoted strings.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let byte = bytes.get(i).copied().unwrap_or(0);
        match quote {
            Some(q) => {
                let rest = &text[i..];
                let ch = rest.chars().next().unwrap_or(' ');
                out.push(ch);
                if byte == q {
                    quote = None;
                }
                i += ch.len_utf8();
            }
            None if byte == b'"' || byte == b'\'' => {
                quote = Some(byte);
                out.push(byte as char);
                i += 1;
            }
            None if byte == b'/' && bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < bytes.len()
                    && !(bytes.get(i) == Some(&b'*') && bytes.get(i + 1) == Some(&b'/'))
                {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                out.push(' ');
            }
            None => {
                // Copy the whole UTF-8 char, not one byte of it.
                let rest = &text[i..];
                let ch = rest.chars().next().unwrap_or(' ');
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

/// Split a declaration block on top-level `;` (parens/quotes aware).
fn split_declarations(block: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut start = 0;
    for (i, ch) in block.char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '(' => depth += 1,
            None if ch == ')' => depth -= 1,
            None if ch == ';' && depth <= 0 => {
                parts.push(&block[start..i]);
                start = i + 1;
            }
            None => {}
        }
    }
    if start < block.len() {
        parts.push(&block[start..]);
    }
    parts
}

/// Resolve `var(--x)` / `var(--x, fallback)` against `vars`,
/// recursively, with a depth cap so cycles end as a warning upstream.
fn resolve_vars(value: &str, vars: &HashMap<String, String>, depth: usize) -> Option<String> {
    if depth > 8 {
        return None;
    }
    let trimmed = value.trim();
    let Some(rest) = trimmed.strip_prefix("var(") else {
        return Some(trimmed.to_string());
    };
    let inner = rest.strip_suffix(')')?;
    // First top-level comma separates the fallback.
    let mut split = None;
    let mut parens = 0i32;
    for (i, ch) in inner.char_indices() {
        match ch {
            '(' => parens += 1,
            ')' => parens -= 1,
            ',' if parens == 0 => {
                split = Some(i);
                break;
            }
            _ => {}
        }
    }
    let (name, fallback) = match split {
        Some(i) => (inner[..i].trim(), Some(inner[i + 1..].trim())),
        None => (inner.trim(), None),
    };
    match vars.get(name) {
        Some(found) => resolve_vars(found, vars, depth + 1),
        None => fallback.and_then(|fallback| resolve_vars(fallback, vars, depth + 1)),
    }
}

/// Parse one snippet. Never fails outright: unsupported pieces are
/// warnings, supported pieces still apply (CSS's own error model).
pub(crate) fn parse_snippet(text: &str, name: &str, scope: Scope, path: PathBuf) -> Snippet {
    let mut warn = Warn {
        kept: Vec::new(),
        count: 0,
    };
    let cleaned = strip_comments(text);

    // Pass 1: split into (selector-list, block) rules; collect the
    // custom properties first so var() resolves regardless of order.
    struct RawRule {
        selectors: Vec<String>,
        block: String,
    }
    let mut raw_rules: Vec<RawRule> = Vec::new();
    let mut rest = cleaned.as_str();
    loop {
        let Some(open) = rest.find('{') else {
            let tail = rest.trim();
            if !tail.is_empty() {
                // A stray at-rule without a block (@import …;) or junk.
                for stmt in tail.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                    warn.push(format!("unsupported statement {stmt:?} ignored"));
                }
            }
            break;
        };
        let prelude = rest[..open].trim();
        // Statements before the rule (@import …;) warn and drop.
        let (statements, selector_text) = match prelude.rfind(';') {
            Some(at) => (&prelude[..at], prelude[at + 1..].trim()),
            None => ("", prelude),
        };
        for stmt in statements
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            warn.push(format!("unsupported statement {stmt:?} ignored"));
        }
        // Matching close brace (nested blocks belong to at-rules).
        let mut depth = 0i32;
        let mut close = None;
        for (i, ch) in rest[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(open + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close) = close else {
            warn.push(format!("unterminated rule {selector_text:?} ignored"));
            break;
        };
        let block = rest[open + 1..close].to_string();
        rest = &rest[close + 1..];
        if selector_text.starts_with('@') {
            warn.push(format!(
                "unsupported at-rule {selector_text:?} ignored (no @media/@import in the subset)"
            ));
            continue;
        }
        if selector_text.is_empty() {
            warn.push("rule with no selector ignored".to_string());
            continue;
        }
        raw_rules.push(RawRule {
            selectors: selector_text
                .split(',')
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect(),
            block,
        });
    }

    // Custom properties from root-ish rules, per appearance condition.
    // Unconditional vars are the base; .theme-dark/.theme-light vars
    // overlay them for that appearance.
    let mut vars_base: HashMap<String, String> = HashMap::new();
    let mut vars_dark: HashMap<String, String> = HashMap::new();
    let mut vars_light: HashMap<String, String> = HashMap::new();
    let condition_of = |selector: &str| -> Option<Option<Appearance>> {
        match selector {
            ":root" | "body" | ".mindvault" => Some(None),
            ".theme-dark" => Some(Some(Appearance::Dark)),
            ".theme-light" => Some(Some(Appearance::Light)),
            _ => None,
        }
    };
    for rule in &raw_rules {
        for selector in &rule.selectors {
            let Some(condition) = condition_of(selector) else {
                continue;
            };
            for decl in split_declarations(&rule.block) {
                if let Some((prop, value)) = decl.split_once(':') {
                    let prop = prop.trim().to_lowercase();
                    if prop.starts_with("--") {
                        let target = match condition {
                            None => &mut vars_base,
                            Some(Appearance::Dark) => &mut vars_dark,
                            Some(Appearance::Light) => &mut vars_light,
                        };
                        target.insert(prop, value.trim().to_string());
                    }
                }
            }
        }
    }
    let vars_for = |condition: Option<Appearance>| -> HashMap<String, String> {
        let mut vars = vars_base.clone();
        match condition {
            Some(Appearance::Dark) => {
                vars.extend(vars_dark.iter().map(|(k, v)| (k.clone(), v.clone())))
            }
            Some(Appearance::Light) => {
                vars.extend(vars_light.iter().map(|(k, v)| (k.clone(), v.clone())))
            }
            None => {}
        }
        vars
    };

    // Pass 2: map declarations to tokens/knobs.
    let mut rules: Vec<SnippetRule> = Vec::new();
    for rule in &raw_rules {
        for selector in &rule.selectors {
            let root_condition = condition_of(selector);
            let mapped = selector_tokens(selector);
            if root_condition.is_none() && mapped.is_none() {
                warn.push(format!("unsupported selector {selector:?} ignored"));
                continue;
            }
            let condition = root_condition.flatten();
            let vars = vars_for(condition);
            let mut decls: Vec<Decl> = Vec::new();
            for decl in split_declarations(&rule.block) {
                let Some((prop, raw_value)) = decl.split_once(':') else {
                    if !decl.trim().is_empty() {
                        warn.push(format!("malformed declaration {:?} ignored", decl.trim()));
                    }
                    continue;
                };
                let prop = prop.trim().to_lowercase();
                let raw_value = raw_value.trim().trim_end_matches("!important").trim();
                let Some(value) = resolve_vars(raw_value, &vars, 0) else {
                    warn.push(format!(
                        "{selector} {{ {prop}: {raw_value} }}: unresolvable var()"
                    ));
                    continue;
                };
                let mut color_decl = |token: Option<&str>, warn: &mut Warn| match token {
                    None => warn.push(format!(
                        "{selector} {{ {prop} }} is not meaningful in the subset"
                    )),
                    Some(token) => match parse_css_color(&value) {
                        Some(color) => decls.push(Decl::Token(token.to_string(), color)),
                        None => warn.push(format!(
                            "{selector} {{ {prop}: {value} }}: unsupported colour"
                        )),
                    },
                };
                if prop.starts_with("--") {
                    let var = prop.as_str();
                    // A variable definition: applied when it names a
                    // known token/knob, on root-ish rules only (a var
                    // on .sidebar would scope in CSS; here it warns).
                    if root_condition.is_none() {
                        warn.push(format!(
                            "{selector} {{ {var} }}: variables only apply on :root/body/.theme-dark/.theme-light"
                        ));
                        continue;
                    }
                    match var {
                        "--radius" | "--mv-radius" | "--radius-s" | "--radius-m" | "--radius-l" => {
                            match parse_css_length(&value) {
                                Some(px) => decls.push(Decl::Radius(px.clamp(
                                    crate::themes::range::RADIUS.0,
                                    crate::themes::range::RADIUS.1,
                                ))),
                                None => warn.push(format!("{var}: {value:?} is not a length")),
                            }
                        }
                        "--font-size" | "--font-text-size" | "--mv-font-size" => {
                            match parse_css_length(&value) {
                                Some(px) => decls.push(Decl::FontSize(px.clamp(
                                    crate::themes::range::FONT_SIZE.0,
                                    crate::themes::range::FONT_SIZE.1,
                                ))),
                                None => warn.push(format!("{var}: {value:?} is not a length")),
                            }
                        }
                        "--line-width" | "--file-line-width" | "--mv-line-width" => {
                            match parse_css_length(&value) {
                                Some(px) => decls.push(Decl::LineWidth(px.clamp(
                                    crate::themes::range::LINE_WIDTH.0,
                                    crate::themes::range::LINE_WIDTH.1,
                                ))),
                                None => warn.push(format!("{var}: {value:?} is not a length")),
                            }
                        }
                        "--mv-glass-opacity" => match value.trim().parse::<f32>() {
                            Ok(pct) => {
                                decls.push(Decl::GlassOpacity(pct.clamp(0.0, 100.0).round() as u8))
                            }
                            Err(_) => warn.push(format!("{var}: {value:?} is not a number")),
                        },
                        "--font-interface" | "--font-text" | "--font-ui" => {
                            if let Some(family) = first_font_family(&value) {
                                decls.push(Decl::FontSans(family.clone()));
                                decls.push(Decl::FontBody(family));
                            }
                        }
                        "--font-monospace" => {
                            if let Some(family) = first_font_family(&value) {
                                decls.push(Decl::FontMono(family));
                            }
                        }
                        _ => match variable_token(var) {
                            Some(token) => color_decl(Some(token.as_str()), &mut warn),
                            None => warn.push(format!("unknown variable {var} ignored")),
                        },
                    }
                    continue;
                }
                let (bg, text, border) = mapped.unwrap_or((None, None, None));
                match prop.as_str() {
                    "background" | "background-color" => {
                        // `background: var(--x)` already resolved; a
                        // gradient/image lands here and warns as a
                        // non-colour, which is the honest subset.
                        color_decl(bg, &mut warn)
                    }
                    "color" => color_decl(text, &mut warn),
                    "border-color" => color_decl(border, &mut warn),
                    "caret-color" => color_decl(Some("caret"), &mut warn),
                    "outline-color" => color_decl(Some("ring"), &mut warn),
                    "font-size"
                        if root_condition.is_some()
                            || matches!(
                                selector.as_str(),
                                ".editor"
                                    | ".markdown-source-view"
                                    | ".markdown-reading-view"
                                    | ".cm-editor"
                            ) =>
                    {
                        match parse_css_length(&value) {
                            Some(px) => decls.push(Decl::FontSize(px.clamp(
                                crate::themes::range::FONT_SIZE.0,
                                crate::themes::range::FONT_SIZE.1,
                            ))),
                            None => warn.push(format!("font-size: {value:?} is not a length")),
                        }
                    }
                    "border-radius" if root_condition.is_some() => match parse_css_length(&value) {
                        Some(px) => decls.push(Decl::Radius(px.clamp(
                            crate::themes::range::RADIUS.0,
                            crate::themes::range::RADIUS.1,
                        ))),
                        None => warn.push(format!("border-radius: {value:?} is not a length")),
                    },
                    "max-width"
                        if matches!(
                            selector.as_str(),
                            ".editor"
                                | ".markdown-source-view"
                                | ".markdown-reading-view"
                                | ".cm-editor"
                        ) =>
                    {
                        match parse_css_length(&value) {
                            Some(px) => decls.push(Decl::LineWidth(px.clamp(
                                crate::themes::range::LINE_WIDTH.0,
                                crate::themes::range::LINE_WIDTH.1,
                            ))),
                            None => warn.push(format!("max-width: {value:?} is not a length")),
                        }
                    }
                    "font-family" => {
                        if let Some(family) = first_font_family(&value) {
                            match selector.as_str() {
                                "code" | ".cm-inline-code" => decls.push(Decl::FontMono(family)),
                                ".editor"
                                | ".markdown-source-view"
                                | ".markdown-reading-view"
                                | ".cm-editor" => decls.push(Decl::FontBody(family)),
                                _ if root_condition.is_some() => {
                                    decls.push(Decl::FontSans(family.clone()));
                                    decls.push(Decl::FontBody(family));
                                }
                                _ => warn.push(format!(
                                    "{selector} {{ font-family }} is not in the subset"
                                )),
                            }
                        }
                    }
                    _ => warn.push(format!(
                        "{selector} {{ {prop} }} is not in the supported subset"
                    )),
                }
            }
            if !decls.is_empty() {
                rules.push(SnippetRule {
                    only: condition,
                    decls,
                });
            }
        }
    }

    Snippet {
        id: style_id(scope, name),
        name: name.to_string(),
        scope,
        path,
        shadowed: false,
        rules,
        warnings: warn.kept,
        warning_count: warn.count,
    }
}

fn first_font_family(value: &str) -> Option<String> {
    let first = value
        .split(',')
        .next()?
        .trim()
        .trim_matches(['"', '\''])
        .trim();
    (!first.is_empty() && first.len() <= 80).then(|| first.to_string())
}

// ---- catalog ----------------------------------------------------------------

/// A file that could not be loaded, shown in the browser.
#[derive(Clone, Debug)]
pub(crate) struct StyleError {
    pub(crate) path: PathBuf,
    pub(crate) message: String,
}

/// Everything found on disk for the open vault + global folders.
#[derive(Clone, Debug, Default)]
pub(crate) struct Catalog {
    pub(crate) themes: Vec<UserTheme>,
    pub(crate) snippets: Vec<Snippet>,
    pub(crate) errors: Vec<StyleError>,
    /// Content fingerprint: a watcher reload that changes nothing
    /// (our own install copy, a touch) is a no-op.
    pub(crate) fingerprint: u64,
}

fn read_style_file(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_STYLE_FILE_BYTES {
        return Err(format!(
            "file is {} KiB; the limit is {} KiB",
            meta.len() / 1024,
            MAX_STYLE_FILE_BYTES / 1024
        ));
    }
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

fn list_style_files(dir: &Path, extensions: &[&str]) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        extensions
                            .iter()
                            .any(|wanted| ext.eq_ignore_ascii_case(wanted))
                    })
        })
        .collect();
    files.sort();
    files.truncate(MAX_STYLE_FILES);
    files
}

fn file_stem_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Untitled");
    stem.trim_end_matches(".mindvault-theme").trim().to_string()
}

/// Scan vault + global theme/snippet folders. Vault wins name
/// collisions (the global copy is marked `shadowed`).
pub(crate) fn scan(vault: Option<&Path>) -> Catalog {
    scan_in(vault, global_style_dir("").as_deref())
}

/// [`scan`] with an explicit global config root (`~/.config/mindvault`
/// in production; a temp dir in tests, so the real HOME never leaks in).
pub(crate) fn scan_in(vault: Option<&Path>, global_root: Option<&Path>) -> Catalog {
    let mut catalog = Catalog::default();
    let mut fingerprint: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for byte in bytes {
            fingerprint ^= u64::from(*byte);
            fingerprint = fingerprint.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };

    let scopes: Vec<(Scope, Option<PathBuf>, Option<PathBuf>)> = vec![
        (
            Scope::Vault,
            vault.map(|v| vault_style_dir(v, "themes")),
            vault.map(|v| vault_style_dir(v, "snippets")),
        ),
        (
            Scope::Global,
            global_root.map(|root| root.join("themes")),
            global_root.map(|root| root.join("snippets")),
        ),
    ];

    let mut theme_names: HashSet<String> = HashSet::new();
    let mut snippet_names: HashSet<String> = HashSet::new();
    for (scope, themes_dir, snippets_dir) in scopes {
        if let Some(dir) = themes_dir {
            for path in list_style_files(&dir, &["json"]) {
                mix(path.to_string_lossy().as_bytes());
                match read_style_file(&path) {
                    Ok(text) => {
                        mix(text.as_bytes());
                        match parse_user_theme(&text, &file_stem_name(&path), scope, path.clone()) {
                            Ok(mut theme) => {
                                theme.shadowed = !theme_names.insert(theme.name.to_lowercase());
                                catalog.themes.push(theme);
                            }
                            Err(message) => catalog.errors.push(StyleError { path, message }),
                        }
                    }
                    Err(message) => catalog.errors.push(StyleError { path, message }),
                }
            }
        }
        if let Some(dir) = snippets_dir {
            for path in list_style_files(&dir, &["css"]) {
                mix(path.to_string_lossy().as_bytes());
                match read_style_file(&path) {
                    Ok(text) => {
                        mix(text.as_bytes());
                        let mut snippet = parse_snippet(&text, &file_stem_name(&path), scope, path);
                        snippet.shadowed = !snippet_names.insert(snippet.name.to_lowercase());
                        catalog.snippets.push(snippet);
                    }
                    Err(message) => catalog.errors.push(StyleError { path, message }),
                }
            }
        }
    }
    catalog.fingerprint = fingerprint;
    catalog
}

impl Catalog {
    pub(crate) fn theme(&self, id: &str) -> Option<&UserTheme> {
        self.themes
            .iter()
            .find(|theme| theme.id == id && !theme.shadowed)
    }
    pub(crate) fn snippet(&self, id: &str) -> Option<&Snippet> {
        self.snippets
            .iter()
            .find(|snippet| snippet.id == id && !snippet.shadowed)
    }
}

// ---- effective layer --------------------------------------------------------

/// The token/knob overrides the active user theme + enabled
/// snippets contribute for one appearance, in application order
/// (theme first, then snippets alphabetically by name — Obsidian's
/// load order — later wins per token).
#[derive(Clone, Debug, Default)]
pub(crate) struct StyleLayer {
    pub(crate) tokens: Vec<(String, gpui::Hsla)>,
    pub(crate) radius: Option<f32>,
    pub(crate) font_size: Option<f32>,
    pub(crate) line_width: Option<f32>,
    pub(crate) glass_opacity: Option<u8>,
    pub(crate) font_sans: Option<String>,
    pub(crate) font_body: Option<String>,
    pub(crate) font_mono: Option<String>,
}

impl StyleLayer {
    pub(crate) fn has_token(&self, name: &str) -> bool {
        self.tokens.iter().any(|(token, _)| token == name)
    }

    fn apply_decl(&mut self, decl: &Decl) {
        match decl {
            Decl::Token(name, color) => self.tokens.push((name.clone(), *color)),
            Decl::Radius(px) => self.radius = Some(*px),
            Decl::FontSize(px) => self.font_size = Some(*px),
            Decl::LineWidth(px) => self.line_width = Some(*px),
            Decl::GlassOpacity(pct) => self.glass_opacity = Some(*pct),
            Decl::FontSans(family) => self.font_sans = Some(family.clone()),
            Decl::FontBody(family) => self.font_body = Some(family.clone()),
            Decl::FontMono(family) => self.font_mono = Some(family.clone()),
        }
    }
}

pub(crate) fn effective_layer(
    catalog: &Catalog,
    active_theme_id: Option<&str>,
    enabled_snippets: &[String],
    appearance: Appearance,
) -> StyleLayer {
    let mut layer = StyleLayer::default();
    if let Some(theme) = active_theme_id.and_then(|id| catalog.theme(id)) {
        layer.tokens.extend(theme.tokens.iter().cloned());
    }
    let mut enabled: Vec<&Snippet> = enabled_snippets
        .iter()
        .filter_map(|id| catalog.snippet(id))
        .collect();
    enabled.sort_by_key(|a| a.name.to_lowercase());
    for snippet in enabled {
        for decl in snippet.decls_for(appearance) {
            layer.apply_decl(decl);
        }
    }
    layer
}

// ---- watcher ----------------------------------------------------------------

/// Watches the four style folders (and their parents, so creating
/// `themes/` itself is noticed) and reports debounced change pings.
/// Dropping it stops the OS watcher.
pub(crate) struct StyleWatcher {
    _watcher: notify::RecommendedWatcher,
    pings: Receiver<()>,
}

impl StyleWatcher {
    pub(crate) fn start(vault: Option<&Path>) -> Result<Self, String> {
        use notify::Watcher as _;
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(vault) = vault {
            dirs.push(vault_style_dir(vault, "themes"));
            dirs.push(vault_style_dir(vault, "snippets"));
            dirs.push(vault.join(crate::vault_config::CONFIG_DIR_NAME));
        }
        if let Some(dir) = global_style_dir("themes") {
            dirs.push(dir);
        }
        if let Some(dir) = global_style_dir("snippets") {
            dirs.push(dir);
        }
        if let Some(dir) = global_style_dir("") {
            dirs.push(dir);
        }
        let watched = dirs.clone();
        let (raw_tx, raw_rx) = channel::<()>();
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                let Ok(event) = result else { return };
                let relevant = event.paths.iter().any(|path| {
                    watched.iter().any(|dir| {
                        path == dir
                            || path.parent() == Some(dir.as_path())
                                && (path.extension().and_then(|ext| ext.to_str()).is_some_and(
                                    |ext| {
                                        ext.eq_ignore_ascii_case("json")
                                            || ext.eq_ignore_ascii_case("css")
                                    },
                                ) || path
                                    .file_name()
                                    .and_then(|name| name.to_str())
                                    .is_some_and(|name| name == "themes" || name == "snippets"))
                    })
                });
                if relevant {
                    let _ = raw_tx.send(());
                }
            })
            .map_err(|error| error.to_string())?;
        let mut watching = 0;
        for dir in &dirs {
            if dir.is_dir()
                && watcher
                    .watch(dir, notify::RecursiveMode::NonRecursive)
                    .is_ok()
            {
                watching += 1;
            }
        }
        if watching == 0 {
            return Err("no theme/snippet folder exists yet".to_string());
        }
        let (ping_tx, pings) = channel::<()>();
        std::thread::Builder::new()
            .name("mindvault-style-watcher".into())
            .spawn(move || {
                loop {
                    if raw_rx.recv().is_err() {
                        return;
                    }
                    // Debounce: editors save in bursts (write + rename).
                    loop {
                        match raw_rx.recv_timeout(Duration::from_millis(250)) {
                            Ok(()) => continue,
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    if ping_tx.send(()).is_err() {
                        return;
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            _watcher: watcher,
            pings,
        })
    }

    /// True when a debounced change is waiting (drains the queue).
    pub(crate) fn poll_changed(&self) -> bool {
        let mut changed = false;
        while self.pings.try_recv().is_ok() {
            changed = true;
        }
        changed
    }
}

/// Install a theme file chosen in a file prompt: validate, then copy
/// it into `dest_dir` under a slugged name (atomic write). Returns
/// the installed path. The caller rescans + enables it.
pub(crate) fn install_theme_file(source: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    let text = read_style_file(source)?;
    // Validate before copying anything into the vault.
    let theme = parse_user_theme(
        &text,
        &file_stem_name(source),
        Scope::Vault,
        source.to_path_buf(),
    )?;
    let slug: String = theme
        .name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let slug = slug.trim_matches('-');
    let file_name = if slug.is_empty() {
        "theme.json".to_string()
    } else {
        format!("{slug}.json")
    };
    std::fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let dest = dest_dir.join(file_name);
    crate::save::atomic_write(&dest, &text).map_err(|e| e.to_string())?;
    Ok(dest)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn snippet(text: &str) -> Snippet {
        parse_snippet(text, "test", Scope::Vault, PathBuf::from("/v/test.css"))
    }

    fn tokens_of(snippet: &Snippet, appearance: Appearance) -> Vec<(String, String)> {
        snippet
            .decls_for(appearance)
            .filter_map(|decl| match decl {
                Decl::Token(name, color) => Some((name.clone(), crate::themes::to_hex(*color))),
                Decl::Radius(_)
                | Decl::FontSize(_)
                | Decl::LineWidth(_)
                | Decl::GlassOpacity(_)
                | Decl::FontSans(_)
                | Decl::FontBody(_)
                | Decl::FontMono(_) => None,
            })
            .collect()
    }

    #[test]
    fn css_colours_parse() {
        assert_eq!(
            crate::themes::to_hex(parse_css_color("#abc").unwrap()),
            "#aabbcc"
        );
        assert_eq!(
            crate::themes::to_hex(parse_css_color("#a78bfa").unwrap()),
            "#a78bfa"
        );
        assert_eq!(
            crate::themes::to_hex(parse_css_color("rgb(167, 139, 250)").unwrap()),
            "#a78bfa"
        );
        assert_eq!(
            crate::themes::to_hex(parse_css_color("rgb(100% 0% 0% / 50%)").unwrap()),
            "#ff0000"
        );
        assert!((parse_css_color("rgba(0,0,0,0.5)").unwrap().a - 0.5).abs() < 0.01);
        assert_eq!(
            crate::themes::to_hex(parse_css_color("hsl(0, 100%, 50%)").unwrap()),
            "#ff0000"
        );
        assert_eq!(parse_css_color("transparent").unwrap().a, 0.0);
        assert!(parse_css_color("linear-gradient(red, blue)").is_none());
        assert!(parse_css_color("#12345").is_none());
        assert!(parse_css_color("var(--x)").is_none());
    }

    #[test]
    fn snippet_variables_and_selectors_map_to_tokens() {
        let parsed = snippet(
            ":root { --background-primary: #101018; --color-accent: #a78bfa; \
             --mv-syntax-keyword: #ff79c6; --mv-surface-raised: #222233; } \
             .sidebar { background-color: #181824; color: var(--color-accent); } \
             a { color: #8be9fd; }",
        );
        assert_eq!(parsed.warning_count, 0, "{:?}", parsed.warnings);
        let tokens = tokens_of(&parsed, Appearance::Dark);
        assert!(tokens.contains(&("bg".into(), "#101018".into())));
        assert!(tokens.contains(&("accent".into(), "#a78bfa".into())));
        assert!(tokens.contains(&("syntax.keyword".into(), "#ff79c6".into())));
        assert!(tokens.contains(&("surface_raised".into(), "#222233".into())));
        assert!(tokens.contains(&("surface".into(), "#181824".into())));
        // var() resolved against the :root definition.
        assert!(tokens.contains(&("text".into(), "#a78bfa".into())));
        assert!(tokens.contains(&("accent".into(), "#8be9fd".into())));
    }

    #[test]
    fn snippet_appearance_gating_and_knobs() {
        let parsed = snippet(
            ".theme-dark { --background-primary: #000000; } \
             .theme-light { --background-primary: #ffffff; } \
             :root { --radius: 4px; --font-text-size: 15px; --file-line-width: 640px; \
             --mv-glass-opacity: 30; }",
        );
        assert_eq!(parsed.warning_count, 0, "{:?}", parsed.warnings);
        assert_eq!(
            tokens_of(&parsed, Appearance::Dark),
            vec![("bg".to_string(), "#000000".to_string())]
        );
        assert_eq!(
            tokens_of(&parsed, Appearance::Light),
            vec![("bg".to_string(), "#ffffff".to_string())]
        );
        let decls: Vec<&Decl> = parsed.decls_for(Appearance::Dark).collect();
        assert!(decls.contains(&&Decl::Radius(4.0)));
        assert!(decls.contains(&&Decl::FontSize(15.0)));
        assert!(decls.contains(&&Decl::LineWidth(640.0)));
        assert!(decls.contains(&&Decl::GlassOpacity(30)));
    }

    #[test]
    fn snippet_unsupported_pieces_warn_not_vanish() {
        let parsed = snippet(
            "@import url(\"https://example.com/x.css\"); \
             @media (max-width: 600px) { body { color: red; } } \
             .cm-line:hover { color: red; } \
             body { background: linear-gradient(red, blue); transform: rotate(1deg); \
             --unknown-thing: 1; color: #eeeeee; }",
        );
        // @import, @media, unknown selector, gradient, transform,
        // unknown variable — each named, the good decl still lands.
        assert!(parsed.warning_count >= 6, "{:?}", parsed.warnings);
        assert!(tokens_of(&parsed, Appearance::Dark).contains(&("text".into(), "#eeeeee".into())));
    }

    #[test]
    fn snippet_var_fallback_and_cycle() {
        let parsed = snippet(
            ":root { --a: var(--b); --b: var(--a); } \
             body { color: var(--missing, #123456); background-color: var(--a); }",
        );
        assert!(tokens_of(&parsed, Appearance::Dark).contains(&("text".into(), "#123456".into())));
        assert!(parsed.warning_count >= 1, "{:?}", parsed.warnings);
    }

    #[test]
    fn user_theme_json_with_tokens() {
        let theme = parse_user_theme(
            r##"{"name":"Midnight","author":"MD","version":"1.0",
                 "base_theme":"MindVault Default Dark","accent_color":"#a78bfa",
                 "tokens":{"bg":"#101018","syntax.keyword":"#ff79c6",
                           "nope":"#ffffff","border":"junk"}}"##,
            "fallback",
            Scope::Vault,
            PathBuf::from("/v/midnight.json"),
        )
        .unwrap();
        assert_eq!(theme.id, "vault:midnight");
        assert_eq!(theme.custom.accent_color.as_deref(), Some("#a78bfa"));
        assert_eq!(theme.tokens.len(), 2);
        assert_eq!(theme.warnings.len(), 2, "{:?}", theme.warnings);
        // Name falls back to the file stem; garbage is an error.
        let unnamed = parse_user_theme("{}", "solar-paper", Scope::Global, PathBuf::new()).unwrap();
        assert_eq!(unnamed.name, "solar-paper");
        assert_eq!(unnamed.id, "global:solar-paper");
        assert!(parse_user_theme("not json", "x", Scope::Vault, PathBuf::new()).is_err());
    }

    #[test]
    fn scan_shadows_global_with_vault_and_reports_errors() {
        let root = std::env::temp_dir().join(format!(
            "mindvault-user-themes-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let vault = root.join("vault");
        let themes_dir = vault_style_dir(&vault, "themes");
        let snippets_dir = vault_style_dir(&vault, "snippets");
        std::fs::create_dir_all(&themes_dir).unwrap();
        std::fs::create_dir_all(&snippets_dir).unwrap();
        std::fs::write(
            themes_dir.join("midnight.json"),
            r##"{"name":"Midnight","tokens":{"bg":"#101018"}}"##,
        )
        .unwrap();
        std::fs::write(themes_dir.join("broken.json"), "{nope").unwrap();
        std::fs::write(
            snippets_dir.join("accent.css"),
            ":root { --color-accent: #ff79c6; }",
        )
        .unwrap();

        // A global theme of the same name is shadowed by the vault's.
        let global_root = root.join("config");
        let global_themes = global_root.join("themes");
        std::fs::create_dir_all(&global_themes).unwrap();
        std::fs::write(
            global_themes.join("midnight.json"),
            r##"{"name":"Midnight","tokens":{"bg":"#ffffff"}}"##,
        )
        .unwrap();
        let catalog = scan_in(Some(&vault), Some(&global_root));
        assert!(
            catalog
                .themes
                .iter()
                .any(|theme| theme.scope == Scope::Global && theme.shadowed)
        );
        assert!(catalog.theme("global:midnight").is_none());
        let midnight = catalog.theme("vault:midnight").expect("vault theme");
        assert_eq!(midnight.tokens.len(), 1);
        assert!(catalog.snippet("vault:accent").is_some());
        assert_eq!(catalog.errors.len(), 1);
        assert!(catalog.fingerprint != 0);

        // Layer: theme tokens first, snippet wins on accent.
        let layer = effective_layer(
            &catalog,
            Some("vault:midnight"),
            &["vault:accent".to_string()],
            Appearance::Dark,
        );
        assert_eq!(layer.tokens.len(), 2);
        assert_eq!(layer.tokens[0].0, "bg");
        assert_eq!(layer.tokens[1].0, "accent");

        // Install-from-file validates and copies.
        let source = root.join("elsewhere.json");
        std::fs::write(&source, r#"{"name":"Solar Paper"}"#).unwrap();
        let installed = install_theme_file(&source, &themes_dir).unwrap();
        assert_eq!(
            installed.file_name().and_then(|n| n.to_str()),
            Some("solar-paper.json")
        );
        assert!(
            scan_in(Some(&vault), Some(&global_root))
                .theme("vault:solar paper")
                .is_some()
        );
        let bad = root.join("bad.json");
        std::fs::write(&bad, "nope").unwrap();
        assert!(install_theme_file(&bad, &themes_dir).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn watcher_reports_style_file_changes() {
        let root = std::env::temp_dir().join(format!(
            "mindvault-style-watch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let snippets_dir = vault_style_dir(&root, "snippets");
        std::fs::create_dir_all(&snippets_dir).unwrap();
        let watcher = StyleWatcher::start(Some(&root)).unwrap();
        std::fs::write(snippets_dir.join("a.css"), "body { color: red; }").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut changed = false;
        while std::time::Instant::now() < deadline {
            if watcher.poll_changed() {
                changed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(changed, "watcher never reported the snippet write");
        let _ = std::fs::remove_dir_all(&root);
    }
}
