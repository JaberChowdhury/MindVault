//! `.todo` v2 pure logic: swimlanes, filters, calendar/timeline
//! buckets, recurrence, dependencies, automation, templates and
//! importers. No GPUI, no IO — the board UI (`todo_board`) and
//! tests share these so every feature is verified headlessly.

use std::collections::HashSet;

use crate::todo_format::{CardComment, Priority, SavedView, Subtask, TodoBoard, TodoCard};

/// Combined checklist + subtask progress `(done, total)`.
pub fn card_progress(card: &TodoCard) -> Option<(usize, usize)> {
    let (mut done, mut total) =
        crate::todo_format::checklist_progress(&card.description).unwrap_or((0, 0));
    for sub in &card.subtasks {
        total += 1;
        if sub.done {
            done += 1;
        }
    }
    (total > 0).then_some((done, total))
}

/// Avatar initials: first letters of first/last word, max 2.
pub fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    match words.as_slice() {
        [] => "?".into(),
        [one] => one.chars().take(2).collect::<String>().to_uppercase(),
        [first, .., last] => format!(
            "{}{}",
            first.chars().next().unwrap_or('?'),
            last.chars().next().unwrap_or('?')
        )
        .to_uppercase(),
    }
}

/// Filter predicate: free text (title/desc/labels/assignee/
/// subtasks/note_link/comments), label, due window relative to
/// `today` (YYYY-MM-DD).
pub fn card_matches(
    card: &TodoCard,
    query: &str,
    label: Option<&str>,
    due: Option<&str>,
    today: &str,
) -> bool {
    if let Some(label) = label
        && !card.labels.iter().any(|l| l.eq_ignore_ascii_case(label))
    {
        return false;
    }
    match due {
        Some("overdue") => {
            if card.completed.is_some() || card.due.as_deref().is_none_or(|d| d >= today) {
                return false;
            }
        }
        Some("today") => {
            if card.due.as_deref() != Some(today) {
                return false;
            }
        }
        Some("week") => {
            let Some(d) = &card.due else { return false };
            if d.as_str() < today || d.as_str() > add_days(today, 7).as_str() {
                return false;
            }
        }
        Some("none") => {
            if card.due.is_some() {
                return false;
            }
        }
        _ => {}
    }
    let q = query.trim().to_ascii_lowercase();
    q.is_empty()
        || card.title.to_ascii_lowercase().contains(&q)
        || card.description.to_ascii_lowercase().contains(&q)
        || card
            .labels
            .iter()
            .any(|l| l.to_ascii_lowercase().contains(&q))
        || card
            .assignee
            .as_deref()
            .is_some_and(|a| a.to_ascii_lowercase().contains(&q))
        || card
            .subtasks
            .iter()
            .any(|sub| sub.title.to_ascii_lowercase().contains(&q))
        || card
            .note_link
            .as_deref()
            .is_some_and(|link| link.to_ascii_lowercase().contains(&q))
        || card.comments.iter().any(|comment| {
            comment.text.to_ascii_lowercase().contains(&q)
                || comment
                    .author
                    .as_deref()
                    .is_some_and(|a| a.to_ascii_lowercase().contains(&q))
        })
}

pub fn view_matches(card: &TodoCard, view: &SavedView, today: &str) -> bool {
    card_matches(
        card,
        &view.query,
        view.label.as_deref(),
        view.due_filter.as_deref(),
        today,
    )
}

/// Swimlane key for a card under `by` (label = first label).
pub fn swimlane_key(card: &TodoCard, by: &str) -> String {
    match by {
        "priority" => card.priority.label().to_string(),
        "assignee" => card.assignee.clone().unwrap_or_else(|| "Unassigned".into()),
        _ => card
            .labels
            .first()
            .map(|l| format!("#{l}"))
            .unwrap_or_else(|| "No label".into()),
    }
}

