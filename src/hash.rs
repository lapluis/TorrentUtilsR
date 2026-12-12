use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use rayon::{ThreadPoolBuilder, prelude::*};
use sha1::{Digest, Sha1};

use crate::error::{TrError, TrResult};
use crate::fs_path::os_path;
use crate::piece::{FileHashInfo, PieceLayout, calc_piece_layout};
use crate::progress::{ProgressGuard, ProgressKind, ProgressReporter};
use crate::tr_file::TrFile;

pub(crate) const SHA1_HASH_SIZE: usize = 20;
const MAX_READ_BUFFER_SIZE: usize = 256 * 1024;
const PROGRESS_BATCH_PIECES: usize = 64;
const PROGRESS_BATCH_BYTES: usize = 16 * 1024 * 1024;

pub(crate) fn hash_tr_files(
    base_path: &Path,
    tr_files: &[TrFile],
    chunk_size: usize,
    n_jobs: usize,
    progress: Option<&dyn ProgressReporter>,
) -> TrResult<Vec<u8>> {
    validate_n_jobs(n_jobs)?;
    let piece_file_info = calc_piece_layout(tr_files, chunk_size)?;
    let fs_base_path = os_path(base_path);
    let f_path_list = tr_files
        .iter()
        .map(|file| file.join_full_path(&fs_base_path))
        .collect::<Vec<_>>();
    let pieces_count = piece_file_info.len();
    let mut progress = ProgressGuard::begin(progress, pieces_count);

    let piece_slices = hash_piece_file(
        chunk_size,
        &piece_file_info,
        &f_path_list,
        None,
        None,
        &progress,
        n_jobs,
    )?;

    let pieces = piece_slices.into_flattened();

    progress.finish();

    Ok(pieces)
}

pub(crate) fn hash_piece_file(
    piece_length: usize,
    piece_file_info: &PieceLayout,
    f_path_list: &[PathBuf],
    selected: Option<&[usize]>,
    expected_hashes: Option<&[[u8; SHA1_HASH_SIZE]]>,
    progress: &ProgressGuard<'_>,
    n_jobs: usize,
) -> TrResult<Vec<[u8; SHA1_HASH_SIZE]>> {
    validate_n_jobs(n_jobs)?;
    let piece_count = selected.map_or(piece_file_info.len(), |indices| indices.len());
    if piece_file_info.is_empty() || piece_count == 0 {
        return Ok(Vec::new());
    }
    let n_jobs = n_jobs.min(piece_count);
    let piece_entry = |index| {
        let piece_index = selected.map_or(index, |indices| indices[index]);
        (
            piece_file_info.piece(piece_index),
            expected_hashes.map(|hashes| &hashes[piece_index]),
        )
    };
    let buf_size = piece_length.clamp(1, MAX_READ_BUFFER_SIZE);

    if n_jobs == 1 || piece_count <= 1 {
        let mut reader = SequentialFileReader::new();
        let mut buf = vec![0u8; buf_size];
        return hash_piece_chunk(
            (0..piece_count).map(piece_entry),
            f_path_list,
            &mut reader,
            &mut buf,
            progress,
        );
    }

    // More chunks than workers retain Rayon's load balancing while each chunk still
    // processes enough adjacent pieces to reuse its current file handle efficiently.
    const CHUNKS_PER_WORKER: usize = 4;
    let chunk_count = n_jobs
        .saturating_mul(CHUNKS_PER_WORKER)
        .min(piece_count)
        .max(1);
    let chunk_size = piece_count.div_ceil(chunk_count);

    let pool = ThreadPoolBuilder::new()
        .num_threads(n_jobs)
        .build()
        .map_err(|e| TrError::ThreadPool(format!("failed to create: {e}")))?;

    pool.install(|| {
        (0..piece_count.div_ceil(chunk_size))
            .into_par_iter()
            .map_init(
                || (SequentialFileReader::new(), vec![0u8; buf_size]),
                |(reader, buf), chunk_index| {
                    let start = chunk_index * chunk_size;
                    let end = start + (piece_count - start).min(chunk_size);
                    hash_piece_chunk(
                        (start..end).map(piece_entry),
                        f_path_list,
                        reader,
                        buf,
                        progress,
                    )
                },
            )
            .collect::<TrResult<Vec<_>>>()
            .map(|chunks| chunks.into_iter().flatten().collect())
    })
}

