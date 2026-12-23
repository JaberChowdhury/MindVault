//! Mermaid first-class: the live diagram editor's pure half
//! (Wave 10). Rendering is bezel-mermaid (`crates/mermaid`) via
//! `markdown::fence::mermaid::{svg,png}` — the same native renderer
//! fences use, so the editor preview, the note and the export can
//! never disagree. This module adds what the fence does not need:
//! validation with the error's line/column for the editor's error
//! strip, and the diagram gallery — one insertable template per
//! diagram type bezel-mermaid draws. Every template is rendered in
//! tests, so the gallery can never offer a diagram that errors.

/// Why a source does not draw, for the editor's error strip.
/// `line`/`column` are 1-based; 0 means "no place to point at".
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiagramError {
    pub(crate) message: String,
    pub(crate) line: usize,
    pub(crate) column: usize,
}

impl DiagramError {
    /// One-line summary: `Line 3, column 5: Parse error …`.
    pub(crate) fn summary(&self) -> String {
        let first = self.message.lines().next().unwrap_or("Diagram error");
        if self.line > 0 {
            format!("Line {}, column {}: {first}", self.line, self.column.max(1))
        } else {
            first.to_string()
        }
    }
}

/// Validate `source` with bezel-mermaid's parser (no drawing).
/// Ok carries the diagram type's name (`flowchart`, `sequence`, …).
pub(crate) fn validate(source: &str) -> Result<&'static str, DiagramError> {
    match mermaid::parse(source, &mermaid::Options::default()) {
        Ok(parsed) => Ok(parsed.kind.name()),
        Err(error) => Err(DiagramError {
            message: error.message,
            line: error.line,
            column: error.column,
        }),
    }
}

/// One gallery entry: a diagram type and a working starter source.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Template {
    pub(crate) kind: mermaid::Kind,
    pub(crate) title: &'static str,
    pub(crate) source: &'static str,
}

