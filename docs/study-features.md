# Study features: flashcards, study mode, task reminders

Three optional built-in plugins (Settings → Core plugins; on by
default, turning one off removes its ribbon button, refuses its
commands, closes its tab and stops its timers). Pure logic lives in
`crates/feat-flashcards`, `crates/feat-study` and
`crates/feat-reminders`; the app wiring is `app/src/app/study_features.rs`.
Everything is local: no cloud, no AI APIs.

## Flashcards (`flashcards`, ribbon + `open-flashcards`)

Cards are parsed from ordinary notes, code fences skipped:

- `Q:: question` line followed by `A:: answer` (answer may continue
  over following lines), or both on one line.
- A line ending in `#flashcard` (or `#flashcard/<deck>`): text before
  the tag is the front, following non-blank lines are the back.
- Cloze deletions `{{c1::hidden}}` / `{{c1::hidden::hint}}`: one card
  per cloze number.

Review tab: due count, deck filter by top folder or tag, reveal, then
Again / Hard / Good / Easy. Scheduling is classic SM-2 (intervals
1d → 6d → previous × easiness, easiness floor 1.3, lapse re-queues the
card in the same session), persisted in `.mindvault/flashcards.json`
keyed by a stable hash of source + question — editing an answer keeps
its schedule, editing the question starts a fresh card.

Export (`export-flashcards-anki`) writes a real Anki **`.apkg`**
deck (ZIP + `collection.anki2` SQLite, Basic + Cloze notes, tags,
SM-2 schedule mapped to Anki interval/ease/reps/lapses) plus the
plain CSV, into the vault root. **Import Anki deck (.apkg)** in the
flashcards tab reads a deck back: cards land in
`Anki Import/<deck>.md` as Q/A lines with scheduling carried over
(due reset to today). Media files inside a package are listed but
not extracted; `collection.anki21b` (zstd) packages need Anki's
"Support older Anki versions" export option.

## Study mode (`study-mode`, ribbon + `open-study-mode`)

Dashboard tab with:

- **Pomodoro**: 25m focus / 5m break / 15m long break every 4,
  tied to the note active when focus starts; auto-break is a plugin
  settings row. State in `.mindvault/study.json`.
- **Exam countdowns**: from note frontmatter (`exam: YYYY-MM-DD`,
  optional `subject:`/`course:`, `exam_date` also accepted) merged
  with a settings list you can add/remove on the dashboard.
- **Syllabus checklists**: any note with `- [ ]` / `- [x]` lines,
  progress percent + next open item.
- **Revision due**: flashcards due, exams within 14 days, unfinished
  syllabi, and stale notes. Stale means *last modified* 14+ days ago
  (labelled as such — there is no last-studied tracking).
- Task reminders (below) are listed here too.

## Task reminders (`task-reminders`, `check-task-reminders`)

Parses due dates from open checkbox tasks (`📅 YYYY-MM-DD`,
`due:: YYYY-MM-DD HH:MM`; done/cancelled never remind) and `.todo`
board cards with a `due` date (completed/archived skipped).
Date-only dues count as 09:00 local.

Scheduling (`.mindvault/reminders.json`): lead time (0/15/60/1440m,
cycled on the dashboard), quiet hours 22:00–07:00 (defer, never
drop; plugin settings row), snooze (default 60m), and dedupe — each
(task, due, lead) fires once; rescheduling re-arms. Firing shows a
toast and, if enabled, an OS notification via `notify-rust` (already
in the lockfile). A background check runs every minute **only while
the plugin is on**.

Honest limits: reminders fire only while MindVault is running (no OS
scheduler registration), and an overdue reminder fires once on the
next check after launch rather than at the exact due time.
