use std::collections::HashMap;
use std::fs::{File, OpenOptions, read};
use std::io::{Error as ioError, ErrorKind, Write};
use std::path::Path;

use sha1::{Digest, Sha1};

use crate::codec::{
    Value, decode_with_info_slice, write_bencode_kv_int, write_bencode_opt_str,
    write_bencode_string, write_bencode_string_list,
};
use crate::error::{TrError, TrResult};
use crate::hash::sha1_hex;
use crate::progress::ProgressReporter;
use crate::tr_file::TrFile;
use crate::tr_info::{CreateOptions, TrInfo};

/// Optional top-level torrent metadata, separate from the info dictionary.
#[derive(Debug, Clone, Default)]
pub struct TorrentMetadata {
    pub announce: Option<String>,
    pub announce_list: Option<Vec<Vec<String>>>,
    pub comment: Option<String>,
    pub created_by: Option<String>,
    pub creation_date: Option<i64>,
    pub encoding: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Torrent {
    announce: Option<String>,
    announce_list: Option<Vec<Vec<String>>>,
    comment: Option<String>,
    created_by: Option<String>,
    creation_date: Option<i64>,
    encoding: Option<String>,
    hash: Option<String>,
    info: Option<TrInfo>,
}

impl Torrent {
    pub fn new(
        announce: Option<String>,
        announce_list: Option<Vec<Vec<String>>>,
        comment: Option<String>,
        created_by: Option<String>,
        creation_date: Option<i64>,
        encoding: Option<String>,
    ) -> Self {
        Torrent {
            announce,
            announce_list,
            comment,
            created_by,
            creation_date,
            encoding,
            hash: None,
            info: None,
        }
    }

    /// Constructs a torrent from metadata and validated info, computing its info hash.
    pub fn from_metadata(metadata: TorrentMetadata, info: TrInfo) -> Self {
        let mut torrent = Self::new(
            metadata.announce,
            metadata.announce_list,
            metadata.comment,
            metadata.created_by,
            metadata.creation_date,
            metadata.encoding,
        );
        torrent.hash = Some(info.hash());
        torrent.info = Some(info);
        torrent
    }

    pub fn create_torrent(
        &mut self,
        target_path: impl AsRef<Path>,
        tr_config: &CreateOptions,
        progress: Option<&dyn ProgressReporter>,
    ) -> TrResult<()> {
        let info = TrInfo::new(target_path, tr_config, progress)?;
        self.hash = Some(info.hash());
        self.info = Some(info);
        Ok(())
    }

    pub fn write_to_file(&self, torrent_path: impl AsRef<Path>, force: bool) -> TrResult<()> {
        let torrent_path = torrent_path.as_ref();
        let bytes = self.to_bytes()?;
        let mut file = if force {
            File::create(torrent_path)?
        } else {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(torrent_path)
                .map_err(|err| {
                    if err.kind() == ErrorKind::AlreadyExists {
                        ioError::new(ErrorKind::AlreadyExists, "output file already exists")
                    } else {
                        err
                    }
                })?
        };
        file.write_all(&bytes)?;
        Ok(())
    }

    pub fn read_torrent(tr_path: impl AsRef<Path>) -> TrResult<Self> {
        let bcode = read(tr_path)?;
        Self::from_bytes(&bcode)
    }

    pub fn from_bytes(bcode: &[u8]) -> TrResult<Self> {
        let (root, raw_info_bytes) = decode_with_info_slice(bcode)?;
        let Value::Dict(tr_dict) = root else {
            return Err(invalid("torrent root is not a dictionary"));
        };
        let Some(Value::Dict(info_dict)) = tr_dict.get("info") else {
            return Err(invalid("missing info dict"));
        };
        let tr_info = parse_info(info_dict)?;
        Ok(Torrent {
            announce: optional_string(&tr_dict, "announce")?,
            announce_list: parse_announce_list(&tr_dict)?,
            comment: optional_string(&tr_dict, "comment")?,
            created_by: optional_string(&tr_dict, "created by")?,
            creation_date: optional_i64(&tr_dict, "creation date"),
            encoding: optional_string(&tr_dict, "encoding")?,
            hash: optional_string(&tr_dict, "hash")?
                .or_else(|| raw_info_bytes.map(|bytes| sha1_hex(Sha1::new_with_prefix(bytes)))),
            info: Some(tr_info),
        })
    }

    pub fn get_info(&self) -> Option<&TrInfo> {
        self.info.as_ref()
    }

    pub fn announce(&self) -> Option<&str> {
        self.announce.as_deref()
    }

    pub fn announce_list(&self) -> Option<&[Vec<String>]> {
        self.announce_list.as_deref()
    }

    pub fn comment(&self) -> Option<&str> {
        self.comment.as_deref()
    }

    pub fn created_by(&self) -> Option<&str> {
        self.created_by.as_deref()
    }

    pub fn creation_date(&self) -> Option<i64> {
        self.creation_date
    }

    pub fn encoding(&self) -> Option<&str> {
        self.encoding.as_deref()
    }

    pub fn hash(&self) -> Option<&str> {
        self.hash.as_deref()
    }

