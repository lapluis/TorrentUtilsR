mod common;

use std::fs;
use std::io::ErrorKind;
use std::sync::atomic::{AtomicUsize, Ordering};

use torrent_utils::{
    BencodeError, CreateOptions, ProgressKind, ProgressReporter, Torrent, TorrentMetadata, TrError,
    TrFile, TrInfo, VerificationOptions, WalkMode,
};

use common::TestDir;

fn create_options(piece_length: usize) -> CreateOptions {
    CreateOptions {
        piece_length,
        private: true,
        n_jobs: 2,
        walk_mode: WalkMode::Lexicographical,
        source: Some(String::from("library-test")),
    }
}

fn utf8_metadata() -> TorrentMetadata {
    TorrentMetadata {
        encoding: Some(String::from("UTF-8")),
        ..Default::default()
    }
}

#[test]
fn reads_utf8_alternatives_to_legacy_names_and_paths() {
    fn string(bytes: &[u8]) -> Vec<u8> {
        let mut encoded = format!("{}:", bytes.len()).into_bytes();
        encoded.extend_from_slice(bytes);
        encoded
    }

    // GBK legacy fields are deliberately invalid as UTF-8. No top-level
    // encoding declaration is needed when explicit UTF-8 fields are present.
    let mut encoded = b"d4:infod5:filesld6:lengthi0e4:pathl".to_vec();
    encoded.extend(string(b"\xd2\xf4\xc0\xd6.tak"));
    encoded.extend_from_slice(b"e10:path.utf-8l");
    encoded.extend(string("音楽.tak".as_bytes()));
    encoded.extend_from_slice(b"eee4:name");
    encoded.extend(string(b"\xd0\xc7\xbf\xd5"));
    encoded.extend_from_slice(b"10:name.utf-8");
    encoded.extend(string("星空".as_bytes()));
    encoded.extend_from_slice(b"12:piece lengthi16384e6:pieces0:ee");

    let torrent = Torrent::from_bytes(&encoded).expect("read legacy torrent with UTF-8 aliases");
    let info = torrent.info();
    assert_eq!(info.name(), "星空");
    assert_eq!(info.files().unwrap()[0].path(), &[String::from("音楽.tak")]);
    // Raw info dictionary bytes include legacy/extra keys, so the parsed info hash
    // must match the raw info slice rather than a re-encoded subset of fields.
    assert!(!torrent.hash().is_empty());
    assert_ne!(torrent.hash(), info.hash());
}

#[test]
fn creates_round_trips_and_verifies_a_single_file() {
    let test_dir = TestDir::new("round_trip");
    let target = test_dir.path().join("payload.bin");
    fs::write(&target, b"abcdefghij").expect("write test payload");

    let torrent = Torrent::create(&target, utf8_metadata(), &create_options(4), None)
        .expect("create torrent metadata");

    let encoded = torrent.to_bytes();
    let parsed = Torrent::from_bytes(&encoded).expect("parse serialized torrent");
    let report = parsed
        .info()
        .verify(&target, &VerificationOptions { n_jobs: 2 }, None)
        .expect("verify payload");

    assert_eq!(report.total_pieces, 3);
    assert_eq!(report.passed_pieces(), 3);
    assert_eq!(report.total_files, 1);
    assert_eq!(report.passed_files(), 1);
    assert!(report.is_ok());

    fs::write(&target, b"abcdxfghij").expect("corrupt test payload");
    let report = parsed
        .info()
        .verify(&target, &VerificationOptions { n_jobs: 1 }, None)
        .expect("verify corrupted payload");
    assert!(!report.is_ok());
    assert_eq!(report.failed_files.len(), 1);
    assert_eq!(report.failed_files[0].path, "payload.bin");
    assert!(!report.failed_files[0].missing_or_size_mismatch);
}

#[test]
fn empty_file_has_a_pieces_field_and_round_trips() {
    let test_dir = TestDir::new("empty_file");
    let target = test_dir.path().join("empty.bin");
    fs::write(&target, []).expect("write empty payload");

    let torrent = Torrent::create(&target, utf8_metadata(), &create_options(16 * 1024), None)
        .expect("create empty torrent");
    let encoded = torrent.to_bytes();

    assert!(
        encoded
            .windows(b"6:pieces0:".len())
            .any(|window| window == b"6:pieces0:")
    );

    let parsed = Torrent::from_bytes(&encoded).expect("parse empty torrent");
    let report = parsed
        .info()
        .verify(&target, &VerificationOptions::default(), None)
        .expect("verify empty payload");
    assert_eq!(report.total_pieces, 0);
    assert!(report.is_ok());
}

