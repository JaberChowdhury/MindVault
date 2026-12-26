//! Citation manager core: identifier parsing (DOI / arXiv / ISBN /
//! URL), metadata lookup against Crossref / arXiv / OpenLibrary,
//! BibTeX generation, `references.bib` append+dedupe, `[@citekey]`
//! insertion text and reference-list rendering.
//!
//! Fetching shells out to the system `curl` (the app's established
//! pattern) and only ever talks to the three fixed HTTPS API hosts
//! below — the identifier is percent-encoded into the path/query, so
//! there is no user-controlled host to SSRF. A bare URL has no
//! metadata API; it becomes a `@misc` entry from the URL plus a title
//! the caller supplies (the app reads it via the clipper extractor),
//! which is stated honestly in the entry (`howpublished`).
//!
//! Tests parse fixture JSON/XML; nothing here needs the network to
//! test.

use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Identifier {
    Doi(String),
    Arxiv(String),
    Isbn(String),
    Url(String),
}

impl Identifier {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Doi(_) => "DOI",
            Self::Arxiv(_) => "arXiv",
            Self::Isbn(_) => "ISBN",
            Self::Url(_) => "URL",
        }
    }
}

/// Parse user input into an identifier. Accepts `doi:10.…`,
/// `https://doi.org/10.…`, bare `10.…/…`, `arXiv:2401.01234v2`,
/// `https://arxiv.org/abs/…`, old-style `hep-th/9901001`,
/// `ISBN 978-0-13-468599-1` (checksum-validated), and http(s) URLs.
pub fn parse_identifier(input: &str) -> Result<Identifier, String> {
    let input = input.trim().trim_matches(|c| c == '<' || c == '>');
    if input.is_empty() {
        return Err("Enter a DOI, arXiv id, ISBN or URL".to_string());
    }
    let lower = input.to_ascii_lowercase();
    // DOI forms.
    for prefix in [
        "doi:",
        "https://doi.org/",
        "http://doi.org/",
        "https://dx.doi.org/",
    ] {
        if lower.starts_with(prefix) {
            return doi(&input[prefix.len()..]);
        }
    }
    if lower.starts_with("10.") && input.contains('/') {
        return doi(input);
    }
    // arXiv forms.
    for prefix in [
        "arxiv:",
        "https://arxiv.org/abs/",
        "http://arxiv.org/abs/",
        "https://arxiv.org/pdf/",
    ] {
        if lower.starts_with(prefix) {
            return arxiv(&input[prefix.len()..]);
        }
    }
    if is_arxiv_id(input) {
        return arxiv(input);
    }
    // ISBN forms.
    let isbn_candidate = lower
        .strip_prefix("isbn")
        .map(|rest| rest.trim_start_matches([':', ' ', '-']))
        .unwrap_or(input);
    if let Some(isbn) = normalize_isbn(isbn_candidate) {
        return Ok(Identifier::Isbn(isbn));
    }
    if lower.starts_with("isbn") {
        return Err(format!("Not a valid ISBN (checksum failed?): {input}"));
    }
    // URL.
    if lower.starts_with("https://") || lower.starts_with("http://") {
        if input.chars().any(|c| c.is_control() || c == ' ') {
            return Err(format!("Not a valid URL: {input}"));
        }
        return Ok(Identifier::Url(input.to_string()));
    }
    Err(format!(
        "Could not recognise “{input}” as a DOI, arXiv id, ISBN or URL"
    ))
}

fn doi(raw: &str) -> Result<Identifier, String> {
    let raw = raw.trim().trim_end_matches(['.', ',']);
    let valid = raw.starts_with("10.")
        && raw.split_once('/').is_some_and(|(registrant, suffix)| {
            registrant.len() > 3
                && registrant[3..].chars().all(|c| c.is_ascii_digit())
                && !suffix.is_empty()
                && !suffix.chars().any(|c| c.is_control() || c == ' ')
        });
    if valid {
        Ok(Identifier::Doi(raw.to_string()))
    } else {
        Err(format!("Not a valid DOI: {raw}"))
    }
}

