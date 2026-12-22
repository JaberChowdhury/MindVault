//! Wave 6.5 scale harness (ignored tests): index/search/graph/tags/
//! watcher-storm timings over a seeded vault.
//!
//! Run: `MV_SCALE_VAULT=/path/to/vault cargo test -p markdown-editor
//! --release scale_bench -- --ignored --nocapture`
//! Seed: deterministic generator in the Wave 6.5 report
//! (`context/stress-index-search-graph.md`).

#[cfg(test)]
#[allow(clippy::print_stdout)] // harness output is the point
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use crate::graph::{Graph, MAX_GRAPH_NODES, Simulation};
    use crate::search::{DocRef, SearchEngine, SortMode, parse_query, rel_path};
    use crate::vault_index::VaultIndex;

    fn vault() -> PathBuf {
        PathBuf::from(
            std::env::var("MV_SCALE_VAULT").expect("set MV_SCALE_VAULT to a seeded vault"),
        )
    }

    fn ms(d: Duration) -> f64 {
        d.as_secs_f64() * 1000.0
    }

    fn pctl(mut samples: Vec<Duration>, q: f64) -> f64 {
        samples.sort();
        let i = ((samples.len() as f64 * q) as usize).min(samples.len() - 1);
        ms(samples[i])
    }

    #[test]
    #[ignore = "scale harness; needs MV_SCALE_VAULT"]
    fn scale_bench() {
        let root = vault();

        let t = Instant::now();
        let scan = crate::app::scan_vault_counts(&root).expect("scan vault");
        println!(
            "vault_scan notes={} folders={} attachments={} notice={:?} ms={:.1}",
            scan.0,
            scan.1,
            scan.2,
            scan.3,
            ms(t.elapsed())
        );

        let t = Instant::now();
        let mut index = VaultIndex::build(&root);
        println!(
            "index_build notes={} skipped_over_cap={} ms={:.1}",
            index.len(),
            index.skipped_over_cap(),
            ms(t.elapsed())
        );

        // Docs exactly as search_vault/app build them.
        let notes: Vec<_> = index.entries().collect();
        let rels: Vec<String> = notes
            .iter()
            .map(|n| rel_path(Some(&root), &n.path))
            .collect();
        let docs: Vec<DocRef<'_>> = notes
            .iter()
            .enumerate()
            .map(|(i, n)| DocRef::from_indexed(n, &rels[i]))
            .collect();

        let mut engine = SearchEngine::default();
        let t = Instant::now();
        engine.sync(1, Some(&root), &docs, false);
        println!("search_sync_cold ms={:.1}", ms(t.elapsed()));

        // Warm re-sync, same key (no-op) and new key, nothing changed.
        let t = Instant::now();
        engine.sync(1, Some(&root), &docs, false);
        println!("search_sync_same_key ms={:.2}", ms(t.elapsed()));
        let t = Instant::now();
        engine.sync(2, Some(&root), &docs, false);
        println!("search_sync_new_key_unchanged ms={:.1}", ms(t.elapsed()));

        // Queries match the script/stress.py vault vocabulary
        // (vault/quixotic/tag:stress) so the harness and this bench
        // measure the same vault; "alpha" hit nothing there.
        for query_text in [
            "quixotic",
            "vault",
            "vault graph",
            "\"quixotic zephyr\"",
            "tag:stress",
            "path:folder-001",
            "nonexistenttermzz",
            "note",
        ] {
            let query = parse_query(query_text).expect("query parses");
            let mut samples = Vec::new();
            let mut hits = 0;
            for _ in 0..50 {
                let t = Instant::now();
                hits = engine.search(&query, &docs, SortMode::Relevance, 200).len();
                samples.push(t.elapsed());
            }
            println!(
                "search q={query_text:?} hits={hits} p50={:.2}ms p95={:.2}ms",
                pctl(samples.clone(), 0.50),
                pctl(samples, 0.95)
            );
        }
        drop(docs);
        drop(notes);

        // Watcher storm: 1000 external edits land in one debounced
        // batch; the app re-indexes each file, then the next search
        // syncs the engine.
        let mut paths: Vec<PathBuf> = index.paths();
        paths.sort();
        let storm: Vec<PathBuf> = paths.iter().take(1000).cloned().collect();
        for path in &storm {
            let mut text = std::fs::read_to_string(path).expect("read storm note");
            text.push_str("\nstormedit marker\n");
            std::fs::write(path, text).expect("write storm note");
        }
        let t = Instant::now();
        for path in &storm {
            index.index_file(path);
        }
        println!("watcher_storm_reindex_1000 ms={:.1}", ms(t.elapsed()));
        // Undo the storm so the seeded vault stays reusable.
        for path in &storm {
            let text = std::fs::read_to_string(path).expect("read storm note");
            std::fs::write(path, text.replace("\nstormedit marker\n", "")).expect("restore");
            index.index_file(path);
        }

        let notes: Vec<_> = index.entries().collect();
        let rels: Vec<String> = notes
            .iter()
            .map(|n| rel_path(Some(&root), &n.path))
            .collect();
        let docs: Vec<DocRef<'_>> = notes
            .iter()
            .enumerate()
            .map(|(i, n)| DocRef::from_indexed(n, &rels[i]))
            .collect();
        let t = Instant::now();
        engine.sync(3, Some(&root), &docs, true);
        println!(
            "search_sync_after_1000_edits_persist ms={:.1}",
            ms(t.elapsed())
        );
        let persisted = root.join(".mindvault/search-index.json");
        if let Ok(meta) = std::fs::metadata(&persisted) {
            println!("persisted_search_index_bytes={}", meta.len());
        }
        // One single edit, then sync+persist (the per-save cost).
        let one = storm[0].clone();
        let mut text = std::fs::read_to_string(&one).expect("read one");
        text.push_str("\nsingleedit\n");
        std::fs::write(&one, &text).expect("write one");
        index.index_file(&one);
        let notes: Vec<_> = index.entries().collect();
        let rels: Vec<String> = notes
            .iter()
            .map(|n| rel_path(Some(&root), &n.path))
            .collect();
        let docs: Vec<DocRef<'_>> = notes
            .iter()
            .enumerate()
            .map(|(i, n)| DocRef::from_indexed(n, &rels[i]))
            .collect();
        let t = Instant::now();
        engine.sync(4, Some(&root), &docs, true);
        println!("search_sync_after_1_edit_persist ms={:.1}", ms(t.elapsed()));
        drop(docs);
        drop(notes);
        // Second single edit right after: persist is debounced, so
        // this is hash + re-tokenise one + rebuild postings only.
        let mut text2 = text.clone();
        text2.push_str("\nsecondedit\n");
        std::fs::write(&one, &text2).expect("write one again");
        index.index_file(&one);
        let notes2: Vec<_> = index.entries().collect();
        let rels2: Vec<String> = notes2
            .iter()
            .map(|n| rel_path(Some(&root), &n.path))
            .collect();
        let docs2: Vec<DocRef<'_>> = notes2
            .iter()
            .enumerate()
            .map(|(i, n)| DocRef::from_indexed(n, &rels2[i]))
            .collect();
        let t = Instant::now();
        engine.sync(5, Some(&root), &docs2, true);
        println!(
            "search_sync_after_1_edit_debounced ms={:.1}",
            ms(t.elapsed())
        );
        drop(docs2);
        drop(notes2);
        std::fs::write(&one, text.replace("\nsingleedit\n", "")).expect("restore one");

        // Tags aggregation (Tags pane source).
        let t = Instant::now();
        let tag_entries = index.tag_entries();
        let tree = crate::tags::aggregate(tag_entries.iter().map(|(_, tags)| tags.as_slice()));
        println!(
            "tags_aggregate roots={} ms={:.1}",
            tree.len(),
            ms(t.elapsed())
        );

        // Backlinks for a hub.
        let t = Instant::now();
        let back = index.backlinks("Note 00000", None);
        println!("backlinks hits={} ms={:.1}", back.len(), ms(t.elapsed()));

        // Graph build + cap + layout settle.
        let t = Instant::now();
        let graph = Graph::build(&index);
        println!(
            "graph_build nodes={} edges={} ms={:.1}",
            graph.nodes.len(),
            graph.edges.len(),
            ms(t.elapsed())
        );
        let t = Instant::now();
        let (capped, hidden) = graph.capped(MAX_GRAPH_NODES, None);
        println!(
            "graph_capped nodes={} hidden={} ms={:.1}",
            capped.nodes.len(),
            hidden,
            ms(t.elapsed())
        );
        let t = Instant::now();
        let mut sim = Simulation::new(&capped, None);
        sim.settle(&capped);
        println!("graph_layout_settle_500 ms={:.1}", ms(t.elapsed()));
        // One frame chunk as the view steps it.
        let mut sim = Simulation::new(&capped, None);
        let t = Instant::now();
        sim.step(&capped, 4);
        println!("graph_layout_4_steps ms={:.2}", ms(t.elapsed()));

        // Cold vs warm CLI-style search: fresh engine each time,
        // persisted BM25 cache removed for cold.
        let cache = root.join(".mindvault/search-index.json");
        let _ = std::fs::remove_file(&cache);
        for label in ["cold", "warm"] {
            let mut engine = SearchEngine::default();
            let t = Instant::now();
            let hits = crate::search::search_vault(&mut engine, 1, &root, &index, "vault", 200)
                .expect("cli search");
            println!(
                "cli_search_{label} hits={} ms={:.1}",
                hits.len(),
                ms(t.elapsed())
            );
        }

        let _ = Path::new(&root);
    }
}
