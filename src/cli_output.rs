use std::fmt::{self, Arguments};
use std::io::{IsTerminal, Write, stderr, stdout};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use anstyle_progress::{TermProgress, supports_term_progress};
use indicatif::{ProgressBar, ProgressState, ProgressStyle};
use torrent_utils::{ProgressKind, ProgressReporter};

const COLOR_RESET: &str = "\x1b[0m";
const COLOR_SUCCESS: &str = "\x1b[92m";
const COLOR_PROGRESS_RED: &str = "\x1b[31m";
const COLOR_PROGRESS_GREEN: &str = "\x1b[32m";
const COLOR_PROGRESS_YELLOW: &str = "\x1b[33m";
const COLOR_PROGRESS_BLUE: &str = "\x1b[34m";
const COLOR_PROGRESS_CYAN: &str = "\x1b[36m";
pub(crate) const COLOR_LABEL: &str = "\x1b[94m";
const COLOR_WARNING: &str = "\x1b[93m";
const COLOR_ERROR: &str = "\x1b[91m";
const PROGRESS_BAR_WIDTH: usize = 40;

#[derive(Clone, Copy)]
pub(crate) enum OutputStream {
    Stdout,
    Stderr,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OutputStyle {
    Plain,
    Success,
    Label,
    Warning,
    Error,
}

impl OutputStyle {
    const fn ansi(self) -> &'static str {
        match self {
            Self::Plain => "",
            Self::Success => COLOR_SUCCESS,
            Self::Label => COLOR_LABEL,
            Self::Warning => COLOR_WARNING,
            Self::Error => COLOR_ERROR,
        }
    }
}

#[derive(Clone, Copy)]
struct MessageStyle {
    output: OutputStyle,
    color_detail: bool,
    newline: bool,
}

struct Message<'a> {
    style: MessageStyle,
    prefix: Arguments<'a>,
    detail: Arguments<'a>,
}

pub(crate) fn print(
    stream: OutputStream,
    style: OutputStyle,
    prefix: Arguments<'_>,
    detail: Arguments<'_>,
    color_detail: bool,
    newline: bool,
) {
    let message = Message {
        style: MessageStyle {
            output: style,
            color_detail,
            newline,
        },
        prefix,
        detail,
    };

    match stream {
        OutputStream::Stdout => {
            let stdout = stdout();
            write_message(stdout.lock(), stdout.is_terminal(), &message);
        }
        OutputStream::Stderr => {
            let stderr = stderr();
            write_message(stderr.lock(), stderr.is_terminal(), &message);
        }
    }
}

fn write_message(mut output: impl Write, is_terminal: bool, message: &Message<'_>) {
    let color = message.style.output.ansi();
    let colored = is_terminal && !color.is_empty();
    if colored {
        let _ = write!(output, "{color}");
    }
    let _ = output.write_fmt(message.prefix);
    if colored && !message.style.color_detail {
        let _ = write!(output, "{COLOR_RESET}");
    }
    let _ = output.write_fmt(message.detail);
    if colored && message.style.color_detail {
        let _ = write!(output, "{COLOR_RESET}");
    }
    if message.style.newline {
        let _ = writeln!(output);
    }
}

macro_rules! outputln {
    (error, $prefix:expr, $($arg:tt)*) => {
        $crate::cli_output::print(
            $crate::cli_output::OutputStream::Stderr,
            $crate::cli_output::OutputStyle::Error,
            format_args!($prefix),
            format_args!($($arg)*),
            true,
            true,
        )
    };
    (plain, $prefix:expr, $($arg:tt)*) => {
        $crate::cli_output::print(
            $crate::cli_output::OutputStream::Stdout,
            $crate::cli_output::OutputStyle::Plain,
            format_args!($prefix),
            format_args!($($arg)*),
            false,
            true,
        )
    };
    (label, $prefix:expr, $($arg:tt)*) => {
        $crate::cli_output::print(
            $crate::cli_output::OutputStream::Stdout,
            $crate::cli_output::OutputStyle::Label,
            format_args!($prefix),
            format_args!($($arg)*),
            false,
            true,
        )
    };
    ($stream:expr, $style:expr, $($arg:tt)*) => {
        $crate::cli_output::print(
            $stream,
            $style,
            format_args!($($arg)*),
            format_args!(""),
            true,
            true,
        )
    };
}

pub(crate) use outputln;

