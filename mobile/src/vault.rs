//! The app-private vault: plain `.md` files under one directory, the same
//! shape a desktop MindVault vault has, so notes stay portable files.
//!
//! The directory comes from gpui-mobile's `path_provider` documents dir on
//! device. External vaults (Android SAF folders, iCloud containers) are NOT
//! supported yet — gpui-mobile's picker imports copies — so nothing here
//! pretends otherwise; see `mobile/README.md`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq)]
pub struct NoteMeta {
    /// Path relative to the vault root, e.g. `Ideas/First note.md`.
    pub rel_path: PathBuf,
    pub title: String,
    pub excerpt: String,
    /// Folder relative to the root (`""` at the top level).
    pub folder: String,
    pub modified: Option<SystemTime>,
}

impl NoteMeta {
    pub fn display_folder(&self) -> &str {
        if self.folder.is_empty() {
            "Vault"
        } else {
            &self.folder
        }
    }
}

pub struct Vault {
    root: PathBuf,
}

impl Vault {
    /// Open (creating if needed) the vault at `root`, seeding sample notes
    /// on first run so the app is never an empty list.
    pub fn open(root: PathBuf) -> std::io::Result<Self> {
        fs::create_dir_all(&root)?;
        let vault = Self { root };
        if vault.notes().is_empty() {
            vault.seed()?;
        }
        Ok(vault)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn seed(&self) -> std::io::Result<()> {
        self.write_note(
            Path::new("Welcome to MindVault.md"),
            "# Welcome to MindVault\n\n\
             Your notes are plain **markdown files** in this app's private \
             vault — the same format the desktop app uses.\n\n\
             - Tap a note to read it\n\
             - Long-press a note for its menu\n\
             - Pinch in a note to zoom the text\n\
             - Swipe from the left edge to go back\n\n\
             ## Tasks\n\n\
             - [x] Open MindVault on your phone\n\
             - [ ] Capture a first thought\n\
             - [ ] Search for `markdown`\n\n\
             ```rust\n\
             fn main() { println!(\"hello, vault\"); }\n\
             ```\n\n\
             Links work too: [MindVault](https://github.com/JaberChowdhury/MindVault).\n",
        )?;
        self.write_note(
            Path::new("Ideas/Capture quickly.md"),
            "# Capture quickly\n\n\
             The Capture tab is for getting a thought down before it leaves. \
             Give it a title, write, save — it lands in the vault as a file.\n",
        )?;
        self.write_note(
            Path::new("Ideas/Reading on mobile.md"),
            "# Reading on mobile\n\n\
             Headings, lists, tasks, code and links render on the phone. \
             Diagrams and tables show their source for now — an honest stub, \
             not a silent omission.\n\n\
             1. First\n2. Second\n3. Third\n",
        )?;
        Ok(())
    }

    /// Every `.md` note in the vault (hidden dirs such as `.trash` skipped),
    /// most recently modified first.
    pub fn notes(&self) -> Vec<NoteMeta> {
        let mut out = Vec::new();
        collect(&self.root, &self.root, &mut out);
        out.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.title.cmp(&b.title)));
        out
    }

    /// Folder names (relative, `/`-joined), sorted. The drawer list.
    pub fn folders(&self) -> Vec<String> {
        let mut folders: Vec<String> = self
            .notes()
            .into_iter()
            .map(|n| n.folder)
            .filter(|f| !f.is_empty())
            .collect();
        folders.sort();
        folders.dedup();
        folders
    }

    pub fn read(&self, rel: &Path) -> std::io::Result<String> {
        fs::read_to_string(self.root.join(rel))
    }

    /// Atomic save: write a temp file in the same directory, fsync, rename
    /// over the note. A crash mid-save leaves the old note intact.
    pub fn write_note(&self, rel: &Path, body: &str) -> std::io::Result<()> {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("md.tmp");
        {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(body.as_bytes())?;
            file.sync_all()?;
        }
        fs::rename(&tmp, &path)
    }

    /// Create a note from a title, de-duplicating the file name
    /// (`Title.md`, `Title 2.md`, …). Returns the relative path.
    pub fn create(&self, title: &str, body: &str) -> std::io::Result<PathBuf> {
        let stem = sanitize_title(title);
        let mut candidate = PathBuf::from(format!("{stem}.md"));
        let mut n = 2;
        while self.root.join(&candidate).exists() {
            candidate = PathBuf::from(format!("{stem} {n}.md"));
            n += 1;
        }
        let content = if body.trim().is_empty() {
            format!("# {stem}\n")
        } else if body.starts_with('#') {
            body.to_string()
        } else {
            format!("# {stem}\n\n{body}")
        };
        self.write_note(&candidate, &content)?;
        Ok(candidate)
    }

    /// Move a note into `.trash/` (never a permanent delete from mobile).
    pub fn trash(&self, rel: &Path) -> std::io::Result<()> {
        let trash = self.root.join(".trash");
        fs::create_dir_all(&trash)?;
        let name = rel.file_name().unwrap_or_default();
        let mut dest = trash.join(name);
        let mut n = 2;
        while dest.exists() {
            let stem = Path::new(name)
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy();
            dest = trash.join(format!("{stem} {n}.md"));
            n += 1;
        }
        fs::rename(self.root.join(rel), dest)
    }

    /// Title + body search, case-insensitive. Empty query matches all.
    pub fn search(&self, query: &str) -> Vec<NoteMeta> {
        let q = query.trim().to_lowercase();
        self.notes()
            .into_iter()
            .filter(|note| {
                q.is_empty()
                    || note.title.to_lowercase().contains(&q)
                    || self
                        .read(&note.rel_path)
                        .map(|body| body.to_lowercase().contains(&q))
                        .unwrap_or(false)
            })
            .collect()
    }
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<NoteMeta>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, out);
        } else if path.extension().is_some_and(|e| e == "md") {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
            let body = fs::read_to_string(&path).unwrap_or_default();
            let folder = rel
                .parent()
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            out.push(NoteMeta {
                title: title_of(&rel, &body),
                excerpt: excerpt_of(&body),
                folder,
                modified: entry.metadata().and_then(|m| m.modified()).ok(),
                rel_path: rel,
            });
        }
    }
}

