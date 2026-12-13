use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use midi_unfolder::{
    config::{Config, DEFAULT_TOML, Overrides},
    core::{chord::note_name, midi::MidiSong},
};
use midly::Timing;
use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

#[derive(Parser)]
#[command(
    name = "MidiUnfolder",
    version,
    about = "Emerging MIDI piano-roll analysis and visualization"
)]
struct Cli {
    /// TOML configuration (default: ./config.toml, if present).
    #[arg(long, global = true, value_name = "FILE")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Launch the interactive Terminal User Interface (TUI) dashboard.
    Tui {
        #[command(flatten)]
        settings: Overrides,
    },
    /// Print the MIDI structure, track statistics, tempo map and meter map.
    Inspect {
        #[command(flatten)]
        settings: Overrides,
        /// Also print counters, chord and recent track events at this time in seconds.
        #[arg(long, value_name = "SECONDS")]
        at: Option<f64>,
    },
    /// Write a commented TOML template to a new file.
    InitConfig {
        #[arg(long, default_value = "config.toml")]
        output: PathBuf,
    },
    /// Open the live piano roll and HUD in a Bevy window.
    Preview {
        #[command(flatten)]
        settings: Overrides,
    },
    /// Render to MP4 or one PNG (Phase 3).
    Export {
        #[command(flatten)]
        settings: Overrides,
        #[arg(long)]
        output: Option<PathBuf>,
        /// Export a single zero-based frame as PNG.
        #[arg(long, value_name = "FRAME_INDEX")]
        dump_frame: Option<u64>,
    },
}

fn settings(file: Option<&Path>, flags: Overrides) -> Result<Config> {
    let cfg = Config::load(file, flags)?;
    ensure!(
        !cfg.general.midi.as_os_str().is_empty(),
        "supply --midi <file.mid> or set general.midi"
    );
    Ok(cfg)
}

fn inspect(cfg: &Config, at: Option<f64>) -> Result<()> {
    if let Some(sec) = at {
        ensure!(
            sec.is_finite() && sec >= 0.0,
            "--at must be finite and nonnegative"
        );
    }
    let raw_song = MidiSong::load_with_bpm(
        &cfg.general.midi,
        cfg.general.ignore_percussion_ch10,
        cfg.general.bpm,
    )?;
    let song = raw_song.without_ignored_tracks(
        &cfg.general.ignored_tracks,
        cfg.general.ignore_percussion_ch10,
    );
    let division = match song.timing.division {
        Timing::Metrical(ppq) => format!("{} PPQ", ppq.as_int()),
        Timing::Timecode(fps, sub) => format!("SMPTE {:.3} fps, {sub} ticks/frame", fps.as_f32()),
    };
    println!(
        "{}  |  SMF {}  |  {division}",
        cfg.general.display_title().escape_debug(),
        song.format
    );
    println!(
        "Duration: {:.6} s ({} ticks)",
        song.duration_sec, song.end_tick
    );
    println!(
        "Notes: {}  Events: {}  Tracks: {} ({} effective)",
        song.notes.len(),
        song.events.len(),
        raw_song.tracks.len(),
        song.tracks.iter().filter(|t| t.is_effective()).count()
    );
    let range = song.pitch_range.map_or_else(
        || "empty".into(),
        |(lo, hi)| format!("{}..{} ({lo}..{hi})", note_name(lo), note_name(hi)),
    );
    println!(
        "Pitch range: {range} (channel 10 {})",
        if cfg.general.ignore_percussion_ch10 {
            "excluded"
        } else {
            "included"
        }
    );
    match cfg.general.resolve_nunito_font() {
        Ok(path) => println!("Latin HUD font: {}", path.display()),
        Err(reason) => println!("Latin HUD font: {reason}"),
    }
    match cfg.general.resolve_font() {
        Ok(path) => println!("CJK HUD font: {}", path.display()),
        Err(reason) => println!("CJK HUD font: {reason}"),
    }
    for (i, track) in raw_song.tracks.iter().enumerate() {
        let tag = if cfg.is_track_ignored(i) {
            " [ignored]"
        } else if song.tracks[i].is_effective() {
            ""
        } else {
            " [metadata]"
        };
        println!(
            "  Track {:02}  {:>6} notes  {:>6} events  {}{}",
            i + 1,
            track.note_count,
            track.event_count,
            track.name.escape_debug(),
            tag
        );
    }
    println!("Tempo map:");
    for t in &song.timing.tempos {
        println!(
            "  tick {:>9}  {:>11.6} s  {:>9.3} BPM  ({} us/quarter)",
            t.tick,
            t.sec,
            60e6 / f64::from(t.micros_per_quarter),
            t.micros_per_quarter
        );
    }
    println!("Meter map:");
    for p in &song.timing.meters {
        println!(
            "  tick {:>9}  {:>11.6} s  bar {:>4}  {}/{}  ({} notated 32nds/quarter)",
            p.tick,
            p.sec,
            p.bar,
            p.meter.numerator,
            p.meter.denominator,
            p.meter.thirty_seconds_per_quarter
        );
    }
    if let Some(sec) = at {
        let (bar, beat, sub) = song.timing.sec_to_bbt(sec);
        let progress = song.progress_at(sec);
        let estimate = song.chord_at(sec, cfg.general.chord_window_ms);
        println!("At {sec:.6} s  |  BBT {bar:03} {beat:02} {sub:03}");
        for (label, count) in [("Notes", progress.notes), ("Events", progress.events)] {
            println!(
                "  Num Played {label}: {} / {} ({:.2}%)",
                count.played,
                count.total,
                count.percent()
            );
        }
        if estimate.primary.is_empty() {
            println!("  Estimated Chord: (silence)");
        } else {
            println!(
                "  Estimated Chord: {}  [{}]",
                estimate.primary,
                estimate.pitch_classes.join(" ")
            );
            if !estimate.candidates.is_empty() {
                println!("  Candidates: {}", estimate.candidates.join(" | "));
            }
        }
        for (i, track) in song
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.is_effective())
        {
            let log: Vec<_> = song.recent_events(i, sec, 4).map(|e| e.label()).collect();
            println!(
                "  Track {:02} {}  {}",
                i + 1,
                track.name.escape_debug(),
                log.join(", ")
            );
        }
    }
    Ok(())
}