fn verification_line(
    label: &str,
    total: usize,
    passed: usize,
    failed: usize,
    color: bool,
) -> String {
    let status = if failed == 0 {
        format!("{passed:8} passed")
    } else {
        format!("{failed:8} failed")
    };
    let colored_status = if color {
        let status_color = if failed == 0 {
            COLOR_SUCCESS
        } else {
            COLOR_ERROR
        };
        format!("{status_color}{status}{COLOR_RESET}")
    } else {
        status
    };

    let label = if color {
        format!("{COLOR_LABEL}{label}{COLOR_RESET}")
    } else {
        label.to_string()
    };

    if failed == 0 {
        format!("{label} {total:8} total = {colored_status} + {failed:8} failed")
    } else {
        format!("{label} {total:8} total = {passed:8} passed + {colored_status}")
    }
}

pub(crate) fn print_verification_line(label: &str, total: usize, passed: usize, failed: usize) {
    println!(
        "{}",
        verification_line(label, total, passed, failed, stdout().is_terminal())
    );
}

pub(crate) struct StyledSpan {
    pub(crate) style: OutputStyle,
    pub(crate) text: String,
}

impl StyledSpan {
    pub(crate) fn plain(text: impl Into<String>) -> Self {
        Self {
            style: OutputStyle::Plain,
            text: text.into(),
        }
    }

    pub(crate) fn label(text: impl Into<String>) -> Self {
        Self {
            style: OutputStyle::Label,
            text: text.into(),
        }
    }
}

pub(crate) type StyledLine = Vec<StyledSpan>;

fn write_styled_line(output: &mut impl Write, line: &[StyledSpan], color: bool) {
    for span in line {
        let ansi = span.style.ansi();
        if color && !ansi.is_empty() {
            let _ = write!(output, "{ansi}{}{COLOR_RESET}", span.text);
        } else {
            let _ = write!(output, "{}", span.text);
        }
    }
    let _ = writeln!(output);
}

pub(crate) fn print_styled_lines(lines: &[StyledLine]) {
    let stdout = stdout();
    let color = stdout.is_terminal();
    let mut output = stdout.lock();
    for line in lines {
        write_styled_line(&mut output, line, color);
    }
}

const NO_PERCENT: u8 = u8::MAX;

fn progress_percent(position: u64, length: u64) -> Option<u8> {
    (length > 0).then(|| (u128::from(position) * 100 / u128::from(length)).min(100) as u8)
}

fn write_terminal_progress(progress: TermProgress) {
    let mut output = stderr().lock();
    let _ = write!(output, "{progress}");
    let _ = output.flush();
}