fn hash_piece_chunk<'a>(
    piece_chunk: impl ExactSizeIterator<Item = (&'a [FileHashInfo], Option<&'a [u8; SHA1_HASH_SIZE]>)>,
    f_path_list: &[PathBuf],
    reader: &mut SequentialFileReader,
    buf: &mut [u8],
    progress: &ProgressGuard<'_>,
) -> TrResult<Vec<[u8; SHA1_HASH_SIZE]>> {
    let mut hashes = Vec::with_capacity(piece_chunk.len());
    let mut batcher = ProgressBatcher::new(progress);

    for (piece, expected_hash) in piece_chunk {
        let mut hasher = Sha1::new();
        let mut piece_bytes = 0usize;
        for file_hash_info in piece {
            let f_path = &f_path_list[file_hash_info.file_index];
            let mut offset = file_hash_info.file_offset as u64;
            let mut remaining = file_hash_info.length;
            piece_bytes += remaining;
            while remaining > 0 {
                let to_read = remaining.min(buf.len());
                let buf_slice = &mut buf[..to_read];
                reader.read_exact_at(file_hash_info.file_index, f_path, offset, buf_slice)?;
                hasher.update(buf_slice);
                offset += to_read as u64;
                remaining -= to_read;
            }
        }

        let calc_hash = hasher.finalize();
        let mut hash = [0u8; SHA1_HASH_SIZE];
        hash.copy_from_slice(&calc_hash);
        let kind = if expected_hash.is_some_and(|expected| &hash != expected) {
            ProgressKind::Failed
        } else {
            ProgressKind::Processed
        };
        hashes.push(hash);

        batcher.record(1, piece_bytes, kind);
    }
    batcher.flush();

    Ok(hashes)
}

struct ProgressBatcher<'a> {
    progress: &'a ProgressGuard<'a>,
    pending_processed: usize,
    pending_failed: usize,
    pending_bytes: usize,
}

impl<'a> ProgressBatcher<'a> {
    const fn new(progress: &'a ProgressGuard<'a>) -> Self {
        Self {
            progress,
            pending_processed: 0,
            pending_failed: 0,
            pending_bytes: 0,
        }
    }

    fn record(&mut self, pieces: usize, bytes: usize, kind: ProgressKind) {
        match kind {
            ProgressKind::Failed => self.pending_failed += pieces,
            ProgressKind::Processed | ProgressKind::Skipped => self.pending_processed += pieces,
        }
        self.pending_bytes += bytes;
        if self.pending_processed + self.pending_failed >= PROGRESS_BATCH_PIECES
            || self.pending_bytes >= PROGRESS_BATCH_BYTES
        {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if self.pending_processed > 0 {
            self.progress
                .advance(self.pending_processed, ProgressKind::Processed);
            self.pending_processed = 0;
        }
        if self.pending_failed > 0 {
            self.progress
                .advance(self.pending_failed, ProgressKind::Failed);
            self.pending_failed = 0;
        }
        self.pending_bytes = 0;
    }
}

pub(crate) fn sha1_hex(hasher: Sha1) -> String {
    hex::encode(hasher.finalize())
}

pub(crate) fn validate_n_jobs(n_jobs: usize) -> TrResult<()> {
    if n_jobs == 0 {
        return Err(TrError::InvalidConfig(
            "number of jobs must be greater than zero".into(),
        ));
    }
    Ok(())
}

struct SequentialFileReader {
    file_index: Option<usize>,
    file: Option<File>,
    next_offset: u64,
}

impl SequentialFileReader {
    const fn new() -> Self {
        Self {
            file_index: None,
            file: None,
            next_offset: 0,
        }
    }

    fn read_exact_at(
        &mut self,
        file_index: usize,
        path: &Path,
        offset: u64,
        buf: &mut [u8],
    ) -> TrResult<()> {
        if self.file.is_none() || self.file_index != Some(file_index) {
            self.file = Some(File::open(path)?);
            self.file_index = Some(file_index);
            self.next_offset = 0;
        }

        let file = self.file.as_mut().expect("file was opened above");
        if self.next_offset != offset {
            file.seek(SeekFrom::Start(offset))?;
        }
        if let Err(err) = file.read_exact(buf) {
            self.file = None;
            self.next_offset = 0;
            return Err(err.into());
        }
        self.next_offset = offset + buf.len() as u64;
        Ok(())
    }
}
