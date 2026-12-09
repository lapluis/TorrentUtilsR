use std::collections::HashMap;
use std::io::Write;

use crate::error::{BencodeError, TrResult};

const MAX_BENCODE_DEPTH: usize = 128;

pub(crate) enum Value<'a> {
    Uint(usize),
    NegInt(i64),
    Bytes(&'a [u8]),
    List(Vec<Value<'a>>),
    Dict(HashMap<&'a str, Value<'a>>),
}

pub(crate) fn decode_with_info_slice(data: &[u8]) -> TrResult<(Value<'_>, Option<&[u8]>)> {
    let mut decoder = Decoder {
        data,
        pos: 0,
        info_slice: None,
    };
    let value = decoder.parse_value(0)?;
    if decoder.pos != data.len() {
        return Err(BencodeError::TrailingData.into());
    }
    Ok((value, decoder.info_slice))
}

struct Decoder<'a> {
    data: &'a [u8],
    pos: usize,
    info_slice: Option<&'a [u8]>,
}

fn is_valid_bencode_digits(s: &str, allow_zero: bool) -> bool {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if s.starts_with('0') {
        allow_zero && s.len() == 1
    } else {
        true
    }
}

impl<'a> Decoder<'a> {
    fn parse_value(&mut self, depth: usize) -> Result<Value<'a>, BencodeError> {
        if depth > MAX_BENCODE_DEPTH {
            return Err(BencodeError::MaxDepthExceeded);
        }
        match self.data.get(self.pos) {
            Some(b'i') => self.parse_integer(),
            Some(b'l') => self.parse_list(depth),
            Some(b'd') => self.parse_dict(depth),
            Some(b'0'..=b'9') => self.parse_bytes(),
            Some(byte) => Err(BencodeError::UnexpectedToken(*byte)),
            None => Err(BencodeError::UnexpectedEof),
        }
    }

    fn parse_integer(&mut self) -> Result<Value<'a>, BencodeError> {
        self.pos += 1;
        let start = self.pos;
        while self.pos < self.data.len() && self.data[self.pos] != b'e' {
            self.pos += 1;
        }
        if self.pos >= self.data.len() {
            return Err(BencodeError::UnterminatedInteger);
        }
        let num_str = std::str::from_utf8(&self.data[start..self.pos])
            .map_err(|_| BencodeError::InvalidUtf8("integer"))?;
        self.pos += 1;
        if let Some(digits) = num_str.strip_prefix('-') {
            if !is_valid_bencode_digits(digits, false) {
                return Err(BencodeError::InvalidInteger);
            }
            let val = num_str
                .parse::<i64>()
                .map_err(|_| BencodeError::InvalidInteger)?;
            Ok(Value::NegInt(val))
        } else {
            if !is_valid_bencode_digits(num_str, true) {
                return Err(BencodeError::InvalidInteger);
            }
            let val = num_str
                .parse::<usize>()
                .map_err(|_| BencodeError::InvalidInteger)?;
            Ok(Value::Uint(val))
        }
    }

    fn parse_list(&mut self, depth: usize) -> Result<Value<'a>, BencodeError> {
        self.pos += 1;
        let mut items = Vec::new();
        while self.data.get(self.pos) != Some(&b'e') {
            items.push(self.parse_value(depth + 1)?);
        }
        self.pos += 1;
        Ok(Value::List(items))
    }

    fn parse_dict(&mut self, depth: usize) -> Result<Value<'a>, BencodeError> {
        self.pos += 1;
        let mut map = HashMap::new();
        while self.data.get(self.pos) != Some(&b'e') {
            let key = match self.parse_value(depth + 1)? {
                Value::Bytes(b) => std::str::from_utf8(b)
                    .map_err(|_| BencodeError::InvalidUtf8("dictionary key"))?,
                _ => return Err(BencodeError::DictKeyNotString),
            };
            let val_start = self.pos;
            let val = self.parse_value(depth + 1)?;
            if depth == 0 && key == "info" {
                self.info_slice = Some(&self.data[val_start..self.pos]);
            }
            map.insert(key, val);
        }
        self.pos += 1;
        Ok(Value::Dict(map))
    }

    fn parse_bytes(&mut self) -> Result<Value<'a>, BencodeError> {
        let start = self.pos;
        while self.pos < self.data.len() && self.data[self.pos] != b':' {
            self.pos += 1;
        }
        if self.pos >= self.data.len() {
            return Err(BencodeError::TruncatedStringLength);
        }
        let len_str = std::str::from_utf8(&self.data[start..self.pos])
            .map_err(|_| BencodeError::InvalidUtf8("string length"))?;
        if !is_valid_bencode_digits(len_str, true) {
            return Err(BencodeError::InvalidStringLength);
        }
        let len = len_str
            .parse::<usize>()
            .map_err(|_| BencodeError::InvalidStringLength)?;
        self.pos += 1;
        let end = self
            .pos
            .checked_add(len)
            .ok_or(BencodeError::StringLengthOverflow)?;
        if end > self.data.len() {
            return Err(BencodeError::TruncatedString);
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(Value::Bytes(slice))
    }
}

pub(crate) fn write_bencode_bytes(out: &mut dyn Write, bytes: &[u8]) -> std::io::Result<()> {
    write!(out, "{}:", bytes.len())?;
    out.write_all(bytes)
}

pub(crate) fn write_bencode_string(out: &mut dyn Write, s: &str) -> std::io::Result<()> {
    write_bencode_bytes(out, s.as_bytes())
}

pub(crate) fn write_bencode_uint(out: &mut dyn Write, value: usize) -> std::io::Result<()> {
    write!(out, "i{value}e")
}

pub(crate) fn write_bencode_int(out: &mut dyn Write, value: i64) -> std::io::Result<()> {
    write!(out, "i{value}e")
}

pub(crate) fn write_bencode_string_list(
    out: &mut dyn Write,
    list: &[String],
) -> std::io::Result<()> {
    out.write_all(b"l")?;
    for item in list {
        write_bencode_string(out, item)?;
    }
    out.write_all(b"e")
}

pub(crate) fn write_bencode_kv_str(
    out: &mut dyn Write,
    key: &str,
    value: &str,
) -> std::io::Result<()> {
    write_bencode_string(out, key)?;
    write_bencode_string(out, value)
}

pub(crate) fn write_bencode_opt_str(
    out: &mut dyn Write,
    key: &str,
    value: Option<&str>,
) -> std::io::Result<()> {
    if let Some(value) = value {
        write_bencode_kv_str(out, key, value)?;
    }
    Ok(())
}

pub(crate) fn write_bencode_kv_uint(
    out: &mut dyn Write,
    key: &str,
    value: usize,
) -> std::io::Result<()> {
    write_bencode_string(out, key)?;
    write_bencode_uint(out, value)
}

pub(crate) fn write_bencode_kv_int(
    out: &mut dyn Write,
    key: &str,
    value: i64,
) -> std::io::Result<()> {
    write_bencode_string(out, key)?;
    write_bencode_int(out, value)
}
