use std::io::{Write, stdin, stdout};
use std::path::Path;
use std::process::ExitCode;

use chrono::Local;
use torrent_utils::{
    CreateOptions, ProgressReporter, Torrent, TorrentMetadata, TrInfo, VerificationOptions,
    VerificationReport, WalkMode,
};

use crate::cli_output::{
    CliProgress, OutputStream, OutputStyle, outputln, print_styled_lines, print_verification_line,
};
use crate::render::{file_tree, human_size, torrent_info};
use crate::{Args, Config, NAME_VERSION};

pub(crate) struct CliError {
    style: OutputStyle,
    message: String,
}

impl CliError {
    pub(crate) fn error(message: impl Into<String>) -> Self {
        Self {
            style: OutputStyle::Error,
            message: message.into(),
        }
    }

    fn warning(message: impl Into<String>) -> Self {
        Self {
            style: OutputStyle::Warning,
            message: message.into(),
        }
    }

    pub(crate) fn report(&self) {
        outputln!(OutputStream::Stderr, self.style, "{}", self.message);
    }
}

fn with_progress<T>(quiet: bool, operation: impl FnOnce(Option<&dyn ProgressReporter>) -> T) -> T {
    let progress = (!quiet).then(CliProgress::new);
    let reporter = progress
        .as_ref()
        .map(|progress| progress as &dyn ProgressReporter);
    let result = operation(reporter);
    drop(progress);
    result
}

const EXIT_VERIFICATION_FAILED: u8 = 2;

fn is_torrent_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 8 && bytes[bytes.len() - 8..].eq_ignore_ascii_case(b".torrent")
}

pub(crate) fn run(args: &Args, config: &Config) -> Result<ExitCode, CliError> {
    match args.input.len() {
        1 if is_torrent_path(&args.input[0]) => {
            run_info(&args.input[0], args).map(|()| ExitCode::SUCCESS)
        }
        1 => run_create(&args.input[0], args, config).map(|()| ExitCode::SUCCESS),
        2 => run_verify(&args.input, args, config),
        _ => Err(CliError::error(
            "Error: Please provide one target (create), one .torrent (info), or a .torrent plus target (verify).",
        )),
    }
}

fn run_info(input: &str, args: &Args) -> Result<(), CliError> {
    if !args.quiet {
        outputln!(plain, "I:", " Info mode.");
        outputln!(label, "Torrent:", " {input}");
    }

    let torrent = Torrent::read_torrent(input)
        .map_err(|e| CliError::error(format!("Error reading torrent file: {e}")))?;

    if args.print_tree {
        print!("{}", file_tree(&torrent));
    } else {
        print_styled_lines(&torrent_info(&torrent));
    }

    Ok(())
}

fn resolve_create_options(args: &Args, config: &Config) -> Result<CreateOptions, CliError> {
    let piece_size = args.piece_size.unwrap_or(config.piece_size);
    if !(14..=27).contains(&piece_size) {
        return Err(CliError::error(
            "Error: Piece size must be between 14 and 27.",
        ));
    }

    let walk_mode = WalkMode::try_from(args.walk_mode.unwrap_or(config.walk_mode))
        .map_err(|_| CliError::error("Error: Invalid walk mode."))?;

    Ok(CreateOptions {
        piece_length: 1usize << piece_size,
        private: args.private || config.private,
        n_jobs: config.n_jobs,
        walk_mode,
        source: args
            .source
            .clone()
            .or_else(|| config.source.clone())
            .filter(|s| !s.is_empty()),
    })
}

fn resolve_tracker_list(args: &Args, config: &Config) -> Vec<String> {
    if args.announce.is_empty() {
        config.tracker_list.clone()
    } else if args.announce.iter().any(|s| s.is_empty()) {
        Vec::new()
    } else {
        args.announce.clone()
    }
}

fn resolve_output_path(input: &str, output: Option<&str>) -> Result<String, CliError> {
    let Some(path) = output else {
        let trimmed = input.trim_end_matches(['/', '\\']);
        let base = if trimmed.is_empty() { input } else { trimmed };
        return Ok(format!("{base}.torrent"));
    };

    if !is_torrent_path(path) {
        return Err(CliError::error("Error: Output path must end with .torrent"));
    }

    let path_obj = Path::new(path);
    let has_directory = path_obj
        .parent()
        .is_some_and(|parent| !parent.as_os_str().is_empty());
    if path_obj.is_absolute() || has_directory {
        return Ok(path.to_string());
    }

    let parent_path = Path::new(input).parent().unwrap_or_else(|| Path::new("."));
    Ok(parent_path.join(path).to_string_lossy().to_string())
}

fn resolve_overwrite_policy(
    torrent_path: &str,
    force: bool,
    confirm: bool,
) -> Result<bool, CliError> {
    if force || !Path::new(torrent_path).exists() {
        return Ok(force);
    }
    if !confirm {
        return Err(CliError::error(
            "Error writing torrent file: File already exists, use -f to overwrite",
        ));
    }
    if confirm_overwrite(torrent_path) {
        return Ok(true);
    }
    Err(CliError::warning(
        "⚠ Creation cancelled; existing torrent file was not changed.",
    ))
}

