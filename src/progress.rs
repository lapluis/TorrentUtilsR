/// Categorizes a batch of completed pieces for progress reporting.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgressKind {
    /// Pieces read and hashed without a verification mismatch.
    Processed,
    /// Pieces whose computed hash did not match the expected torrent hash.
    Failed,
    /// Pieces skipped because a referenced file was missing or had the wrong size.
    Skipped,
}

/// Receives piece-processing progress without coupling the core library to a UI.
pub trait ProgressReporter: Sync {
    fn begin(&self, total: usize);
    fn advance(&self, delta: usize, kind: ProgressKind);
    fn finish(&self);
    /// Clears progress after a failure or cancellation without reporting success.
    fn abandon(&self);
}

pub(crate) struct ProgressGuard<'a> {
    reporter: Option<&'a dyn ProgressReporter>,
    completed: bool,
}

impl<'a> ProgressGuard<'a> {
    pub(crate) fn begin(reporter: Option<&'a dyn ProgressReporter>, total: usize) -> Self {
        if let Some(reporter) = reporter {
            reporter.begin(total);
        }
        Self {
            reporter,
            completed: false,
        }
    }

    pub(crate) fn advance(&self, delta: usize, kind: ProgressKind) {
        if let Some(reporter) = self.reporter {
            reporter.advance(delta, kind);
        }
    }

    pub(crate) fn finish(&mut self) {
        if self.completed {
            return;
        }
        self.completed = true;
        if let Some(reporter) = self.reporter {
            reporter.finish();
        }
    }
}

impl Drop for ProgressGuard<'_> {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        self.completed = true;
        if let Some(reporter) = self.reporter {
            reporter.abandon();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Recording {
        begins: AtomicUsize,
        processed: AtomicUsize,
        failed: AtomicUsize,
        skipped: AtomicUsize,
        finishes: AtomicUsize,
        abandons: AtomicUsize,
    }

    impl ProgressReporter for Recording {
        fn begin(&self, _total: usize) {
            self.begins.fetch_add(1, Ordering::SeqCst);
        }

        fn advance(&self, delta: usize, kind: ProgressKind) {
            match kind {
                ProgressKind::Processed => self.processed.fetch_add(delta, Ordering::SeqCst),
                ProgressKind::Failed => self.failed.fetch_add(delta, Ordering::SeqCst),
                ProgressKind::Skipped => self.skipped.fetch_add(delta, Ordering::SeqCst),
            };
        }

        fn finish(&self) {
            self.finishes.fetch_add(1, Ordering::SeqCst);
        }

        fn abandon(&self) {
            self.abandons.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn guard_finishes_on_success() {
        let recording = Recording::default();
        {
            let mut guard = ProgressGuard::begin(Some(&recording), 5);
            guard.advance(2, ProgressKind::Processed);
            guard.advance(1, ProgressKind::Failed);
            guard.advance(2, ProgressKind::Skipped);
            guard.finish();
        }

        assert_eq!(recording.begins.load(Ordering::SeqCst), 1);
        assert_eq!(recording.processed.load(Ordering::SeqCst), 2);
        assert_eq!(recording.failed.load(Ordering::SeqCst), 1);
        assert_eq!(recording.skipped.load(Ordering::SeqCst), 2);
        assert_eq!(recording.finishes.load(Ordering::SeqCst), 1);
        assert_eq!(recording.abandons.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn guard_abandons_when_dropped_without_finish() {
        let recording = Recording::default();
        {
            let guard = ProgressGuard::begin(Some(&recording), 3);
            guard.advance(1, ProgressKind::Processed);
        }

        assert_eq!(recording.begins.load(Ordering::SeqCst), 1);
        assert_eq!(recording.processed.load(Ordering::SeqCst), 1);
        assert_eq!(recording.finishes.load(Ordering::SeqCst), 0);
        assert_eq!(recording.abandons.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn finish_is_idempotent() {
        let recording = Recording::default();
        {
            let mut guard = ProgressGuard::begin(Some(&recording), 1);
            guard.finish();
            guard.finish();
        }

        assert_eq!(recording.finishes.load(Ordering::SeqCst), 1);
        assert_eq!(recording.abandons.load(Ordering::SeqCst), 0);
    }
}
