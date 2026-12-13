//! Core BitTorrent creation, parsing, serialization, and verification APIs.

mod codec;
mod error;
mod fs_path;
mod hash;
mod piece;
mod progress;
mod torrent;
mod tr_file;
mod tr_info;
mod verify;
mod walk;

pub use error::{BencodeError, TrError, TrResult};
#[cfg(feature = "cli")]
#[doc(hidden)]
pub use fs_path::os_path;
pub use progress::{ProgressKind, ProgressReporter};
pub use torrent::{Torrent, TorrentMetadata};
pub use tr_file::TrFile;
pub use tr_info::{CreateOptions, TrInfo};
pub use verify::{FailedFile, VerificationOptions, VerificationReport};
pub use walk::WalkMode;
