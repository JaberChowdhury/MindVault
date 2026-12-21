//! Debounced autosave scheduling: a pure state machine, no GPUI, no I/O.
//!
//! The app owns the actual writing (see `NotesApp::save_note`); this module
//! only decides *when* a dirty note becomes due for saving. Time is injected
//! as [`Instant`] so the debounce behaviour is unit-testable without a clock
//! or an executor.
//!
//! Behaviour:
//! - Every edit calls [`Autosave::schedule`], which (re)arms that note's
//!   deadline to `now + delay`. Typing therefore keeps pushing the save out;
//!   the note is saved only after `delay` of quiet for that note. Notes are
//!   independent: editing note A does not delay a pending save of note B.
//! - Each `schedule` bumps a generation counter. The app spawns one timer
//!   task per schedule and drops the previous task; a timer that still fires
//!   (already running when replaced) checks [`Autosave::is_current`] and
//!   does nothing if a newer edit superseded it.
//! - [`Autosave::due`] drains the notes whose deadline has passed. The app
//!   saves those that are still dirty; a note saved manually in the meantime
//!   is filtered out there (and cancelled here via [`Autosave::cancel`]).
//! - Disabling autosave cancels everything pending. Manual save, tab close
//!   and quit flushes are unaffected: they do not go through this scheduler.
//! - A failed save is *not* rescheduled here. The app keeps the note dirty
//!   and surfaces the error once; the next edit (or a manual save / close)
//!   retries. Retrying on a timer would hammer a read-only file forever,
//!   and even edit-driven retries back off: after a failure
//!   ([`Autosave::record_failure`]) further edits only re-arm the save
//!   after an exponentially growing cooldown (30s, doubling to a 5min
//!   cap), so typing in a read-only vault does not attempt a doomed
//!   write — and re-report the same error — after every pause. A
//!   successful save or a manual-save cancel clears the backoff, and
//!   manual save / close / quit flushes never consult it.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Quiet period after the last edit before a dirty note is written.
pub const DEFAULT_DELAY: Duration = Duration::from_millis(1500);

/// Cooldown before autosave retries a note whose save just failed
/// (read-only vault, full disk, …). Doubles per consecutive failure.
pub const FAILURE_COOLDOWN: Duration = Duration::from_secs(30);
/// Cap on the failure cooldown, however many saves have failed.
pub const MAX_FAILURE_COOLDOWN: Duration = Duration::from_secs(300);

/// What the app needs to arm a timer after a successful [`Autosave::schedule`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wakeup {
    /// Generation this wakeup belongs to; stale wakeups must be ignored.
    pub generation: u64,
    /// How long to wait before checking [`Autosave::due`].
    pub wait: Duration,
}

#[derive(Clone, Debug)]
pub struct Autosave {
    enabled: bool,
    delay: Duration,
    /// Note index -> deadline. `BTreeMap` keeps `due`/`take_all` output in
    /// note order, which keeps saves (and tests) deterministic.
    pending: BTreeMap<usize, Instant>,
    /// Note index -> (consecutive failures, earliest retry instant).
    failures: BTreeMap<usize, (u32, Instant)>,
    generation: u64,
}

impl Autosave {
    pub fn new(enabled: bool, delay: Duration) -> Self {
        Self {
            enabled,
            delay,
            pending: BTreeMap::new(),
            failures: BTreeMap::new(),
            generation: 0,
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Turn autosave on or off. Turning it off cancels every pending save:
    /// notes stay dirty until a manual save, tab close or quit flush.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.cancel_all();
        }
    }

