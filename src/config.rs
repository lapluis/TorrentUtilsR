use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::thread;

use torrent_utils::os_path;

use crate::Args;
use crate::cli_output::outputln;
use crate::commands::CliError;

const DEFAULT_CONFIG_FILE: &str = "TorrentUtilsR.conf";

pub(crate) struct Config {
    pub wait_exit: bool,
    pub confirm_overwrite: bool,
    pub n_jobs: usize,
    pub walk_mode: u8,
    pub private: bool,
    pub piece_size: u8,
    pub source: Option<String>,
    pub tracker_list: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            wait_exit: false,
            confirm_overwrite: false,
            n_jobs: 1,
            walk_mode: 0,
            private: false,
            piece_size: 24, // 16 MiB
            source: None,
            tracker_list: Vec::new(),
        }
    }
}

impl Config {
    pub(crate) fn load(args: &Args) -> Result<Self, CliError> {
        let path = args.config.clone().unwrap_or_else(|| {
            std::env::current_exe()
                .map(|exe| exe.with_file_name(DEFAULT_CONFIG_FILE))
                .unwrap_or_else(|_| PathBuf::from(DEFAULT_CONFIG_FILE))
        });
        let mut config = Self::read(&path, args.quiet)?;
        config.wait_exit |= args.wait_exit;
        config.n_jobs = args
            .n_jobs
            .unwrap_or(config.n_jobs)
            .clamp(1, thread::available_parallelism().map_or(1, |p| p.get()));
        Ok(config)
    }

    fn read(path: &Path, quiet: bool) -> Result<Self, CliError> {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
        {
            return Ok(Self::default());
        }
        let content = match fs::read_to_string(os_path(path)) {
            Ok(content) => content,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => {
                return Err(CliError::error(format!(
                    "Error reading config file '{}': {err}",
                    path.display()
                )));
            }
        };
        let config = Self::parse(&content).map_err(|err| {
            CliError::error(format!(
                "Error parsing config file '{}': {err}",
                path.display()
            ))
        })?;
        if !quiet {
            outputln!(plain, "I:", " Config loaded.");
        }
        Ok(config)
    }

    fn parse(content: &str) -> Result<Self, String> {
        let mut config = Self::default();
        // At most seven single-value keys, borrowed directly from the input.
        let mut seen = Vec::new();
        let content = content.strip_prefix('\u{feff}').unwrap_or(content);
        for (index, line) in content.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(['#', ';']) {
                continue;
            }
            let number = index + 1;
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| format!("line {number}: expected key = value"))?;
            let key = key.trim();
            let value = value.trim();
            // Never echo a malformed line or a tracker URL in diagnostics.
            if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return Err(format!("line {number}: invalid option name"));
            }
            let error = |reason: &str| format!("line {number}, '{key}': {reason}");
            if key != "tracker" {
                if seen.contains(&key) {
                    return Err(error("duplicate option"));
                }
                seen.push(key);
            }
            let boolean = |_| error("expected true or false");
            let integer = |_| error("expected a non-negative decimal integer in range");
            match key {
                "wait_exit" => config.wait_exit = value.parse().map_err(boolean)?,
                "confirm_overwrite" => config.confirm_overwrite = value.parse().map_err(boolean)?,
                "private" => config.private = value.parse().map_err(boolean)?,
                "n_jobs" => config.n_jobs = value.parse().map_err(integer)?,
                "walk_mode" => config.walk_mode = value.parse().map_err(integer)?,
                "piece_size" => config.piece_size = value.parse().map_err(integer)?,
                "source" => config.source = (!value.is_empty()).then(|| value.to_owned()),
                "tracker" if value.is_empty() => return Err(error("expected a tracker URL")),
                "tracker" => config.tracker_list.push(value.to_owned()),
                _ => return Err(error("unknown option")),
            }
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_is_valid() {
        let config = Config::parse(include_str!("../TorrentUtilsR.conf.example")).unwrap();
        assert!(config.wait_exit);
        assert!(!config.confirm_overwrite);
        assert_eq!(config.n_jobs, 4);
        assert_eq!(config.walk_mode, 0);
        assert!(!config.private);
        assert_eq!(config.piece_size, 22);
        assert_eq!(config.source.as_deref(), Some("ExampleSource"));
        assert_eq!(config.tracker_list.len(), 4);
    }

    #[test]
    fn empty_settings_keep_defaults() {
        for content in ["", "  # ignored\n ; ignored\n\nsource = \t"] {
            let config = Config::parse(content).unwrap();
            assert!(!config.wait_exit && !config.confirm_overwrite && !config.private);
            assert_eq!(config.n_jobs, 1);
            assert_eq!(config.piece_size, 24);
            assert_eq!(config.walk_mode, 0);
            assert!(config.source.is_none());
            assert!(config.tracker_list.is_empty());
        }
    }

    #[test]
    fn parses_bom_crlf_and_literal_values() {
        let config = Config::parse(concat!(
            "\u{feff}confirm_overwrite=true\r\n",
            "  ; tracker = ignored\r\n",
            "  source = 示例 #1; site=A  \r\n",
            "tracker=https://a.example/announce?x=1&y=2#frag\r\n",
            "tracker = udp://b.example:123/announce\r\n",
            "tracker = udp://b.example:123/announce",
        ))
        .unwrap();
        assert!(config.confirm_overwrite);
        assert_eq!(config.source.as_deref(), Some("示例 #1; site=A"));
        assert_eq!(
            config.tracker_list,
            [
                "https://a.example/announce?x=1&y=2#frag",
                "udp://b.example:123/announce",
                "udp://b.example:123/announce",
            ]
        );
    }

    #[test]
    fn rejects_invalid_lines_without_echoing_values() {
        for (line, reason) in [
            ("private", "expected key = value"),
            ("=value", "invalid option name"),
            ("Private=true", "unknown option"),
            ("privte=true", "unknown option"),
            ("source=again", "duplicate option"),
            ("wait_exit=True", "expected true or false"),
            ("private=1", "expected true or false"),
            ("piece_size=256", "integer"),
            ("walk_mode=1 # comment", "integer"),
            ("n_jobs=-1", "integer"),
            ("tracker= ", "expected a tracker URL"),
            (
                "tracker_list=https://example.org/key=secret",
                "unknown option",
            ),
            ("https://example.org/?passkey=secret", "invalid option name"),
        ] {
            let input = format!("source =\n# comment\n\n{line}");
            let err = Config::parse(&input).err().expect("invalid config");
            assert!(err.contains("line 4") && err.contains(reason), "{err}");
            assert!(!err.contains("secret"));
        }
    }
}
