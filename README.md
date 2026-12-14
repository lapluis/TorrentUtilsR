# TorrentUtilsR

A fast and reliable command-line utility for creating, reading, and verifying BitTorrent files, written in Rust.

## Features

- **Create torrents** from files or directories
- **Read torrent files** and display comprehensive information
- **Verify torrents** against existing files with detailed reporting
- **Terminal progress integration** via OSC 9;4 (Windows Terminal tab/taskbar, ConEmu, WezTerm, Ghostty)
- **Configurable** with a plain-text `TorrentUtilsR.conf` file

## Installation

### From Source

```bash
git clone https://github.com/lapluis/TorrentUtilsR.git
cd TorrentUtilsR
cargo build --release
```

## Usage

### Creating Torrents

Create a torrent from a file or directory:

```bash
# Create torrent from a file
TorrentUtilsR path/to/file.txt

# Create torrent from a directory
TorrentUtilsR path/to/directory

# Specify output location
TorrentUtilsR path/to/data -o my-torrent.torrent

# Create private torrent with custom piece size
TorrentUtilsR path/to/data -p -l 18
```

### Reading Torrent Information

Display detailed information about a torrent file:

```bash
TorrentUtilsR example.torrent

# Print torrent information with file tree structure
TorrentUtilsR example.torrent --print-tree
```

### Verifying Torrents

Verify that files match their torrent:

```bash
# Verify torrent against files (order doesn't matter)
TorrentUtilsR example.torrent path/to/data
TorrentUtilsR path/to/data example.torrent
```

#### Exit Codes

- **`0`**: Command succeeded (for verify mode, all pieces and files passed)
- **`1`**: Argument, configuration, I/O, or torrent parsing error
- **`2`**: Verification completed, but one or more files or pieces failed

### Command Line Options

```
Usage: TorrentUtilsR [<input...>] [-g <config>] [-o <output>] [-l <piece-size>] [-a <announce...>] [-p] [-c <comment>] [-d] [-s <source>] [-w <walk-mode>] [-f] [-j <n-jobs>] [-q] [-t] [-e]

A utility for working with torrent files.

Positional Arguments:
  input             torrent/target path or both

Options:
  -g, --config      config file (default TorrentUtilsR.conf beside the executable)
  -o, --output      output path or torrent name (only for create mode)
  -l, --piece-size  piece size (1 << n, 14..=27), overrides config [default: 24]
  -a, --announce    announce URLs, multiple allowed, overrides config ("" to
                    clear)
  -p, --private     private torrent, overrides config
  -c, --comment     comment
  -d, --no-date     no creation date
  -s, --source      torrent source
  -w, --walk-mode   walk mode (0..=7) [default: 0]
  -f, --force       force overwrite
  -j, --n-jobs      number of threads to use for create and verify modes [default: 1]
  -q, --quiet       hide progress bar and other non-error output
  -t, --print-tree  print torrent file tree, only for info mode
  -e, --wait-exit   wait for Enter key before exiting
  -h, --help        display usage information
  -v, --version     print version info and exit
```

#### Walk Modes

Use `-w` or `--walk-mode` to override `walk_mode` when creating a torrent from a directory. File order affects the info hash.

| Mode | Rust `WalkMode` | File order |
| --- | --- | --- |
| 0 | `Default` | Unsorted depth-first filesystem traversal |
| 1 | `Lexicographical` | Case-sensitive UTF-8 order by path segment (libtorrent v2/Hybrid payload order) |
| 2 | `CaseInsensitiveLexicographical` | Case-insensitive lexicographical order by path segment (Windows TorrentUtils / `tu.exe`) |
| 3 | `Natural` | Case-insensitive natural order with files and subdirectories interleaved |
| 4 | `FilesFirstNatural` | Natural order with files before subdirectories (qBittorrent v1) |
| 5 | `FilesFirstExtensionNatural` | Files first, grouped alphabetically by extension |
| 6 | `FilesFirstExtensionSizeDescNatural` | Files first, grouped by extension in descending order of total group size |
| 7 | `FileSizeDesc` | All files by size, largest first |

Modes 5 and 6 group files within each directory, ignore extension case and sort filenames naturally within each group. Mode 6 breaks size ties alphabetically by extension.

**Upgrading from v0.3.5** — Keep modes `0` and `1`. To preserve file order, change `2` to `3`, `3` to `4`, and `4` to `7`.

## Configuration

Copy [TorrentUtilsR.conf.example](TorrentUtilsR.conf.example) to `TorrentUtilsR.conf` next to the executable. The default filename stays the same even if you rename the executable. For `cargo run`, the directory is usually `target/debug`. Use `-g path/to/custom.conf` or `--config path/to/custom.conf` to select a different file. A missing file or an empty one uses the built-in defaults.

### Example Configuration

```ini
# TorrentUtilsR.conf
wait_exit = true
confirm_overwrite = false
n_jobs = 4
walk_mode = 0
private = false
# 22 means 4 MiB per piece.
piece_size = 22
source = ExampleSource

tracker = http://nyaa.tracker.wf:7777/announce
tracker = udp://tracker.torrent.eu.org:451/announce
tracker = udp://open.stealth.si:80/announce
tracker = udp://tracker.opentrackr.org:1337/announce
```

