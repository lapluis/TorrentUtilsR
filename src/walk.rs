use std::cmp;
use std::fs::metadata;
use std::path::{Component, Path};

use natord::compare_ignore_case;
use walkdir::WalkDir;

use crate::error::{TrError, TrResult};
use crate::fs_path::os_path;
use crate::tr_file::TrFile;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WalkMode {
    /// Filesystem traversal order (unsorted `WalkDir` DFS).
    #[default]
    Default,
    /// Case-insensitive natural sort with direct files before subdirectories (qBittorrent v1 compatible).
    FilesFirstNatural,
    /// Case-insensitive natural sort across path segments (files and subdirectories interleaved).
    Natural,
    /// Case-insensitive (lowercased) path-segment lexicographical order (Windows `tu.exe` compatible).
    CaseInsensitiveLexicographical,
    /// Case-sensitive UTF-8 path-segment lexicographical order (libtorrent v2/Hybrid payload order).
    Lexicographical,
    /// Descending file size order (largest first).
    FileSizeDesc,
}

pub(crate) struct WalkedFiles {
    pub(crate) name: String,
    pub(crate) single_file: bool,
    pub(crate) files: Vec<TrFile>,
}

fn cmp_str_lowercase(a: &str, b: &str) -> cmp::Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

fn compare_paths_lowercase_lex(a: &[String], b: &[String]) -> cmp::Ordering {
    a.iter()
        .zip(b.iter())
        .find_map(|(seg_a, seg_b)| {
            let cmp_res = cmp_str_lowercase(seg_a, seg_b);
            (cmp_res != cmp::Ordering::Equal).then_some(cmp_res)
        })
        .unwrap_or_else(|| a.len().cmp(&b.len()))
        .then_with(|| a.cmp(b))
}

fn compare_paths_natural(a: &[String], b: &[String], files_first: bool) -> cmp::Ordering {
    a.iter()
        .zip(b.iter())
        .enumerate()
        .find_map(|(depth, (seg_a, seg_b))| {
            if files_first {
                match (depth + 1 == a.len(), depth + 1 == b.len()) {
                    (true, false) => return Some(cmp::Ordering::Less),
                    (false, true) => return Some(cmp::Ordering::Greater),
                    _ => {}
                }
            }
            let cmp_res = compare_ignore_case(seg_a, seg_b);
            (cmp_res != cmp::Ordering::Equal).then_some(cmp_res)
        })
        .unwrap_or_else(|| a.len().cmp(&b.len()))
}

pub(crate) fn walk_target(target_path: &Path, walk_mode: WalkMode) -> TrResult<WalkedFiles> {
    let base_path = target_path;
    let name = base_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| {
            TrError::InvalidPath(format!(
                "Invalid file name in path: {}",
                base_path.display()
            ))
        })?;
    let fs_base_path = os_path(base_path);
    let base_metadata = metadata(&fs_base_path)?;
    let single_file = base_metadata.is_file();
    let mut tr_files = if single_file {
        vec![TrFile::new(
            checked_file_len(base_metadata.len())?,
            Vec::new(),
        )]
    } else if base_metadata.is_dir() {
        collect_dir_files(&fs_base_path)?
    } else {
        return Err(TrError::InvalidPath(
            "Target path is neither a file nor a directory".into(),
        ));
    };
    sort_files(&mut tr_files, walk_mode);
    Ok(WalkedFiles {
        name: name.to_owned(),
        single_file,
        files: tr_files,
    })
}

fn checked_file_len(len: u64) -> TrResult<usize> {
    usize::try_from(len)
        .map_err(|_| TrError::InvalidTorrent("file size exceeds platform limit".into()))
}

fn collect_dir_files(base_path: &Path) -> TrResult<Vec<TrFile>> {
    let mut files = Vec::new();
    for entry in WalkDir::new(base_path).follow_links(true) {
        let entry = entry.map_err(std::io::Error::from)?;
        if !entry.file_type().is_file() {
            continue;
        }
        let entry_metadata = entry.metadata().map_err(std::io::Error::from)?;
        let rel = entry
            .path()
            .strip_prefix(base_path)
            .map_err(|_| TrError::InvalidPath("Failed to create relative path".into()))?;
        files.push(TrFile::new(
            checked_file_len(entry_metadata.len())?,
            relative_path_segments(rel)?,
        ));
    }
    Ok(files)
}

fn relative_path_segments(rel: &Path) -> TrResult<Vec<String>> {
    rel.components()
        .map(|component| {
            let Component::Normal(segment) = component else {
                return Err(TrError::InvalidPath(format!(
                    "Unexpected path component in relative path: {}",
                    rel.display()
                )));
            };
            segment
                .to_str()
                .map(str::to_owned)
                .ok_or_else(|| TrError::InvalidPath("Path contains invalid UTF-8".into()))
        })
        .collect()
}

