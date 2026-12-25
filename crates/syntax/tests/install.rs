//! What `install` puts into the registry.
//!
//! One sequential test: the registry is process-global, so under plain
//! `cargo test` (threads, not nextest processes) a parallel test that
//! installs first makes "nothing paints until install" unobservable.

use std::path::Path;
use syntax::registry::{self, Known};

#[test]
fn install_registry_lifecycle() {
    // Before install the registry names these languages and paints none.
    assert!(registry::ready().is_empty());
    assert_eq!(registry::of_tag("rs"), Some(Known::Named("rust")));

    syntax::grammars::install();

    assert_eq!(registry::of_tag("rs").map(Known::name), Some("rust"));
    assert!(registry::of_tag("rs").and_then(Known::lang).is_some());

    // Every row this build carries paints, and answers to its files.
    for lang in syntax::grammars::LANGS {
        let known = registry::of_tag(lang.name).expect("a carried row answers to its own name");
        assert!(
            known.lang().is_some(),
            "{} registered without a lang",
            lang.name
        );
    }
    assert_eq!(registry::ready().len(), syntax::grammars::LANGS.len());
    assert_eq!(
        registry::of_path(Path::new("src/main.rs")).map(Known::name),
        Some("rust")
    );
    assert!(syntax::highlight("fn main() {}", "rust").is_some_and(|spans| !spans.is_empty()));

    // Installing twice replaces the same rows rather than doubling them.
    let once = registry::names().len();
    syntax::grammars::install();
    assert_eq!(registry::names().len(), once);

    // A language no provider here carries stays named and unpainted.
    assert_eq!(registry::of_tag("svelte"), Some(Known::Named("svelte")));
    assert_eq!(
        registry::of_path(Path::new("routes/+page.svelte")),
        Some(Known::Named("svelte"))
    );
}