fn is_arxiv_id(input: &str) -> bool {
    let base = strip_arxiv_version(input);
    // New style YYMM.NNNNN (4-5 digits after the dot).
    if let Some((yymm, num)) = base.split_once('.') {
        return yymm.len() == 4
            && yymm.chars().all(|c| c.is_ascii_digit())
            && (4..=5).contains(&num.len())
            && num.chars().all(|c| c.is_ascii_digit());
    }
    // Old style archive/YYMMNNN, e.g. hep-th/9901001, math.GT/0309136.
    if let Some((archive, num)) = base.split_once('/') {
        return !archive.is_empty()
            && archive
                .chars()
                .all(|c| c.is_ascii_alphabetic() || c == '-' || c == '.')
            && num.len() == 7
            && num.chars().all(|c| c.is_ascii_digit());
    }
    false
}

fn strip_arxiv_version(input: &str) -> &str {
    let input = input.trim().trim_end_matches(".pdf");
    match input.rfind('v') {
        Some(at)
            if at > 0
                && input[at + 1..].chars().all(|c| c.is_ascii_digit())
                && at + 1 < input.len() =>
        {
            &input[..at]
        }
        _ => input,
    }
}

fn arxiv(raw: &str) -> Result<Identifier, String> {
    let id = strip_arxiv_version(raw.trim());
    if is_arxiv_id(id) {
        Ok(Identifier::Arxiv(id.to_string()))
    } else {
        Err(format!("Not a valid arXiv id: {raw}"))
    }
}

/// Normalise + checksum-validate an ISBN-10 or ISBN-13.
pub fn normalize_isbn(raw: &str) -> Option<String> {
    let digits: String = raw
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == 'X' || *c == 'x')
        .collect::<String>()
        .to_ascii_uppercase();
    // Only accept when the input was digits/hyphens/spaces (plus X):
    // a random word containing digits is not an ISBN.
    if raw
        .chars()
        .any(|c| !(c.is_ascii_digit() || matches!(c, '-' | ' ' | 'X' | 'x')))
    {
        return None;
    }
    match digits.len() {
        10 => {
            let sum: u32 = digits
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    let value = if c == 'X' {
                        10
                    } else {
                        c.to_digit(10).unwrap_or(0)
                    };
                    (10 - i as u32) * value
                })
                .sum();
            (sum % 11 == 0).then_some(digits)
        }
        13 => {
            if !(digits.starts_with("978") || digits.starts_with("979")) {
                return None;
            }
            let sum: u32 = digits
                .chars()
                .enumerate()
                .map(|(i, c)| c.to_digit(10).unwrap_or(0) * if i % 2 == 0 { 1 } else { 3 })
                .sum();
            (sum % 10 == 0).then_some(digits)
        }
        _ => None,
    }
}

// ---- reference model ----------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reference {
    /// BibTeX entry type: article / book / misc / inproceedings…
    pub kind: String,
    pub title: String,
    pub authors: Vec<String>,
    pub year: Option<u32>,
    pub venue: Option<String>,
    pub publisher: Option<String>,
    pub doi: Option<String>,
    pub arxiv: Option<String>,
    pub isbn: Option<String>,
    pub url: Option<String>,
    pub pages: Option<String>,
    pub volume: Option<String>,
    pub abstract_text: Option<String>,
}