/// Ordered distinct swimlane keys (priority in rank order).
pub fn swimlanes(cards: &[&TodoCard], by: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for card in cards {
        let key = swimlane_key(card, by);
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    if by == "priority" {
        let rank = |k: &str| match k {
            "Urgent" => 0,
            "High" => 1,
            "Medium" => 2,
            "Low" => 3,
            _ => 4,
        };
        keys.sort_by_key(|k| rank(k));
    } else {
        keys.sort();
        // Catch-all lane last.
        keys.sort_by_key(|k| matches!(k.as_str(), "No label" | "Unassigned"));
    }
    keys
}

/// Add `days` to a YYYY-MM-DD date (invalid input returned as-is).
pub fn add_days(date: &str, days: i64) -> String {
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .map(|d| {
            (d + chrono::Duration::days(days))
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_else(|_| date.to_string())
}

/// Next due date for a recurrence rule after `due`.
pub fn next_due(due: &str, rule: &str) -> Option<String> {
    let date = chrono::NaiveDate::parse_from_str(due, "%Y-%m-%d").ok()?;
    let next = match rule.trim().to_ascii_lowercase().as_str() {
        "daily" => date + chrono::Duration::days(1),
        "weekly" => date + chrono::Duration::days(7),
        "monthly" => {
            let (y, m) = if date.format("%m").to_string() == "12" {
                (date.format("%Y").to_string().parse::<i32>().ok()? + 1, 1)
            } else {
                (
                    date.format("%Y").to_string().parse::<i32>().ok()?,
                    date.format("%m").to_string().parse::<u32>().ok()? + 1,
                )
            };
            let day: u32 = date.format("%d").to_string().parse().ok()?;
            // Clamp to month length by trying 28..=day downwards.
            (28..=day)
                .rev()
                .find_map(|d| chrono::NaiveDate::from_ymd_opt(y, m, d))?
        }
        other => {
            let n: i64 = other
                .strip_prefix("every:")?
                .strip_suffix('d')?
                .parse()
                .ok()?;
            if n <= 0 {
                return None;
            }
            date + chrono::Duration::days(n)
        }
    };
    Some(next.format("%Y-%m-%d").to_string())
}

/// On completing a recurring card: spawn the next occurrence in
/// the same column (due advanced), return its id.
pub fn spawn_recurrence(board: &mut TodoBoard, card_id: &str, now: &str) -> Option<String> {
    let card = board.card(card_id)?.clone();
    let rule = card.recurrence.as_ref()?;
    let due = card.due.as_ref()?;
    let next = next_due(due, rule)?;
    let target = board
        .columns
        .iter()
        .find(|c| !c.done)
        .map(|c| c.id.clone())
        .unwrap_or_else(|| card.column_id.clone());
    let id = board.add_card(&target, card.title.clone(), now)?;
    board.update_card(&id, now, |copy| {
        copy.description = card.description.clone();
        copy.priority = card.priority;
        copy.labels = card.labels.clone();
        copy.color = card.color.clone();
        copy.assignee = card.assignee.clone();
        copy.cover = card.cover.clone();
        copy.subtasks = card
            .subtasks
            .iter()
            .map(|s| crate::todo_format::Subtask {
                title: s.title.clone(),
                done: false,
                extra: Default::default(),
            })
            .collect();
        copy.recurrence = card.recurrence.clone();
        copy.estimate_minutes = card.estimate_minutes;
        copy.due = Some(next);
        copy.completed = None;
    });
    Some(id)
}

/// Blockers of `card` that are not completed/archived.
pub fn open_blockers<'a>(board: &'a TodoBoard, card: &TodoCard) -> Vec<&'a TodoCard> {
    card.blocked_by
        .iter()
        .filter_map(|id| board.card(id))
        .filter(|b| b.completed.is_none() && !b.archived)
        .collect()
}

/// Would adding `blocked_by` to `card_id` create a cycle?
pub fn dependency_cycles(board: &TodoBoard, card_id: &str, blocked_by: &str) -> bool {
    if card_id == blocked_by {
        return true;
    }
    let mut seen = HashSet::new();
    let mut stack = vec![blocked_by.to_string()];
    while let Some(id) = stack.pop() {
        if id == card_id {
            return true;
        }
        if seen.insert(id.clone())
            && let Some(card) = board.card(&id)
        {
            stack.extend(card.blocked_by.iter().cloned());
        }
    }
    false
}

/// Apply a column's on-enter automation to a card.
pub fn apply_automation(board: &mut TodoBoard, card_id: &str, column_id: &str) {
    let Some(auto) = board.column(column_id).and_then(|c| c.automation.clone()) else {
        return;
    };
    if let Some(card) = board.card_mut(card_id) {
        for label in &auto.add_labels {
            if !card.labels.iter().any(|l| l.eq_ignore_ascii_case(label)) {
                card.labels.push(label.clone());
            }
        }
        card.labels
            .retain(|l| !auto.remove_labels.iter().any(|r| r.eq_ignore_ascii_case(l)));
        if let Some(priority) = auto.set_priority.as_deref().and_then(Priority::parse) {
            card.priority = priority;
        }
    }
}

/// WIP state: `(count, limit, over_by)`.
pub fn wip_state(board: &TodoBoard, column_id: &str) -> (usize, Option<usize>, usize) {
    let count = board
        .cards
        .iter()
        .filter(|c| c.column_id == column_id && !c.archived)
        .count();
    let limit = board.column(column_id).and_then(|c| c.wip_limit);
    let over = limit.map_or(0, |l| count.saturating_sub(l));
    (count, limit, over)
}

/// Calendar buckets for a month: day-of-month → card ids due.
pub fn calendar_month(board: &TodoBoard, year: i32, month: u32) -> Vec<(u32, Vec<String>)> {
    let prefix = format!("{year:04}-{month:02}-");
    let mut days: Vec<(u32, Vec<String>)> = Vec::new();
    for card in board.cards.iter().filter(|c| !c.archived) {
        if let Some(due) = &card.due
            && let Some(day) = due
                .strip_prefix(&prefix)
                .and_then(|d| d.parse::<u32>().ok())
        {
            match days.iter_mut().find(|(d, _)| *d == day) {
                Some((_, ids)) => ids.push(card.id.clone()),
                None => days.push((day, vec![card.id.clone()])),
            }
        }
    }
    days.sort_by_key(|(d, _)| *d);
    days
}

/// Timeline bars: `(card_id, start, end)` sorted by start;
/// start defaults to due, end defaults to start.
pub fn timeline(board: &TodoBoard) -> Vec<(String, String, String)> {
    let mut bars: Vec<(String, String, String)> = board
        .cards
        .iter()
        .filter(|c| !c.archived && (c.start_date.is_some() || c.due.is_some()))
        .map(|c| {
            let start = c
                .start_date
                .clone()
                .or_else(|| c.due.clone())
                .unwrap_or_default();
            let end = c.due.clone().unwrap_or_else(|| start.clone());
            (
                c.id.clone(),
                start,
                end.max(c.start_date.clone().unwrap_or_default()),
            )
        })
        .collect();
    bars.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.cmp(&b.2)));
    bars
}