/// The diagram gallery: every type bezel-mermaid 12.1 draws
/// (`Kind::ALL`), each with a minimal template that renders.
/// Order is gallery order — the common types first.
pub(crate) const TEMPLATES: &[Template] = &[
    Template {
        kind: mermaid::Kind::Flowchart,
        title: "Flowchart",
        source: "flowchart TD\n    Start[Start] --> Decide{Ready?}\n    Decide -->|Yes| Ship[Ship it]\n    Decide -->|No| Fix[Fix it]\n    Fix --> Decide\n",
    },
    Template {
        kind: mermaid::Kind::Sequence,
        title: "Sequence",
        source: "sequenceDiagram\n    participant User\n    participant App\n    User->>App: Open note\n    App-->>User: Rendered note\n",
    },
    Template {
        kind: mermaid::Kind::Class,
        title: "Class",
        source: "classDiagram\n    class Note {\n        +String title\n        +save()\n    }\n    Vault \"1\" --> \"*\" Note : contains\n",
    },
    Template {
        kind: mermaid::Kind::State,
        title: "State",
        source: "stateDiagram-v2\n    [*] --> Draft\n    Draft --> Published : publish\n    Published --> [*]\n",
    },
    Template {
        kind: mermaid::Kind::Er,
        title: "Entity relationship",
        source: "erDiagram\n    VAULT ||--|{ NOTE : contains\n    NOTE {\n        string title\n        string path\n    }\n",
    },
    Template {
        kind: mermaid::Kind::Pie,
        title: "Pie chart",
        source: "pie title Notes by folder\n    \"Projects\" : 42\n    \"Journal\" : 27\n    \"Archive\" : 13\n",
    },
    Template {
        kind: mermaid::Kind::Gantt,
        title: "Gantt",
        source: "gantt\n    title Release plan\n    dateFormat YYYY-MM-DD\n    section Build\n    Importers :a1, 2026-01-05, 7d\n    Polish :after a1, 4d\n",
    },
    Template {
        kind: mermaid::Kind::GitGraph,
        title: "Git graph",
        source: "gitGraph\n    commit\n    branch feature\n    commit\n    checkout main\n    merge feature\n",
    },
    Template {
        kind: mermaid::Kind::Mindmap,
        title: "Mindmap",
        source: "mindmap\n  root((MindVault))\n    Notes\n      Links\n      Tags\n    Diagrams\n      Mermaid\n",
    },
    Template {
        kind: mermaid::Kind::Timeline,
        title: "Timeline",
        source: "timeline\n    title Project history\n    2025 : First vault\n    2026 : Importers : Mermaid editor\n",
    },
    Template {
        kind: mermaid::Kind::Journey,
        title: "User journey",
        source: "journey\n    title Import a vault\n    section Export\n      Export from old app: 3: User\n    section Import\n      Preview the plan: 5: User\n      Confirm import: 5: User\n",
    },
    Template {
        kind: mermaid::Kind::XyChart,
        title: "XY chart",
        source: "xychart-beta\n    title \"Notes per month\"\n    x-axis [Jan, Feb, Mar, Apr]\n    y-axis \"Notes\" 0 --> 100\n    bar [24, 41, 63, 88]\n    line [24, 41, 63, 88]\n",
    },
    Template {
        kind: mermaid::Kind::QuadrantChart,
        title: "Quadrant chart",
        source: "quadrantChart\n    title Priorities\n    x-axis Low effort --> High effort\n    y-axis Low impact --> High impact\n    quadrant-1 Do first\n    quadrant-2 Plan\n    quadrant-3 Later\n    quadrant-4 Avoid\n    Importers: [0.35, 0.85]\n    Themes: [0.65, 0.45]\n",
    },
    Template {
        kind: mermaid::Kind::Requirement,
        title: "Requirement",
        source: "requirementDiagram\n    requirement import_never_overwrites {\n        id: 1\n        text: Import never overwrites existing notes.\n        risk: high\n        verifymethod: test\n    }\n    element importer {\n        type: module\n    }\n    importer - satisfies -> import_never_overwrites\n",
    },
    Template {
        kind: mermaid::Kind::C4,
        title: "C4 context",
        source: "C4Context\n    Person(user, \"User\")\n    System(app, \"MindVault\", \"Markdown vault\")\n    Rel(user, app, \"Writes notes\")\n",
    },
    Template {
        kind: mermaid::Kind::Sankey,
        title: "Sankey",
        source: "sankey-beta\n\nDrafts,Published,30\nDrafts,Archived,12\nPublished,Shared,18\n",
    },
    Template {
        kind: mermaid::Kind::Block,
        title: "Block",
        source: "block-beta\n    columns 3\n    Editor Preview Export\n    Editor --> Preview\n    Preview --> Export\n",
    },
    Template {
        kind: mermaid::Kind::Packet,
        title: "Packet",
        source: "packet-beta\n    title Note header\n    0-7: \"Version\"\n    8-31: \"Length\"\n    32-63: \"Checksum\"\n",
    },
    Template {
        kind: mermaid::Kind::Kanban,
        title: "Kanban",
        source: "kanban\n    Todo\n        [Importers]\n        [Gallery]\n    Doing\n        [Mermaid editor]\n    Done\n        [Renderer]\n",
    },
    Template {
        kind: mermaid::Kind::Architecture,
        title: "Architecture",
        source: "architecture-beta\n    group vault(cloud)[Vault]\n    service editor(server)[Editor] in vault\n    service index(database)[Index] in vault\n    editor:R --> L:index\n",
    },
    Template {
        kind: mermaid::Kind::Radar,
        title: "Radar",
        source: "radar-beta\n    axis speed[\"Speed\"], links[\"Links\"], search[\"Search\"]\n    curve now[\"Now\"]{4, 5, 3}\n    max 5\n",
    },
    Template {
        kind: mermaid::Kind::Treemap,
        title: "Treemap",
        source: "treemap-beta\n\"Vault\"\n    \"Projects\": 42\n    \"Journal\": 27\n    \"Archive\": 13\n",
    },
    Template {
        kind: mermaid::Kind::Info,
        title: "Info",
        source: "info\n",
    },
    Template {
        kind: mermaid::Kind::Agentflow,
        title: "Agent flow",
        source: "agentflow-beta TB\n\nflow demo\n  helper[\"Helper\"]\nend\n\nhelper@{ instruction: \"Answer precisely.\" }\n",
    },
    Template {
        kind: mermaid::Kind::Usecase,
        title: "Use case",
        source: "usecase-beta\n    actor User\n    User --> ImportNotes\n    User --> EditDiagrams\n",
    },
    Template {
        kind: mermaid::Kind::Railroad,
        title: "Railroad (EBNF)",
        source: "railroad-ebnf-beta\ntitle \"Simple Expression\"\nexpression = term ( \"+\" term | \"-\" term )* ;\nterm = factor ( \"*\" factor | \"/\" factor )* ;\nfactor = number | \"(\" expression \")\" ;\nnumber = digit+ ;\ndigit = \"0\" | \"1\" | \"2\" | \"3\" | \"4\" | \"5\" | \"6\" | \"7\" | \"8\" | \"9\" ;\n",
    },
    Template {
        kind: mermaid::Kind::TreeView,
        title: "Tree view",
        source: "treeView-beta\n    \"Vault\"\n        \"Projects\"\n            \"Atlas.md\"\n        \"Journal\"\n",
    },
    Template {
        kind: mermaid::Kind::Venn,
        title: "Venn",
        source: "venn-beta\n    set Notes: 40\n    set Diagrams: 25\n    union Notes, Diagrams: 10\n",
    },
    Template {
        kind: mermaid::Kind::Cynefin,
        title: "Cynefin",
        source: "cynefin-beta\n    complex\n        \"Importer formats\"\n    clear\n        \"File naming\"\n",
    },
    Template {
        kind: mermaid::Kind::Wardley,
        title: "Wardley map",
        source: "wardley-beta\n    title Note taking\n    anchor User [0.9, 0.6]\n    component Editor [0.7, 0.5]\n    component Files [0.4, 0.8]\n    User -> Editor\n    Editor -> Files\n",
    },
    Template {
        kind: mermaid::Kind::Swimlane,
        title: "Swimlane",
        source: "swimlane-beta LR\n  subgraph User\n    Export[Export]\n  end\n  subgraph MindVault\n    Preview[Preview]\n    Import[Import]\n  end\n  Export --> Preview --> Import\n",
    },
    Template {
        kind: mermaid::Kind::Ishikawa,
        title: "Ishikawa (fishbone)",
        source: "ishikawa-beta\n    Slow import\n    Files\n        Many small notes\n    Parsing\n        Large attachments\n",
    },
    Template {
        kind: mermaid::Kind::Eventmodeling,
        title: "Event modeling",
        source: "eventmodeling\n    timeframe 01 event NoteImported\n    timeframe 02 event IndexUpdated\n",
    },
    Template {
        kind: mermaid::Kind::ZenUml,
        title: "ZenUML sequence",
        source: "zenuml\n    title Order Service\n    @Actor Customer\n    @Boundary OrderController\n    @Database OrderDB\n    Customer->OrderController.createOrder() {\n        OrderController->OrderDB.save()\n        return \"Order Created\"\n    }\n",
    },
];