Save the file as UTF-8 with or without a BOM. LF and CRLF are supported. Use one `key = value` per line. Blank lines and lines beginning with `#` or `;` after whitespace are ignored.

Only the first `=` separates a key from its value. Surrounding whitespace is trimmed. Quotes, backslashes, `#`, `;` and additional `=` characters in strings are literal. Use `true` or `false` for booleans. Keys are case-sensitive. Unknown keys, invalid values and duplicate keys other than `tracker` cause an error.

### Configuration Options

- **`wait_exit`**: Boolean, wait for Enter key before exiting
- **`confirm_overwrite`**: Boolean, ask before overwriting an existing torrent file (default: false). Enter `y` or `yes` to overwrite; any other response cancels creation. When disabled, an existing output file causes an error before torrent creation starts. `--force` bypasses the check
- **`n_jobs`**: Integer, number of threads to use for create and verify modes (default: 1). The `-j, --n-jobs` command-line option overrides this value; the effective count is clamped to between 1 and the system's available parallelism
- **`walk_mode`**: Integer (0-7), default file walking mode for directories
- **`private`**: Boolean, creates private torrents by default
- **`piece_size`**: Integer, piece size exponent (14-27), piece length will be 2^piece_size bytes
- Each **`tracker`** line adds one nonempty URL in its own tier. The first URL is the primary announce URL. `-a` replaces the list and `-a ""` clears it.
- **`source`** sets the torrent source. Leave it empty or omit it to skip the field. `-s` overrides the setting.

## Examples

### Basic Torrent Creation

```bash
# Create a torrent for a movie file
TorrentUtilsR "My Movie.mkv"

# This creates "My Movie.mkv.torrent" with default settings
```

### Advanced Torrent Creation

```bash
# Create private torrent with custom settings
TorrentUtilsR "My Series/" \
  --output "My-Series-Complete.torrent" \
  --private \
  --piece-size 22 \
  --comment "Complete series collection" \
  --announce "http://private-tracker.example.com/announce"

# Create torrent and set torrent source metadata
TorrentUtilsR "My Series/" \
  --output "My-Series-Complete-with-source.torrent" \
  --private \
  --piece-size 22 \
  --comment "Complete series collection" \
  --source "ExampleSource" \
  --announce "http://private-tracker.example.com/announce"

# Create torrent with lexicographical file ordering
TorrentUtilsR "My Directory/" \
  --walk-mode 1 \
  --output "sorted-torrent.torrent"

# Create torrent with Windows TorrentUtils (tu.exe)-compatible file ordering
TorrentUtilsR "My Directory/" \
  --walk-mode 2 \
  --output "tu-compatible.torrent"

# Create torrent with qBittorrent-compatible file ordering
TorrentUtilsR "My Directory/" \
  --walk-mode 4 \
  --output "qbittorrent-compatible.torrent"
```

### Verification Example

```bash
# Verify downloaded files against torrent
TorrentUtilsR ubuntu-22.04.torrent ~/Downloads/ubuntu-22.04/

# Output shows verification results:
# Verification Result:
# Pieces:     1234 total =     1234 passed +        0 failed
# Files:        15 total =       15 passed +        0 failed
# All files are OK.
```

## Testing

The test suite contains two complementary layers:

- `tests/library_api.rs` tests the reusable library API, including creation, serialization,
  parsing, progress reporting, single-file and multi-file verification, malformed input, empty
  files, overwrite behavior, and deterministic formatting.
- `tests/cli_compat.rs` is a black-box compatibility suite covering CLI help and version output,
  configuration, metadata, file trees, create/info/verify workflows, overwrite handling, invalid
  arguments, empty files, and malformed piece data.

Run the same checks used by CI with:

```bash
cargo fmt --all -- --check
cargo test --locked --all-targets
cargo test --locked --no-default-features --lib --test library_api
cargo clippy --locked --all-targets --all-features -- -D warnings
```

The CLI compatibility suite normally uses the binary built by Cargo. To test another build or
branch, set `TORRENTUTILSR_TEST_BIN` to that executable before running
`cargo test --test cli_compat`.

## Library API

The project also exposes a `torrent_utils` library target. The library handles torrent creation,
parsing, serialization, and verification, while terminal interaction remains in the CLI.

```rust
use torrent_utils::{CreateOptions, Torrent, TorrentMetadata, WalkMode};

let options = CreateOptions {
    piece_length: 1 << 20,
    private: false,
    n_jobs: 4,
    walk_mode: WalkMode::Lexicographical,
    source: None,
};

let metadata = TorrentMetadata {
    encoding: Some("UTF-8".into()),
    ..Default::default()
};
let torrent = Torrent::create("path/to/data", metadata, &options, None)?;
torrent.write_to_file("data.torrent", false)?;
# Ok::<(), torrent_utils::TrError>(())
```

Pass an implementation of `ProgressReporter` instead of `None` when an application wants progress
updates. Reporters implement `begin`, `advance`, `finish`, and `abandon`; the library calls
`abandon` automatically when hashing or verification fails. Verification returns a
`VerificationReport`; rendering that report is the caller's responsibility. Library-only consumers
can disable CLI dependencies with `default-features = false`.

## Thanks to

[airium/TorrentUtils](https://github.com/airium/TorrentUtils)
