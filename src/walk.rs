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
    #[default]
    Default,
    Alphabetical,
    BreadthFirstAlphabetical, // tu like
    BreadthFirstLevel,        // qb like
    FileSize,
}

pub(crate) struct WalkedFiles {
    pub(crate) name: String,
    pub(crate) single_file: bool,
    pub(crate) files: Vec<TrFile>,
}

fn compare_paths(a: &[String], b: &[String], level_first: bool) -> cmp::Ordering {
    a.iter()
        .zip(b.iter())
        .enumerate()
        .find_map(|(depth, (seg_a, seg_b))| {
            if level_first {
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
        WalkMode::Alphabetical => {
            tr_files.sort_by(|a, b| a.path().cmp(b.path()));
        }
        WalkMode::BreadthFirstAlphabetical => {
            tr_files.sort_by(|a, b| compare_paths(a.path(), b.path(), false));
        }
        WalkMode::BreadthFirstLevel => {
            tr_files.sort_by(|a, b| compare_paths(a.path(), b.path(), true));
        }
        WalkMode::FileSize => {
            tr_files.sort_by_key(|file| cmp::Reverse(file.length()));
        }
    }
}

impl TryFrom<u8> for WalkMode {
    type Error = TrError;
    fn try_from(value: u8) -> TrResult<Self> {
        match value {
            0 => Ok(Self::Default),
            1 => Ok(Self::Alphabetical),
            2 => Ok(Self::BreadthFirstAlphabetical),
            3 => Ok(Self::BreadthFirstLevel),
            4 => Ok(Self::FileSize),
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
    fn breadth_first_alphabetical_compares_path_segments() {
        assert_eq!(
            compare_paths(&path(&["a", "z"]), &path(&["b"]), false),
            cmp::Ordering::Less
        );
        assert_eq!(
            compare_paths(&path(&["dir"]), &path(&["dir", "a"]), false),
            cmp::Ordering::Less
        );
    }

    #[test]
    fn breadth_first_level_prioritizes_shallower_entries() {
        assert_eq!(
            compare_paths(&path(&["a", "z"]), &path(&["b"]), true),
            cmp::Ordering::Greater
        );
        assert_eq!(
            compare_paths(&path(&["b"]), &path(&["a", "z"]), true),
            cmp::Ordering::Less
        );
        assert_eq!(
            compare_paths(&path(&["dir", "x"]), &path(&["dir", "sub", "y"]), true),
            cmp::Ordering::Less
        );
        assert_eq!(
            compare_paths(&path(&["dir", "a"]), &path(&["dir", "b"]), true),
            cmp::Ordering::Less
        );
    }
}