    /// Record an edit to `note` at `now`, pushing its deadline out by the
    /// full delay. Returns the timer wakeup to arm, or `None` when autosave
    /// is disabled (the edit is then manual-save-only).
    pub fn schedule(&mut self, note: usize, now: Instant) -> Option<Wakeup> {
        if !self.enabled {
            return None;
        }
        // After a failed save the deadline is the later of the usual
        // debounce and the failure cooldown, so a read-only vault is
        // retried at most once per cooldown however much typing happens.
        let mut deadline = now + self.delay;
        if let Some((_, retry_at)) = self.failures.get(&note) {
            deadline = deadline.max(*retry_at);
        }
        self.pending.insert(note, deadline);
        self.generation = self.generation.wrapping_add(1);
        Some(Wakeup {
            generation: self.generation,
            wait: deadline.saturating_duration_since(now),
        })
    }

    /// Record that saving `note` just failed at `now`: the next
    /// edit-driven autosave waits out a cooldown (see module docs).
    /// Returns the cooldown now in effect.
    pub fn record_failure(&mut self, note: usize, now: Instant) -> Duration {
        let failures = self.failures.get(&note).map_or(0, |(count, _)| *count);
        let failures = failures.saturating_add(1);
        let cooldown = FAILURE_COOLDOWN
            .checked_mul(1u32.checked_shl(failures - 1).unwrap_or(u32::MAX))
            .unwrap_or(MAX_FAILURE_COOLDOWN)
            .min(MAX_FAILURE_COOLDOWN);
        self.failures.insert(note, (failures, now + cooldown));
        cooldown
    }

    /// Consecutive save failures recorded for `note` (0 when healthy).
    #[cfg(test)]
    pub fn failure_count(&self, note: usize) -> u32 {
        self.failures.get(&note).map_or(0, |(count, _)| *count)
    }

    /// True when `generation` is still the latest schedule. A timer armed
    /// for an older generation was superseded by a newer edit and must not
    /// save anything (the newer timer will).
    pub fn is_current(&self, generation: u64) -> bool {
        generation == self.generation
    }

    /// The current generation, for re-arming a timer for notes that are
    /// still pending after a partial drain.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Drop `note` from the pending set (saved manually, closed, deleted).
    /// Returns whether it was pending. Also clears any failure backoff:
    /// reaching cancel means the note saved (or went away), so the next
    /// edit starts from a clean slate.
    pub fn cancel(&mut self, note: usize) -> bool {
        self.failures.remove(&note);
        self.pending.remove(&note).is_some()
    }

    pub fn cancel_all(&mut self) {
        // Failure backoff is keyed by note index, and indices are
        // reused across vault switches: a stale cooldown must never
        // delay an unrelated note in the next vault.
        self.failures.clear();
        if !self.pending.is_empty() {
            self.pending.clear();
            // Invalidate any timer already armed for the cancelled saves.
            self.generation = self.generation.wrapping_add(1);
        }
    }

    #[cfg(test)]
    pub fn is_pending(&self, note: usize) -> bool {
        self.pending.contains_key(&note)
    }

    #[cfg(test)]
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// The earliest pending deadline, if any.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.pending.values().copied().min()
    }

    /// How long from `now` until the next note is due. `Some(ZERO)` when a
    /// note is already due; `None` when nothing is pending.
    pub fn time_until_next(&self, now: Instant) -> Option<Duration> {
        self.next_deadline()
            .map(|deadline| deadline.saturating_duration_since(now))
    }

    /// Drain and return the notes whose deadline is at or before `now`, in
    /// note order. Notes not yet due stay pending.
    pub fn due(&mut self, now: Instant) -> Vec<usize> {
        let due: Vec<usize> = self
            .pending
            .iter()
            .filter(|(_, deadline)| **deadline <= now)
            .map(|(note, _)| *note)
            .collect();
        for note in &due {
            self.pending.remove(note);
        }
        due
    }

    /// Drain every pending note regardless of deadline (close/quit flush).
    #[cfg(test)]
    pub fn take_all(&mut self) -> Vec<usize> {
        let notes: Vec<usize> = self.pending.keys().copied().collect();
        self.cancel_all();
        notes
    }

    /// Fix pending indices after the note at `removed` was deleted from the
    /// notes vector: its own pending save is dropped and every later note
    /// shifts down by one, mirroring the app's dirty-set fixup.
    pub fn shift_after_removal(&mut self, removed: usize) {
        self.remap(&|note| {
            if note == removed {
                None
            } else if note > removed {
                Some(note - 1)
            } else {
                Some(note)
            }
        });
    }

    /// Remap every pending/failure index through `map` (`None` drops
    /// the entry), for bulk removals (folder delete) where survivors
    /// renumber by more than a shift. Generation is deliberately not
    /// bumped: deadlines are unchanged, so the already-armed timer is
    /// still the right wakeup and will drain the remapped indices.
    pub fn remap(&mut self, map: &dyn Fn(usize) -> Option<usize>) {
        let old_failures = std::mem::take(&mut self.failures);
        for (note, failure) in old_failures {
            if let Some(note) = map(note) {
                self.failures.insert(note, failure);
            }
        }
        let old = std::mem::take(&mut self.pending);
        for (note, deadline) in old {
            if let Some(note) = map(note) {
                self.pending.insert(note, deadline);
            }
        }
    }
}

