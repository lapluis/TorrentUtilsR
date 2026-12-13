use std::io::{Write, stdin, stdout};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;

use argh::FromArgs;
use serde::Deserialize;
use torrent_utils::os_path;

mod cli_output;
mod commands;
mod render;

use crate::cli_output::outputln;

const DEF_PIECE_SIZE: u8 = 24; // 1 << 24 = 16777216 bytes = 16 MiB

pub(crate) const NAME_VERSION: &str =
    concat!(env!("CARGO_PKG_NAME"), " ", env!("TORRENTUTILSR_VERSION"));

#[derive(Deserialize)]
#[serde(default)]
struct Config {
    wait_exit: bool,
    confirm_overwrite: bool,
    n_jobs: usize,
    walk_mode: u8,
    private: bool,
    piece_size: u8,
    source: Option<String>,
    tracker_list: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            wait_exit: false,
            confirm_overwrite: false,
            n_jobs: 1,
            walk_mode: 0,
            private: false,
            piece_size: DEF_PIECE_SIZE,
            source: None,
            tracker_list: Vec::new(),
        }
    }
}

/// A utility for working with torrent files.
#[derive(FromArgs)]
#[argh(help_triggers("-h", "--help"))]
struct Args {
    /// torrent/target path or both
    #[argh(positional)]
    input: Vec<String>,

    /// config file
    #[argh(option, short = 'g', default = "get_config_path()")]
    config: String,

    /// output path or torrent name (only for create mode)
    #[argh(option, short = 'o')]
    output: Option<String>,

    /// piece size (1 << n, 14..=27), overrides config [default: 24]
    #[argh(option, short = 'l')]
    piece_size: Option<u8>,

    /// announce URLs, multiple allowed, overrides config (\"\" to clear)
    #[argh(option, short = 'a')]
    announce: Vec<String>,

    /// private torrent, overrides config
    #[argh(switch, short = 'p')]
    private: bool,

    /// comment
    #[argh(option, short = 'c')]
    comment: Option<String>,

    /// no creation date
    #[argh(switch, short = 'd')]
    no_date: bool,

    /// torrent source
    #[argh(option, short = 's')]
    source: Option<String>,

    /// walk mode (0..=7) [default: 0]
    #[argh(option, short = 'w')]
    walk_mode: Option<u8>,

    /// force overwrite
    #[argh(switch, short = 'f')]
    force: bool,

    /// number of threads to use for create and verify modes [default: 1]
    #[argh(option, short = 'j')]
    n_jobs: Option<usize>,

    /// hide progress bar and other non-error output
    #[argh(switch, short = 'q')]
    quiet: bool,

    /// print torrent file tree, only for info mode
    #[argh(switch, short = 't')]
    print_tree: bool,

    /// wait for Enter key before exiting
    #[argh(switch, short = 'e')]
    wait_exit: bool,

    /// print version info and exit
    #[argh(switch, short = 'v')]
    version: bool,
}

fn get_config_path() -> String {
    let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
    let exe_dir = exe_path.parent().unwrap_or_else(|| Path::new("."));
    exe_dir.join("config.toml").to_string_lossy().to_string()
}

fn load_config(args: &Args) -> Result<Config, commands::CliError> {
    let mut config = match std::fs::read_to_string(os_path(Path::new(&args.config))) {
        Ok(content) => {
            let parsed = toml::from_str::<Config>(&content).map_err(|err| {
                commands::CliError::error(format!(
                    "Error parsing config file '{}': {err}",
                    args.config
                ))
            })?;
            if !args.quiet {
                outputln!(plain, "I:", " Config loaded.");
            }
            parsed
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Config::default(),
        Err(err) => {
            return Err(commands::CliError::error(format!(
                "Error reading config file '{}': {err}",
                args.config
            )));
        }
    };

    config.wait_exit = args.wait_exit || config.wait_exit;

    config.n_jobs = args.n_jobs.unwrap_or(config.n_jobs).clamp(
        1,
        thread::available_parallelism()
            .map(|p| p.get())
            .unwrap_or(1),
    );

    Ok(config)
}

fn wait_for_enter(wait: bool) {
    if wait {
        print!("Press Enter to exit...");
        let _ = stdout().flush();
        let _ = stdin().read_line(&mut String::new());
    }
}

fn main() -> ExitCode {
    let args: Args = argh::from_env();

    if args.version {
        println!("{NAME_VERSION}");
        return ExitCode::SUCCESS;
    }

    let config = match load_config(&args) {
        Ok(config) => config,
        Err(error) => {
            error.report();
            wait_for_enter(args.wait_exit);
            return ExitCode::FAILURE;
        }
    };
    let result = commands::run(&args, &config);

    if let Err(error) = &result {
        error.report();
    }
    wait_for_enter(config.wait_exit);

    match result {
        Ok(code) => code,
        Err(_) => ExitCode::FAILURE,
    }
}
