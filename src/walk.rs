use std::cmp;
use std::collections::HashMap;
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
    /// Case-insensitive natural sort with direct files before subdirectories, grouped by lowercase extension.
    FilesFirstExtensionNatural,
    /// Case-insensitive natural sort with direct files before subdirectories, grouped by descending total size per extension within each directory.
    FilesFirstExtensionSizeDescNatural,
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

fn file_extension(filename: &str) -> &str {
    Path::new(filename)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
}

fn compare_paths_files_first_ext(
    a: &[String],
    b: &[String],
    group_size_a: Option<u128>,
    group_size_b: Option<u128>,
) -> cmp::Ordering {
    a.iter()
        .zip(b.iter())
        .enumerate()
        .find_map(|(depth, (seg_a, seg_b))| {
            let a_is_file = depth + 1 == a.len();
            let b_is_file = depth + 1 == b.len();
            match (a_is_file, b_is_file) {
                (true, false) => return Some(cmp::Ordering::Less),
                (false, true) => return Some(cmp::Ordering::Greater),
                (true, true) => {
                    let size_cmp = match (group_size_a, group_size_b) {
                        (Some(sa), Some(sb)) => sb.cmp(&sa),
                        _ => cmp::Ordering::Equal,
                    };
                    let ord = size_cmp
                        .then_with(|| {
                            cmp_str_lowercase(file_extension(seg_a), file_extension(seg_b))
                        })
                        .then_with(|| compare_ignore_case(seg_a, seg_b));
                    return (ord != cmp::Ordering::Equal).then_some(ord);
                }
                (false, false) => {}
            }
            let cmp_res = compare_ignore_case(seg_a, seg_b);
            (cmp_res != cmp::Ordering::Equal).then_some(cmp_res)
        })
        .unwrap_or_else(|| a.len().cmp(&b.len()))
}

fn sort_files_by_extension_size(tr_files: &mut Vec<TrFile>) {
    let mut group_sizes: HashMap<(&[String], String), u128> = HashMap::new();
    for file in tr_files.iter() {
        let Some((name, parent)) = file.path().split_last() else {
            continue;
        };
        let ext = file_extension(name).to_lowercase();
        *group_sizes.entry((parent, ext)).or_default() += file.length() as u128;
    }

    let sizes: Vec<u128> = tr_files
        .iter()
        .map(|file| {
            file.path()
                .split_last()
                .and_then(|(name, parent)| {
                    group_sizes
                        .get(&(parent, file_extension(name).to_lowercase()))
                        .copied()
                })
                .unwrap_or(0)
        })
        .collect();
    drop(group_sizes);

    let mut keyed: Vec<(TrFile, u128)> = tr_files.drain(..).zip(sizes).collect();
    keyed.sort_by(|(a, sa), (b, sb)| {
        compare_paths_files_first_ext(a.path(), b.path(), Some(*sa), Some(*sb))
    });
    tr_files.extend(keyed.into_iter().map(|(file, _)| file));
}

fn sort_files(tr_files: &mut Vec<TrFile>, walk_mode: WalkMode) {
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
        WalkMode::FilesFirstExtensionNatural => {
            tr_files.sort_by(|a, b| compare_paths_files_first_ext(a.path(), b.path(), None, None));
        }
        WalkMode::FilesFirstExtensionSizeDescNatural => {
            sort_files_by_extension_size(tr_files);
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
            6 => Ok(Self::FilesFirstExtensionNatural),
            7 => Ok(Self::FilesFirstExtensionSizeDescNatural),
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
    fn files_first_extension_natural_groups_by_extension_within_each_dir() {
        let mut files = vec![
            TrFile::new(100, path(&["CDs", "02.flac"])),
            TrFile::new(100, path(&["CDs", "01.webp"])),
            TrFile::new(100, path(&["CDs", "10.flac"])),
            TrFile::new(100, path(&["02.mkv"])),
            TrFile::new(100, path(&["01.tc.ass"])),
            TrFile::new(100, path(&["README"])),
            TrFile::new(100, path(&[".gitignore"])),
            TrFile::new(100, path(&["10.mkv"])),
            TrFile::new(100, path(&["01.sc.ass"])),
            TrFile::new(100, path(&["01.MKV"])),
        ];
        sort_files(&mut files, WalkMode::FilesFirstExtensionNatural);
        let ordered: Vec<Vec<String>> = files.iter().map(|f| f.path().to_vec()).collect();
        assert_eq!(
            ordered,
            vec![
                path(&[".gitignore"]),
                path(&["README"]),
                path(&["01.sc.ass"]),
                path(&["01.tc.ass"]),
                path(&["01.MKV"]),
                path(&["02.mkv"]),
                path(&["10.mkv"]),
                path(&["CDs", "02.flac"]),
                path(&["CDs", "10.flac"]),
                path(&["CDs", "01.webp"]),
            ]
        );
    }

    #[test]
    fn files_first_extension_size_desc_natural_sorts_groups_by_dir_total_size() {
        let mut files = vec![
            // Root: mkv total = 3000, mka total = 500, ass total = 20, txt total = 20 (tie -> ass < txt)
            TrFile::new(10, path(&["readme.txt"])),
            TrFile::new(10, path(&["notes.txt"])),
            TrFile::new(10, path(&["02.sc.ass"])),
            TrFile::new(10, path(&["01.sc.ass"])),
            TrFile::new(500, path(&["01.mka"])),
            TrFile::new(1000, path(&["10.mkv"])),
            TrFile::new(2000, path(&["02.mkv"])),
            // Subdir CDs: webp total = 4000 > flac total = 1500 (independent from root)
            TrFile::new(1000, path(&["CDs", "02.flac"])),
            TrFile::new(500, path(&["CDs", "10.flac"])),
            TrFile::new(4000, path(&["CDs", "cover.webp"])),
        ];
        sort_files(&mut files, WalkMode::FilesFirstExtensionSizeDescNatural);
        let ordered: Vec<Vec<String>> = files.iter().map(|f| f.path().to_vec()).collect();
        assert_eq!(
            ordered,
            vec![
                path(&["02.mkv"]),
                path(&["10.mkv"]),
                path(&["01.mka"]),
                path(&["01.sc.ass"]),
                path(&["02.sc.ass"]),
                path(&["notes.txt"]),
                path(&["readme.txt"]),
                path(&["CDs", "cover.webp"]),
                path(&["CDs", "02.flac"]),
                path(&["CDs", "10.flac"]),
            ]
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
        assert_eq!(
            WalkMode::try_from(6).unwrap(),
            WalkMode::FilesFirstExtensionNatural
        );
        assert_eq!(
            WalkMode::try_from(7).unwrap(),
            WalkMode::FilesFirstExtensionSizeDescNatural
        );
        assert!(WalkMode::try_from(8).is_err());
    }
}
