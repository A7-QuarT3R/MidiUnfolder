use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn invoke(cwd: &Path, args: &[impl AsRef<OsStr>]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_MidiUnfolder"))
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn inspect_reads_a_real_file_and_queries_the_sustained_chord() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = invoke(
        dir,
        &[
            "inspect",
            "--config",
            "assets/default.toml",
            "--midi",
            "tests/fixtures/meter-pedal.mid",
            "--at",
            "0.6",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    for expected in [
        "SMF 1",
        "Notes: 20  Events: 55",
        "Track 02",
        "6/8",
        "150.000 BPM",
        "Estimated Chord: C  [C E G]",
        "Num Played Notes: 4 / 20 (20.00%)",
    ] {
        assert!(text.contains(expected), "{text}");
    }
}

struct TestDir(PathBuf);
impl Drop for TestDir {
    fn drop(&mut self) {
        for file in ["config.toml", "score.mid"] {
            let _ = fs::remove_file(self.0.join(file));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

#[test]
fn generated_config_auto_loads_and_overrides_work_in_a_separate_process() {
    let path = std::env::temp_dir().join(format!(
        "midi-unfolder-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&path).unwrap();
    let dir = TestDir(path);
    let output = invoke(&dir.0, &["init-config"]);
    assert!(output.status.success());
    let config = dir.0.join("config.toml");
    let template = fs::read_to_string(&config).unwrap();
    assert!(template.contains("MiSans"));
    assert!(!invoke(&dir.0, &["init-config"]).status.success());
    assert_eq!(fs::read_to_string(&config).unwrap(), template);
    fs::write(&config, "[general]\nmidi='score.mid'\ntitle='Test score'\n").unwrap();
    fs::write(
        dir.0.join("score.mid"),
        include_bytes!("fixtures/meter-pedal.mid"),
    )
    .unwrap();
    let output = invoke(&dir.0, &["inspect", "--ignore-percussion-ch10", "false"]);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.status.success() && text.contains("Test score") && text.contains("(36..67)"),
        "{text}"
    );
    let output = invoke(
        Path::new(env!("CARGO_MANIFEST_DIR")),
        &[
            OsStr::new("inspect"),
            OsStr::new("--config"),
            config.as_os_str(),
            OsStr::new("--title"),
            OsStr::new("From CLI"),
        ],
    );
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("From CLI")
    );
}

#[test]
fn missing_midi_and_future_commands_return_actionable_errors() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (args, expected) in [
        (
            vec!["inspect", "--midi", "missing-midi-score.mid"],
            "missing-midi-score.mid",
        ),
        (
            vec![
                "export",
                "--midi",
                "missing-midi-score.mid",
                "--dump-frame",
                "0",
                "--output",
                "x.png",
            ],
            "missing-midi-score.mid",
        ),
    ] {
        let mut args = args;
        args.extend(["--config", "assets/default.toml"]);
        let output = invoke(dir, &args);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(expected));
    }
}

#[cfg(feature = "renderer")]
#[test]
fn preview_reports_a_missing_font_before_opening_a_window() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = invoke(
        dir,
        &[
            "preview",
            "--config",
            "assets/default.toml",
            "--midi",
            "tests/fixtures/meter-pedal.mid",
            "--font",
            "missing-preview-font.ttf",
        ],
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing-preview-font.ttf"));
}
