use std::collections::HashMap;
use std::fmt::{self, Display, Formatter, Result as FmtResult, Write};

use chrono::{Local, TimeZone};
use natord::compare_ignore_case;
use torrent_utils::{Torrent, TrFile};

use crate::cli_output::{StyledLine, StyledSpan};

const MAX_DISPLAYED_ANNOUNCES: usize = 20;
const MAX_DISPLAYED_FILES: usize = 100;

pub(crate) fn human_size(bytes: usize) -> String {
    const UNITS: &[(u64, &str)] = &[
        (1024 * 1024 * 1024 * 1024, "TiB"),
        (1024 * 1024 * 1024, "GiB"),
        (1024 * 1024, "MiB"),
        (1024, "KiB"),
    ];

    let bytes = bytes as u64;
    for &(unit_size, unit_name) in UNITS {
        if bytes >= unit_size {
            return if bytes.is_multiple_of(unit_size) {
                format!("{} {}", bytes / unit_size, unit_name)
            } else {
                let value = bytes as f64 / unit_size as f64;
                format!("{value:.2} {unit_name}")
            };
        }
    }

    format!("{bytes} B")
}

fn labeled_line(label: impl Into<String>, value: impl Into<String>) -> StyledLine {
    vec![StyledSpan::label(label), StyledSpan::plain(value)]
}

fn format_creation_date(timestamp: i64) -> String {
    // Whole-second timestamps need only NaiveDateTime's default display format.
    let local = Local
        .timestamp_opt(timestamp, 0)
        .single()
        .and_then(|dt| dt.naive_utc().checked_add_offset(*dt.offset()));
    match local {
        Some(dt) => format!(" {timestamp} [{dt}]"),
        None => format!(" {timestamp}"),
    }
}

pub(crate) fn torrent_info(torrent: &Torrent) -> Vec<StyledLine> {
    let mut lines: Vec<StyledLine> = vec![vec![StyledSpan::label("Torrent Info:")]];

    let info = torrent.info();

    lines.push(labeled_line("  Name:", format!(" {}", info.name())));

    if let Some(announce_list) = torrent.announce_list() {
        lines.push(vec![StyledSpan::label("  Announce List:")]);
        let pad = if announce_list.len() >= 10 { 2 } else { 1 };
        let announce_count: usize = announce_list.iter().map(Vec::len).sum();
        for (tier_id, url) in announce_list
            .iter()
            .enumerate()
            .flat_map(|(tier_id, tier)| tier.iter().map(move |url| (tier_id, url)))
            .take(MAX_DISPLAYED_ANNOUNCES)
        {
            let tier_str = format!("{tier_id:0pad$}");
            lines.push(labeled_line(
                format!("    Tier {tier_str}:"),
                format!(" {url}"),
            ));
        }
        if announce_count > MAX_DISPLAYED_ANNOUNCES {
            lines.push(vec![StyledSpan::plain(format!(
                "    Truncated at {MAX_DISPLAYED_ANNOUNCES} announces..."
            ))]);
        }
    } else if let Some(announce) = torrent.announce() {
        lines.push(labeled_line("  Announce:", format!(" {announce}")));
    }

    if let Some(comment) = torrent.comment() {
        lines.push(labeled_line("  Comment:", format!(" {comment}")));
    }
    if let Some(created_by) = torrent.created_by() {
        lines.push(labeled_line("  Created by:", format!(" {created_by}")));
    }
    if let Some(date) = torrent.creation_date() {
        lines.push(labeled_line("  Creation date:", format_creation_date(date)));
    }
    if let Some(encoding) = torrent.encoding() {
        lines.push(labeled_line("  Encoding:", format!(" {encoding}")));
    }
    lines.push(labeled_line("  Hash:", format!(" {}", torrent.hash())));

    lines.push(labeled_line(
        "  Private:",
        format!(" {}", info.is_private()),
    ));
    if let Some(source) = info.source() {
        lines.push(labeled_line("  Source:", format!(" {source}")));
    }

    lines.push(labeled_line(
        "  Piece length:",
        format!(
            " {} [{}]",
            info.piece_length(),
            human_size(info.piece_length())
        ),
    ));

    let total_length = info.total_length();
    lines.push(labeled_line(
        "  Length:",
        format!(" {} [{}]", total_length, human_size(total_length)),
    ));

    lines.push(labeled_line(
        "  Pieces:",
        format!(" {}", info.piece_count()),
    ));

    if let Some(files) = info.files() {
        lines.push(labeled_line("  Files:", format!("  {}", files.len())));
        lines.push(vec![StyledSpan::label("  RelPath [Length]:")]);
        for file in files.iter().take(MAX_DISPLAYED_FILES) {
            let path_str = file.path().join("/");
            lines.push(vec![StyledSpan::plain(format!(
                "    - {path_str} [{} ({})]",
                file.length(),
                human_size(file.length())
            ))]);
        }
        if files.len() > MAX_DISPLAYED_FILES {
            lines.push(vec![StyledSpan::plain(format!(
                "    Truncated at {MAX_DISPLAYED_FILES} files..."
            ))]);
        }
    }

    lines
}

