use std::collections::HashMap;
use std::fs::{File, OpenOptions, read};
use std::io::{Error as ioError, ErrorKind, Write};
use std::path::Path;

use sha1::{Digest, Sha1};

use crate::codec::{
    Value, decode_with_info_slice, write_bencode_kv_int, write_bencode_opt_str,
    write_bencode_string, write_bencode_string_list,
};
use crate::error::{BencodeError, TrError, TrResult};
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
    hash: String,
    info: TrInfo,
}

impl Torrent {
    /// Constructs a torrent from metadata and validated info, computing its info hash.
    pub fn from_metadata(metadata: TorrentMetadata, info: TrInfo) -> Self {
        let hash = info.hash();
        Self {
            announce: metadata.announce,
            announce_list: metadata.announce_list,
            comment: metadata.comment,
            created_by: metadata.created_by,
            creation_date: metadata.creation_date,
            encoding: metadata.encoding,
            hash,
            info,
        }
    }

    /// Creates a torrent directly from a file or directory on disk.
    pub fn create(
        target_path: impl AsRef<Path>,
        metadata: TorrentMetadata,
        tr_config: &CreateOptions,
        progress: Option<&dyn ProgressReporter>,
    ) -> TrResult<Self> {
        let info = TrInfo::new(target_path, tr_config, progress)?;
        Ok(Self::from_metadata(metadata, info))
    }

    pub fn write_to_file(&self, torrent_path: impl AsRef<Path>, force: bool) -> TrResult<()> {
        let torrent_path = torrent_path.as_ref();
        let bytes = self.to_bytes();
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
        let hash = optional_string(&tr_dict, "hash")?
            .or_else(|| raw_info_bytes.map(|bytes| sha1_hex(Sha1::new_with_prefix(bytes))))
            .unwrap_or_else(|| tr_info.hash());
        Ok(Torrent {
            announce: optional_string(&tr_dict, "announce")?,
            announce_list: parse_announce_list(&tr_dict)?,
            comment: optional_string(&tr_dict, "comment")?,
            created_by: optional_string(&tr_dict, "created by")?,
            creation_date: optional_i64(&tr_dict, "creation date"),
            encoding: optional_string(&tr_dict, "encoding")?,
            hash,
            info: tr_info,
        })
    }

    pub fn info(&self) -> &TrInfo {
        &self.info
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

    pub fn hash(&self) -> &str {
        &self.hash
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bcode = Vec::with_capacity(self.info.pieces().len().saturating_add(256));
        bcode.push(b'd');
        write_bencode_opt_str(&mut bcode, "announce", self.announce())
            .expect("writing to Vec cannot fail");
        if let Some(announce_list) = &self.announce_list {
            write_bencode_string(&mut bcode, "announce-list").expect("writing to Vec cannot fail");
            bcode.push(b'l');
            for tier in announce_list {
                write_bencode_string_list(&mut bcode, tier).expect("writing to Vec cannot fail");
            }
            bcode.push(b'e');
        }
        write_bencode_opt_str(&mut bcode, "comment", self.comment())
            .expect("writing to Vec cannot fail");
        write_bencode_opt_str(&mut bcode, "created by", self.created_by())
            .expect("writing to Vec cannot fail");
        if let Some(creation_date) = self.creation_date {
            write_bencode_kv_int(&mut bcode, "creation date", creation_date)
                .expect("writing to Vec cannot fail");
        }
        write_bencode_opt_str(&mut bcode, "encoding", self.encoding())
            .expect("writing to Vec cannot fail");
        write_bencode_opt_str(&mut bcode, "hash", Some(self.hash()))
            .expect("writing to Vec cannot fail");
        write_bencode_string(&mut bcode, "info").expect("writing to Vec cannot fail");
        self.info
            .write_bencode(&mut bcode)
            .expect("writing to Vec cannot fail");
        bcode.push(b'e');
        bcode
    }
}

fn optional_string(dict: &HashMap<&str, Value<'_>>, key: &'static str) -> TrResult<Option<String>> {
    match dict.get(key) {
        Some(Value::Bytes(bytes)) => Ok(Some(decode_string(bytes, key)?)),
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

fn decode_string(bytes: &[u8], context: &'static str) -> TrResult<String> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| BencodeError::InvalidUtf8(context).into())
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
    )?
    .ok_or(TrError::MissingField("name"))?;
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
        parse_string_list(parts, "file path", "file path component is not a string")?,
    ))
}

fn parse_string_list(
    values: &[Value<'_>],
    context: &'static str,
    error: &str,
) -> TrResult<Vec<String>> {
    values
        .iter()
        .map(|value| {
            let Value::Bytes(bytes) = value else {
                return Err(invalid(error));
            };
            decode_string(bytes, context)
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
            parse_string_list(urls, "announce-list", "Announce URL is not a string")
        })
        .collect::<TrResult<Vec<_>>>()
        .map(Some)
}