impl Reference {
    /// `smith2024attention` — first author's surname + year + first
    /// significant title word, disambiguated against `existing`.
    pub fn citekey(&self, existing: &BTreeSet<String>) -> String {
        let surname = self
            .authors
            .first()
            .map(|author| {
                author
                    .rsplit(|c: char| c.is_whitespace() || c == ',')
                    .find(|part| !part.is_empty())
                    .unwrap_or("anon")
                    .to_string()
            })
            .unwrap_or_else(|| "anon".to_string());
        let surname: String = surname
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .collect::<String>()
            .to_ascii_lowercase();
        let year = self.year.map(|year| year.to_string()).unwrap_or_default();
        const STOP: &[&str] = &[
            "the", "a", "an", "on", "of", "for", "and", "to", "in", "with",
        ];
        let word = self
            .title
            .split(|c: char| !c.is_ascii_alphanumeric())
            .map(|word| word.to_ascii_lowercase())
            .find(|word| word.len() > 2 && !STOP.contains(&word.as_str()))
            .unwrap_or_else(|| "untitled".to_string());
        let base = format!("{surname}{year}{word}");
        if !existing.contains(&base) {
            return base;
        }
        for suffix in ('a'..='z').chain('A'..='Z') {
            let candidate = format!("{base}{suffix}");
            if !existing.contains(&candidate) {
                return candidate;
            }
        }
        format!("{base}x")
    }

    pub fn bibtex(&self, citekey: &str) -> String {
        let mut fields: Vec<(&str, String)> = Vec::new();
        if !self.authors.is_empty() {
            fields.push(("author", self.authors.join(" and ")));
        }
        fields.push(("title", self.title.clone()));
        if let Some(year) = self.year {
            fields.push(("year", year.to_string()));
        }
        if let Some(venue) = &self.venue {
            let name = if self.kind == "inproceedings" {
                "booktitle"
            } else {
                "journal"
            };
            fields.push((name, venue.clone()));
        }
        if let Some(publisher) = &self.publisher {
            fields.push(("publisher", publisher.clone()));
        }
        if let Some(volume) = &self.volume {
            fields.push(("volume", volume.clone()));
        }
        if let Some(pages) = &self.pages {
            fields.push(("pages", pages.clone()));
        }
        if let Some(doi) = &self.doi {
            fields.push(("doi", doi.clone()));
        }
        if let Some(arxiv) = &self.arxiv {
            fields.push(("eprint", arxiv.clone()));
            fields.push(("archivePrefix", "arXiv".to_string()));
        }
        if let Some(isbn) = &self.isbn {
            fields.push(("isbn", isbn.clone()));
        }
        if let Some(url) = &self.url {
            fields.push(("url", url.clone()));
        }
        let mut out = format!("@{}{{{citekey},\n", self.kind);
        for (name, value) in fields {
            out.push_str(&format!("  {name} = {{{}}},\n", escape_bibtex(&value)));
        }
        out.push_str("}\n");
        out
    }

    /// One-line human reference for the rendered list.
    pub fn formatted(&self) -> String {
        let mut out = String::new();
        if !self.authors.is_empty() {
            out.push_str(&self.authors.join(", "));
            out.push_str(". ");
        }
        if let Some(year) = self.year {
            out.push_str(&format!("({year}). "));
        }
        out.push_str(&self.title);
        if !self.title.ends_with('.') {
            out.push('.');
        }
        if let Some(venue) = &self.venue {
            out.push_str(&format!(" *{venue}*."));
        }
        if let Some(doi) = &self.doi {
            out.push_str(&format!(" https://doi.org/{doi}"));
        } else if let Some(arxiv) = &self.arxiv {
            out.push_str(&format!(" https://arxiv.org/abs/{arxiv}"));
        } else if let Some(url) = &self.url {
            out.push_str(&format!(" <{url}>"));
        }
        out
    }
}

fn escape_bibtex(value: &str) -> String {
    value
        .replace(['\\', '{', '}'], "")
        .replace('&', "\\&")
        .replace('%', "\\%")
        .replace('#', "\\#")
        .replace('_', "\\_")
}

/// A `@misc` entry for a bare URL (no metadata API exists for it).
pub fn reference_from_url(url: &str, title: Option<&str>, year: Option<u32>) -> Reference {
    Reference {
        kind: "misc".to_string(),
        title: title
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .unwrap_or(url)
            .to_string(),
        year,
        url: Some(url.to_string()),
        ..Reference::default()
    }
}

// ---- references.bib -----------------------------------------------------------