pub(crate) fn file_tree(torrent: &Torrent) -> String {
    let mut output = String::new();
    write_file_tree(&mut output, torrent).expect("writing to a String cannot fail");
    output
}

fn write_file_tree(output: &mut impl Write, torrent: &Torrent) -> fmt::Result {
    let info = torrent.info();
    writeln!(output, "{}", info.name())?;
    if let Some(files) = info.files() {
        write!(output, "{}", FileTree::build(files))?;
    } else if let Some(length) = info.length() {
        writeln!(
            output,
            "  [Single file, {} ({})]",
            length,
            human_size(length)
        )?;
    } else {
        writeln!(output, "  [No files information available]")?;
    }
    Ok(())
}

#[derive(Debug)]
struct FileTree {
    name: String,
    length: Option<usize>, // None -> dir, Some(size) -> file
    children: HashMap<String, FileTree>,
}

impl FileTree {
    fn new_dir(name: &str) -> Self {
        FileTree {
            name: name.into(),
            length: None,
            children: HashMap::new(),
        }
    }

    fn new_file(name: &str, size: usize) -> Self {
        FileTree {
            name: name.into(),
            length: Some(size),
            children: HashMap::new(),
        }
    }

    fn insert_path(&mut self, segments: &[String], size: usize) {
        let Some((first, rest)) = segments.split_first() else {
            return;
        };

        if rest.is_empty() {
            if let Some(node) = self.children.get_mut(first.as_str()) {
                node.length = Some(size);
            } else {
                self.children
                    .insert(first.clone(), FileTree::new_file(first, size));
            }
            return;
        }

        match self.children.get_mut(first.as_str()) {
            Some(dir) => dir.insert_path(rest, size),
            None => {
                let mut dir = FileTree::new_dir(first);
                dir.insert_path(rest, size);
                self.children.insert(first.clone(), dir);
            }
        }
    }

    fn build(files: &[TrFile]) -> FileTree {
        let mut root = FileTree::new_dir("");
        for f in files {
            root.insert_path(f.path(), f.length());
        }
        root
    }

    fn fmt_children(&self, f: &mut Formatter<'_>, prefix: &mut String) -> FmtResult {
        let mut children: Vec<(&String, &FileTree)> = self.children.iter().collect();
        children.sort_by(|(a, _), (b, _)| compare_ignore_case(a, b));

        let last_index = children.len().saturating_sub(1);
        for (idx, (_, child)) in children.iter().enumerate() {
            child.fmt_branch(f, prefix, idx == last_index)?;
        }
        Ok(())
    }

