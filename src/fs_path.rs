use std::borrow::Cow;
use std::path::Path;

/// Converts a filesystem path into a Windows extended-length (`\\?\` / `\\?\UNC\`)
/// path so Win32 file APIs bypass the legacy `MAX_PATH` (260-char) limit even when
/// `LongPathsEnabled` is not set in the registry.
///
/// On non-Windows platforms this is a zero-cost borrow.
#[cfg(windows)]
pub(crate) fn os_path(path: &Path) -> Cow<'_, Path> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Component, PathBuf, Prefix};

    if matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(
                prefix.kind(),
                Prefix::Verbatim(_)
                    | Prefix::VerbatimUNC(..)
                    | Prefix::VerbatimDisk(_)
                    | Prefix::DeviceNS(_)
            )
    ) {
        return Cow::Borrowed(path);
    }

    let Ok(absolute) = std::path::absolute(path) else {
        return Cow::Borrowed(path);
    };

    match absolute.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) => {
                let mut verbatim = OsString::from(r"\\?\");
                verbatim.push(absolute.as_os_str());
                Cow::Owned(PathBuf::from(verbatim))
            }
            Prefix::UNC(_, _) => {
                let wide: Vec<u16> = absolute.as_os_str().encode_wide().collect();
                if wide.starts_with(&[b'\\' as u16, b'\\' as u16]) {
                    let mut verbatim = OsString::from(r"\\?\UNC\");
                    verbatim.push(OsString::from_wide(&wide[2..]));
                    Cow::Owned(PathBuf::from(verbatim))
                } else {
                    Cow::Owned(absolute)
                }
            }
            Prefix::Verbatim(_)
            | Prefix::VerbatimUNC(..)
            | Prefix::VerbatimDisk(_)
            | Prefix::DeviceNS(_) => Cow::Owned(absolute),
        },
        _ => Cow::Owned(absolute),
    }
}

#[cfg(not(windows))]
pub(crate) fn os_path(path: &Path) -> Cow<'_, Path> {
    Cow::Borrowed(path)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn prepends_verbatim_prefix_to_disk_paths() {
        let converted = os_path(Path::new(r"C:\foo\bar\baz.txt"));
        assert_eq!(converted.as_ref(), Path::new(r"\\?\C:\foo\bar\baz.txt"));
    }

    #[test]
    fn normalizes_forward_slashes_and_dot_segments() {
        let converted = os_path(Path::new("C:/foo/./bar/../baz.txt"));
        assert_eq!(converted.as_ref(), Path::new(r"\\?\C:\foo\baz.txt"));
    }

    #[test]
    fn converts_unc_paths_to_verbatim_unc() {
        let converted = os_path(Path::new(r"\\server\share\dir\file.bin"));
        assert_eq!(
            converted.as_ref(),
            Path::new(r"\\?\UNC\server\share\dir\file.bin")
        );

        let slash_unc = os_path(Path::new("//server/share/dir/../file.bin"));
        assert_eq!(
            slash_unc.as_ref(),
            Path::new(r"\\?\UNC\server\share\file.bin")
        );
    }

    #[test]
    fn preserves_already_verbatim_and_device_paths() {
        let verbatim = Path::new(r"\\?\C:\already\verbatim");
        assert!(matches!(os_path(verbatim), Cow::Borrowed(p) if p == verbatim));

        let verbatim_unc = Path::new(r"\\?\UNC\server\share\file");
        assert!(matches!(os_path(verbatim_unc), Cow::Borrowed(p) if p == verbatim_unc));

        let device = Path::new(r"\\.\NUL");
        assert!(matches!(os_path(device), Cow::Borrowed(p) if p == device));
    }

    #[test]
    fn resolves_relative_paths_against_current_dir() {
        let cwd = std::env::current_dir().expect("current dir");
        let converted = os_path(Path::new("Cargo.toml"));
        let expected_suffix = cwd.join("Cargo.toml");
        let mut expected = std::ffi::OsString::from(r"\\?\");
        expected.push(expected_suffix.as_os_str());
        assert_eq!(converted.as_ref(), PathBuf::from(expected));
    }
}