fn write_repeated(w: &mut dyn fmt::Write, ch: char, count: usize) -> fmt::Result {
    for _ in 0..count {
        w.write_char(ch)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct SegmentedBarState {
    pos: u64,
    skipped: u64,
    failed: u64,
    len: u64,
    finished: bool,
}

fn write_segmented_bar(
    w: &mut dyn fmt::Write,
    bar: SegmentedBarState,
    width: usize,
    color: bool,
) -> fmt::Result {
    let (skipped_chars, failed_chars, checked_chars, remaining_chars) = if bar.len == 0 {
        if bar.finished {
            (0, 0, width, 0)
        } else {
            (0, 0, 0, width)
        }
    } else {
        let pos = bar.pos.min(bar.len);
        let skipped = bar.skipped.min(pos);
        let failed = bar.failed.min(pos - skipped);
        let mut skipped_chars = if skipped == 0 {
            0
        } else {
            ((u128::from(skipped) * width as u128) / u128::from(bar.len))
                .max(1)
                .min(width as u128) as usize
        };
        let mut failed_chars = if failed == 0 {
            0
        } else {
            ((u128::from(failed) * width as u128) / u128::from(bar.len))
                .max(1)
                .min(width as u128) as usize
        };
        if skipped_chars + failed_chars > width {
            if skipped_chars >= failed_chars {
                skipped_chars = width - failed_chars;
            } else {
                failed_chars = width - skipped_chars;
            }
        }
        let filled = ((u128::from(pos) * width as u128) / u128::from(bar.len))
            .max((skipped_chars + failed_chars) as u128)
            .min(width as u128) as usize;
        let checked_chars = filled - skipped_chars - failed_chars;
        let remaining_chars = width - filled;
        (skipped_chars, failed_chars, checked_chars, remaining_chars)
    };

    if skipped_chars > 0 {
        if color {
            w.write_str(COLOR_PROGRESS_YELLOW)?;
        }
        write_repeated(w, '#', skipped_chars)?;
        if color {
            w.write_str(COLOR_RESET)?;
        }
    }

    if failed_chars > 0 {
        if color {
            w.write_str(COLOR_PROGRESS_RED)?;
        }
        write_repeated(w, '#', failed_chars)?;
        if color {
            w.write_str(COLOR_RESET)?;
        }
    }

    if checked_chars > 0 {
        if color {
            w.write_str(COLOR_PROGRESS_CYAN)?;
        }
        if remaining_chars > 0 {
            write_repeated(w, '#', checked_chars - 1)?;
            w.write_char('>')?;
        } else {
            write_repeated(w, '#', checked_chars)?;
        }
        if color {
            w.write_str(COLOR_RESET)?;
        }
    }

    if remaining_chars > 0 {
        if color {
            w.write_str(COLOR_PROGRESS_BLUE)?;
        }
        write_repeated(w, '-', remaining_chars)?;
        if color {
            w.write_str(COLOR_RESET)?;
        }
    }

    Ok(())
}

pub(crate) struct CliProgress {
    bar: RwLock<Option<ProgressBar>>,
    skipped: Arc<AtomicUsize>,
    failed: Arc<AtomicUsize>,
    terminal_enabled: AtomicBool,
    last_percent: AtomicU8,
}

impl CliProgress {
    pub(crate) fn new() -> Self {
        Self {
            bar: RwLock::new(None),
            skipped: Arc::new(AtomicUsize::new(0)),
            failed: Arc::new(AtomicUsize::new(0)),
            terminal_enabled: AtomicBool::new(false),
            last_percent: AtomicU8::new(NO_PERCENT),
        }
    }

    fn bar_read(&self) -> RwLockReadGuard<'_, Option<ProgressBar>> {
        self.bar.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn bar_write(&self) -> RwLockWriteGuard<'_, Option<ProgressBar>> {
        self.bar.write().unwrap_or_else(PoisonError::into_inner)
    }

    fn take_bar(&self) -> Option<ProgressBar> {
        self.bar_write().take()
    }

    fn clear_terminal(&self) {
        if self.terminal_enabled.swap(false, Ordering::AcqRel) {
            write_terminal_progress(TermProgress::remove());
        }
        self.last_percent.store(NO_PERCENT, Ordering::Release);
    }

    fn cleanup(&self) {
        if let Some(bar) = self.take_bar() {
            bar.finish_and_clear();
        }
        self.skipped.store(0, Ordering::Release);
        self.failed.store(0, Ordering::Release);
        self.clear_terminal();
    }
}

impl ProgressReporter for CliProgress {
    fn begin(&self, total: usize) {
        self.skipped.store(0, Ordering::Release);
        self.failed.store(0, Ordering::Release);
        let skipped = Arc::clone(&self.skipped);
        let failed = Arc::clone(&self.failed);
        let is_tty = stderr().is_terminal();

        let pb = ProgressBar::new(total as u64);
        pb.set_style(
            ProgressStyle::with_template(
                "{spinner:.green} [{segmented_bar}] [{pos}/{len}] pieces ({percent}%, eta: {eta})",
            )
            .expect("the progress bar template is valid")
            .with_key(
                "segmented_bar",
                move |state: &ProgressState, w: &mut dyn fmt::Write| {
                    let _ = write_segmented_bar(
                        w,
                        SegmentedBarState {
                            pos: state.pos(),
                            skipped: skipped.load(Ordering::Acquire) as u64,
                            failed: failed.load(Ordering::Acquire) as u64,
                            len: state.len().unwrap_or_default(),
                            finished: false,
                        },
                        PROGRESS_BAR_WIDTH,
                        is_tty,
                    );
                },
            ),
        );
        *self.bar_write() = Some(pb);
        self.clear_terminal();

        let enabled = total > 0 && supports_term_progress(is_tty);
        if enabled {
            self.last_percent.store(0, Ordering::Release);
            self.terminal_enabled.store(true, Ordering::Release);
            write_terminal_progress(TermProgress::start().percent(0));
        }
    }

    fn advance(&self, delta: usize, kind: ProgressKind) {
        match kind {
            ProgressKind::Skipped => {
                self.skipped.fetch_add(delta, Ordering::AcqRel);
            }
            ProgressKind::Failed => {
                self.failed.fetch_add(delta, Ordering::AcqRel);
            }
            ProgressKind::Processed => {}
        }

        let percent = {
            let bar = self.bar_read();
            let Some(pb) = bar.as_ref() else {
                return;
            };
            pb.inc(delta as u64);
            if !self.terminal_enabled.load(Ordering::Acquire) {
                return;
            }
            progress_percent(pb.position(), pb.length().unwrap_or_default())
        };
        let Some(percent) = percent else {
            return;
        };

        let mut prev = self.last_percent.load(Ordering::Acquire);
        while prev == NO_PERCENT || percent > prev {
            match self.last_percent.compare_exchange_weak(
                prev,
                percent,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    write_terminal_progress(TermProgress::start().percent(percent));
                    break;
                }
                Err(actual) => prev = actual,
            }
        }
    }

    fn finish(&self) {
        let skipped = self.skipped.swap(0, Ordering::AcqRel) as u64;
        let failed = self.failed.swap(0, Ordering::AcqRel) as u64;
        if let Some(pb) = self.take_bar() {
            let elapsed = pb.elapsed();
            let pieces_count = pb.length().unwrap_or_default();
            pb.finish_and_clear();
            if stderr().is_terminal() {
                let mut bar = String::with_capacity(PROGRESS_BAR_WIDTH + 48);
                let _ = write_segmented_bar(
                    &mut bar,
                    SegmentedBarState {
                        pos: pieces_count,
                        skipped,
                        failed,
                        len: pieces_count,
                        finished: true,
                    },
                    PROGRESS_BAR_WIDTH,
                    true,
                );
                let (icon_color, icon) = if failed > 0 {
                    (COLOR_PROGRESS_RED, '✗')
                } else if skipped > 0 {
                    (COLOR_PROGRESS_YELLOW, '✗')
                } else {
                    (COLOR_PROGRESS_GREEN, '✓')
                };
                eprintln!(
                    "{icon_color}{icon}{COLOR_RESET} [{bar}] [{pieces_count}/{pieces_count}] pieces (100%, eta: 0s)"
                );
            }
            eprintln!("Processed {pieces_count} pieces in {elapsed:.2?}");
        }

        self.clear_terminal();
    }

    fn abandon(&self) {
        self.cleanup();
    }
}