/// The source wrapped as a fenced block, ready to insert into a note.
pub(crate) fn fenced(source: &str) -> String {
    format!("```mermaid\n{}\n```\n", source.trim_end())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn gallery_covers_every_diagram_type() {
        for kind in mermaid::Kind::ALL {
            assert!(
                TEMPLATES.iter().any(|t| t.kind == kind),
                "no gallery template for {}",
                kind.name()
            );
        }
        assert_eq!(TEMPLATES.len(), mermaid::Kind::ALL.len());
    }

    #[test]
    fn every_gallery_template_renders() {
        for template in TEMPLATES {
            let drawing = mermaid::render(
                template.source,
                &mermaid::Options::default(),
                &mermaid::Metrics,
            )
            .unwrap_or_else(|e| panic!("{} template: {}", template.title, e.message));
            assert_eq!(drawing.kind, template.kind, "{}", template.title);
            assert!(drawing.svg.starts_with("<svg"), "{}", template.title);
        }
    }

    #[test]
    fn validate_reports_error_line() {
        assert_eq!(validate("flowchart TD\n A --> B\n").unwrap(), "flowchart");
        let error = validate("flowchart TD\n A -->\n").unwrap_err();
        assert!(error.line >= 1, "{error:?}");
        assert!(error.summary().contains("Line"), "{}", error.summary());
        let error = validate("not a diagram at all").unwrap_err();
        assert!(!error.message.is_empty());
    }

    #[test]
    fn fenced_wraps_source() {
        assert_eq!(fenced("pie\n"), "```mermaid\npie\n```\n");
    }
}