    pub fn to_bytes(&self) -> TrResult<Vec<u8>> {
        let Some(info) = &self.info else {
            return Err(TrError::MissingField("info"));
        };
        let mut bcode = Vec::with_capacity(info.pieces().len().saturating_add(256));
        bcode.push(b'd');
        write_bencode_opt_str(&mut bcode, "announce", self.announce())?;
        if let Some(announce_list) = &self.announce_list {
            write_bencode_string(&mut bcode, "announce-list")?;
            bcode.push(b'l');
            for tier in announce_list {
                write_bencode_string_list(&mut bcode, tier)?;
            }
            bcode.push(b'e');
        }
        write_bencode_opt_str(&mut bcode, "comment", self.comment())?;
        write_bencode_opt_str(&mut bcode, "created by", self.created_by())?;
        if let Some(creation_date) = self.creation_date {
            write_bencode_kv_int(&mut bcode, "creation date", creation_date)?;
        }
        write_bencode_opt_str(&mut bcode, "encoding", self.encoding())?;
        write_bencode_opt_str(&mut bcode, "hash", self.hash())?;
        write_bencode_string(&mut bcode, "info")?;
        info.write_bencode(&mut bcode)?;
        bcode.push(b'e');
        Ok(bcode)
    }
}

fn optional_string(dict: &HashMap<&str, Value<'_>>, key: &str) -> TrResult<Option<String>> {
    match dict.get(key) {
        Some(Value::Bytes(bytes)) => Ok(Some(decode_string(bytes)?)),
        _ => Ok(None),
    }
}

fn optional_int(dict: &HashMap<&str, Value<'_>>, key: &str) -> Option<usize> {
    match dict.get(key) {
        Some(Value::Uint(value)) => Some(*value),
        _ => None,
    }
}

fn optional_i64(dict: &HashMap<&str, Value<'_>>, key: &str) -> Option<i64> {
    match dict.get(key) {
        Some(Value::NegInt(value)) => Some(*value),
        Some(Value::Uint(value)) => i64::try_from(*value).ok(),
        _ => None,
    }
}

fn invalid(message: &str) -> TrError {
    TrError::InvalidTorrent(message.to_owned())
}

fn decode_string(bytes: &[u8]) -> TrResult<String> {
    // Preserve the public Encoding(FromUtf8Error) variant on invalid input.
    match std::str::from_utf8(bytes) {
        Ok(value) => Ok(value.to_owned()),
        Err(_) => Ok(String::from_utf8(bytes.to_vec())?),
    }
}

fn parse_info(info_dict: &HashMap<&str, Value<'_>>) -> TrResult<TrInfo> {
    let tr_files = parse_files(info_dict)?;
    let length = optional_int(info_dict, "length");
    let name = optional_string(
        info_dict,
        if info_dict.contains_key("name.utf-8") {
            "name.utf-8"
        } else {
            "name"
        },
    )?;
    let piece_length =
        optional_int(info_dict, "piece length").ok_or_else(|| invalid("piece length missing"))?;
    let Some(Value::Bytes(pieces)) = info_dict.get("pieces") else {
        return Err(invalid("pieces missing"));
    };
    let pieces = pieces.to_vec();
    let private = optional_int(info_dict, "private").is_some_and(|value| value != 0);
    let source = optional_string(info_dict, "source")?;
    TrInfo::from_parts(
        tr_files,
        length,
        name,
        piece_length,
        pieces,
        private,
        source,
    )
}

fn parse_files(dict: &HashMap<&str, Value<'_>>) -> TrResult<Option<Vec<TrFile>>> {
    let Some(Value::List(files)) = dict.get("files") else {
        return Ok(None);
    };
    files
        .iter()
        .map(parse_file_entry)
        .collect::<TrResult<Vec<_>>>()
        .map(Some)
}

fn parse_file_entry(file: &Value<'_>) -> TrResult<TrFile> {
    let Value::Dict(dict) = file else {
        return Err(invalid("files entry is not a dictionary"));
    };
    let length = optional_int(dict, "length").ok_or_else(|| invalid("file length invalid"))?;
    let Some(Value::List(parts)) = dict.get("path.utf-8").or_else(|| dict.get("path")) else {
        return Err(invalid("file path invalid"));
    };
    Ok(TrFile::new(
        length,
        parse_string_list(parts, "file path component is not a string")?,
    ))
}

fn parse_string_list(values: &[Value<'_>], error: &str) -> TrResult<Vec<String>> {
    values
        .iter()
        .map(|value| {
            let Value::Bytes(bytes) = value else {
                return Err(invalid(error));
            };
            decode_string(bytes)
        })
        .collect()
}

fn parse_announce_list(dict: &HashMap<&str, Value<'_>>) -> TrResult<Option<Vec<Vec<String>>>> {
    let Some(Value::List(tiers)) = dict.get("announce-list") else {
        return Ok(None);
    };
    tiers
        .iter()
        .map(|tier| {
            let Value::List(urls) = tier else {
                return Err(invalid("Announce tier is not a list"));
            };
            parse_string_list(urls, "Announce URL is not a string")
        })
        .collect::<TrResult<Vec<_>>>()
        .map(Some)
}
