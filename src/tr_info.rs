use std::io::{self, Write};
use std::path::Path;

use sha1::{Digest, Sha1};

use crate::codec::{
    write_bencode_bytes, write_bencode_kv_str, write_bencode_kv_uint, write_bencode_opt_str,
    write_bencode_string,
};
use crate::error::{TrError, TrResult};
use crate::hash::{SHA1_HASH_SIZE, hash_tr_files, sha1_hex, validate_n_jobs};
use crate::progress::ProgressReporter;
use crate::tr_file::{TrFile, write_bencode_file_list};
use crate::walk::{WalkMode, walk_target};

#[derive(Clone, Debug)]
pub struct CreateOptions {
    pub piece_length: usize,
    pub private: bool,
    pub n_jobs: usize,
    pub walk_mode: WalkMode,
    pub source: Option<String>,
}

/// Backwards-compatible name for [`CreateOptions`].
pub type TrConfig = CreateOptions;

#[derive(Clone, Debug)]
pub struct TrInfo {
    layout: FileLayout,
    name: String,
    piece_length: usize,
    pieces: Vec<u8>,
    private: bool,
    source: Option<String>,
}

#[derive(Clone, Debug)]
enum FileLayout {
    Single { length: usize },
    Multi(Vec<TrFile>),
}

fn is_safe_path_segment(segment: &str) -> bool {
    if segment.is_empty() || segment == "." || segment == ".." || segment.contains('\0') {
        return false;
    }
    if segment.contains('/') {
        return false;
    }
    #[cfg(windows)]
    if segment.contains('\\') || segment.contains(':') {
        return false;
    }
    true
}

pub(crate) fn total_file_length(files: &[TrFile]) -> TrResult<usize> {
    files
        .iter()
        .try_fold(0usize, |total, file| total.checked_add(file.length()))
        .ok_or_else(|| TrError::InvalidTorrent(String::from("total file size overflow")))
}

pub(crate) fn validate_piece_layout(
    piece_length: usize,
    pieces: &[u8],
    total_length: usize,
) -> TrResult<()> {
    if piece_length == 0 {
        return Err(TrError::InvalidTorrent(String::from(
            "piece length must be greater than zero",
        )));
    }
    if !pieces.len().is_multiple_of(SHA1_HASH_SIZE) {
        return Err(TrError::InvalidTorrent(String::from(
            "pieces length is not a multiple of the SHA-1 hash size",
        )));
    }

    let expected_piece_count = total_length.div_ceil(piece_length);
    let found_piece_count = pieces.len() / SHA1_HASH_SIZE;
    if found_piece_count != expected_piece_count {
        return Err(TrError::InvalidTorrent(format!(
            "piece count mismatch: expected {expected_piece_count}, found {found_piece_count}"
        )));
    }

    Ok(())
}

impl TrInfo {
    pub fn new(
        target_path: impl AsRef<Path>,
        tr_config: &CreateOptions,
        progress: Option<&dyn ProgressReporter>,
    ) -> TrResult<TrInfo> {
        if tr_config.piece_length == 0 {
            return Err(TrError::InvalidConfig(String::from(
                "piece length must be greater than zero",
            )));
        }
        validate_n_jobs(tr_config.n_jobs)?;
        let base_path = target_path.as_ref();
        let walked = walk_target(base_path, tr_config.walk_mode)?;
        total_file_length(&walked.files)?;
        let pieces = hash_tr_files(
            base_path,
            &walked.files,
            tr_config.piece_length,
            tr_config.n_jobs,
            progress,
        )?;

        let length = if walked.single_file {
            Some(walked.files[0].length())
        } else {
            None
        };
        let files = if walked.single_file {
            None
        } else {
            Some(walked.files)
        };

        TrInfo::from_parts(
            files,
            length,
            Some(walked.name),
            tr_config.piece_length,
            pieces,
            tr_config.private,
            tr_config.source.clone(),
        )
    }