/// Citekeys already in a `.bib` file's text.
pub fn bib_keys(bib: &str) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    let mut rest = bib;
    while let Some(at) = rest.find('@') {
        rest = &rest[at + 1..];
        let Some(open) = rest.find('{') else { break };
        let kind = &rest[..open];
        if kind.chars().all(|c| c.is_ascii_alphabetic()) && !kind.is_empty() {
            let after = &rest[open + 1..];
            let key = after.split([',', '\n']).next().unwrap_or("").trim();
            if !key.is_empty() {
                keys.insert(key.to_string());
            }
            rest = after;
        }
    }
    keys
}

/// Whether `bib` already holds this work (same DOI/arXiv/ISBN),
/// returning its existing citekey.
pub fn bib_find(bib: &str, reference: &Reference) -> Option<String> {
    let needles: Vec<String> = [
        reference.doi.as_ref().map(|doi| doi.to_ascii_lowercase()),
        reference.arxiv.clone(),
        reference.isbn.clone(),
    ]
    .into_iter()
    .flatten()
    .collect();
    if needles.is_empty() {
        return None;
    }
    // Walk entries; an entry matches if any needle appears in it.
    let mut rest = bib;
    while let Some(at) = rest.find('@') {
        rest = &rest[at..];
        let end = entry_end(rest);
        let entry = &rest[..end];
        let lower = entry.to_ascii_lowercase();
        if needles
            .iter()
            .any(|needle| lower.contains(&needle.to_ascii_lowercase()))
        {
            let open = entry.find('{')?;
            let key = entry[open + 1..].split(',').next()?.trim();
            return Some(key.to_string());
        }
        rest = &rest[end..];
    }
    None
}

fn entry_end(entry: &str) -> usize {
    let mut depth = 0i32;
    for (index, ch) in entry.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
    }
    entry.len()
}

/// Append `reference` to `bib` text unless already present.
/// Returns `(new_text, citekey, added)`.
pub fn append_bib(bib: &str, reference: &Reference) -> (String, String, bool) {
    if let Some(existing) = bib_find(bib, reference) {
        return (bib.to_string(), existing, false);
    }
    let citekey = reference.citekey(&bib_keys(bib));
    let mut out = bib.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(&reference.bibtex(&citekey));
    (out, citekey, true)
}

