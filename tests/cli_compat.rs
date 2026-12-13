#![cfg(feature = "cli")]

mod common;

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use common::TestDir;

fn binary_path() -> OsString {
    std::env::var_os("TORRENTUTILSR_TEST_BIN")
        .or_else(|| option_env!("CARGO_BIN_EXE_TorrentUtilsR").map(OsString::from))
        .expect("set TORRENTUTILSR_TEST_BIN or run this test through Cargo")
}

fn run(args: &[String]) -> Output {
    run_with_env(args, &[])
}

fn run_with_env(args: &[String], env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(binary_path());
    command.args(args);
    for (key, value) in env {
        command.env(key, value);
    }
    command.output().expect("run TorrentUtilsR")
}

fn run_in_dir(args: &[String], cwd: &Path) -> Output {
    Command::new(binary_path())
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("run TorrentUtilsR")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

fn path_string(path: &Path) -> String {
    path.display().to_string()
}

#[test]
fn version_and_help_are_available() {
    let version = run(&[String::from("-v")]);
    assert!(version.status.success(), "{}", text(&version.stderr));
    let expected_version = format!("TorrentUtilsR {}", env!("CARGO_PKG_VERSION"));
    assert!(text(&version.stdout).starts_with(&expected_version));

    let help = run(&[String::from("-h")]);
    assert!(help.status.success(), "{}", text(&help.stderr));
    let stdout = text(&help.stdout);
    assert!(stdout.contains("A utility for working with torrent files."));
    assert!(stdout.contains("--print-tree"));
    assert!(stdout.contains("--version"));
    assert!(stdout.contains("TorrentUtilsR.conf"));
}

#[test]
fn misspelled_option_suggests_the_closest_flag() {
    let output = run(&[String::from("--privat")]);
    assert_eq!(output.status.code(), Some(1));
    let stderr = text(&output.stderr);
    assert!(stderr.contains("--private"), "{stderr}");
}

#[test]
fn single_file_create_info_tree_and_verify_lifecycle() {
    let test_dir = TestDir::new("lifecycle");
    let payload = test_dir.path().join("payload.bin");
    let torrent = test_dir.path().join("payload.torrent");
    fs::write(&payload, vec![0x5a; 20_000]).expect("write payload");

    let create = run(&[
        path_string(&payload),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-o"),
        path_string(&torrent),
        String::from("-l"),
        String::from("14"),
        String::from("-q"),
        String::from("-d"),
        String::from("-p"),
        String::from("-s"),
        String::from("compat-suite"),
        String::from("-c"),
        String::from("test comment"),
        String::from("-a"),
        String::from("https://tracker.example/announce"),
    ]);
    assert!(create.status.success(), "{}", text(&create.stderr));
    assert!(torrent.is_file());

    let info = run(&[
        path_string(&torrent),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-q"),
    ]);
    assert!(info.status.success(), "{}", text(&info.stderr));
    let stdout = text(&info.stdout);
    assert!(stdout.contains("Name: payload.bin"));
    assert!(stdout.contains("Tier 0: https://tracker.example/announce"));
    assert!(stdout.contains("Comment: test comment"));
    assert!(stdout.contains("Private: true"));
    assert!(stdout.contains("Source: compat-suite"));
    assert!(stdout.contains("Pieces: 2"));
    assert!(!stdout.contains("Creation date:"));

    let tree = run(&[
        path_string(&torrent),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-q"),
        String::from("-t"),
    ]);
    assert!(tree.status.success(), "{}", text(&tree.stderr));
    assert!(text(&tree.stdout).contains("[Single file, 20000 (19.53 KiB)]"));

    let verify = run(&[
        path_string(&torrent),
        path_string(&payload),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-q"),
    ]);
    assert!(verify.status.success(), "{}", text(&verify.stderr));
    assert_eq!(
        text(&verify.stdout),
        concat!(
            "Verification Result:\n",
            "Pieces:        2 total =        2 passed +        0 failed\n",
            "Files:         1 total =        1 passed +        0 failed\n",
            "\n",
            "✓ All files are OK.\n",
        )
    );
    assert!(verify.stderr.is_empty());

    fs::write(&payload, vec![0x33; 20_000]).expect("corrupt payload");
    let verify = run(&[
        path_string(&payload),
        path_string(&torrent),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-q"),
    ]);
    assert_eq!(verify.status.code(), Some(2), "{}", text(&verify.stderr));
    assert_eq!(
        text(&verify.stdout),
        concat!(
            "Verification Result:\n",
            "Pieces:        2 total =        0 passed +        2 failed\n",
            "Files:         1 total =        0 passed +        1 failed\n",
            "\n",
            "⚠ Some files failed verification:\n",
            "- payload.bin (20000 [19.53 KiB])\n",
        )
    );
    assert!(verify.stderr.is_empty());
}

#[test]
fn piped_output_does_not_emit_terminal_progress() {
    let test_dir = TestDir::new("terminal_progress_pipe");
    let payload = test_dir.path().join("payload.bin");
    let torrent = test_dir.path().join("payload.torrent");
    fs::write(&payload, vec![0x5a; 20_000]).expect("write payload");

    let create = run_with_env(
        &[
            path_string(&payload),
            String::from("-g"),
            test_dir.missing_config(),
            String::from("-o"),
            path_string(&torrent),
            String::from("-l"),
            String::from("14"),
            String::from("-d"),
        ],
        &[("WT_SESSION", "test-session")],
    );
    assert!(create.status.success(), "{}", text(&create.stderr));

    let stderr = text(&create.stderr);
    assert!(stderr.contains("Processed 2 pieces in "), "{stderr}");
    assert!(!stderr.contains("✓ ["), "{stderr}");
    assert!(!stderr.contains('\x1b'), "{stderr}");

    let stdout = text(&create.stdout);
    assert!(!stdout.contains("Processed 2 pieces in "), "{stdout}");
    assert!(!stdout.contains('\x1b'), "{stdout}");
}

#[test]
fn relative_output_with_forward_slashes_uses_working_directory() {
    let test_dir = TestDir::new("relative_output");
    let data_dir = test_dir.path().join("data");
    let out_dir = test_dir.path().join("out");
    fs::create_dir(&data_dir).expect("create data directory");
    fs::create_dir(&out_dir).expect("create output directory");
    fs::write(data_dir.join("payload.bin"), b"payload").expect("write payload");

    let create = run_in_dir(
        &[
            String::from("data/payload.bin"),
            String::from("-g"),
            test_dir.missing_config(),
            String::from("-o"),
            String::from("out/payload.torrent"),
            String::from("-l"),
            String::from("14"),
            String::from("-d"),
            String::from("-q"),
        ],
        test_dir.path(),
    );
    assert!(create.status.success(), "{}", text(&create.stderr));
    assert!(out_dir.join("payload.torrent").is_file());
    assert!(!data_dir.join("out").exists());
}

#[test]
fn directory_tree_and_config_file_are_supported() {
    let test_dir = TestDir::new("directory");
    let payload = test_dir.path().join("payload");
    let nested = payload.join("nested");
    let torrent = test_dir.path().join("directory.torrent");
    let config = test_dir.path().join("TorrentUtilsR.conf");
    fs::create_dir(&payload).expect("create payload directory");
    fs::create_dir(&nested).expect("create nested directory");
    fs::write(payload.join("a.txt"), b"a").expect("write first file");
    fs::write(nested.join("b.txt"), b"bb").expect("write second file");
    fs::write(
        &config,
        concat!(
            "piece_size = 14\n",
            "private = true\n",
            "source = config-source\n",
            "tracker = https://config.example/announce?x=1&y=2\n",
            "tracker = udp://second.example:123/announce\n",
            "walk_mode = 1\n",
        ),
    )
    .expect("write config");

    let create = run(&[
        path_string(&payload),
        String::from("-g"),
        path_string(&config),
        String::from("-o"),
        path_string(&torrent),
        String::from("-q"),
        String::from("-d"),
    ]);
    assert!(create.status.success(), "{}", text(&create.stderr));

    let info = run(&[
        path_string(&torrent),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-q"),
    ]);
    assert!(info.status.success(), "{}", text(&info.stderr));
    let stdout = text(&info.stdout);
    assert!(stdout.contains("Private: true"));
    assert!(stdout.contains("Source: config-source"));
    assert!(stdout.contains("Tier 0: https://config.example/announce?x=1&y=2"));
    assert!(stdout.contains("Tier 1: udp://second.example:123/announce"));
    assert!(stdout.contains("Files:  2"));

    let tree = run(&[
        path_string(&torrent),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-q"),
        String::from("-t"),
    ]);
    assert!(tree.status.success(), "{}", text(&tree.stderr));
    let stdout = text(&tree.stdout);
    assert!(stdout.contains("├── a.txt"));
    assert!(stdout.contains("└── nested"));
    assert!(stdout.contains("    └── b.txt"));
}

#[test]
fn cli_overrides_config_before_create_validation() {
    let test_dir = TestDir::new("config_override");
    let payload = test_dir.path().join("payload.bin");
    let config = test_dir.path().join("custom.conf");
    fs::write(&payload, b"data").unwrap();
    fs::write(
        &config,
        concat!(
            "piece_size = 13\nwalk_mode = 8\nn_jobs = 0\nsource = old\n",
            "tracker = https://config.example/announce\n",
        ),
    )
    .unwrap();
    for (index, announce) in ["https://cli.example/announce", ""].into_iter().enumerate() {
        let torrent = test_dir.path().join(format!("out{index}.torrent"));
        let create = Command::new(binary_path())
            .arg(&payload)
            .arg("--config")
            .arg(&config)
            .arg("-o")
            .arg(&torrent)
            .args(["-q", "-l", "14", "-w", "0", "-s", "new", "-a", announce])
            .output()
            .unwrap();
        assert!(create.status.success(), "{}", text(&create.stderr));
        assert!(create.stdout.is_empty());
        let parsed = torrent_utils::Torrent::read_torrent(&torrent).unwrap();
        assert_eq!(parsed.info().piece_length(), 1 << 14);
        assert_eq!(parsed.info().source(), Some("new"));
        if announce.is_empty() {
            assert!(parsed.announce().is_none());
            assert!(parsed.announce_list().is_none());
        } else {
            assert_eq!(parsed.announce(), Some(announce));
            assert_eq!(parsed.announce_list().unwrap().len(), 1);
        }
    }
}

#[test]
fn legacy_toml_is_silently_ignored() {
    let test_dir = TestDir::new("legacy_config");
    let exe = test_dir
        .path()
        .join(format!("renamed{}", std::env::consts::EXE_SUFFIX));
    fs::copy(binary_path(), &exe).unwrap();
    let payload = test_dir.path().join("payload.bin");
    let torrent = test_dir.path().join("out.torrent");
    let legacy = test_dir.path().join("config.toml");
    fs::write(&payload, b"test").unwrap();
    fs::write(&legacy, "private = true\n").unwrap();
    let create = |args: &[&str]| {
        Command::new(&exe)
            .arg(&payload)
            .arg("-f")
            .arg("-o")
            .arg(&torrent)
            .args(args)
            .output()
            .unwrap()
    };
    for args in [&[][..], &["-g", legacy.to_str().unwrap()]] {
        let created = create(args);
        assert!(created.status.success(), "{}", text(&created.stderr));
        assert!(!text(&created.stdout).contains("Config loaded."));
        assert!(!text(&created.stderr).contains("config.toml"));
        let parsed = torrent_utils::Torrent::read_torrent(&torrent).unwrap();
        assert!(!parsed.info().is_private());
    }
    fs::write(
        test_dir.path().join("TorrentUtilsR.conf"),
        "source = current\n",
    )
    .unwrap();
    let created = create(&[]);
    assert!(created.status.success(), "{}", text(&created.stderr));
    assert!(text(&created.stdout).contains("Config loaded."));
    let parsed = torrent_utils::Torrent::read_torrent(torrent).unwrap();
    assert_eq!(parsed.info().source(), Some("current"));
    assert!(!parsed.info().is_private());
    assert_eq!(fs::read_to_string(legacy).unwrap(), "private = true\n");
}

#[test]
fn overwrite_requires_force() {
    let test_dir = TestDir::new("overwrite");
    let payload = test_dir.path().join("payload.bin");
    let torrent = test_dir.path().join("payload.torrent");
    fs::write(&payload, b"first").expect("write payload");
    let base_args = vec![
        path_string(&payload),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-o"),
        path_string(&torrent),
        String::from("-q"),
        String::from("-d"),
    ];

    let first = run(&base_args);
    assert!(first.status.success(), "{}", text(&first.stderr));
    let original = fs::read(&torrent).expect("read original torrent");

    fs::write(&payload, b"second payload").expect("change payload");
    let refused = run(&base_args);
    assert_eq!(refused.status.code(), Some(1));
    let stderr = text(&refused.stderr);
    assert!(
        stderr.contains("File already exists, use -f to overwrite"),
        "{stderr}"
    );
    assert_eq!(
        fs::read(&torrent).expect("read unchanged torrent"),
        original
    );

    let mut forced_args = base_args;
    forced_args.push(String::from("-f"));
    let forced = run(&forced_args);
    assert!(forced.status.success(), "{}", text(&forced.stderr));
    assert_ne!(fs::read(&torrent).expect("read replaced torrent"), original);
}

#[test]
fn invalid_arguments_return_actionable_errors() {
    let no_input = run(&[]);
    assert_eq!(no_input.status.code(), Some(1));
    assert!(text(&no_input.stderr).contains("Please provide one target"));

    let test_dir = TestDir::new("invalid_args");
    let payload = test_dir.path().join("payload.bin");
    fs::write(&payload, b"data").expect("write payload");
    let invalid_piece = run(&[
        path_string(&payload),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-l"),
        String::from("13"),
        String::from("-q"),
    ]);
    assert_eq!(invalid_piece.status.code(), Some(1));
    assert!(text(&invalid_piece.stderr).contains("Piece size must be between 14 and 27"));

    let two_plain_inputs = run(&[
        path_string(&payload),
        path_string(&payload),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-q"),
    ]);
    assert_eq!(two_plain_inputs.status.code(), Some(1));
    assert!(text(&two_plain_inputs.stderr).contains("provide a .torrent file"));
}

#[test]
fn empty_file_torrent_can_be_read_and_verified() {
    let test_dir = TestDir::new("empty_file");
    let payload = test_dir.path().join("empty.bin");
    let torrent = test_dir.path().join("empty.torrent");
    fs::write(&payload, []).expect("write empty payload");

    let create = run(&[
        path_string(&payload),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-o"),
        path_string(&torrent),
        String::from("-q"),
        String::from("-d"),
    ]);
    assert!(create.status.success(), "{}", text(&create.stderr));

    let info = run(&[
        path_string(&torrent),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-q"),
    ]);
    assert!(info.status.success(), "{}", text(&info.stderr));
    assert!(text(&info.stdout).contains("Pieces: 0"));

    let verify = run(&[
        path_string(&torrent),
        path_string(&payload),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-q"),
    ]);
    assert!(verify.status.success(), "{}", text(&verify.stderr));
    assert_eq!(
        text(&verify.stdout),
        concat!(
            "Verification Result:\n",
            "Pieces:        0 total =        0 passed +        0 failed\n",
            "Files:         1 total =        1 passed +        0 failed\n",
            "\n",
            "✓ All files are OK.\n",
        )
    );
    assert!(verify.stderr.is_empty());
}

#[test]
fn inconsistent_piece_count_is_reported_without_panicking() {
    let test_dir = TestDir::new("piece_count");
    let payload = test_dir.path().join("payload.bin");
    let torrent = test_dir.path().join("malformed.torrent");
    fs::write(&payload, b"abc").expect("write payload");
    fs::write(
        &torrent,
        b"d4:infod6:lengthi3e4:name11:payload.bin12:piece lengthi2e6:pieces0:ee",
    )
    .expect("write malformed torrent");

    let verify = run(&[
        path_string(&torrent),
        path_string(&payload),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-q"),
    ]);
    assert_eq!(verify.status.code(), Some(1), "{}", text(&verify.stderr));
    let stderr = text(&verify.stderr);
    assert!(stderr.contains("piece count mismatch"), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
}

#[test]
fn trailing_slash_directory_creates_sibling_torrent() {
    let test_dir = TestDir::new("trailing_slash");
    let payload = test_dir.path().join("series");
    fs::create_dir(&payload).expect("create payload dir");
    fs::write(payload.join("ep1.bin"), b"episode1").expect("write file");

    let input_with_slash = format!("{}/", path_string(&payload));
    let create = run(&[
        input_with_slash,
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-l"),
        String::from("14"),
        String::from("-d"),
        String::from("-q"),
    ]);
    assert!(create.status.success(), "{}", text(&create.stderr));
    assert!(test_dir.path().join("series.torrent").is_file());
    assert!(!payload.join(".torrent").exists());
}

#[test]
fn malformed_config_file_returns_error() {
    let test_dir = TestDir::new("malformed_config");
    let payload = test_dir.path().join("payload.bin");
    let config = test_dir.path().join("bad.conf");
    fs::write(&payload, b"data").expect("write payload");
    fs::write(&config, "# comment\npiece_size = not-a-number\n").expect("write malformed config");

    let create = run(&[
        path_string(&payload),
        String::from("-g"),
        path_string(&config),
        String::from("-q"),
    ]);
    assert_eq!(create.status.code(), Some(1));
    let stderr = text(&create.stderr);
    assert!(stderr.contains("Error parsing config file"), "{stderr}");
    assert!(
        stderr.contains("bad.conf") && stderr.contains("line 2"),
        "{stderr}"
    );
    assert!(stderr.contains("piece_size"), "{stderr}");
    assert!(!test_dir.path().join("payload.bin.torrent").exists());
}

#[cfg(windows)]
#[test]
fn cli_handles_windows_long_paths_without_verbatim_prefix() {
    let test_dir = TestDir::new("cli_win_long_path");
    let long_segment = "segment_0123456789_abcdefghijklmnopqrstuvwxyz_0123456789";

    let long_parent = test_dir
        .path()
        .join(long_segment)
        .join(long_segment)
        .join(long_segment);
    let target_dir = long_parent.join("cli_release_root");
    let deep_dir = target_dir.join(long_segment).join(long_segment);
    let deep_file = deep_dir.join("deep_payload.bin");
    let torrent_path = long_parent.join(format!("{long_segment}.torrent"));
    let config = long_parent.join(format!("{long_segment}.conf"));

    assert!(deep_file.as_os_str().len() > 300);
    assert!(torrent_path.as_os_str().len() > 260);

    fs::create_dir_all(common::verbatim_path(&deep_dir)).expect("create deep directory");
    fs::write(common::verbatim_path(&config), "source = long-path\n").unwrap();
    fs::write(common::verbatim_path(&deep_file), vec![0x3c; 20_000]).expect("write deep payload");

    let create = run(&[
        path_string(&target_dir),
        String::from("-g"),
        path_string(&config),
        String::from("-o"),
        path_string(&torrent_path),
        String::from("-l"),
        String::from("14"),
        String::from("-d"),
    ]);
    assert!(create.status.success(), "{}", text(&create.stderr));
    let create_stdout = text(&create.stdout);
    assert!(!create_stdout.contains(r"\\?\"), "{create_stdout}");

    let info = run(&[
        path_string(&torrent_path),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-q"),
    ]);
    assert!(info.status.success(), "{}", text(&info.stderr));
    let info_stdout = text(&info.stdout);
    assert!(info_stdout.contains("Source: long-path"), "{info_stdout}");
    assert!(
        info_stdout.contains("Name: cli_release_root"),
        "{info_stdout}"
    );
    assert!(!info_stdout.contains(r"\\?\"), "{info_stdout}");

    let verify = run(&[
        path_string(&torrent_path),
        path_string(&target_dir),
        String::from("-g"),
        test_dir.missing_config(),
        String::from("-j"),
        String::from("2"),
    ]);
    assert!(verify.status.success(), "{}", text(&verify.stderr));
    let verify_stdout = text(&verify.stdout);
    assert!(
        verify_stdout.contains("All files are OK."),
        "{verify_stdout}"
    );
    assert!(!verify_stdout.contains(r"\\?\"), "{verify_stdout}");
}