impl Drop for CliProgress {
    fn drop(&mut self) {
        self.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_colors_only_the_relevant_result() {
        let passed = verification_line("Pieces:", 2, 2, 0, true);
        assert!(passed.contains("\x1b[92m       2 passed\x1b[0m"));
        assert!(!passed.contains("\x1b[91m"));

        let failed = verification_line("Pieces:", 2, 1, 1, true);
        assert!(failed.contains("\x1b[91m       1 failed\x1b[0m"));
        assert!(!failed.contains("\x1b[92m"));
    }

    #[test]
    fn progress_percent_is_bounded() {
        assert_eq!(progress_percent(0, 10), Some(0));
        assert_eq!(progress_percent(5, 10), Some(50));
        assert_eq!(progress_percent(10, 10), Some(100));
        assert_eq!(progress_percent(11, 10), Some(100));
        assert_eq!(progress_percent(0, 0), None);
    }

    #[test]
    fn styled_lines_color_only_labeled_spans() {
        let line = vec![StyledSpan::label("  Name:"), StyledSpan::plain(" example")];

        let mut colored = Vec::new();
        write_styled_line(&mut colored, &line, true);
        assert_eq!(
            String::from_utf8(colored).expect("styled output is UTF-8"),
            "\x1b[94m  Name:\x1b[0m example\n"
        );

        let mut plain = Vec::new();
        write_styled_line(&mut plain, &line, false);
        assert_eq!(
            String::from_utf8(plain).expect("styled output is UTF-8"),
            "  Name: example\n"
        );
    }

    #[test]
    fn segmented_bar_colors_skipped_failed_checked_and_remaining_segments() {
        let render = |pos, skipped, failed, len, width, color, finished| {
            let mut out = String::new();
            write_segmented_bar(
                &mut out,
                SegmentedBarState {
                    pos,
                    skipped,
                    failed,
                    len,
                    finished,
                },
                width,
                color,
            )
            .expect("write segmented bar");
            out
        };

        // 2 yellow skipped + 1 red failed + 3 cyan checked (##>) + 2 blue remaining (--)
        assert_eq!(
            render(6, 2, 1, 8, 8, true, false),
            "\x1b[33m##\x1b[0m\x1b[31m#\x1b[0m\x1b[36m##>\x1b[0m\x1b[34m--\x1b[0m"
        );

        // Tiny non-zero skipped and failed (1 of 1000 each) both remain visible.
        assert_eq!(
            render(2, 1, 1, 1000, 8, true, false),
            "\x1b[33m#\x1b[0m\x1b[31m#\x1b[0m\x1b[34m------\x1b[0m"
        );

        // All skipped at completion renders fully yellow.
        assert_eq!(
            render(10, 10, 0, 10, 8, true, true),
            "\x1b[33m########\x1b[0m"
        );

        // All failed at completion renders fully red.
        assert_eq!(
            render(10, 0, 10, 10, 8, true, true),
            "\x1b[31m########\x1b[0m"
        );

        // No skipped or failed at completion renders fully cyan.
        assert_eq!(
            render(10, 0, 0, 10, 8, true, true),
            "\x1b[36m########\x1b[0m"
        );

        // Plain mode emits no ANSI escapes.
        assert_eq!(render(6, 2, 1, 8, 8, false, false), "#####>--");
    }
}