impl Default for Autosave {
    fn default() -> Self {
        Self::new(true, DEFAULT_DELAY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, millis: u64) -> Instant {
        base + Duration::from_millis(millis)
    }

    #[test]
    fn schedule_then_due_after_delay() {
        let base = Instant::now();
        let mut autosave = Autosave::new(true, Duration::from_millis(1500));
        let wakeup = autosave.schedule(3, base);
        assert_eq!(wakeup.map(|w| w.wait), Some(Duration::from_millis(1500)));
        assert!(autosave.is_pending(3));
        assert!(autosave.due(at(base, 1499)).is_empty());
        assert!(autosave.is_pending(3));
        // Deadline is inclusive.
        assert_eq!(autosave.due(at(base, 1500)), vec![3]);
        assert!(!autosave.is_pending(3));
        assert!(autosave.due(at(base, 5000)).is_empty());
    }

    #[test]
    fn further_edits_reset_the_deadline() {
        let base = Instant::now();
        let mut autosave = Autosave::new(true, Duration::from_millis(1000));
        let first = autosave.schedule(0, base);
        let second = autosave.schedule(0, at(base, 900));
        // The first timer is stale; only the second may save.
        assert!(!autosave.is_current(first.map(|w| w.generation).unwrap_or(0)));
        assert!(autosave.is_current(second.map(|w| w.generation).unwrap_or(0)));
        assert!(autosave.due(at(base, 1000)).is_empty());
        assert_eq!(autosave.due(at(base, 1900)), vec![0]);
    }

    #[test]
    fn notes_debounce_independently() {
        let base = Instant::now();
        let mut autosave = Autosave::new(true, Duration::from_millis(1000));
        autosave.schedule(1, base);
        autosave.schedule(2, at(base, 600));
        assert_eq!(autosave.pending_count(), 2);
        assert_eq!(autosave.due(at(base, 1000)), vec![1]);
        assert!(autosave.is_pending(2));
        assert_eq!(
            autosave.time_until_next(at(base, 1000)),
            Some(Duration::from_millis(600))
        );
        assert_eq!(autosave.due(at(base, 1600)), vec![2]);
        assert_eq!(autosave.time_until_next(at(base, 1600)), None);
    }

    #[test]
    fn cancel_and_cancel_all() {
        let base = Instant::now();
        let mut autosave = Autosave::new(true, Duration::from_millis(1000));
        autosave.schedule(0, base);
        autosave.schedule(1, base);
        assert!(autosave.cancel(0));
        assert!(!autosave.cancel(0));
        assert_eq!(autosave.due(at(base, 1000)), vec![1]);

        let wakeup = autosave.schedule(2, base);
        autosave.cancel_all();
        assert_eq!(autosave.pending_count(), 0);
        assert!(!autosave.is_current(wakeup.map(|w| w.generation).unwrap_or(0)));
        assert!(autosave.due(at(base, 1000)).is_empty());
    }

    #[test]
    fn disabled_autosave_never_schedules() {
        let base = Instant::now();
        let mut autosave = Autosave::new(false, Duration::from_millis(1000));
        assert_eq!(autosave.schedule(0, base), None);
        assert_eq!(autosave.pending_count(), 0);

        // Disabling mid-flight cancels what was already pending.
        autosave.set_enabled(true);
        assert!(autosave.schedule(0, base).is_some());
        autosave.set_enabled(false);
        assert_eq!(autosave.pending_count(), 0);
        assert!(autosave.due(at(base, 1000)).is_empty());
    }

    #[test]
    fn take_all_drains_in_note_order() {
        let base = Instant::now();
        let mut autosave = Autosave::new(true, Duration::from_millis(1000));
        autosave.schedule(5, base);
        autosave.schedule(2, at(base, 500));
        assert_eq!(autosave.take_all(), vec![2, 5]);
        assert_eq!(autosave.pending_count(), 0);
    }

    #[test]
    fn shift_after_removal_remaps_indices() {
        let base = Instant::now();
        let mut autosave = Autosave::new(true, Duration::from_millis(1000));
        autosave.schedule(0, base);
        autosave.schedule(2, base);
        autosave.schedule(4, at(base, 500));
        autosave.shift_after_removal(2);
        assert!(autosave.is_pending(0));
        assert!(!autosave.is_pending(2));
        // Note 4 became note 3, keeping its later deadline.
        assert!(autosave.is_pending(3));
        assert_eq!(autosave.due(at(base, 1000)), vec![0]);
        assert_eq!(autosave.due(at(base, 1500)), vec![3]);
    }

    #[test]
    fn failed_save_backs_off_instead_of_retry_storming() {
        // Read-only vault: save fails, user keeps typing. Each edit
        // re-arms autosave, but the deadline must stay at the cooldown
        // end — not 1.5s after every pause.
        let base = Instant::now();
        let mut autosave = Autosave::new(true, Duration::from_millis(1500));
        autosave.schedule(0, base);
        assert_eq!(autosave.due(at(base, 1500)), vec![0]);
        assert_eq!(autosave.record_failure(0, at(base, 1500)), FAILURE_COOLDOWN);
        // Typing right after the failure: due only when cooldown ends.
        let wakeup = autosave.schedule(0, at(base, 2000));
        assert_eq!(
            wakeup.map(|w| w.wait),
            Some(FAILURE_COOLDOWN - Duration::from_millis(500))
        );
        assert!(autosave.due(at(base, 3500)).is_empty());
        let retry_at = at(base, 1500) + FAILURE_COOLDOWN;
        assert_eq!(autosave.due(retry_at), vec![0]);
        // A second consecutive failure doubles the cooldown.
        assert_eq!(autosave.record_failure(0, retry_at), FAILURE_COOLDOWN * 2);
        assert_eq!(autosave.failure_count(0), 2);
        // Other notes are unaffected by note 0's backoff.
        let wakeup = autosave.schedule(1, retry_at);
        assert_eq!(wakeup.map(|w| w.wait), Some(Duration::from_millis(1500)));
        // Success (cancel) clears the backoff entirely.
        autosave.cancel(0);
        assert_eq!(autosave.failure_count(0), 0);
        let wakeup = autosave.schedule(0, retry_at);
        assert_eq!(wakeup.map(|w| w.wait), Some(Duration::from_millis(1500)));
    }

    #[test]
    fn failure_cooldown_is_capped() {
        let base = Instant::now();
        let mut autosave = Autosave::default();
        let mut cooldown = Duration::ZERO;
        for _ in 0..32 {
            cooldown = autosave.record_failure(0, base);
        }
        assert_eq!(cooldown, MAX_FAILURE_COOLDOWN);
        // Removal remaps the backoff with the note index.
        autosave.shift_after_removal(0);
        assert_eq!(autosave.failure_count(0), 0);
    }
}