/// Human duration: `45m`, `1h 20m`, `2h`.
pub fn format_duration(seconds: u64) -> String {
    let minutes = seconds / 60;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// Board templates: `(name, description, builder)`.
pub fn template_names() -> &'static [(&'static str, &'static str)] {
    &[
        (
            "Sprint",
            "Backlog → In Progress → Review → Done, WIP limits",
        ),
        ("Personal", "Today / This Week / Someday"),
        ("Content", "Ideas → Drafting → Editing → Published"),
        ("Study", "To Learn → Practising → Revision → Mastered"),
        ("Bug triage", "Reported → Triaged → Fixing → Verified"),
    ]
}

pub fn template_board(name: &str, title: &str, now: &str) -> TodoBoard {
    let (columns, cards): (Vec<(&str, bool, Option<usize>)>, Vec<(&str, &str)>) = match name {
        "Personal" => (
            vec![
                ("Today", false, Some(5)),
                ("This Week", false, None),
                ("Someday", false, None),
                ("Done", true, None),
            ],
            vec![("Today", "Pick three priorities")],
        ),
        "Content" => (
            vec![
                ("Ideas", false, None),
                ("Drafting", false, Some(3)),
                ("Editing", false, Some(2)),
                ("Published", true, None),
            ],
            vec![("Ideas", "First post idea")],
        ),
        "Study" => (
            vec![
                ("To Learn", false, None),
                ("Practising", false, Some(4)),
                ("Revision", false, None),
                ("Mastered", true, None),
            ],
            vec![("To Learn", "First topic")],
        ),
        "Bug triage" => (
            vec![
                ("Reported", false, None),
                ("Triaged", false, None),
                ("Fixing", false, Some(3)),
                ("Verified", true, None),
            ],
            vec![("Reported", "Example bug report")],
        ),
        _ => (
            vec![
                ("Backlog", false, None),
                ("In Progress", false, Some(3)),
                ("Review", false, Some(2)),
                ("Done", true, None),
            ],
            vec![("Backlog", "First story"), ("In Progress", "Kickoff")],
        ),
    };
    let mut board = TodoBoard::new(title);
    board.columns.clear();
    for (col_title, done, wip) in &columns {
        let id = board.add_column(*col_title);
        if let Some(column) = board.column_mut(&id) {
            column.done = *done;
            column.wip_limit = *wip;
        }
    }
    for (column, card_title) in cards {
        if let Some(id) = board
            .columns
            .iter()
            .find(|c| c.title == column)
            .map(|c| c.id.clone())
        {
            board.add_card(&id, card_title, now);
        }
    }
    board
}