#[test]
fn verifies_multi_file_hash_and_metadata_failures() {
    let test_dir = TestDir::new("multi_file");
    let target = test_dir.path().join("payload");
    fs::create_dir(&target).expect("create payload directory");
    fs::create_dir(target.join("nested")).expect("create nested directory");
    fs::write(target.join("a.bin"), b"abcdefgh").expect("write first file");
    fs::write(target.join("nested").join("b.bin"), b"ijklmnop").expect("write second file");

    let torrent = Torrent::create(&target, utf8_metadata(), &create_options(4), None)
        .expect("create multi-file torrent");
    let info = torrent.info();
    let files = info.files().expect("multi-file torrent has files");
    assert_eq!(files[0].path(), ["a.bin"].map(String::from).as_slice());
    assert_eq!(
        files[1].path(),
        ["nested", "b.bin"].map(String::from).as_slice()
    );

    let report = info
        .verify(&target, &VerificationOptions { n_jobs: 2 }, None)
        .expect("verify intact directory");
    assert!(report.is_ok());

    fs::write(target.join("a.bin"), b"abcdxfgh").expect("corrupt first file");
    let report = info
        .verify(&target, &VerificationOptions::default(), None)
        .expect("verify hash mismatch");
    assert_eq!(report.failed_files.len(), 1);
    assert_eq!(report.failed_files[0].path, "a.bin");
    assert!(!report.failed_files[0].missing_or_size_mismatch);

    fs::write(target.join("a.bin"), b"abcdefgh").expect("restore first file");
    fs::remove_file(target.join("nested").join("b.bin")).expect("remove second file");
    let report = info
        .verify(&target, &VerificationOptions::default(), None)
        .expect("verify missing file");
    assert_eq!(report.failed_files.len(), 1);
    assert_eq!(report.failed_files[0].path, "nested/b.bin");
    assert!(report.failed_files[0].missing_or_size_mismatch);
}

#[test]
fn chunked_hashing_preserves_cross_file_piece_hashes() {
    let test_dir = TestDir::new("cross_file_pieces");
    let directory = test_dir.path().join("payload");
    let single_file = test_dir.path().join("payload.bin");
    let payload: Vec<u8> = (0..41).collect();

    fs::create_dir(&directory).expect("create payload directory");
    fs::write(directory.join("a.bin"), &payload[..13]).expect("write first file");
    fs::write(directory.join("b.bin"), &payload[13..]).expect("write second file");
    fs::write(&single_file, &payload).expect("write equivalent single file");

    let options = create_options(4);
    let multi_file_torrent = Torrent::create(&directory, utf8_metadata(), &options, None)
        .expect("create multi-file torrent");
    let single_file_torrent = Torrent::create(&single_file, utf8_metadata(), &options, None)
        .expect("create single-file torrent");

    assert_eq!(
        multi_file_torrent.info().pieces(),
        single_file_torrent.info().pieces()
    );
}

#[derive(Default)]
struct RecordingProgress {
    total: AtomicUsize,
    processed: AtomicUsize,
    failed: AtomicUsize,
    skipped: AtomicUsize,
    finished: AtomicUsize,
    abandoned: AtomicUsize,
}

impl ProgressReporter for RecordingProgress {
    fn begin(&self, total: usize) {
        self.total.store(total, Ordering::SeqCst);
    }

    fn advance(&self, delta: usize, kind: ProgressKind) {
        match kind {
            ProgressKind::Processed => self.processed.fetch_add(delta, Ordering::SeqCst),
            ProgressKind::Failed => self.failed.fetch_add(delta, Ordering::SeqCst),
            ProgressKind::Skipped => self.skipped.fetch_add(delta, Ordering::SeqCst),
        };
    }

    fn finish(&self) {
        self.finished.fetch_add(1, Ordering::SeqCst);
    }

