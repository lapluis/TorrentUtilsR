use std::fs::metadata;
use std::path::{Path, PathBuf};

use rayon::{ThreadPoolBuilder, prelude::*};

use crate::error::{TrError, TrResult};
use crate::fs_path::os_path;
use crate::hash::{SHA1_HASH_SIZE, hash_piece_file, validate_n_jobs};
use crate::piece::{FileHashInfo, calc_piece_layout};
use crate::progress::{ProgressGuard, ProgressKind, ProgressReporter};
use crate::tr_file::TrFile;
use crate::tr_info::{TrInfo, total_file_length, validate_piece_layout};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VerificationOptions {
    pub n_jobs: usize,
}

impl Default for VerificationOptions {
    fn default() -> Self {
        Self { n_jobs: 1 }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FailedFile {
    pub index: usize,
    pub path: String,
    pub length: usize,
    pub missing_or_size_mismatch: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerificationReport {
    pub total_pieces: usize,
    pub failed_pieces: Vec<usize>,
    pub total_files: usize,
    pub failed_files: Vec<FailedFile>,
}

impl VerificationReport {
    pub fn passed_pieces(&self) -> usize {
        self.total_pieces.saturating_sub(self.failed_pieces.len())
    }

    pub fn passed_files(&self) -> usize {
        self.total_files.saturating_sub(self.failed_files.len())
    }

    pub fn is_ok(&self) -> bool {
        self.failed_pieces.is_empty() && self.failed_files.is_empty()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileStatus {
    Ok,
    Failed,
    MissingOrSizeMismatch,
}

struct FailedInfo {
    files: Vec<FileStatus>,
    pieces: Vec<bool>,
}

impl FailedInfo {
    fn mark_piece_failed(&mut self, index: usize, piece: &[FileHashInfo]) {
        self.pieces[index] = true;
        for span in piece {
            if self.files[span.file_index] == FileStatus::Ok {
                self.files[span.file_index] = FileStatus::Failed;
            }
        }
    }
}

impl TrInfo {
    pub fn verify(
        &self,
        target_path: impl AsRef<Path>,
        options: &VerificationOptions,
        progress: Option<&dyn ProgressReporter>,
    ) -> TrResult<VerificationReport> {
        validate_n_jobs(options.n_jobs)?;

        let base_path = target_path.as_ref();
        let single_file;
        let tr_files: &[TrFile] = match self.files() {
            Some(files) => files,
            None => {
                single_file = vec![TrFile::new(
                    self.length().ok_or(TrError::MissingField("length"))?,
                    Vec::new(),
                )];
                &single_file
            }
        };

        let total_length = total_file_length(tr_files)?;
        validate_piece_layout(self.piece_length(), self.pieces(), total_length)?;
        let (piece_slices, _) = self.pieces().as_chunks::<SHA1_HASH_SIZE>();

        let failed_info = verify_tr_files(
            piece_slices,
            tr_files,
            base_path,
            self.piece_length(),
            options.n_jobs,
            progress,
        )?;

        let total_pieces = self.piece_count();
        let total_files = tr_files.len();
        let failed_pieces = failed_info
            .pieces
            .iter()
            .enumerate()
            .filter_map(|(index, failed)| failed.then_some(index))
            .collect();
        let failed_files = failed_info
            .files
            .iter()
            .enumerate()
            .filter(|(_, status)| **status != FileStatus::Ok)
            .map(|(file_index, status)| {
                let tr_file = &tr_files[file_index];
                let path = if tr_file.path().is_empty() {
                    self.name().to_owned()
                } else {
                    tr_file.path().join("/")
                };
                FailedFile {
                    index: file_index,
                    path,
                    length: tr_file.length(),
                    missing_or_size_mismatch: *status == FileStatus::MissingOrSizeMismatch,
                }
            })
            .collect();

        Ok(VerificationReport {
            total_pieces,
            failed_pieces,
            total_files,
            failed_files,
        })
    }
}

const PARALLEL_METADATA_THRESHOLD: usize = 64;

fn check_file_status(file: &TrFile, path: &Path) -> FileStatus {
    if metadata(path)
        .ok()
        .is_some_and(|meta| meta.is_file() && meta.len() == file.length() as u64)
    {
        FileStatus::Ok
    } else {
        FileStatus::MissingOrSizeMismatch
    }
}

fn check_file_statuses(
    tr_files: &[TrFile],
    f_path_list: &[PathBuf],
    n_jobs: usize,
) -> TrResult<Vec<FileStatus>> {
    if n_jobs == 1 || tr_files.len() < PARALLEL_METADATA_THRESHOLD {
        return Ok(tr_files
            .iter()
            .zip(f_path_list)
            .map(|(file, path)| check_file_status(file, path))
            .collect());
    }

    let pool = ThreadPoolBuilder::new()
        .num_threads(n_jobs.min(tr_files.len()))
        .build()
        .map_err(|e| TrError::ThreadPool(format!("failed to create: {e}")))?;

    Ok(pool.install(|| {
        tr_files
            .par_iter()
            .zip(f_path_list.par_iter())
            .map(|(file, path)| check_file_status(file, path))
            .collect()
    }))
}

fn verify_tr_files(
    piece_slices: &[[u8; SHA1_HASH_SIZE]],
    tr_files: &[TrFile],
    base_path: &Path,
    piece_length: usize,
    n_jobs: usize,
    progress: Option<&dyn ProgressReporter>,
) -> TrResult<FailedInfo> {
    let piece_file_info = calc_piece_layout(tr_files, piece_length)?;
    let pieces_count = piece_slices.len();
    let mut progress = ProgressGuard::begin(progress, pieces_count);
    let fs_base_path = os_path(base_path);
    let f_path_list = tr_files
        .iter()
        .map(|file| file.join_full_path(&fs_base_path))
        .collect::<Vec<_>>();
    let files = check_file_statuses(tr_files, &f_path_list, n_jobs)?;
    let mut failed_info = FailedInfo {
        files,
        pieces: vec![false; pieces_count],
    };
    let mut pieces_to_check = Vec::with_capacity(pieces_count);
    let mut skipped_pieces = 0usize;
    for (index, piece) in piece_file_info.iter().enumerate() {
        if piece
            .iter()
            .any(|span| failed_info.files[span.file_index] == FileStatus::MissingOrSizeMismatch)
        {
            failed_info.mark_piece_failed(index, piece);
            skipped_pieces += 1;
        } else {
            pieces_to_check.push(index);
        }
    }
    if skipped_pieces > 0 {
        progress.advance(skipped_pieces, ProgressKind::Skipped);
    }

    let calc_piece_slices = hash_piece_file(
        piece_length,
        &piece_file_info,
        &f_path_list,
        Some(&pieces_to_check),
        Some(piece_slices),
        &progress,
        n_jobs,
    )?;
    for (index, actual) in pieces_to_check.into_iter().zip(calc_piece_slices) {
        if actual != piece_slices[index] {
            failed_info.mark_piece_failed(index, piece_file_info.piece(index));
        }
    }
    progress.finish();
    Ok(failed_info)
}