/// Citekeys cited in a note: `[@key]`, `[@a; @b]`, `[-@key]`.
pub fn cited_keys(markdown: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    let mut rest = markdown;
    while let Some(at) = rest.find("[@") {
        rest = &rest[at + 1..];
        let Some(close) = rest.find(']') else { break };
        for part in rest[..close].split(';') {
            let part = part.trim().trim_start_matches('-');
            if let Some(key) = part.strip_prefix('@') {
                let key: String = key
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.'))
                    .collect();
                if !key.is_empty() && !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        rest = &rest[close..];
    }
    // Also bare [-@key] / [@key] handled above; narrative @key is
    // deliberately not guessed (emails, handles).
    keys
}

/// Parse the fields of one bib entry back into a [`Reference`]
/// (enough to render the list; not a full BibTeX parser).
pub fn parse_bib_entry(entry: &str) -> Option<(String, Reference)> {
    let at = entry.find('@')?;
    let entry = &entry[at + 1..];
    let open = entry.find('{')?;
    let kind = entry[..open].trim().to_ascii_lowercase();
    let body = &entry[open + 1..];
    let citekey = body.split(',').next()?.trim().to_string();
    let field = |name: &str| -> Option<String> {
        let lower = body.to_ascii_lowercase();
        let mut search = lower.as_str();
        loop {
            let pos = search.find(name)?;
            let after = &search[pos + name.len()..];
            let boundary = pos == 0
                || !search[..pos]
                    .chars()
                    .last()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            if boundary {
                let after = after.trim_start();
                if let Some(value) = after.strip_prefix('=') {
                    let value = value.trim_start();
                    if let Some(braced) = value.strip_prefix('{') {
                        // Original-case slice at the same offset.
                        let offset = body.len() - value.len() + 1;
                        let original = &body[offset..];
                        let mut depth = 1i32;
                        for (index, ch) in original.char_indices() {
                            match ch {
                                '{' => depth += 1,
                                '}' => {
                                    depth -= 1;
                                    if depth == 0 {
                                        return Some(
                                            original[..index]
                                                .replace("\\&", "&")
                                                .replace("\\%", "%")
                                                .replace("\\#", "#")
                                                .replace("\\_", "_")
                                                .trim()
                                                .to_string(),
                                        );
                                    }
                                }
                                _ => {}
                            }
                        }
                        return Some(braced.trim().to_string());
                    }
                    return value
                        .split([',', '\n'])
                        .next()
                        .map(|v| v.trim().trim_matches('"').to_string());
                }
            }
            search = &search[pos + name.len()..];
        }
    };
    let reference = Reference {
        kind,
        title: field("title").unwrap_or_default(),
        authors: field("author")
            .map(|authors| {
                authors
                    .split(" and ")
                    .map(|author| author.trim().to_string())
                    .filter(|author| !author.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        year: field("year").and_then(|year| year.parse().ok()),
        venue: field("journal").or_else(|| field("booktitle")),
        publisher: field("publisher"),
        doi: field("doi"),
        arxiv: field("eprint"),
        isbn: field("isbn"),
        url: field("url"),
        pages: field("pages"),
        volume: field("volume"),
        abstract_text: None,
    };
    Some((citekey, reference))
}

/// Render a `## References` list for the keys cited in `markdown`,
/// resolved against `bib`. Missing keys are listed honestly.
pub fn reference_list(markdown: &str, bib: &str) -> String {
    let keys = cited_keys(markdown);
    if keys.is_empty() {
        return "No citations ([@citekey]) found in this note.".to_string();
    }
    let mut entries: std::collections::HashMap<String, Reference> = Default::default();
    let mut rest = bib;
    while let Some(at) = rest.find('@') {
        rest = &rest[at..];
        let end = entry_end(rest);
        if let Some((key, reference)) = parse_bib_entry(&rest[..end]) {
            entries.insert(key, reference);
        }
        rest = &rest[end.max(1)..];
    }
    let mut out = String::from("## References\n\n");
    for key in &keys {
        match entries.get(key) {
            Some(reference) => out.push_str(&format!("- [@{key}] {}\n", reference.formatted())),
            None => out.push_str(&format!("- [@{key}] *(missing from references.bib)*\n")),
        }
    }
    out
}

// ---- metadata APIs --------------------------------------------------------------

/// The fixed API URL for an identifier (`None` for bare URLs).
pub fn api_url(identifier: &Identifier) -> Option<String> {
    match identifier {
        Identifier::Doi(doi) => Some(format!(
            "https://api.crossref.org/works/{}",
            percent_encode(doi)
        )),
        Identifier::Arxiv(id) => Some(format!(
            "https://export.arxiv.org/api/query?id_list={}",
            percent_encode(id)
        )),
        Identifier::Isbn(isbn) => Some(format!(
            "https://openlibrary.org/isbn/{}.json",
            percent_encode(isbn)
        )),
        Identifier::Url(_) => None,
    }
}

pub fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Fetch metadata for a DOI/arXiv/ISBN via curl (fixed HTTPS hosts,
/// capped). URL identifiers return an error — the caller builds
/// those from the page title instead.
pub fn fetch_reference(identifier: &Identifier) -> Result<Reference, String> {
    let url = api_url(identifier).ok_or("URLs have no metadata API")?;
    let body = curl_get(&url)?;
    match identifier {
        Identifier::Doi(doi) => parse_crossref(&body).map(|mut reference| {
            reference.doi.get_or_insert_with(|| doi.clone());
            reference
        }),
        Identifier::Arxiv(id) => parse_arxiv_atom(&body).map(|mut reference| {
            reference.arxiv.get_or_insert_with(|| id.clone());
            reference
        }),
        Identifier::Isbn(isbn) => parse_openlibrary(&body).map(|mut reference| {
            reference.isbn.get_or_insert_with(|| isbn.clone());
            reference
        }),
        Identifier::Url(_) => Err("URLs have no metadata API".to_string()),
    }
}

fn curl_get(url: &str) -> Result<String, String> {
    let output = std::process::Command::new("curl")
        .args([
            "-q",
            "-sSL",
            "--compressed",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "3",
            "--connect-timeout",
            "8",
            "--max-time",
            "20",
            "--max-filesize",
            "2097152",
            "-A",
            "MindVault/0.1 (citations; mailto:mindvault@example.invalid)",
            "-H",
            "Accept: application/json, application/atom+xml",
            "-w",
            "\n%{http_code}",
            "--",
            url,
        ])
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "curl is not installed; citations fetch with the system curl".to_string()
            } else {
                format!("Could not run curl: {error}")
            }
        })?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (body, status) = match stdout.rsplit_once('\n') {
        Some((body, code)) => (body.to_string(), code.trim().parse::<u32>().unwrap_or(0)),
        None => (stdout.into_owned(), 0),
    };
    if status == 404 {
        return Err("Not found in the metadata database".to_string());
    }
    if !(200..300).contains(&status) {
        return Err(format!("Metadata lookup failed (HTTP {status})"));
    }
    Ok(body)
}

pub fn parse_crossref(json: &str) -> Result<Reference, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|error| format!("Bad Crossref response: {error}"))?;
    let work = value.get("message").unwrap_or(&value);
    let title = work
        .get("title")
        .and_then(|title| title.get(0))
        .and_then(|title| title.as_str())
        .ok_or("Crossref response has no title")?
        .trim()
        .to_string();
    let authors = work
        .get("author")
        .and_then(|authors| authors.as_array())
        .map(|authors| {
            authors
                .iter()
                .filter_map(|author| {
                    let family = author.get("family").and_then(|v| v.as_str());
                    let given = author.get("given").and_then(|v| v.as_str());
                    match (given, family) {
                        (Some(given), Some(family)) => Some(format!("{given} {family}")),
                        (None, Some(family)) => Some(family.to_string()),
                        (Some(given), None) => Some(given.to_string()),
                        (None, None) => author
                            .get("name")
                            .and_then(|v| v.as_str())
                            .map(str::to_string),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let year = ["published-print", "published-online", "issued", "created"]
        .iter()
        .find_map(|key| {
            work.get(key)?
                .get("date-parts")?
                .get(0)?
                .get(0)?
                .as_u64()
                .map(|year| year as u32)
        });
    let kind = match work.get("type").and_then(|v| v.as_str()).unwrap_or("") {
        "journal-article" | "posted-content" => "article",
        "proceedings-article" => "inproceedings",
        "book" | "monograph" | "edited-book" => "book",
        "book-chapter" => "incollection",
        _ => "misc",
    }
    .to_string();
    let text = |key: &str| {
        work.get(key)
            .and_then(|value| value.as_str())
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    Ok(Reference {
        kind,
        title,
        authors,
        year,
        venue: work
            .get("container-title")
            .and_then(|venue| venue.get(0))
            .and_then(|venue| venue.as_str())
            .map(|venue| venue.trim().to_string()),
        publisher: text("publisher"),
        doi: text("DOI"),
        arxiv: None,
        isbn: work
            .get("ISBN")
            .and_then(|isbn| isbn.get(0))
            .and_then(|isbn| isbn.as_str())
            .map(str::to_string),
        url: text("URL"),
        pages: text("page"),
        volume: text("volume"),
        abstract_text: text("abstract"),
    })
}

pub fn parse_arxiv_atom(xml: &str) -> Result<Reference, String> {
    // The feed's first <entry> is the paper; feed-level title/id come
    // before it, so scope everything to the entry.
    let entry_start = xml
        .find("<entry>")
        .ok_or("arXiv response has no entry (unknown id?)")?;
    let entry = &xml[entry_start..];
    let title = xml_tag(entry, "title")
        .ok_or("arXiv entry has no title")?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if title.is_empty() {
        return Err("arXiv entry has no title".to_string());
    }
    let mut authors = Vec::new();
    let mut rest = entry;
    while let Some(at) = rest.find("<author>") {
        rest = &rest[at..];
        if let Some(name) = xml_tag(rest, "name") {
            authors.push(name.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        rest = &rest[8..];
    }
    let year = xml_tag(entry, "published")
        .and_then(|published| published.get(..4).and_then(|y| y.parse().ok()));
    let arxiv = xml_tag(entry, "id").and_then(|id| {
        id.rsplit("/abs/")
            .next()
            .map(|id| strip_arxiv_version(id.trim()).to_string())
    });
    Ok(Reference {
        kind: "article".to_string(),
        title,
        authors,
        year,
        venue: Some("arXiv preprint".to_string()),
        doi: xml_tag(entry, "arxiv:doi"),
        arxiv,
        url: xml_tag(entry, "id"),
        abstract_text: xml_tag(entry, "summary")
            .map(|summary| summary.split_whitespace().collect::<Vec<_>>().join(" ")),
        ..Reference::default()
    })
}

fn xml_tag(xml: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    let text = xml[start..end]
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"");
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

pub fn parse_openlibrary(json: &str) -> Result<Reference, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|error| format!("Bad OpenLibrary response: {error}"))?;
    let title = value
        .get("title")
        .and_then(|title| title.as_str())
        .ok_or("OpenLibrary response has no title")?
        .trim()
        .to_string();
    // Authors are key references ("/authors/OL…A") without names in
    // this endpoint; only inline names are usable without a second
    // fetch per author, so key-only authors are honestly omitted.
    let authors = value
        .get("authors")
        .and_then(|authors| authors.as_array())
        .map(|authors| {
            authors
                .iter()
                .filter_map(|author| {
                    author
                        .get("name")
                        .and_then(|name| name.as_str())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let year = value
        .get("publish_date")
        .and_then(|date| date.as_str())
        .and_then(|date| {
            date.split(|c: char| !c.is_ascii_digit())
                .find(|part| part.len() == 4)
                .and_then(|year| year.parse().ok())
        });
    let publisher = value
        .get("publishers")
        .and_then(|publishers| publishers.get(0))
        .and_then(|publisher| publisher.as_str())
        .map(str::to_string);
    Ok(Reference {
        kind: "book".to_string(),
        title,
        authors,
        year,
        publisher,
        ..Reference::default()
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn parses_identifiers() {
        assert_eq!(
            parse_identifier("10.1038/s41586-020-2649-2").unwrap(),
            Identifier::Doi("10.1038/s41586-020-2649-2".into())
        );
        assert_eq!(
            parse_identifier("https://doi.org/10.1145/3292500.3330701").unwrap(),
            Identifier::Doi("10.1145/3292500.3330701".into())
        );
        assert_eq!(
            parse_identifier("arXiv:1706.03762v5").unwrap(),
            Identifier::Arxiv("1706.03762".into())
        );
        assert_eq!(
            parse_identifier("hep-th/9901001").unwrap(),
            Identifier::Arxiv("hep-th/9901001".into())
        );
        assert_eq!(
            parse_identifier("ISBN 978-0-13-468599-1").unwrap(),
            Identifier::Isbn("9780134685991".into())
        );
        assert_eq!(
            parse_identifier("0-306-40615-2").unwrap(),
            Identifier::Isbn("0306406152".into())
        );
        assert!(parse_identifier("978-0-13-468599-2").is_err());
        assert_eq!(
            parse_identifier("https://example.com/post").unwrap(),
            Identifier::Url("https://example.com/post".into())
        );
        assert!(parse_identifier("hello world").is_err());
        assert!(parse_identifier("10.1").is_err());
    }

    const CROSSREF: &str = r#"{"message":{"type":"journal-article",
      "title":["Attention Is All You Need"],
      "author":[{"given":"Ashish","family":"Vaswani"},{"given":"Noam","family":"Shazeer"}],
      "container-title":["Advances in Neural Information Processing Systems"],
      "issued":{"date-parts":[[2017,6,12]]},
      "DOI":"10.48550/arXiv.1706.03762","page":"5998-6008","volume":"30",
      "publisher":"Curran Associates","URL":"https://doi.org/10.48550/arXiv.1706.03762"}}"#;

    #[test]
    fn crossref_fixture_to_bibtex() {
        let reference = parse_crossref(CROSSREF).unwrap();
        assert_eq!(reference.title, "Attention Is All You Need");
        assert_eq!(reference.authors.len(), 2);
        assert_eq!(reference.year, Some(2017));
        let key = reference.citekey(&BTreeSet::new());
        assert_eq!(key, "vaswani2017attention");
        let bib = reference.bibtex(&key);
        assert!(bib.starts_with("@article{vaswani2017attention,"));
        assert!(bib.contains("author = {Ashish Vaswani and Noam Shazeer}"));
        assert!(bib.contains("doi = {10.48550/arXiv.1706.03762}"));
        // Collision disambiguates.
        let taken = BTreeSet::from([key.clone()]);
        assert_eq!(reference.citekey(&taken), "vaswani2017attentiona");
    }

    const ARXIV: &str = r#"<?xml version="1.0"?><feed>
      <title>arXiv Query</title><entry>
      <id>http://arxiv.org/abs/1706.03762v5</id>
      <title>Attention Is All You Need</title>
      <summary>The dominant sequence transduction models are based on complex recurrent networks.</summary>
      <published>2017-06-12T17:57:34Z</published>
      <author><name>Ashish Vaswani</name></author>
      <author><name>Noam Shazeer</name></author>
      </entry></feed>"#;

    #[test]
    fn arxiv_fixture() {
        let reference = parse_arxiv_atom(ARXIV).unwrap();
        assert_eq!(reference.title, "Attention Is All You Need");
        assert_eq!(reference.arxiv.as_deref(), Some("1706.03762"));
        assert_eq!(reference.year, Some(2017));
        assert!(reference.bibtex("k").contains("eprint = {1706.03762}"));
    }

    #[test]
    fn openlibrary_fixture() {
        let reference = parse_openlibrary(
            r#"{"title":"Effective Java","publish_date":"December 27, 2017",
                "publishers":["Addison-Wesley"],"authors":[{"key":"/authors/OL1A"}]}"#,
        )
        .unwrap();
        assert_eq!(reference.kind, "book");
        assert_eq!(reference.year, Some(2017));
        assert!(reference.authors.is_empty()); // key-only: honestly omitted
    }

    #[test]
    fn append_bib_dedupes_by_doi() {
        let reference = parse_crossref(CROSSREF).unwrap();
        let (bib, key, added) = append_bib("", &reference);
        assert!(added);
        let (bib2, key2, added2) = append_bib(&bib, &reference);
        assert!(!added2);
        assert_eq!(key, key2);
        assert_eq!(bib, bib2);
        assert_eq!(bib_keys(&bib), BTreeSet::from([key]));
    }

    #[test]
    fn cited_keys_and_reference_list() {
        let reference = parse_crossref(CROSSREF).unwrap();
        let (bib, key, _) = append_bib("", &reference);
        let note = format!("Transformers [@{key}] and more [@{key}; @missing2020x].");
        assert_eq!(
            cited_keys(&note),
            vec![key.clone(), "missing2020x".to_string()]
        );
        let list = reference_list(&note, &bib);
        assert!(list.contains("Ashish Vaswani, Noam Shazeer. (2017). Attention Is All You Need."));
        assert!(list.contains("missing from references.bib"));
    }

    #[test]
    fn api_urls_are_fixed_hosts() {
        assert_eq!(
            api_url(&Identifier::Doi("10.1/a b".into())).unwrap(),
            "https://api.crossref.org/works/10.1%2Fa%20b"
        );
        assert!(api_url(&Identifier::Url("https://example.com".into())).is_none());
    }
}