/// Import Trello board JSON export (lists + cards + labels +
/// due + members + checklists + comments, best-effort).
///
/// Checklists become structured subtasks (`complete` items are
/// done; the checklist's name is kept in the subtask's `extra`
/// map as `checklist`). Comments come from `commentCard` actions
/// (author from `memberCreator`, stamp from `date`, oldest
/// first); exports that embed `checklists`/`comments` on the
/// card itself are honoured too. Checklists/comments belonging
/// to closed or unknown cards are dropped with their card.
pub fn import_trello(json: &str, now: &str) -> Result<TodoBoard, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("Trello import: invalid JSON: {e}"))?;
    let title = value["name"].as_str().unwrap_or("Imported board");
    let mut board = TodoBoard::new(title);
    board.columns.clear();
    let mut list_ids = std::collections::HashMap::new();
    for list in value["lists"].as_array().cloned().unwrap_or_default() {
        if list["closed"].as_bool() == Some(true) {
            continue;
        }
        let id = board.add_column(list["name"].as_str().unwrap_or("List"));
        if let Some(trello_id) = list["id"].as_str() {
            list_ids.insert(trello_id.to_string(), id);
        }
    }
    if board.columns.is_empty() {
        return Err("Trello import: no open lists found".into());
    }
    let members: std::collections::HashMap<String, String> = value["members"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|m| {
            Some((
                m["id"].as_str()?.to_string(),
                m["fullName"].as_str().unwrap_or("").to_string(),
            ))
        })
        .collect();
    // Trello card id -> new card id, for attaching the top-level
    // `checklists` / `actions` that reference cards by id.
    let mut card_ids = std::collections::HashMap::new();
    for card in value["cards"].as_array().cloned().unwrap_or_default() {
        if card["closed"].as_bool() == Some(true) {
            continue;
        }
        let Some(column_id) = card["idList"]
            .as_str()
            .and_then(|id| list_ids.get(id))
            .cloned()
        else {
            continue;
        };
        let Some(id) = board.add_card(&column_id, card["name"].as_str().unwrap_or("Card"), now)
        else {
            continue;
        };
        if let Some(trello_id) = card["id"].as_str() {
            card_ids.insert(trello_id.to_string(), id.clone());
        }
        // Embedded checklists/comments (non-standard exports).
        let embedded_subtasks =
            trello_checklists(card["checklists"].as_array().map_or(&[], Vec::as_slice));
        let embedded_comments: Vec<CardComment> = card["comments"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|comment| {
                let text = comment["text"]
                    .as_str()
                    .or_else(|| comment["data"]["text"].as_str())?
                    .trim();
                (!text.is_empty()).then(|| CardComment {
                    author: comment["author"]
                        .as_str()
                        .or_else(|| comment["memberCreator"]["fullName"].as_str())
                        .map(str::to_string),
                    text: text.to_string(),
                    created: comment["date"].as_str().map(str::to_string),
                    extra: Default::default(),
                })
            })
            .collect();
        board.update_card(&id, now, |copy| {
            copy.description = card["desc"].as_str().unwrap_or("").to_string();
            copy.due = card["due"].as_str().map(|d| d.chars().take(10).collect());
            copy.labels = card["labels"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|l| {
                    l["name"]
                        .as_str()
                        .filter(|n| !n.is_empty())
                        .map(str::to_string)
                })
                .collect();
            copy.assignee = card["idMembers"]
                .as_array()
                .and_then(|m| m.first())
                .and_then(|m| m.as_str())
                .and_then(|id| members.get(id).cloned())
                .filter(|n| !n.is_empty());
            copy.subtasks = embedded_subtasks;
            copy.comments = embedded_comments;
            if card["dueComplete"].as_bool() == Some(true) {
                copy.completed = Some(now.to_string());
            }
        });
    }
    // Top-level checklists, grouped by card, in `pos` order.
    let mut checklists = value["checklists"].as_array().cloned().unwrap_or_default();
    checklists.sort_by(|a, b| {
        a["pos"]
            .as_f64()
            .unwrap_or(f64::MAX)
            .partial_cmp(&b["pos"].as_f64().unwrap_or(f64::MAX))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for checklist in &checklists {
        let Some(card_id) = checklist["idCard"]
            .as_str()
            .and_then(|id| card_ids.get(id))
            .cloned()
        else {
            continue;
        };
        let subtasks = trello_checklists(std::slice::from_ref(checklist));
        if let Some(card) = board.card_mut(&card_id) {
            card.subtasks.extend(subtasks);
        }
    }
    // Comments: `commentCard` actions, oldest first (exports list
    // actions newest-first, so sort by date; undated keep order).
    let mut actions: Vec<&serde_json::Value> = value["actions"]
        .as_array()
        .map(|actions| {
            actions
                .iter()
                .filter(|a| a["type"].as_str() == Some("commentCard"))
                .collect()
        })
        .unwrap_or_default();
    actions.sort_by(|a, b| {
        a["date"]
            .as_str()
            .unwrap_or("")
            .cmp(b["date"].as_str().unwrap_or(""))
    });
    for action in actions {
        let text = action["data"]["text"].as_str().unwrap_or("").trim();
        if text.is_empty() {
            continue;
        }
        let Some(card_id) = action["data"]["card"]["id"]
            .as_str()
            .and_then(|id| card_ids.get(id))
            .cloned()
        else {
            continue;
        };
        let author = action["memberCreator"]["fullName"]
            .as_str()
            .filter(|n| !n.is_empty())
            .or_else(|| action["memberCreator"]["username"].as_str())
            .map(str::to_string);
        if let Some(card) = board.card_mut(&card_id) {
            card.comments.push(CardComment {
                author,
                text: text.to_string(),
                created: action["date"].as_str().map(str::to_string),
                extra: Default::default(),
            });
        }
    }
    Ok(board)
}

/// Trello checklists -> subtasks, checklists and items in `pos`
/// order; the checklist name rides in each subtask's `extra`.
fn trello_checklists(checklists: &[serde_json::Value]) -> Vec<Subtask> {
    let mut lists: Vec<&serde_json::Value> = checklists.iter().collect();
    lists.sort_by(|a, b| {
        a["pos"]
            .as_f64()
            .unwrap_or(f64::MAX)
            .partial_cmp(&b["pos"].as_f64().unwrap_or(f64::MAX))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut subtasks = Vec::new();
    for checklist in lists {
        let name = checklist["name"].as_str().unwrap_or("").trim();
        let mut items: Vec<&serde_json::Value> = checklist["checkItems"]
            .as_array()
            .map(|items| items.iter().collect())
            .unwrap_or_default();
        items.sort_by(|a, b| {
            a["pos"]
                .as_f64()
                .unwrap_or(f64::MAX)
                .partial_cmp(&b["pos"].as_f64().unwrap_or(f64::MAX))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for item in items {
            let item_title = item["name"].as_str().unwrap_or("").trim();
            if item_title.is_empty() {
                continue;
            }
            let mut extra = serde_json::Map::new();
            if !name.is_empty() {
                extra.insert(
                    "checklist".into(),
                    serde_json::Value::String(name.to_string()),
                );
            }
            subtasks.push(Subtask {
                title: item_title.to_string(),
                done: item["state"].as_str() == Some("complete"),
                extra,
            });
        }
    }
    subtasks
}

/// Import Obsidian Kanban plugin markdown: `## Column` headings,
/// `- [ ] card` / `- [x] done` items, `@{date}` / `#label` tokens.
/// Items indented under a card (≥2 spaces or a tab) become that
/// card's subtasks; other indented lines append to its
/// description. An indented item with no card above it in the
/// column still becomes a card, so nothing is dropped.
pub fn import_obsidian_kanban(markdown: &str, title: &str, now: &str) -> Result<TodoBoard, String> {
    let mut board = TodoBoard::new(title);
    board.columns.clear();
    let mut current: Option<String> = None;
    let mut last_card: Option<String> = None;
    for line in markdown.lines() {
        let line = line.trim_end();
        if line.trim_start().starts_with("%%") {
            // Kanban settings block: not board content.
            current = None;
            last_card = None;
            continue;
        }
        if let Some(heading) = line.strip_prefix("## ") {
            let heading = heading
                .trim()
                .trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ');
            last_card = None;
            if heading.eq_ignore_ascii_case("archive") {
                current = None;
                continue;
            }
            let done = heading.to_ascii_lowercase().contains("done")
                || heading.to_ascii_lowercase().contains("complete");
            let id = board.add_column(heading);
            if let Some(column) = board.column_mut(&id) {
                column.done = done;
            }
            current = Some(id);
            continue;
        }
        let Some(column_id) = current.clone() else {
            continue;
        };
        let indent: usize = line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .map(|c| if c == '\t' { 4 } else { 1 })
            .sum();
        let item = line.trim_start();
        let parsed = item
            .strip_prefix("- [x] ")
            .or_else(|| item.strip_prefix("- [X] "))
            .map(|rest| (true, rest))
            .or_else(|| item.strip_prefix("- [ ] ").map(|rest| (false, rest)))
            .or_else(|| item.strip_prefix("- ").map(|rest| (false, rest)));
        if indent >= 2
            && let Some(card_id) = &last_card
        {
            match parsed {
                Some((done, rest)) if !rest.trim().is_empty() => {
                    if let Some(card) = board.card_mut(card_id) {
                        card.subtasks.push(Subtask {
                            title: rest.trim().to_string(),
                            done,
                            extra: Default::default(),
                        });
                    }
                }
                Some(_) => {}
                None if !item.is_empty() => {
                    if let Some(card) = board.card_mut(card_id) {
                        if !card.description.is_empty() {
                            card.description.push('\n');
                        }
                        card.description.push_str(item);
                    }
                }
                None => {}
            }
            continue;
        }
        let Some((done, rest)) = parsed else {
            continue;
        };
        let mut title = rest.trim().to_string();
        let mut due = None;
        if let Some(at) = title.find("@{")
            && let Some(end) = title[at..].find('}')
        {
            due = Some(title[at + 2..at + end].to_string());
            title.replace_range(at..at + end + 1, "");
        }
        let mut labels = Vec::new();
        title = title
            .split_whitespace()
            .filter(|word| {
                if let Some(label) = word.strip_prefix('#')
                    && !label.is_empty()
                {
                    labels.push(label.to_string());
                    false
                } else {
                    true
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        if title.is_empty() {
            continue;
        }
        if let Some(id) = board.add_card(&column_id, title, now) {
            board.update_card(&id, now, |copy| {
                copy.due = due;
                copy.labels = labels;
                if done {
                    copy.completed = Some(now.to_string());
                }
            });
            last_card = Some(id);
        }
    }
    if board.columns.is_empty() {
        return Err("Obsidian Kanban import: no ## columns found".into());
    }
    Ok(board)
}

/// Card → standalone note markdown (convert-to-note).
pub fn card_to_note(card: &TodoCard, board_title: &str) -> String {
    let mut out = format!("# {}\n\n", card.title);
    if !card.description.trim().is_empty() {
        out.push_str(card.description.trim());
        out.push_str("\n\n");
    }
    if !card.subtasks.is_empty() {
        out.push_str("## Subtasks\n\n");
        for sub in &card.subtasks {
            out.push_str(&format!(
                "- [{}] {}\n",
                if sub.done { "x" } else { " " },
                sub.title
            ));
        }
        out.push('\n');
    }
    if !card.comments.is_empty() {
        out.push_str("## Comments\n\n");
        for comment in &card.comments {
            let who = comment.author.as_deref().unwrap_or("unknown");
            let when = comment
                .created
                .as_deref()
                .map(|date| format!(" ({date})"))
                .unwrap_or_default();
            out.push_str(&format!("- **{who}**{when}: {}\n", comment.text));
        }
        out.push('\n');
    }
    out.push_str(&format!("From board: [[{board_title}]]\n"));
    if let Some(due) = &card.due {
        out.push_str(&format!("Due: {due}\n"));
    }
    out
}

/// Cards whose description/note_link references `target`
/// (backlinks for a note title/path).
pub fn backlinks<'a>(board: &'a TodoBoard, target: &str) -> Vec<&'a TodoCard> {
    let needle = target.trim().to_ascii_lowercase();
    board
        .cards
        .iter()
        .filter(|card| {
            card.note_link
                .as_deref()
                .is_some_and(|link| link.to_ascii_lowercase().contains(&needle))
                || card
                    .description
                    .to_ascii_lowercase()
                    .contains(&format!("[[{needle}"))
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    const NOW: &str = "2026-12-27T10:00:00+06:00";

    fn board_with_card() -> (TodoBoard, String, String) {
        let mut board = TodoBoard::new("B");
        let col = board.columns[0].id.clone();
        let card = board.add_card(&col, "Ship", NOW).unwrap();
        (board, col, card)
    }

    #[test]
    fn progress_combines_checklist_and_subtasks() {
        let (mut board, _, id) = board_with_card();
        board.update_card(&id, NOW, |c| {
            c.description = "- [x] a\n- [ ] b".into();
            c.subtasks = vec![
                crate::todo_format::Subtask {
                    title: "s1".into(),
                    done: true,
                    extra: Default::default(),
                },
                crate::todo_format::Subtask {
                    title: "s2".into(),
                    done: false,
                    extra: Default::default(),
                },
            ];
        });
        assert_eq!(card_progress(board.card(&id).unwrap()), Some((2, 4)));
    }

    #[test]
    fn filters_and_swimlanes() {
        let (mut board, _, id) = board_with_card();
        board.update_card(&id, NOW, |c| {
            c.labels = vec!["release".into()];
            c.due = Some("2026-12-20".into());
            c.assignee = Some("MD Rahman".into());
            c.priority = Priority::High;
        });
        let card = board.card(&id).unwrap();
        assert!(card_matches(
            card,
            "ship",
            Some("release"),
            Some("overdue"),
            "2026-12-27"
        ));
        assert!(!card_matches(card, "", None, Some("today"), "2026-12-27"));
        assert_eq!(swimlane_key(card, "label"), "#release");
        assert_eq!(swimlane_key(card, "assignee"), "MD Rahman");
        assert_eq!(initials("MD Rahman"), "MR");
    }

    #[test]
    fn recurrence_next_and_spawn() {
        assert_eq!(
            next_due("2026-01-31", "monthly").as_deref(),
            Some("2026-02-28")
        );
        assert_eq!(
            next_due("2026-12-27", "every:3d").as_deref(),
            Some("2026-12-30")
        );
        let (mut board, _, id) = board_with_card();
        board.update_card(&id, NOW, |c| {
            c.due = Some("2026-12-27".into());
            c.recurrence = Some("weekly".into());
        });
        let next = spawn_recurrence(&mut board, &id, NOW).unwrap();
        assert_eq!(
            board.card(&next).unwrap().due.as_deref(),
            Some("2027-01-03")
        );
    }

    #[test]
    fn dependencies_cycle_and_blockers() {
        let (mut board, col, a) = board_with_card();
        let b = board.add_card(&col, "B", NOW).unwrap();
        board.update_card(&a, NOW, |c| c.blocked_by = vec![b.clone()]);
        assert_eq!(open_blockers(&board, board.card(&a).unwrap()).len(), 1);
        assert!(dependency_cycles(&board, &b, &a));
        assert!(!dependency_cycles(&board, &a, &b));
    }

    #[test]
    fn automation_and_wip() {
        let (mut board, col, id) = board_with_card();
        board.column_mut(&col).unwrap().wip_limit = Some(0);
        board.column_mut(&col).unwrap().automation = Some(crate::todo_format::ColumnAutomation {
            add_labels: vec!["doing".into()],
            remove_labels: vec![],
            set_priority: Some("high".into()),
            extra: Default::default(),
        });
        apply_automation(&mut board, &id, &col);
        assert_eq!(board.card(&id).unwrap().labels, vec!["doing"]);
        assert_eq!(wip_state(&board, &col), (1, Some(0), 1));
    }

    #[test]
    fn calendar_timeline_templates() {
        let (mut board, _, id) = board_with_card();
        board.update_card(&id, NOW, |c| {
            c.start_date = Some("2026-12-25".into());
            c.due = Some("2026-12-27".into());
        });
        assert_eq!(calendar_month(&board, 2026, 12)[0].0, 27);
        assert_eq!(timeline(&board)[0].1, "2026-12-25");
        let sprint = template_board("Sprint", "S", NOW);
        assert_eq!(sprint.columns.len(), 4);
        assert!(sprint.columns[1].wip_limit.is_some());
    }

    #[test]
    fn imports_trello_and_obsidian() {
        let trello = r#"{"name":"T","lists":[{"id":"l1","name":"Todo"}],"cards":[{"idList":"l1","name":"Card A","desc":"d","due":"2026-12-30T00:00:00.000Z","labels":[{"name":"bug"}]}],"members":[]}"#;
        let board = import_trello(trello, NOW).unwrap();
        assert_eq!(board.cards[0].labels, vec!["bug"]);
        assert_eq!(board.cards[0].due.as_deref(), Some("2026-12-30"));
        let md = "## Todo\n\n- [ ] Write docs @{2026-12-30} #docs\n- [x] Old\n\n## Done\n\n- [x] Shipped\n";
        let board = import_obsidian_kanban(md, "K", NOW).unwrap();
        assert_eq!(board.columns.len(), 2);
        assert_eq!(board.cards[0].title, "Write docs");
        assert!(board.columns[1].done);
    }

    #[test]
    fn search_matches_assignee_subtasks_note_link_comments() {
        let (mut board, _, id) = board_with_card();
        board.update_card(&id, NOW, |c| {
            c.assignee = Some("Priya Nair".into());
            c.subtasks = vec![Subtask {
                title: "Book the venue".into(),
                done: false,
                extra: Default::default(),
            }];
            c.note_link = Some("Projects/Launch Plan".into());
            c.comments = vec![CardComment {
                author: Some("Sam Ortiz".into()),
                text: "Budget approved".into(),
                created: None,
                extra: Default::default(),
            }];
        });
        let card = board.card(&id).unwrap();
        for query in ["priya", "venue", "launch plan", "budget", "ortiz"] {
            assert!(
                card_matches(card, query, None, None, "2026-12-27"),
                "{query}"
            );
        }
        assert!(!card_matches(card, "nonexistent", None, None, "2026-12-27"));
        // Vault-index text carries the same fields.
        let text = board.search_text();
        for needle in [
            "Priya Nair",
            "Book the venue",
            "Projects/Launch Plan",
            "Budget approved",
            "Sam Ortiz",
        ] {
            assert!(text.contains(needle), "{text} missing {needle}");
        }
    }

    #[test]
    fn trello_checklists_and_comments_import() {
        // Shape of a real Trello board export: checklists and
        // commentCard actions are top-level, actions newest-first.
        let trello = r#"{
          "name": "Launch",
          "lists": [{"id": "l1", "name": "Todo"}, {"id": "l2", "name": "Old", "closed": true}],
          "members": [{"id": "m1", "fullName": "Priya Nair"}],
          "cards": [
            {"id": "c1", "idList": "l1", "name": "Ship", "desc": "d", "idMembers": ["m1"]},
            {"id": "c2", "idList": "l1", "name": "Gone", "closed": true}
          ],
          "checklists": [
            {"id": "k2", "idCard": "c1", "name": "QA", "pos": 200, "checkItems": [
              {"name": "Smoke test", "state": "incomplete", "pos": 2},
              {"name": "Unit tests", "state": "complete", "pos": 1}]},
            {"id": "k1", "idCard": "c1", "name": "Prep", "pos": 100, "checkItems": [
              {"name": "Tag release", "state": "complete", "pos": 1},
              {"name": "", "state": "incomplete", "pos": 2}]},
            {"id": "k3", "idCard": "c2", "name": "Nope", "pos": 1, "checkItems": [
              {"name": "Dropped with closed card", "state": "incomplete", "pos": 1}]}
          ],
          "actions": [
            {"type": "commentCard", "date": "2026-12-02T09:00:00.000Z",
             "memberCreator": {"fullName": "Sam Ortiz", "username": "sam"},
             "data": {"text": "Second comment", "card": {"id": "c1"}}},
            {"type": "updateCard", "date": "2026-12-01T10:00:00.000Z",
             "data": {"card": {"id": "c1"}}},
            {"type": "commentCard", "date": "2026-12-01T09:00:00.000Z",
             "memberCreator": {"username": "priya"},
             "data": {"text": "First comment", "card": {"id": "c1"}}},
            {"type": "commentCard", "date": "2026-12-03T09:00:00.000Z",
             "memberCreator": {"fullName": "Sam Ortiz"},
             "data": {"text": "On closed card", "card": {"id": "c2"}}}
          ]
        }"#;
        let board = import_trello(trello, NOW).unwrap();
        assert_eq!(board.cards.len(), 1);
        let card = &board.cards[0];
        // Checklist pos order, then item pos order; empty dropped.
        let subtasks: Vec<(&str, bool)> = card
            .subtasks
            .iter()
            .map(|sub| (sub.title.as_str(), sub.done))
            .collect();
        assert_eq!(
            subtasks,
            [
                ("Tag release", true),
                ("Unit tests", true),
                ("Smoke test", false)
            ]
        );
        assert_eq!(card.subtasks[0].extra["checklist"].as_str(), Some("Prep"));
        assert_eq!(card_progress(card), Some((2, 3)));
        // Comments oldest first, author/date preserved, closed-card
        // and non-comment actions excluded.
        assert_eq!(card.comments.len(), 2);
        assert_eq!(card.comments[0].text, "First comment");
        assert_eq!(card.comments[0].author.as_deref(), Some("priya"));
        assert_eq!(card.comments[1].author.as_deref(), Some("Sam Ortiz"));
        assert_eq!(
            card.comments[1].created.as_deref(),
            Some("2026-12-02T09:00:00.000Z")
        );
        // Preserved through save/load and findable by search.
        let parsed = crate::todo_format::TodoBoard::parse(&board.to_bytes()).unwrap();
        assert_eq!(parsed.cards[0].comments, card.comments);
        assert_eq!(parsed.cards[0].subtasks, card.subtasks);
        assert!(card_matches(
            card,
            "second comment",
            None,
            None,
            "2026-12-27"
        ));
        assert!(card_to_note(card, "Launch").contains("## Comments"));
        assert!(board.to_markdown().contains("Comment by Sam Ortiz"));
        assert!(board.to_markdown().contains("  - [x] Tag release"));
    }

    #[test]
    fn obsidian_indented_items_become_subtasks() {
        let md = "---\nkanban-plugin: basic\n---\n\n## Todo\n\n- [ ] Write docs @{2026-12-30} #docs\n\t- [x] Outline\n  - [ ] Draft\n    - plain nested\n  A description line\n- [ ] Second\n  - [ ] Sub of second\n\n## Archive\n\n- [x] Old\n  - [ ] Archived sub\n\n%% kanban:settings\n```\n{\"kanban-plugin\":\"basic\"}\n```\n%%\n";
        let board = import_obsidian_kanban(md, "K", NOW).unwrap();
        assert_eq!(board.columns.len(), 1);
        assert_eq!(board.cards.len(), 2);
        let first = &board.cards[0];
        assert_eq!(first.title, "Write docs");
        let subtasks: Vec<(&str, bool)> = first
            .subtasks
            .iter()
            .map(|sub| (sub.title.as_str(), sub.done))
            .collect();
        assert_eq!(
            subtasks,
            [("Outline", true), ("Draft", false), ("plain nested", false)]
        );
        assert_eq!(first.description, "A description line");
        assert_eq!(board.cards[1].subtasks.len(), 1);
        assert_eq!(board.cards[1].subtasks[0].title, "Sub of second");
        // Indented item before any card is kept as a card.
        let board = import_obsidian_kanban("## Todo\n\n  - [ ] Orphan\n", "K", NOW).unwrap();
        assert_eq!(board.cards.len(), 1);
        assert_eq!(board.cards[0].title, "Orphan");
    }

    #[test]
    fn note_conversion_and_backlinks() {
        let (mut board, _, id) = board_with_card();
        board.update_card(&id, NOW, |c| {
            c.description = "See [[Roadmap]]".into();
            c.note_link = Some("Roadmap.md".into());
        });
        assert!(card_to_note(board.card(&id).unwrap(), "B").contains("From board"));
        assert_eq!(backlinks(&board, "roadmap").len(), 1);
        assert_eq!(format_duration(4800), "1h 20m");
    }
}