    fn fmt_branch(&self, f: &mut Formatter<'_>, prefix: &mut String, is_last: bool) -> FmtResult {
        let (connector, child_prefix) = if is_last {
            ("└── ", "    ")
        } else {
            ("├── ", "│   ")
        };

        match self.length {
            Some(sz) => writeln!(
                f,
                "{prefix}{connector}{} ({sz} [{}])",
                self.name,
                human_size(sz)
            )?,
            None => writeln!(f, "{prefix}{connector}{}", self.name)?,
        }

        // Leaves print nothing below, so they need no prefix bookkeeping.
        if self.children.is_empty() {
            return Ok(());
        }
        let prefix_len = prefix.len();
        prefix.push_str(child_prefix);
        self.fmt_children(f, prefix)?;
        prefix.truncate(prefix_len);
        Ok(())
    }
}

impl Display for FileTree {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        let mut prefix = String::new();
        self.fmt_children(f, &mut prefix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_output::OutputStyle;

    #[test]
    fn creation_date_displays_local_time_to_the_second() {
        let timestamp = Local
            .with_ymd_and_hms(2024, 2, 29, 14, 5, 6)
            .single()
            .unwrap()
            .timestamp();
        assert_eq!(
            format_creation_date(timestamp),
            format!(" {timestamp} [2024-02-29 14:05:06]")
        );
    }

    #[test]
    fn creation_date_keeps_out_of_range_timestamps() {
        for timestamp in [i64::MIN, i64::MAX] {
            assert_eq!(format_creation_date(timestamp), format!(" {timestamp}"));
        }
    }

    #[test]
    fn torrent_info_uses_structured_label_spans() {
        let encoded = b"d13:announce-listll15:https://exampleee4:infod6:lengthi3e4:name8:test.bin12:piece lengthi16384e6:pieces20:....................ee";
        let torrent = Torrent::from_bytes(encoded).expect("valid torrent");
        let lines = torrent_info(&torrent);

        assert_eq!(lines[0][0].text, "Torrent Info:");
        assert_eq!(lines[0][0].style, OutputStyle::Label);

        let tier = lines
            .iter()
            .find(|line| line[0].text == "    Tier 0:")
            .expect("tier line");
        assert_eq!(tier[0].style, OutputStyle::Label);
        assert_eq!(tier[1].text, " https://example");
        assert_eq!(tier[1].style, OutputStyle::Plain);

        let name = lines
            .iter()
            .find(|line| line[0].text == "  Name:")
            .expect("name line");
        assert_eq!(name[0].style, OutputStyle::Label);
        assert_eq!(name[1].text, " test.bin");
        assert_eq!(name[1].style, OutputStyle::Plain);
    }

    #[test]
    fn file_tree_and_human_sizes_are_deterministic() {
        let files = vec![
            TrFile::new(1024, vec![String::from("dir"), String::from("b.bin")]),
            TrFile::new(3, vec![String::from("a.txt")]),
        ];

        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1536), "1.50 KiB");
        #[cfg(target_pointer_width = "64")]
        assert_eq!(human_size(1024 * 1024 * 1024 * 1024), "1 TiB");
        assert_eq!(
            FileTree::build(&files).to_string(),
            "├── a.txt (3 [3 B])\n└── dir\n    └── b.bin (1024 [1 KiB])\n"
        );
    }

    #[test]
    fn torrent_info_displays_single_announce_without_announce_list() {
        let encoded = b"d8:announce15:https://example4:infod6:lengthi3e4:name8:test.bin12:piece lengthi16384e6:pieces20:....................ee";
        let torrent = Torrent::from_bytes(encoded).expect("valid torrent");
        let lines = torrent_info(&torrent);

        let announce = lines
            .iter()
            .find(|line| line[0].text == "  Announce:")
            .expect("announce line");
        assert_eq!(announce[0].style, OutputStyle::Label);
        assert_eq!(announce[1].text, " https://example");
        assert_eq!(announce[1].style, OutputStyle::Plain);
    }
}
