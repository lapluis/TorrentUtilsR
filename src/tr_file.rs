use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::codec::{write_bencode_kv_uint, write_bencode_string, write_bencode_string_list};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrFile {
    length: usize,
    path: Vec<String>,
}

impl TrFile {
    /// Creates a file entry. Path safety is validated by [`crate::TrInfo::from_parts`].
    pub fn new(length: usize, path: Vec<String>) -> Self {
        Self { length, path }
    }

    pub fn length(&self) -> usize {
        self.length
    }

    pub fn path(&self) -> &[String] {
        &self.path
    }

    fn write_bencode(&self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(b"d")?;
        write_bencode_kv_uint(out, "length", self.length)?;
        write_bencode_string(out, "path")?;
        write_bencode_string_list(out, &self.path)?;
        out.write_all(b"e")
    }

    pub fn join_full_path(&self, base_path: &Path) -> PathBuf {
        let mut full_path = base_path.to_path_buf();
        for segment in &self.path {
            full_path.push(segment);
        }
        full_path
    }
}

pub(crate) fn write_bencode_file_list(out: &mut dyn Write, list: &[TrFile]) -> io::Result<()> {
    out.write_all(b"l")?;
    for item in list {
        item.write_bencode(out)?;
    }
    out.write_all(b"e")
}