    fn abandon(&self) {
        self.abandoned.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn reports_progress_for_every_piece() {
    let test_dir = TestDir::new("progress");
    let target = test_dir.path().join("payload.bin");
    fs::write(&target, b"abcdefghij").expect("write payload");
    let progress = RecordingProgress::default();

    let torrent = Torrent::create(
        &target,
        utf8_metadata(),
        &create_options(4),
        Some(&progress),
    )
    .expect("create torrent");

    assert_eq!(progress.total.load(Ordering::SeqCst), 3);
    assert_eq!(progress.processed.load(Ordering::SeqCst), 3);
    assert_eq!(progress.failed.load(Ordering::SeqCst), 0);
    assert_eq!(progress.skipped.load(Ordering::SeqCst), 0);
    assert_eq!(progress.finished.load(Ordering::SeqCst), 1);
    assert_eq!(progress.abandoned.load(Ordering::SeqCst), 0);

    // Corrupt the first piece while keeping file size identical -> 1 Failed, 2 Processed.
    fs::write(&target, b"Xbcdefghij").expect("corrupt payload");
    let verify_progress = RecordingProgress::default();
    let report = torrent
        .info()
        .verify(
            &target,
            &VerificationOptions { n_jobs: 2 },
            Some(&verify_progress),
        )
        .expect("verify corrupted file");

    assert_eq!(report.failed_pieces, vec![0]);
    assert_eq!(verify_progress.total.load(Ordering::SeqCst), 3);
    assert_eq!(verify_progress.processed.load(Ordering::SeqCst), 2);
    assert_eq!(verify_progress.failed.load(Ordering::SeqCst), 1);
    assert_eq!(verify_progress.skipped.load(Ordering::SeqCst), 0);
    assert_eq!(verify_progress.finished.load(Ordering::SeqCst), 1);
}

#[test]
fn rejects_invalid_options_and_inconsistent_piece_data() {
    let test_dir = TestDir::new("invalid_options");
    let target = test_dir.path().join("payload.bin");
    fs::write(&target, b"abc").expect("write payload");

    let error = Torrent::create(&target, utf8_metadata(), &create_options(0), None)
        .expect_err("zero piece length must fail");
    assert!(matches!(error, TrError::InvalidConfig(_)));

    let mut options = create_options(4);
    options.n_jobs = 0;
    let error =
        Torrent::create(&target, utf8_metadata(), &options, None).expect_err("zero jobs must fail");
    assert!(matches!(error, TrError::InvalidConfig(_)));

    let error = TrInfo::from_parts(
        None,
        Some(3),
        String::from("payload.bin"),
        2,
        Vec::new(),
        false,
        None,
    )
    .expect_err("piece count mismatch must fail");
    assert!(matches!(error, TrError::InvalidTorrent(_)));

    let error = TrInfo::from_parts(
        Some(vec![TrFile::new(1, vec![String::from("..")])]),
        None,
        String::from("payload"),
        1,
        vec![0; 20],
        false,
        None,
    )
    .expect_err("path traversal must fail");
    assert!(matches!(error, TrError::InvalidTorrent(_)));

    let error = TrInfo::from_parts(
        Some(Vec::new()),
        Some(0),
        String::from("payload"),
        1,
        Vec::new(),
        false,
        None,
    )
    .expect_err("files and length are mutually exclusive");
    assert!(matches!(error, TrError::InvalidTorrent(_)));

    let error = TrInfo::from_parts(
        Some(Vec::new()),
        None,
        String::from("payload"),
        1,
        Vec::new(),
        false,
        None,
    )
    .expect_err("files list must not be empty");
    assert!(matches!(error, TrError::InvalidTorrent(_)));
    assert!(
        error.to_string().contains("files list must not be empty"),
        "{error}"
    );

    let error = TrInfo::from_parts(None, Some(0), String::new(), 1, Vec::new(), false, None)
        .expect_err("empty name must fail");
    assert!(matches!(error, TrError::InvalidTorrent(_)));

    let error = TrInfo::from_parts(
        None,
        Some(0),
        String::from("payload"),
        0,
        Vec::new(),
        false,
        None,
    )
    .expect_err("zero piece length must fail");
    assert!(matches!(error, TrError::InvalidTorrent(_)));

    let error = TrInfo::from_parts(
        None,
        Some(0),
        String::from("payload"),
        1,
        vec![0; 19],
        false,
        None,
    )
    .expect_err("partial piece hash must fail");
    assert!(matches!(error, TrError::InvalidTorrent(_)));
}

#[test]
fn parser_rejects_malformed_data() {
    for malformed in [
        &b""[..],
        &b"le"[..],
        &b"d4:infoe"[..],
        &b"d4:infod6:lengthi1eee"[..],
        &b"d4:infod6:lengthi0e4:name2:..12:piece lengthi1e6:pieces0:ee"[..],
        &b"d4:infod5:filesld6:lengthi1e4:pathl2:..eee4:name4:test12:piece lengthi1e6:pieces20:....................ee"[..],
        &b"d4:infod6:lengthi0e4:name4:test12:piece lengthi1e6:pieces0:eeX"[..],
        &b"d4:infod5:filesld6:lengthi1e4:pathl5:ai1eee4:name4:test12:piece lengthi1e6:pieces20:....................ee"[..],
        &b"d4:infod5:filesli1ee4:name4:test12:piece lengthi1e6:pieces0:ee"[..],
        &b"18446744073709551615:x"[..],
    ] {
        assert!(Torrent::from_bytes(malformed).is_err());
    }
}

#[test]
fn parser_returns_structured_bencode_errors() {
    let error = Torrent::from_bytes(b"x").expect_err("invalid bencode");
    assert!(matches!(
        error,
        TrError::Bencode(BencodeError::UnexpectedToken(b'x'))
    ));

    for invalid_int in [
        &b"i-0e"[..],
        &b"i01e"[..],
        &b"i-01e"[..],
        &b"i+1e"[..],
        &b"ie"[..],
    ] {
        let error = Torrent::from_bytes(invalid_int).expect_err("invalid integer");
        assert!(
            matches!(error, TrError::Bencode(BencodeError::InvalidInteger)),
            "unexpected error for {invalid_int:?}: {error}"
        );
    }

    let error = Torrent::from_bytes(b"01:a").expect_err("leading zero string length");
    assert!(matches!(
        error,
        TrError::Bencode(BencodeError::InvalidStringLength)
    ));

    let mut deeply_nested = vec![b'l'; 200];
    deeply_nested.extend(vec![b'e'; 200]);
    let error = Torrent::from_bytes(&deeply_nested).expect_err("deep nesting must fail");
    assert!(matches!(
        error,
        TrError::Bencode(BencodeError::MaxDepthExceeded)
    ));
}

#[test]
fn file_writes_respect_overwrite_policy() {
    let test_dir = TestDir::new("overwrite");
    let target = test_dir.path().join("payload.bin");
    let torrent_path = test_dir.path().join("payload.torrent");
    fs::write(&target, b"abc").expect("write payload");
    let torrent = Torrent::create(&target, utf8_metadata(), &create_options(4), None)
        .expect("create torrent");

    torrent
        .write_to_file(&torrent_path, false)
        .expect("initial write succeeds");
    let error = torrent
        .write_to_file(&torrent_path, false)
        .expect_err("second write is rejected");
    let message = error.to_string();
    assert!(matches!(error, TrError::IO(error) if error.kind() == ErrorKind::AlreadyExists));
    // Overwrite guidance such as "-f" belongs to the CLI, not the library.
    assert!(message.contains("output file already exists"), "{message}");
    assert!(!message.contains("-f"), "{message}");
    torrent
        .write_to_file(&torrent_path, true)
        .expect("forced write succeeds");
}

#[test]
fn verifies_zero_byte_files_in_single_and_multi_file_torrents() {
    let test_dir = TestDir::new("zero_byte_verify");

    // Single-file 0-byte torrent
    let empty_single = test_dir.path().join("empty.bin");
    fs::write(&empty_single, []).expect("write empty file");
    let single_torrent = Torrent::create(
        &empty_single,
        utf8_metadata(),
        &create_options(16 * 1024),
        None,
    )
    .expect("create single empty torrent");
    let single_info = single_torrent.info();

    // Modified to non-empty should fail
    fs::write(&empty_single, b"not empty").expect("make empty file non-empty");
    let report = single_info
        .verify(&empty_single, &VerificationOptions::default(), None)
        .expect("verify modified empty file");
    assert!(!report.is_ok());
    assert_eq!(report.failed_files.len(), 1);
    assert!(report.failed_files[0].missing_or_size_mismatch);

    // Deleted file should fail
    fs::remove_file(&empty_single).expect("remove empty file");
    let report = single_info
        .verify(&empty_single, &VerificationOptions::default(), None)
        .expect("verify missing empty file");
    assert!(!report.is_ok());
    assert_eq!(report.failed_files.len(), 1);
    assert!(report.failed_files[0].missing_or_size_mismatch);

    // Replaced with directory should fail
    fs::create_dir(&empty_single).expect("create dir at file path");
    let report = single_info
        .verify(&empty_single, &VerificationOptions::default(), None)
        .expect("verify dir instead of file");
    assert!(!report.is_ok());
    assert_eq!(report.failed_files.len(), 1);
    assert!(report.failed_files[0].missing_or_size_mismatch);

    // Multi-file torrent with a 0-byte file alongside a non-empty file
    let multi_dir = test_dir.path().join("multi");
    fs::create_dir(&multi_dir).expect("create multi dir");
    fs::write(multi_dir.join("data.bin"), b"abcdefgh").expect("write data file");
    fs::write(multi_dir.join("empty.txt"), []).expect("write empty file");

    let multi_torrent = Torrent::create(&multi_dir, utf8_metadata(), &create_options(4), None)
        .expect("create multi torrent");
    let multi_info = multi_torrent.info();
    assert!(
        multi_info
            .verify(&multi_dir, &VerificationOptions::default(), None)
            .expect("verify intact multi dir")
            .is_ok()
    );

    // Deleting the 0-byte file must be detected
    fs::remove_file(multi_dir.join("empty.txt")).expect("remove empty file");
    let report = multi_info
        .verify(&multi_dir, &VerificationOptions::default(), None)
        .expect("verify multi dir with missing empty file");
    assert!(!report.is_ok());
    assert_eq!(report.failed_files.len(), 1);
    assert_eq!(report.failed_files[0].path, "empty.txt");
    assert!(report.failed_files[0].missing_or_size_mismatch);

    // Making the 0-byte file non-empty must also be detected
    fs::write(multi_dir.join("empty.txt"), b"x").expect("write bytes to empty file");
    let report = multi_info
        .verify(&multi_dir, &VerificationOptions::default(), None)
        .expect("verify multi dir with non-empty zero-byte file");
    assert!(!report.is_ok());
    assert_eq!(report.failed_files.len(), 1);
    assert_eq!(report.failed_files[0].path, "empty.txt");
    assert!(report.failed_files[0].missing_or_size_mismatch);
}

#[test]
fn omits_top_level_hash_and_computes_info_hash_from_info_bytes() {
    let test_dir = TestDir::new("info_hash_only");
    let target = test_dir.path().join("payload.bin");
    fs::write(&target, b"abcdefghij").expect("write payload");

    let torrent = Torrent::create(&target, utf8_metadata(), &create_options(4), None)
        .expect("create torrent");
    let encoded = torrent.to_bytes();
    assert!(
        !encoded
            .windows(b"4:hash".len())
            .any(|window| window == b"4:hash")
    );

    let fake_top_level_hash =
        b"d4:hash40:00000000000000000000000000000000000000004:infod6:lengthi3e4:name8:test.bin12:piece lengthi16384e6:pieces20:....................ee";
    let parsed = Torrent::from_bytes(fake_top_level_hash).expect("parse torrent with bogus hash");
    assert_eq!(parsed.hash(), parsed.info().hash());
    assert_ne!(parsed.hash(), "0000000000000000000000000000000000000000");
}

#[cfg(windows)]
#[test]
fn creates_writes_reads_and_verifies_windows_long_paths() {
    let test_dir = TestDir::new("win_long_path");
    let long_segment = "segment_0123456789_abcdefghijklmnopqrstuvwxyz_0123456789";

    // Build a root directory under TestDir whose nested files and sibling .torrent
    // both exceed Windows legacy MAX_PATH (260 chars).
    let long_parent = test_dir
        .path()
        .join(long_segment)
        .join(long_segment)
        .join(long_segment);
    let target_dir = long_parent.join("release_root");
    let deep_dir = target_dir.join(long_segment).join(long_segment);
    let deep_file = deep_dir.join("payload_long_path_test.bin");
    let torrent_path = long_parent.join(format!("{long_segment}.torrent"));

    assert!(deep_file.as_os_str().len() > 300);
    assert!(torrent_path.as_os_str().len() > 260);

    // Use verbatim paths only for test fixture setup (the test runner itself has no manifest).
    fs::create_dir_all(common::verbatim_path(&deep_dir)).expect("create deep directory");
    fs::write(common::verbatim_path(&deep_file), vec![0xab; 10_000]).expect("write deep payload");

    // Pass plain (non-verbatim) long paths to TorrentUtilsR library APIs.
    let torrent = Torrent::create(&target_dir, utf8_metadata(), &create_options(4096), None)
        .expect("create torrent from long path");
    assert_eq!(torrent.info().name(), "release_root");
    let files = torrent.info().files().expect("multi-file torrent");
    assert_eq!(files.len(), 1);
    assert_eq!(
        files[0].path(),
        &[
            long_segment.to_string(),
            long_segment.to_string(),
            String::from("payload_long_path_test.bin"),
        ]
    );

    torrent
        .write_to_file(&torrent_path, false)
        .expect("write torrent to long path");
    let parsed = Torrent::read_torrent(&torrent_path).expect("read torrent from long path");
    let report = parsed
        .info()
        .verify(&target_dir, &VerificationOptions { n_jobs: 2 }, None)
        .expect("verify torrent at long path");
    assert!(report.is_ok());
    assert_eq!(report.total_files, 1);
    assert_eq!(report.passed_files(), 1);
}
