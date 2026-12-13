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

pub(crate) fn walk_target(target_path: &Path, walk_mode: WalkMode) -> TrResult<WalkedFiles> {
    let name = target_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| {
            TrError::InvalidPath(format!(
                "Invalid file name in path: {}",
                target_path.display()
            ))
        })?;
    let fs_base_path = os_path(target_path);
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

fn cmp_str_lowercase(a: &str, b: &str) -> cmp::Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

fn file_extension(filename: &str) -> &str {
    Path::new(filename)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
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

fn compare_paths_natural(
    a: &[String],
    b: &[String],
    files_first: bool,
    cmp_files: impl Fn(&str, &str) -> cmp::Ordering,
) -> cmp::Ordering {
    a.iter()
        .zip(b.iter())
        .enumerate()
        .find_map(|(depth, (seg_a, seg_b))| {
            let a_is_file = depth + 1 == a.len();
            let b_is_file = depth + 1 == b.len();
            if files_first {
                match (a_is_file, b_is_file) {
                    (true, false) => return Some(cmp::Ordering::Less),
                    (false, true) => return Some(cmp::Ordering::Greater),
                    _ => {}
                }
            }
            let cmp_res = if a_is_file && b_is_file {
                cmp_files(seg_a, seg_b)
            } else {
                compare_ignore_case(seg_a, seg_b)
            };
            (cmp_res != cmp::Ordering::Equal).then_some(cmp_res)
        })
        .unwrap_or_else(|| a.len().cmp(&b.len()))
}

fn compare_files_by_extension(a: &str, b: &str) -> cmp::Ordering {
    cmp_str_lowercase(file_extension(a), file_extension(b)).then_with(|| compare_ignore_case(a, b))
}

fn sort_files_by_extension_size(tr_files: &mut Vec<TrFile>) {
    // First sort by FilesFirstExtensionNatural so every directory's direct files
    // form a contiguous slice, partitioned into contiguous lowercase-extension runs.
    sort_files(tr_files, WalkMode::FilesFirstExtensionNatural);

    let mut runs: Vec<(usize, usize, u128)> = Vec::new();
    let mut order: Vec<(usize, usize)> = Vec::with_capacity(tr_files.len());
    let mut dir_start = 0;

    while dir_start < tr_files.len() {
        let dir_parent = parent_segments(tr_files[dir_start].path());
        let mut dir_end = dir_start + 1;
        while dir_end < tr_files.len() && parent_segments(tr_files[dir_end].path()) == dir_parent {
            dir_end += 1;
        }

        runs.clear();
        let mut ext_start = dir_start;
        while ext_start < dir_end {
            let ext = file_extension(file_name(tr_files[ext_start].path()));
            let mut total = tr_files[ext_start].length() as u128;
            let mut ext_end = ext_start + 1;
            while ext_end < dir_end
                && cmp_str_lowercase(file_extension(file_name(tr_files[ext_end].path())), ext)
                    == cmp::Ordering::Equal
            {
                total += tr_files[ext_end].length() as u128;
                ext_end += 1;
            }
            runs.push((ext_start, ext_end, total));
            ext_start = ext_end;
        }

        // Stable descending sort by group total size; ties keep lowercase-extension order.
        for i in 1..runs.len() {
            let mut j = i;
            while j > 0 && runs[j].2 > runs[j - 1].2 {
                runs.swap(j, j - 1);
                j -= 1;
            }
        }
        for &(start, end, _) in &runs {
            order.push((start, end));
        }

        dir_start = dir_end;
    }

    let mut slots: Vec<Option<TrFile>> = tr_files.drain(..).map(Some).collect();
    for (start, end) in order {
        for slot in &mut slots[start..end] {
            if let Some(file) = slot.take() {
                tr_files.push(file);
            }
        }
    }
}

fn parent_segments(path: &[String]) -> &[String] {
    path.split_last().map_or(&[], |(_, parent)| parent)
}

fn file_name(path: &[String]) -> &str {
    path.last().map_or("", String::as_str)
}

fn compare_for_mode(a: &TrFile, b: &TrFile, walk_mode: WalkMode) -> cmp::Ordering {
    match walk_mode {
        WalkMode::FilesFirstNatural => {
            compare_paths_natural(a.path(), b.path(), true, compare_ignore_case)
        }
        WalkMode::Natural => compare_paths_natural(a.path(), b.path(), false, compare_ignore_case),
        WalkMode::CaseInsensitiveLexicographical => compare_paths_lowercase_lex(a.path(), b.path()),
        WalkMode::Lexicographical => a.path().cmp(b.path()),
        WalkMode::FileSizeDesc => b.length().cmp(&a.length()),
        WalkMode::FilesFirstExtensionNatural => {
            compare_paths_natural(a.path(), b.path(), true, compare_files_by_extension)
        }
        WalkMode::Default | WalkMode::FilesFirstExtensionSizeDescNatural => cmp::Ordering::Equal,
    }
}

fn sort_files(tr_files: &mut Vec<TrFile>, walk_mode: WalkMode) {
    if tr_files.len() <= 1 || walk_mode == WalkMode::Default {
        return;
    }
    if walk_mode == WalkMode::FilesFirstExtensionSizeDescNatural {
        sort_files_by_extension_size(tr_files);
        return;
    }
    tr_files.sort_by(|a, b| compare_for_mode(a, b, walk_mode));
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
            compare_paths_natural(
                &path(&["a", "z"]),
                &path(&["b"]),
                false,
                compare_ignore_case
            ),
            cmp::Ordering::Less
        );
        assert_eq!(
            compare_paths_natural(
                &path(&["dir"]),
                &path(&["dir", "a"]),
                false,
                compare_ignore_case
            ),
            cmp::Ordering::Less
        );
        assert_eq!(
            compare_paths_natural(
                &path(&["ep_2.bin"]),
                &path(&["ep_10.bin"]),
                false,
                compare_ignore_case,
            ),
            cmp::Ordering::Less
        );
    }

    #[test]
    fn files_first_natural_prioritizes_direct_files_over_subdirectories() {
        assert_eq!(
            compare_paths_natural(&path(&["a", "z"]), &path(&["b"]), true, compare_ignore_case),
            cmp::Ordering::Greater
        );
        assert_eq!(
            compare_paths_natural(&path(&["b"]), &path(&["a", "z"]), true, compare_ignore_case),
            cmp::Ordering::Less
        );
        assert_eq!(
            compare_paths_natural(
                &path(&["dir", "x"]),
                &path(&["dir", "sub", "y"]),
                true,
                compare_ignore_case,
            ),
            cmp::Ordering::Less
        );
        assert_eq!(
            compare_paths_natural(
                &path(&["dir", "ep_2"]),
                &path(&["dir", "ep_10"]),
                true,
                compare_ignore_case,
            ),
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