fn run(cli: Cli) -> Result<()> {
    let file = cli.config.as_deref();
    let cmd = cli.command.unwrap_or(Command::Tui {
        settings: Overrides::default(),
    });
    match cmd {
        Command::Tui { settings: flags } => {
            let cfg = Config::load(file, flags)?;
            midi_unfolder::tui::run(cfg)
        }
        Command::InitConfig { output } => {
            let mut out = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&output)
                .with_context(|| format!("create new config {}", output.display()))?;
            if let Err(error) = out
                .write_all(DEFAULT_TOML.as_bytes())
                .and_then(|()| out.flush())
            {
                drop(out);
                std::fs::remove_file(&output).with_context(|| {
                    format!(
                        "remove incomplete config {} after {error}",
                        output.display()
                    )
                })?;
                return Err(error).context("write configuration template");
            }
            println!("Wrote {}", output.display());
            Ok(())
        }
        Command::Inspect {
            settings: flags,
            at,
        } => inspect(&settings(file, flags)?, at),
        Command::Preview { settings: flags } => {
            let cfg = settings(file, flags)?;
            #[cfg(feature = "renderer")]
            {
                midi_unfolder::render::preview(cfg)
            }
            #[cfg(not(feature = "renderer"))]
            {
                let _ = cfg;
                bail!("preview requires a build with the renderer feature")
            }
        }
        Command::Export {
            settings: flags,
            output,
            dump_frame,
        } => {
            let mut cfg = settings(file, flags)?;
            if let Some(path) = output {
                cfg.export.output = path;
            }
            if let Some(index) = dump_frame {
                cfg.export.dump_frame = Some(index);
            }
            #[cfg(feature = "renderer")]
            {
                midi_unfolder::render::export::export(cfg)
            }
            #[cfg(not(feature = "renderer"))]
            {
                let _ = cfg;
                bail!("export requires a build with the renderer feature")
            }
        }
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("MidiUnfolder: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_is_consistent_and_accepts_export_example_with_negative_offset() {
        Cli::command().debug_assert();
        let args = Cli::try_parse_from([
            "MidiUnfolder",
            "export",
            "--midi",
            "song.mid",
            "--audio",
            "song.wav",
            "--bg",
            "bga.mp4",
            "--bg-blur",
            "0",
            "--bg-dim",
            "0.5",
            "--bg-offset",
            "-0.2",
            "--title",
            "Nocturne",
            "--artist",
            "Kashiwade",
            "--font",
            "MiSans-Light.ttf",
            "--bg-loop",
            "false",
            "--fps",
            "60",
            "--width",
            "1920",
            "--height",
            "1080",
            "--output",
            "debug.png",
            "--dump-frame",
            "1800",
            "--config",
            "custom.toml",
        ])
        .unwrap();
        assert_eq!(args.config.as_deref(), Some(Path::new("custom.toml")));
        let Some(Command::Export {
            settings,
            output,
            dump_frame,
        }) = args.command
        else {
            panic!("wrong command")
        };
        assert_eq!(output.as_deref(), Some(Path::new("debug.png")));
        assert_eq!(dump_frame, Some(1800));
        let cfg = Config::from_toml("", Path::new(""), settings).unwrap();
        assert_eq!(cfg.background.video_offset_sec, -0.2);
        assert_eq!(cfg.background.mode, midi_unfolder::config::BgMode::Video);
        assert!(!cfg.background.video_loop);
        assert_eq!(cfg.general.font_path, Path::new("MiSans-Light.ttf"));
    }

    #[test]
    fn preview_accepts_palette_boolean_and_image_overrides() {
        let args = Cli::try_parse_from([
            "MidiUnfolder",
            "--config",
            "show.toml",
            "preview",
            "--midi",
            "s.mid",
            "--bg",
            "cover.jpg",
            "--bg-blur",
            "16",
            "--bg-dim",
            "0.45",
            "--track-colors",
            "#FFFFFF,#FF0000",
            "--note-emerge-speed",
            "2.5",
            "--note-emerge-snap",
            "3.5",
            "--note-emerge-ease",
            "8.0",
            "--note-exit-shrink",
            "0.5",
            "--note-vertical-spacing",
            "1.45",
            "--ignore-percussion-ch10",
            "false",
            "--auto-track-colors",
            "--material-style",
            "vibrant",
            "--percussion-source",
            "separate",
            "--percussion-midi",
            "drums.mid",
        ])
        .unwrap();
        let Some(Command::Preview { settings }) = args.command else {
            panic!("wrong command")
        };
        let cfg = Config::from_toml("", Path::new(""), settings).unwrap();
        assert_eq!(cfg.visual.track_colors, ["#FFFFFF", "#FF0000"]);
        assert_eq!(cfg.visual.note_emerge_speed, 2.5);
        assert_eq!(cfg.visual.note_emerge_snap, 3.5);
        assert_eq!(cfg.visual.note_emerge_ease, 8.0);
        assert_eq!(cfg.visual.note_exit_shrink, 0.5);
        assert!((cfg.visual.note_vertical_spacing - 1.45).abs() < 1e-6);
        assert!(cfg.visual.auto_track_colors);
        assert_eq!(
            cfg.visual.material_style,
            midi_unfolder::config::MaterialStyle::Vibrant
        );
        assert!(!cfg.general.ignore_percussion_ch10);
        assert_eq!(cfg.background.mode, midi_unfolder::config::BgMode::Image);
        assert_eq!(
            cfg.percussion.source,
            midi_unfolder::config::PercussionSource::Separate
        );
        assert_eq!(cfg.percussion.midi, Path::new("drums.mid"));
    }

    #[test]
    fn default_command_is_none_which_runs_tui() {
        let args = Cli::try_parse_from(["MidiUnfolder"]).unwrap();
        assert!(args.command.is_none());

        let args = Cli::try_parse_from(["MidiUnfolder", "tui", "--bpm", "135", "--bg", "test.png"]).unwrap();
        let Some(Command::Tui { settings }) = args.command else {
            panic!("wrong command");
        };
        assert_eq!(settings.bpm, Some(135.0));
        assert_eq!(settings.source.as_deref(), Some(Path::new("test.png")));
    }

    #[test]
    fn bars_per_page_and_alias_bars_override_config() {
        let args = Cli::try_parse_from(["MidiUnfolder", "preview", "--midi", "s.mid", "--bars", "4"]).unwrap();
        let Some(Command::Preview { settings }) = args.command else {
            panic!("wrong command");
        };
        assert_eq!(settings.bars_per_page, Some(4));
        let cfg = Config::from_toml("", Path::new(""), settings).unwrap();
        assert_eq!(cfg.general.bars_per_page, 4);

        let args2 = Cli::try_parse_from(["MidiUnfolder", "preview", "--midi", "s.mid", "--bars-per-page", "8"]).unwrap();
        let Some(Command::Preview { settings: settings2 }) = args2.command else {
            panic!("wrong command");
        };
        assert_eq!(settings2.bars_per_page, Some(8));
        let cfg2 = Config::from_toml("", Path::new(""), settings2).unwrap();
        assert_eq!(cfg2.general.bars_per_page, 8);
    }

    #[test]
    fn aspect_flag_sets_common_video_and_preview_ratios() {
        let portrait = Cli::try_parse_from([
            "MidiUnfolder",
            "preview",
            "--midi",
            "s.mid",
            "--aspect",
            "9:16",
        ])
        .unwrap();
        let Some(Command::Preview { settings }) = portrait.command else {
            panic!("wrong command");
        };
        let cfg = Config::from_toml("", Path::new(""), settings).unwrap();
        assert_eq!((cfg.general.width, cfg.general.height), (1080, 1920));

        let ultrawide = Cli::try_parse_from([
            "MidiUnfolder",
            "export",
            "--midi",
            "s.mid",
            "--aspect",
            "21:9",
            "--output",
            "wide.mp4",
        ])
        .unwrap();
        let Some(Command::Export { settings, .. }) = ultrawide.command else {
            panic!("wrong command");
        };
        let cfg_wide = Config::from_toml("", Path::new(""), settings).unwrap();
        assert_eq!((cfg_wide.general.width, cfg_wide.general.height), (2560, 1080));
    }

    #[test]
    fn ignore_tracks_flag_parses_one_based_indices() {
        let args = Cli::try_parse_from([
            "MidiUnfolder",
            "preview",
            "--midi",
            "s.mid",
            "--ignore-tracks",
            "4,6,10,4",
        ])
        .unwrap();
        let Some(Command::Preview { settings }) = args.command else {
            panic!("wrong command");
        };
        let cfg = Config::from_toml("", Path::new(""), settings).unwrap();
        assert_eq!(cfg.general.ignored_tracks, vec![4, 6, 10]);
        assert!(cfg.is_track_ignored(3));
        assert!(!cfg.is_track_ignored(0));
    }
}