fn build_torrent_metadata(args: &Args, tracker_list: Vec<String>) -> TorrentMetadata {
    let announce = tracker_list.first().cloned();
    let announce_list = if tracker_list.is_empty() {
        None
    } else {
        Some(tracker_list.into_iter().map(|url| vec![url]).collect())
    };

    TorrentMetadata {
        announce,
        announce_list,
        comment: args.comment.clone(),
        created_by: Some(NAME_VERSION.to_string()),
        creation_date: if args.no_date {
            None
        } else {
            Some(Local::now().timestamp())
        },
        encoding: Some(String::from("UTF-8")),
    }
}

fn run_create(input: &str, args: &Args, config: &Config) -> Result<(), CliError> {
    if !args.quiet {
        outputln!(plain, "I:", " Create mode.");
    }

    let create_options = resolve_create_options(args, config)?;
    let torrent_path = resolve_output_path(input, args.output.as_deref())?;
    let force_overwrite =
        resolve_overwrite_policy(&torrent_path, args.force, config.confirm_overwrite)?;

    if !args.quiet {
        outputln!(label, "Target:", "  {input}");
        outputln!(label, "Torrent:", " {torrent_path}");
        outputln!(
            label,
            "Piece Length:",
            " {} bytes [{}]",
            create_options.piece_length,
            human_size(create_options.piece_length)
        );
        if create_options.private {
            println!("Private Torrent");
        }
    }

    let metadata = build_torrent_metadata(args, resolve_tracker_list(args, config));
    let info = with_progress(args.quiet, |reporter| {
        TrInfo::new(input, &create_options, reporter)
    })
    .map_err(|e| CliError::error(format!("Error creating torrent: {e}")))?;
    let torrent = Torrent::from_metadata(metadata, info);

    torrent
        .write_to_file(torrent_path, force_overwrite)
        .map_err(|e| CliError::error(format!("Error writing torrent file: {e}")))?;

    Ok(())
}

fn run_verify(inputs: &[String], args: &Args, config: &Config) -> Result<ExitCode, CliError> {
    let (torrent_path, target_path) = if is_torrent_path(&inputs[0]) {
        (inputs[0].as_str(), inputs[1].as_str())
    } else if is_torrent_path(&inputs[1]) {
        (inputs[1].as_str(), inputs[0].as_str())
    } else {
        return Err(CliError::error(
            "Error: Please provide a .torrent file as one of the arguments.",
        ));
    };

    if !args.quiet {
        outputln!(plain, "I:", " Verify mode.");
        outputln!(label, "Target:", "  {target_path}");
        outputln!(label, "Torrent:", " {torrent_path}");
    }

    let torrent = Torrent::read_torrent(torrent_path)
        .map_err(|e| CliError::error(format!("Error reading torrent file: {e}")))?;
    let tr_info = torrent.get_info().ok_or_else(|| {
        CliError::error("Error: Torrent file does not contain valid info section")
    })?;

    let base_path = Path::new(target_path);
    let name = base_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let tr_name = tr_info.name().unwrap_or("<unknown>");
    if name != tr_name {
        return Err(CliError::error(format!(
            "Error: Target name '{name}' does not match torrent name '{tr_name}'"
        )));
    }

    let resolved_target = base_path
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .join(tr_name);
    if !resolved_target.exists() {
        return Err(CliError::error(format!(
            "Error: Target path '{}' does not exist",
            resolved_target.display()
        )));
    }

    let verify_options = VerificationOptions {
        n_jobs: config.n_jobs,
    };
    let report = with_progress(args.quiet, |reporter| {
        tr_info.verify(target_path, &verify_options, reporter)
    })
    .map_err(|e| CliError::error(format!("Error during verification: {e}")))?;

    print_verification_report(&report);
    if report.is_ok() {
        Ok(ExitCode::SUCCESS)
    } else {
        Ok(ExitCode::from(EXIT_VERIFICATION_FAILED))
    }
}

fn confirm_overwrite(torrent_path: &str) -> bool {
    print!("Torrent file '{torrent_path}' already exists. Overwrite? [y/N]: ");
    let _ = stdout().flush();

    let mut answer = String::new();
    if stdin().read_line(&mut answer).is_err() {
        return false;
    }

    let answer = answer.trim();
    answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes")
}

fn print_verification_report(report: &VerificationReport) {
    let failed_piece_count = report.failed_pieces.len();
    let failed_file_count = report.failed_files.len();

    outputln!(label, "Verification Result:", "");
    print_verification_line(
        "Pieces:",
        report.total_pieces,
        report.passed_pieces(),
        failed_piece_count,
    );
    print_verification_line(
        "Files: ",
        report.total_files,
        report.passed_files(),
        failed_file_count,
    );

    println!();

    if report.is_ok() {
        outputln!(
            OutputStream::Stdout,
            OutputStyle::Success,
            "✓ All files are OK."
        );
    } else {
        outputln!(
            OutputStream::Stdout,
            OutputStyle::Warning,
            "⚠ Some files failed verification:"
        );
        for file in &report.failed_files {
            let known_issue = if file.missing_or_size_mismatch {
                " [missing or size mismatch]"
            } else {
                ""
            };
            println!(
                "- {} ({} [{}]){}",
                file.path,
                file.length,
                human_size(file.length),
                known_issue
            );
        }
    }
}