fn sort_files(tr_files: &mut [TrFile], walk_mode: WalkMode) {
    match walk_mode {
        WalkMode::Default => {}
        WalkMode::FilesFirstNatural => {
            tr_files.sort_by(|a, b| compare_paths_natural(a.path(), b.path(), true));
        }
        WalkMode::Natural => {
            tr_files.sort_by(|a, b| compare_paths_natural(a.path(), b.path(), false));
        }
        WalkMode::CaseInsensitiveLexicographical => {
            tr_files.sort_by(|a, b| compare_paths_lowercase_lex(a.path(), b.path()));
        }
        WalkMode::Lexicographical => {
            tr_files.sort_by(|a, b| a.path().cmp(b.path()));
        }
        WalkMode::FileSizeDesc => {
            tr_files.sort_by_key(|file| cmp::Reverse(file.length()));
        }
    }
}

impl TryFrom<u8> for WalkMode {
    type Error = TrError;
    fn try_from(value: u8) -> TrResult<Self> {
        match value {
            0 => Ok(Self::Default),
            1 => Ok(Self::FilesFirstNatural),
            2 => Ok(Self::Natural),
            3 => Ok(Self::CaseInsensitiveLexicographical),
            4 => Ok(Self::Lexicographical),
            5 => Ok(Self::FileSizeDesc),
            _ => Err(TrError::InvalidConfig(format!(
                "invalid walk mode: {value}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(segments: &[&str]) -> Vec<String> {
        segments
            .iter()
            .map(|segment| (*segment).to_string())
            .collect()
    }

    #[test]
    fn case_insensitive_lexicographical_matches_windows_tu_order() {
        // Digits compared lexicographically as text, not numerically.
        assert_eq!(
            compare_paths_lowercase_lex(&path(&["ep_10.bin"]), &path(&["ep_2.bin"])),
            cmp::Ordering::Less
        );
        // Lowercase folding puts '[' (91) before 'c' (99) before 'r' (114),
        // and interleaves subdirectories with sibling files.
        assert_eq!(
            compare_paths_lowercase_lex(&path(&["[Airota]"]), &path(&["CDs", "01.flac"])),
            cmp::Ordering::Less
        );
        assert_eq!(
            compare_paths_lowercase_lex(&path(&["CDs", "01.flac"]), &path(&["readme.txt"])),
            cmp::Ordering::Less
        );
        assert_eq!(
            compare_paths_lowercase_lex(
                &path(&["Group_1", "Part_1", "a.bin"]),
                &path(&["Group_1", "ReadMe.txt"]),
            ),
            cmp::Ordering::Less
        );
        // Case-insensitive comparison across directories.
        assert_eq!(
            compare_paths_lowercase_lex(&path(&["Dir_A", "b.bin"]), &path(&["dir_b", "a.bin"])),
            cmp::Ordering::Less
        );
    }

    #[test]
    fn natural_compares_path_segments_interleaved() {
        assert_eq!(
            compare_paths_natural(&path(&["a", "z"]), &path(&["b"]), false),
            cmp::Ordering::Less
        );
        assert_eq!(
            compare_paths_natural(&path(&["dir"]), &path(&["dir", "a"]), false),
            cmp::Ordering::Less
        );
        assert_eq!(
            compare_paths_natural(&path(&["ep_2.bin"]), &path(&["ep_10.bin"]), false),
            cmp::Ordering::Less
        );
    }

    #[test]
    fn files_first_natural_prioritizes_direct_files_over_subdirectories() {
        assert_eq!(
            compare_paths_natural(&path(&["a", "z"]), &path(&["b"]), true),
            cmp::Ordering::Greater
        );
        assert_eq!(
            compare_paths_natural(&path(&["b"]), &path(&["a", "z"]), true),
            cmp::Ordering::Less
        );
        assert_eq!(
            compare_paths_natural(&path(&["dir", "x"]), &path(&["dir", "sub", "y"]), true),
            cmp::Ordering::Less
        );
        assert_eq!(
            compare_paths_natural(&path(&["dir", "ep_2"]), &path(&["dir", "ep_10"]), true),
            cmp::Ordering::Less
        );
    }

    #[test]
    fn walk_mode_try_from_covers_all_variants() {
        assert_eq!(WalkMode::try_from(0).unwrap(), WalkMode::Default);
        assert_eq!(WalkMode::try_from(1).unwrap(), WalkMode::FilesFirstNatural);
        assert_eq!(WalkMode::try_from(2).unwrap(), WalkMode::Natural);
        assert_eq!(
            WalkMode::try_from(3).unwrap(),
            WalkMode::CaseInsensitiveLexicographical
        );
        assert_eq!(WalkMode::try_from(4).unwrap(), WalkMode::Lexicographical);
        assert_eq!(WalkMode::try_from(5).unwrap(), WalkMode::FileSizeDesc);
        assert!(WalkMode::try_from(6).is_err());
    }
}
