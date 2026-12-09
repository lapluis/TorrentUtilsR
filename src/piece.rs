use crate::error::{TrError, TrResult};
use crate::tr_file::TrFile;
use crate::tr_info::total_file_length;

pub(crate) struct FileHashInfo {
    pub(crate) file_index: usize,
    pub(crate) file_offset: usize,
    pub(crate) length: usize,
}

pub(crate) struct PieceLayout {
    spans: Vec<FileHashInfo>,
    offsets: Vec<usize>,
}

impl PieceLayout {
    pub(crate) fn len(&self) -> usize {
        self.offsets.len() - 1
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub(crate) fn piece(&self, index: usize) -> &[FileHashInfo] {
        &self.spans[self.offsets[index]..self.offsets[index + 1]]
    }
    pub(crate) fn iter(&self) -> impl ExactSizeIterator<Item = &[FileHashInfo]> {
        (0..self.len()).map(|index| self.piece(index))
    }
}

pub(crate) fn calc_piece_layout(tr_files: &[TrFile], piece_length: usize) -> TrResult<PieceLayout> {
    if piece_length == 0 {
        return Err(TrError::InvalidConfig(
            "piece length must be greater than zero".into(),
        ));
    }
    let total = total_file_length(tr_files)?;
    let count = total.div_ceil(piece_length);
    let mut offsets = Vec::new();
    offsets
        .try_reserve_exact(
            count
                .checked_add(1)
                .ok_or_else(|| TrError::InvalidTorrent("piece count overflow".into()))?,
        )
        .map_err(|_| TrError::InvalidTorrent("piece layout exceeds capacity".into()))?;
    offsets.push(0);
    let mut spans = Vec::new();
    spans
        .try_reserve(count)
        .map_err(|_| TrError::InvalidTorrent("piece layout exceeds capacity".into()))?;
    let mut remaining = piece_length;
    for (file_index, file) in tr_files.iter().enumerate() {
        let mut file_offset = 0;
        while file_offset < file.length() {
            let length = (file.length() - file_offset).min(remaining);
            spans.push(FileHashInfo {
                file_index,
                file_offset,
                length,
            });
            file_offset += length;
            remaining -= length;
            if remaining == 0 {
                offsets.push(spans.len());
                remaining = piece_length;
            }
        }
    }
    if remaining != piece_length {
        offsets.push(spans.len());
    }
    Ok(PieceLayout { spans, offsets })
}