/// First `# heading`, else the file stem.
pub fn title_of(rel: &Path, body: &str) -> String {
    for line in body.lines() {
        let line = line.trim();
        if let Some(heading) = line.strip_prefix("# ") {
            let heading = heading.trim();
            if !heading.is_empty() {
                return heading.to_string();
            }
        }
        if !line.is_empty() {
            break;
        }
    }
    rel.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "Untitled".to_string())
}

/// First prose line after any heading, markdown markers stripped, truncated.
pub fn excerpt_of(body: &str) -> String {
    for line in body.lines() {
        if line.trim_start().starts_with('#') {
            continue; // the title already shows in the row
        }
        let line = line.trim().trim_start_matches(['-', '*', '>', ' ']);
        if line.is_empty() || line.starts_with("```") {
            continue;
        }
        let clean: String = line.chars().filter(|c| !matches!(c, '*' | '`')).collect();
        return if clean.chars().count() > 90 {
            format!("{}…", clean.chars().take(90).collect::<String>())
        } else {
            clean
        };
    }
    String::new()
}

/// A title safe to use as a file name on Android/iOS/desktop alike.
pub fn sanitize_title(title: &str) -> String {
    let cleaned: String = title
        .trim()
        .chars()
        .map(|c| {
            if matches!(
                c,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
            ) {
                '-'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches(['.', ' ']).to_string();
    if cleaned.is_empty() {
        "Untitled".to_string()
    } else {
        cleaned.chars().take(80).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_vault(name: &str) -> (PathBuf, Vault) {
        let root = std::env::temp_dir().join(format!(
            "mindvault-mobile-test-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let vault = Vault::open(root.clone()).unwrap();
        (root, vault)
    }

    #[test]
    fn seeds_sample_notes_first_run_only() {
        let (root, vault) = temp_vault("seed");
        assert_eq!(vault.notes().len(), 3);
        assert!(vault.folders().contains(&"Ideas".to_string()));
        // Reopening must not duplicate the samples.
        let again = Vault::open(root.clone()).unwrap();
        assert_eq!(again.notes().len(), 3);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn create_dedupes_and_sanitizes() {
        let (root, vault) = temp_vault("create");
        let a = vault.create("My/Note: one?", "body").unwrap();
        let b = vault.create("My/Note: one?", "again").unwrap();
        assert_eq!(a, PathBuf::from("My-Note- one-.md"));
        assert_eq!(b, PathBuf::from("My-Note- one- 2.md"));
        assert!(vault.read(&a).unwrap().contains("# My-Note- one-"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn atomic_save_replaces_and_leaves_no_temp() {
        let (root, vault) = temp_vault("atomic");
        let rel = vault.create("Atomic", "one").unwrap();
        vault.write_note(&rel, "# Atomic\n\ntwo\n").unwrap();
        assert_eq!(vault.read(&rel).unwrap(), "# Atomic\n\ntwo\n");
        assert!(!root.join("Atomic.md.tmp").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn search_matches_title_and_body() {
        let (root, vault) = temp_vault("search");
        vault.create("Groceries", "oat milk and eggs").unwrap();
        assert_eq!(vault.search("grocer").len(), 1);
        assert_eq!(vault.search("OAT MILK").len(), 1);
        assert_eq!(vault.search("nonexistent-xyz").len(), 0);
        assert_eq!(vault.search("").len(), vault.notes().len());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn trash_hides_note_but_keeps_file() {
        let (root, vault) = temp_vault("trash");
        let rel = vault.create("Doomed", "bye").unwrap();
        vault.trash(&rel).unwrap();
        assert!(vault.notes().iter().all(|n| n.rel_path != rel));
        assert!(root.join(".trash/Doomed.md").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn title_and_excerpt() {
        assert_eq!(title_of(Path::new("x.md"), "\n# Hello\n\nbody"), "Hello");
        assert_eq!(title_of(Path::new("file name.md"), "body"), "file name");
        assert_eq!(excerpt_of("# T\n\nSome **bold** text"), "Some bold text");
    }
}