    /// Builds a validated `TrInfo` from parsed or externally supplied fields.
    ///
    /// Validates the name and file paths, the `files`/`length` invariant, the
    /// piece length, and that the piece data matches the file sizes.
    pub fn from_parts(
        files: Option<Vec<TrFile>>,
        length: Option<usize>,
        name: Option<String>,
        piece_length: usize,
        pieces: Vec<u8>,
        private: bool,
        source: Option<String>,
    ) -> TrResult<Self> {
        let name = name.ok_or(TrError::MissingField("name"))?;
        if !is_safe_path_segment(&name) {
            return Err(TrError::InvalidTorrent(format!(
                "invalid torrent name: {name}"
            )));
        }

        if files.is_some() == length.is_some() {
            return Err(TrError::InvalidTorrent(String::from(
                "torrent must contain exactly one of files or length",
            )));
        }

        if let Some(files) = &files {
            if files.is_empty() {
                return Err(TrError::InvalidTorrent(String::from(
                    "torrent files list must not be empty",
                )));
            }
            for file in files {
                let path = file.path();
                if path.is_empty() || !path.iter().all(|segment| is_safe_path_segment(segment)) {
                    return Err(TrError::InvalidTorrent(format!(
                        "invalid file path: {}",
                        path.join("/")
                    )));
                }
            }
        }

        let total_length = match &files {
            Some(files) => total_file_length(files)?,
            None => length.unwrap_or_default(),
        };
        validate_piece_layout(piece_length, &pieces, total_length)?;

        Ok(Self {
            layout: match (files, length) {
                (Some(files), None) => FileLayout::Multi(files),
                (None, Some(length)) => FileLayout::Single { length },
                _ => unreachable!("validated file layout"),
            },
            name,
            piece_length,
            pieces,
            private,
            source,
        })
    }

    pub fn files(&self) -> Option<&[TrFile]> {
        match &self.layout {
            FileLayout::Multi(files) => Some(files),
            _ => None,
        }
    }

    pub fn length(&self) -> Option<usize> {
        match self.layout {
            FileLayout::Single { length } => Some(length),
            _ => None,
        }
    }

    pub fn name(&self) -> Option<&str> {
        Some(&self.name)
    }

    pub fn piece_length(&self) -> usize {
        self.piece_length
    }

    pub fn pieces(&self) -> &[u8] {
        &self.pieces
    }

    pub fn is_private(&self) -> bool {
        self.private
    }

    pub fn source(&self) -> Option<&str> {
        self.source.as_deref()
    }

    pub fn get_name(&self) -> TrResult<String> {
        Ok(self.name.clone())
    }

    /// Returns the combined length of all files, in bytes.
    pub fn total_length(&self) -> usize {
        match &self.layout {
            FileLayout::Single { length } => *length,
            FileLayout::Multi(files) => total_file_length(files).expect("validated total length"),
        }
    }

    /// Returns the number of SHA-1 piece hashes.
    pub fn piece_count(&self) -> usize {
        self.pieces.len() / SHA1_HASH_SIZE
    }

    pub(crate) fn write_bencode(&self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(b"d")?;
        match &self.layout {
            FileLayout::Multi(files) => {
                write_bencode_string(out, "files")?;
                write_bencode_file_list(out, files)?;
            }
            FileLayout::Single { length } => write_bencode_kv_uint(out, "length", *length)?,
        }
        write_bencode_kv_str(out, "name", &self.name)?;
        write_bencode_kv_uint(out, "piece length", self.piece_length)?;
        write_bencode_string(out, "pieces")?;
        write_bencode_bytes(out, &self.pieces)?;
        if self.private {
            write_bencode_kv_uint(out, "private", 1)?;
        }
        write_bencode_opt_str(out, "source", self.source())?;
        out.write_all(b"e")
    }

    pub fn bencode(&self) -> Vec<u8> {
        let mut bcode = Vec::with_capacity(self.pieces.len().saturating_add(128));
        self.write_bencode(&mut bcode)
            .expect("writing to Vec cannot fail");
        bcode
    }

    pub fn hash(&self) -> String {
        let mut hasher = Sha1::new();
        self.write_bencode(&mut Sha1Writer(&mut hasher))
            .expect("writing to Sha1 cannot fail");
        sha1_hex(hasher)
    }
}

struct Sha1Writer<'a>(&'a mut Sha1);

impl Write for Sha1Writer<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
