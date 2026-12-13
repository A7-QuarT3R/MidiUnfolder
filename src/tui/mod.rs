use crate::{
    config::{
        AspectPreset, BgMode, Config, DrumShape, Fit, MaterialStyle, PercussionSource,
        PercussionTriggerMode, PercussionWidthMode, ResolutionTier, VISUAL_PRESETS,
        aspect_display, dimensions_for_ratio_pair, resolution_display, round_even_dimension,
        scale_dimensions_for_tier,
    },
    core::{
        chord::note_name,
        color::{normalize_hex_rgb, nudge_hex_lightness, oklch_summary, parse_hex_rgb},
        midi::{MidiSong, OverlapKind, TrackDuplicateMatch, TrackSummary},
    },
};
use anyhow::{Context, Result};
use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph, Tabs, Wrap},
    Terminal,
};
use std::{
    fs,
    io::{self, stdout},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivePane {
    Settings,
    MidiList,
    AudioList,
    BgList,
    ColorPalette,
    PercTrackList,
    PercMidiList,
    TrackFilterList,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingTab {
    General,
    Background,
    Visual,
    Percussion,
    Tracks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeneralField {
    MidiPath,
    AudioPath,
    Bpm,
    Title,
    Artist,
    BarsPerPage,
    AspectRatio,
    Resolution,
    Fps,
    LatinFont,
    CjkFont,
}

pub const RESOLUTION_PRESETS: &[(u32, u32, &str)] = &[
    (1920, 1080, "1080p (1920x1080)"),
    (2560, 1440, "2K (2560x1440)"),
    (3840, 2160, "4K (3840x2160)"),
    (1280, 720, "720p (1280x720)"),
];

pub const FPS_PRESETS: &[u32] = &[30, 60, 120, 144];

pub fn resolution_label(w: u32, h: u32) -> String {
    resolution_display(w, h)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BgField {
    Mode,
    Source,
    Fit,
    Blur,
    Dim,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisualField {
    Preset,
    EmergeSpeed,
    EmergeSnap,
    EmergeEase,
    FadeBeats,
    ExitShrink,
    NoteActiveHeight,
    NoteVerticalSpacing,
    BloomIntensity,
    AutoTrackColors,
    MaterialStyle,
}

const MIDI_DIRS: &[&str] = &["midi"];
const AUDIO_DIRS: &[&str] = &["audio"];
const BG_DIRS: &[&str] = &["background"];
const FONT_DIRS: &[&str] = &["fonts", "assets/fonts"];

const MIDI_EXTS: &[&str] = &["mid", "midi"];
const AUDIO_EXTS: &[&str] = &["mp3", "wav", "flac", "m4a", "ogg", "aac"];
const BG_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "mp4", "mkv", "mov", "webm", "avi"];
const FONT_EXTS: &[&str] = &["ttf", "otf"];

pub fn ensure_directories() {
    let _ = fs::create_dir_all("midi");
    let _ = fs::create_dir_all("audio");
    let _ = fs::create_dir_all("background");
    let _ = fs::create_dir_all("fonts");
}

#[derive(Clone, Debug)]
pub struct PercTrackEntry {
    pub track_idx: usize,
    pub name: String,
    pub note_count: usize,
    pub has_ch10: bool,
    pub dup: Option<TrackDuplicateMatch>,
}

#[derive(Clone, Debug)]
pub struct TrackInspectEntry {
    pub track_idx: usize,
    pub name: String,
    pub note_count: usize,
    pub pitch_range: Option<(u8, u8)>,
    pub distinct_pitches: usize,
    pub has_ch10: bool,
    pub is_drum: bool,
    pub dup: Option<TrackDuplicateMatch>,
}

pub struct TuiApp {
    pub config: Config,
    pub active_pane: ActivePane,
    pub setting_tab: SettingTab,
    pub general_field: usize,
    pub bg_field: usize,
    pub visual_field: usize,
    pub perc_field: usize,
    pub track_field: usize,
    pub color_field: usize,
    pub dup_threshold: f32,
    pub editing: bool,
    pub edit_buffer: String,
    pub midi_files: Vec<PathBuf>,
    pub midi_list_state: ListState,
    pub audio_files: Vec<PathBuf>,
    pub audio_list_state: ListState,
    pub bg_files: Vec<PathBuf>,
    pub bg_list_state: ListState,
    pub font_files: Vec<PathBuf>,
    pub main_tracks: Vec<TrackInspectEntry>,
    pub track_filter_state: ListState,
    pub perc_tracks: Vec<PercTrackEntry>,
    pub perc_track_state: ListState,
    pub perc_midi_state: ListState,
    pub status: String,
    pub prompt_modal: Option<(String, String)>, // (Prompt title, buffer)
    pub info_modal: Option<(String, Vec<String>)>, // (Modal title, content lines)
    cached_main_midi: Option<(PathBuf, Option<u64>, MidiSong, Vec<TrackSummary>)>,
    cached_sep_midi: Option<(PathBuf, Option<u64>, MidiSong, Vec<TrackSummary>)>,
    cached_bg_thumb: Option<(BgMode, PathBuf, Option<Vec<u8>>)>,
}

impl TuiApp {
    pub fn new(config: Config) -> Self {
        ensure_directories();
        let midi_files = scan_files(MIDI_DIRS, MIDI_EXTS);
        let audio_files = scan_files(AUDIO_DIRS, AUDIO_EXTS);
        let bg_files = scan_files(BG_DIRS, BG_EXTS);
        let font_files = scan_files(FONT_DIRS, FONT_EXTS);

        let mut midi_list_state = ListState::default();
        if let Some(pos) = midi_files.iter().position(|p| p == &config.general.midi) {
            midi_list_state.select(Some(pos));
        } else if !midi_files.is_empty() {
            midi_list_state.select(Some(0));
        }

        let mut audio_list_state = ListState::default();
        if config.general.audio.as_os_str().is_empty() {
            audio_list_state.select(Some(0));
        } else if let Some(pos) = audio_files.iter().position(|p| p == &config.general.audio) {
            audio_list_state.select(Some(pos + 1));
        } else {
            audio_list_state.select(Some(0));
        }

        let mut bg_list_state = ListState::default();
        if config.background.source.as_os_str().is_empty() {
            bg_list_state.select(Some(0));
        } else if let Some(pos) = bg_files.iter().position(|p| p == &config.background.source) {
            bg_list_state.select(Some(pos + 1));
        } else if let Some(pos) = bg_files.iter().position(|p| p.file_name() == config.background.source.file_name()) {
            bg_list_state.select(Some(pos + 1));
        } else {
            bg_list_state.select(Some(0));
        }

        // Clean up any stale temporary config files from past crashed runs
        if let Ok(entries) = fs::read_dir(".") {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Some(name) = p.file_name().and_then(|s| s.to_str())
                    && (name.starts_with(".midi_unfolder_run_") || name.starts_with(".astrum_vis_run_"))
                    && name.ends_with(".toml")
                {
                    let _ = fs::remove_file(p);
                }
            }
        }

        let mut perc_midi_state = ListState::default();
        if config.percussion.midi.as_os_str().is_empty() {
            perc_midi_state.select(Some(0));
        } else if let Some(pos) = midi_files.iter().position(|p| p == &config.percussion.midi) {
            perc_midi_state.select(Some(pos + 1));
        } else if let Some(pos) = midi_files
            .iter()
            .position(|p| p.file_name() == config.percussion.midi.file_name())
        {
            perc_midi_state.select(Some(pos + 1));
        } else {
            perc_midi_state.select(Some(0));
        }

        let mut app = Self {
            config,
            active_pane: ActivePane::Settings,
            setting_tab: SettingTab::General,
            general_field: 0,
            bg_field: 0,
            visual_field: 0,
            perc_field: 0,
            track_field: 0,
            color_field: 0,
            dup_threshold: 0.85,
            editing: false,
            edit_buffer: String::new(),
            midi_files,
            midi_list_state,
            audio_files,
            audio_list_state,
            bg_files,
            bg_list_state,
            font_files,
            main_tracks: Vec::new(),
            track_filter_state: ListState::default(),
            perc_tracks: Vec::new(),
            perc_track_state: ListState::default(),
            perc_midi_state,
            status: "欢迎使用 MidiUnfolder！按 [1]/[2]/[V]/[K]/[T] 切换设置页，[P] 实时预览，[E] 导出视频，[R] 刷新目录。".into(),
            prompt_modal: None,
            info_modal: None,
            cached_main_midi: None,
            cached_sep_midi: None,
            cached_bg_thumb: None,
        };
        app.reload_perc_tracks();
        app.refresh_material_track_colors();
        app
    }

    pub fn selected_midi(&self) -> Option<&PathBuf> {
        self.midi_list_state.selected().and_then(|i| self.midi_files.get(i))
    }

    pub fn selected_audio(&self) -> Option<Option<&PathBuf>> {
        let sel = self.audio_list_state.selected()?;
        if sel == 0 {
            Some(None) // [No audio]
        } else {
            self.audio_files.get(sel - 1).map(Some)
        }
    }

    pub fn load_selected_midi(&mut self) {
        if let Some(path) = self.selected_midi().cloned() {
            self.config.general.midi = path.clone();
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
            if (self.config.general.title.is_empty() || self.config.general.title == "Default Title")
                && !stem.is_empty()
            {
                self.config.general.title = stem.clone();
            }

            // Auto-detect audio with matching stem in audio_files
            let mut matched_audio = None;
            for (idx, a) in self.audio_files.iter().enumerate() {
                if a.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case(&stem)) {
                    matched_audio = Some((idx, a.clone()));
                    break;
                }
            }

            if let Some((idx, audio_path)) = matched_audio {
                self.config.general.audio = audio_path.clone();
                self.audio_list_state.select(Some(idx + 1));
                self.status = format!(
                    "已载入 MIDI: {}，并自动匹配关联伴奏: {}",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    audio_path.file_name().unwrap_or_default().to_string_lossy()
                );
            } else {
                self.status = format!(
                    "已载入 MIDI: {}（可在下方 [4] 音频伴奏库手动选择音频）",
                    path.file_name().unwrap_or_default().to_string_lossy()
                );
            }
            self.reload_perc_tracks();
        }
    }

    fn ensure_main_midi_cached(&mut self) {
        let main_path = &self.config.general.midi;
        let bpm_bits = self.config.general.bpm.map(f64::to_bits);
        if main_path.as_os_str().is_empty() || !main_path.is_file() {
            self.cached_main_midi = None;
            return;
        }
        if self
            .cached_main_midi
            .as_ref()
            .is_some_and(|(p, b, _, _)| p == main_path && *b == bpm_bits)
        {
            return;
        }
        if let Ok(song) = MidiSong::load_with_bpm(main_path, false, self.config.general.bpm) {
            let summaries = song.track_summaries();
            self.cached_main_midi = Some((main_path.clone(), bpm_bits, song, summaries));
        } else {
            self.cached_main_midi = None;
        }
    }

    fn ensure_sep_midi_cached(&mut self) {
        let target = &self.config.percussion.midi;
        let bpm_bits = self.config.general.bpm.map(f64::to_bits);
        if target.as_os_str().is_empty() || !target.is_file() {
            self.cached_sep_midi = None;
            return;
        }
        if self
            .cached_sep_midi
            .as_ref()
            .is_some_and(|(p, b, _, _)| p == target && *b == bpm_bits)
        {
            return;
        }
        if let Ok(song) = MidiSong::load_with_bpm(target, false, self.config.general.bpm) {
            let summaries = song.track_summaries();
            self.cached_sep_midi = Some((target.clone(), bpm_bits, song, summaries));
        } else {
            self.cached_sep_midi = None;
        }
    }

    pub fn reload_perc_tracks(&mut self) {
        self.main_tracks.clear();
        self.perc_tracks.clear();

        self.ensure_main_midi_cached();
        if let Some((_, _, song, summaries)) = &self.cached_main_midi {
            let perc_flags: Vec<bool> = summaries
                .iter()
                .map(|s| {
                    let ch10_only =
                        s.note_count > 0 && s.has_ch10 && song.tracks[s.track].is_ch10_only();
                    self.config.is_track_percussion_hud(ch10_only, s.track)
                })
                .collect();
            let dups = song.detect_duplicate_tracks(&perc_flags, self.dup_threshold);
            for sum in summaries {
                if sum.note_count > 0 {
                    let dup = dups.get(&sum.track).cloned();
                    self.main_tracks.push(TrackInspectEntry {
                        track_idx: sum.track,
                        name: song.tracks[sum.track].name.clone(),
                        note_count: sum.note_count,
                        pitch_range: sum.pitch_range,
                        distinct_pitches: sum.distinct_pitches,
                        has_ch10: sum.has_ch10,
                        is_drum: perc_flags[sum.track],
                        dup,
                    });
                }
            }
            // Group normal melodic tracks before drum tracks so users inspect both groups cleanly.
            self.main_tracks.sort_by_key(|e| (e.is_drum, e.track_idx));
            if self.config.percussion.source == PercussionSource::Main {
                for sum in summaries {
                    if sum.note_count > 0 {
                        self.perc_tracks.push(PercTrackEntry {
                            track_idx: sum.track,
                            name: song.tracks[sum.track].name.clone(),
                            note_count: sum.note_count,
                            has_ch10: sum.has_ch10,
                            dup: dups.get(&sum.track).cloned(),
                        });
                    }
                }
            }
        }

        if self.config.percussion.source == PercussionSource::Separate {
            self.ensure_sep_midi_cached();
            if let Some((_, _, song, summaries)) = &self.cached_sep_midi {
                let all_perc = vec![true; song.tracks.len()];
                let dups = song.detect_duplicate_tracks(&all_perc, self.dup_threshold);
                for sum in summaries {
                    if sum.note_count > 0 {
                        self.perc_tracks.push(PercTrackEntry {
                            track_idx: sum.track,
                            name: song.tracks[sum.track].name.clone(),
                            note_count: sum.note_count,
                            has_ch10: sum.has_ch10,
                            dup: dups.get(&sum.track).cloned(),
                        });
                    }
                }
            }
        }

        if self.main_tracks.is_empty() {
            self.track_filter_state.select(None);
        } else {
            let keep = self
                .track_filter_state
                .selected()
                .filter(|&i| i < self.main_tracks.len())
                .unwrap_or(0);
            self.track_filter_state.select(Some(keep));
        }

        if self.perc_tracks.is_empty() {
            self.perc_track_state.select(None);
        } else {
            let keep = self
                .perc_track_state
                .selected()
                .filter(|&i| i < self.perc_tracks.len())
                .unwrap_or(0);
            self.perc_track_state.select(Some(keep));
        }
    }

    pub fn recompute_track_duplicates_in_memory(&mut self) {
        let main_path = &self.config.general.midi;
        let sep_active = self.config.percussion.source == PercussionSource::Separate
            && !self.config.percussion.midi.as_os_str().is_empty()
            && self.config.percussion.midi.is_file();
        if (!main_path.as_os_str().is_empty() && main_path.is_file()) || sep_active {
            self.reload_perc_tracks();
        }
    }

    pub fn toggle_selected_main_track_ignored(&mut self) {
        let Some(sel) = self.track_filter_state.selected() else {
            return;
        };
        let Some(entry) = self.main_tracks.get(sel) else {
            return;
        };
        let track = entry.track_idx;
        let name = entry.name.clone();
        let next = !self.config.is_track_ignored(track);
        self.config.set_track_ignored(track, next);
        self.status = if next {
            format!("已将 Track {:02} ({}) 设为 [舍弃]（可视化与计数将跳过此轨）", track + 1, name)
        } else {
            format!("已恢复保留 Track {:02} ({})", track + 1, name)
        };
    }

    pub fn discard_detected_main_duplicates(&mut self) -> usize {
        let mut added = 0usize;
        let indices: Vec<usize> = self
            .main_tracks
            .iter()
            .filter(|e| e.dup.is_some())
            .map(|e| e.track_idx)
            .collect();
        for track in &indices {
            if !self.config.is_track_ignored(*track) {
                self.config.set_track_ignored(*track, true);
                added += 1;
            }
        }
        self.status = if indices.is_empty() {
            format!("当前 {:.0}% 阈值下未检测到重叠重复轨", self.dup_threshold * 100.0)
        } else {
            format!(
                "已将全部分组检测出的 {} 条疑似重复轨标为 [舍弃]（新增 {} 条）",
                indices.len(),
                added
            )
        };
        added
    }

    pub fn discard_detected_group_duplicates(&mut self, drum_group: bool) -> usize {
        let mut added = 0usize;
        let indices: Vec<usize> = self
            .main_tracks
            .iter()
            .filter(|e| e.is_drum == drum_group && e.dup.is_some())
            .map(|e| e.track_idx)
            .collect();
        for track in &indices {
            if !self.config.is_track_ignored(*track) {
                self.config.set_track_ignored(*track, true);
                added += 1;
            }
        }
        let group_name = if drum_group { "打击乐组" } else { "正常音轨组" };
        self.status = if indices.is_empty() {
            format!("[{group_name}] 当前 {:.0}% 阈值下未检测到重复轨", self.dup_threshold * 100.0)
        } else {
            format!(
                "已将 [{group_name}] 检测出的 {} 条重复轨标为 [舍弃]（新增 {} 条）",
                indices.len(),
                added
            )
        };
        added
    }

    pub fn restore_all_main_tracks(&mut self) {
        let prev = self.config.general.ignored_tracks.len();
        self.config.general.ignored_tracks.clear();
        self.status = if prev > 0 {
            format!("已恢复全部 {prev} 条被舍弃的主 MIDI 轨道为 [保留]")
        } else {
            "当前全部主 MIDI 轨道均处于保留状态".into()
        };
    }

    pub fn toggle_selected_perc_track_ignored(&mut self) {
        let Some(sel) = self.perc_track_state.selected() else {
            return;
        };
        let Some(entry) = self.perc_tracks.get(sel) else {
            return;
        };
        let track = entry.track_idx;
        match self.config.percussion.source {
            PercussionSource::Main => {
                let next = !self.config.is_track_ignored(track);
                self.config.set_track_ignored(track, next);
                self.status = if next {
                    format!("已将 Track {:02} 整轨舍弃（打击乐与主卷帘均不再显示）", track + 1)
                } else {
                    format!("已恢复保留 Track {:02}", track + 1)
                };
            }
            PercussionSource::Separate => {
                let next = !self.config.percussion.is_sep_track_ignored(track);
                self.config.percussion.set_sep_track_ignored(track, next);
                self.status = if next {
                    format!("已舍弃独立鼓 MIDI 的 Track {:02}", track + 1)
                } else {
                    format!("已恢复保留独立鼓 MIDI 的 Track {:02}", track + 1)
                };
            }
        }
    }

    pub fn step_selected_perc_track(&mut self, dir: i32) {
        let Some(sel) = self.perc_track_state.selected() else {
            return;
        };
        let Some(entry) = self.perc_tracks.get(sel) else {
            return;
        };
        let track = entry.track_idx;
        let suppress_ch10 = entry.has_ch10 && self.config.percussion.auto_ch10;
        let cur = self
            .config
            .percussion
            .explicit_shape(track)
            .unwrap_or(DrumShape::Off);
        let next = cur.cycle(dir);
        self.config
            .percussion
            .set_track_shape(track, next, suppress_ch10);
        if self.config.percussion.source == PercussionSource::Main
            && ((cur == DrumShape::Off) != (next == DrumShape::Off))
        {
            self.recompute_track_duplicates_in_memory();
        }
        self.status = format!("Track {:02} 打击乐图形已设为: {}", track + 1, next.label());
    }

    pub fn load_selected_perc_midi(&mut self) {
        let sel = self.perc_midi_state.selected().unwrap_or(0);
        if sel == 0 {
            self.config.percussion.midi = PathBuf::new();
            self.config.percussion.source = PercussionSource::Main;
            self.reload_perc_tracks();
            self.status = "已清空独立鼓 MIDI，切回从主 MIDI 挑选打击乐轨道".into();
        } else if let Some(path) = self.midi_files.get(sel - 1).cloned() {
            self.config.percussion.midi = path.clone();
            self.config.percussion.source = PercussionSource::Separate;
            self.reload_perc_tracks();
            let mut auto_bound = false;
            if self.config.percussion.track_shapes.is_empty() {
                for entry in &self.perc_tracks {
                    if !entry.has_ch10 || !self.config.percussion.auto_ch10 {
                        self.config
                            .percussion
                            .set_track_shape(entry.track_idx, DrumShape::Auto, false);
                        auto_bound = true;
                    }
                }
            }
            let suffix = if auto_bound {
                "（已为非 Ch10 轨道自动预分配 GM 分层，可在上方 [3] 微调各轨高度）"
            } else {
                ""
            };
            self.status = format!(
                "已挂载独立打击乐 MIDI: {}{}",
                path.file_name().unwrap_or_default().to_string_lossy(),
                suffix
            );
        }
    }

    pub fn load_selected_audio(&mut self) {
        let sel = self.audio_list_state.selected().unwrap_or(0);
        if sel == 0 {
            self.config.general.audio = PathBuf::new();
            self.status = "已设置为无外部音频伴奏模式（使用默认静音时钟）".into();
        } else if let Some(path) = self.audio_files.get(sel - 1).cloned() {
            self.config.general.audio = path.clone();
            self.status = format!(
                "已绑定音频伴奏: {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            );
        }
    }

    pub fn selected_bg(&self) -> Option<Option<&PathBuf>> {
        let sel = self.bg_list_state.selected()?;
        if sel == 0 {
            Some(None)
        } else {
            self.bg_files.get(sel - 1).map(Some)
        }
    }

    pub fn load_selected_bg(&mut self) {
        let sel = self.bg_list_state.selected().unwrap_or(0);
        if sel == 0 {
            self.config.background.source = PathBuf::new();
            self.config.background.mode = BgMode::Gradient;
            self.status = "已设置为无外部背景素材（使用默认渐变背景）".into();
        } else if let Some(path) = self.bg_files.get(sel - 1).cloned() {
            self.config.background.source = path.clone();
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
            let is_video = ["mp4", "mkv", "mov", "webm", "avi"].iter().any(|&e| e.eq_ignore_ascii_case(ext));
            if is_video {
                self.config.background.mode = BgMode::Video;
            } else {
                self.config.background.mode = BgMode::Image;
            }
            let mode_name = match self.config.background.mode {
                BgMode::Video => "动态视频 (Video)",
                BgMode::Image => "静态图片 (Image)",
                _ => "其他",
            };
            self.status = format!(
                "已设置背景素材: {}（已自动识别切换为 {} 模式）",
                path.file_name().unwrap_or_default().to_string_lossy(),
                mode_name
            );
        }
        self.refresh_material_track_colors();
    }

    pub fn ensure_six_track_colors(&mut self) {
        let cur = &mut self.config.visual.track_colors;
        if cur.is_empty() {
            *cur = vec![
                "#FFFFFF".into(),
                "#FFD6E0".into(),
                "#F4A6B8".into(),
                "#E56B8B".into(),
                "#C94A6A".into(),
                "#FF9E80".into(),
            ];
            return;
        }
        let base_len = cur.len();
        while cur.len() < 6 {
            let next = cur[cur.len() % base_len].clone();
            cur.push(next);
        }
    }

    pub fn color_hex_at(&self, slot: usize) -> String {
        if slot == 6 {
            self.config.visual.progress_bar_color.clone()
        } else if let Some(c) = self.config.visual.track_colors.get(slot) {
            c.clone()
        } else if !self.config.visual.track_colors.is_empty() {
            let len = self.config.visual.track_colors.len();
            self.config.visual.track_colors[slot % len].clone()
        } else {
            "#FFFFFF".into()
        }
    }

    fn extract_material_hex_from_cache(&mut self) -> [String; 6] {
        let bg = &self.config.background;
        let need_thumb = matches!(bg.mode, BgMode::Image | BgMode::Video);
        if need_thumb {
            let hit = self
                .cached_bg_thumb
                .as_ref()
                .is_some_and(|(m, p, _)| *m == bg.mode && p == &bg.source);
            if !hit {
                let thumb = crate::render::background::load_background_thumbnail_rgba(
                    bg,
                    self.config.general.fps,
                );
                self.cached_bg_thumb = Some((bg.mode, bg.source.clone(), thumb));
            }
        }
        let rgba = self
            .cached_bg_thumb
            .as_ref()
            .filter(|(m, p, _)| *m == self.config.background.mode && p == &self.config.background.source)
            .and_then(|(_, _, bytes)| bytes.as_deref());
        crate::render::background::extract_background_material_hex_cached(&self.config, rgba)
    }

    pub fn refresh_material_track_colors(&mut self) {
        if self.config.visual.auto_track_colors {
            let pal = self.extract_material_hex_from_cache();
            self.config.visual.track_colors = pal.to_vec();
        }
    }

    pub fn force_reextract_material_colors(&mut self) {
        self.config.visual.auto_track_colors = true;
        let pal = self.extract_material_hex_from_cache();
        self.config.visual.track_colors = pal.to_vec();
        self.status = format!(
            "已按 Material [{}] 从背景提取 6 组轨道配色",
            self.config.visual.material_style.label()
        );
    }

    pub fn apply_hex_color(&mut self, slot: usize, raw: &str) -> bool {
        let Some(hex) = normalize_hex_rgb(raw) else {
            self.status = "色号格式无效：请输入 6 位 16 进制色号（例如 #F4A6B8 或 F4A6B8）".into();
            return false;
        };
        if slot == 6 {
            self.config.visual.progress_bar_color = hex.clone();
            self.status = format!("已更新进度条色彩 -> {hex}");
        } else {
            self.ensure_six_track_colors();
            if let Some(target) = self.config.visual.track_colors.get_mut(slot) {
                *target = hex.clone();
            }
            self.config.visual.auto_track_colors = false;
            self.status = format!(
                "已自定义轨道色 {:02} -> {hex}（已切换为手动/微调色板，按 G 可重新从背景取色）",
                slot + 1
            );
        }
        true
    }

    pub fn nudge_selected_color(&mut self, dir: i32) {
        let cur = self.color_hex_at(self.color_field);
        if let Some(next) = nudge_hex_lightness(&cur, (dir as f32) * 0.035) {
            if self.color_field == 6 {
                self.config.visual.progress_bar_color = next.clone();
                self.status = format!("已微调进度条亮度 -> {next}");
            } else {
                self.ensure_six_track_colors();
                if let Some(target) = self.config.visual.track_colors.get_mut(self.color_field) {
                    *target = next.clone();
                }
                self.config.visual.auto_track_colors = false;
                self.status = format!(
                    "已微调轨道色 {:02} 亮度 -> {next}（已切换为手动/微调色板）",
                    self.color_field + 1
                );
            }
        }
    }

    pub fn rescan_files(&mut self) {
        ensure_directories();
        self.cached_main_midi = None;
        self.cached_sep_midi = None;
        self.cached_bg_thumb = None;
        self.midi_files = scan_files(MIDI_DIRS, MIDI_EXTS);
        self.audio_files = scan_files(AUDIO_DIRS, AUDIO_EXTS);
        self.bg_files = scan_files(BG_DIRS, BG_EXTS);
        self.font_files = scan_files(FONT_DIRS, FONT_EXTS);

        // Keep MIDI selection in sync
        if let Some(pos) = self.midi_files.iter().position(|p| p == &self.config.general.midi) {
            self.midi_list_state.select(Some(pos));
        } else if !self.midi_files.is_empty() && self.midi_list_state.selected().is_none() {
            self.midi_list_state.select(Some(0));
        }

        // Keep Audio selection in sync
        if self.config.general.audio.as_os_str().is_empty() {
            self.audio_list_state.select(Some(0));
        } else if let Some(pos) = self.audio_files.iter().position(|p| p == &self.config.general.audio) {
            self.audio_list_state.select(Some(pos + 1));
        } else if self.audio_list_state.selected().is_none() {
            self.audio_list_state.select(Some(0));
        }

        // Keep Background selection in sync
        if self.config.background.source.as_os_str().is_empty() {
            self.bg_list_state.select(Some(0));
        } else if let Some(pos) = self.bg_files.iter().position(|p| p == &self.config.background.source) {
            self.bg_list_state.select(Some(pos + 1));
        } else if let Some(pos) = self.bg_files.iter().position(|p| p.file_name() == self.config.background.source.file_name()) {
            self.bg_list_state.select(Some(pos + 1));
        } else if self.bg_list_state.selected().is_none() {
            self.bg_list_state.select(Some(0));
        }

        if self.config.percussion.midi.as_os_str().is_empty() {
            self.perc_midi_state.select(Some(0));
        } else if let Some(pos) = self
            .midi_files
            .iter()
            .position(|p| p == &self.config.percussion.midi)
        {
            self.perc_midi_state.select(Some(pos + 1));
        } else if self.perc_midi_state.selected().is_none() {
            self.perc_midi_state.select(Some(0));
        }
        self.reload_perc_tracks();

        self.status = format!(
            "目录刷新成功！发现 {} 个 MIDI (midi/)，{} 个音频 (audio/)，{} 个背景素材 (background/)。",
            self.midi_files.len(),
            self.audio_files.len(),
            self.bg_files.len()
        );
    }

    pub fn save_config(&mut self) -> Result<()> {
        let s = toml::to_string_pretty(&self.config)?;
        fs::write("config.toml", s)?;
        self.status = "已成功将设置保存至当前目录下的 config.toml".into();
        Ok(())
    }
}

fn scan_files(dirs: &[&str], extensions: &[&str]) -> Vec<PathBuf> {
    ensure_directories();
    let mut results = Vec::new();
    for d in dirs {
        let path = Path::new(d);
        if !path.exists() {
            continue;
        }
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file()
                    && let Some(ext) = p.extension().and_then(|s| s.to_str())
                    && extensions.iter().any(|&e| e.eq_ignore_ascii_case(ext))
                {
                    results.push(p);
                }
            }
        }
    }
    results.sort();
    results.dedup();
    results
}

pub type TuiTerminal = Terminal<CrosstermBackend<io::Stdout>>;

pub fn run(initial_config: Config) -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = TuiApp::new(initial_config);

    let res = run_loop(&mut terminal, &mut app);

    disable_raw_mode()?;
    execute!(
        io::stdout(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;

    if let Err(err) = res {
        eprintln!("TUI error: {err:?}");
    }

    Ok(())
}

fn run_loop(
    terminal: &mut TuiTerminal,
    app: &mut TuiApp,
) -> Result<()> {
    loop {
        terminal.draw(|f| ui(f, app))?;

        if event::poll(std::time::Duration::from_millis(50))?
            && let Event::Key(key) = event::read()?
        {
            if key.kind != KeyEventKind::Press {
                continue;
            }

                // Modal dialog handling
                if app.info_modal.is_some() {
                    if key.code == KeyCode::Esc || key.code == KeyCode::Enter || key.code == KeyCode::Char('q') {
                        app.info_modal = None;
                    }
                    continue;
                }

                if let Some((title, buffer)) = app.prompt_modal.as_mut() {
                    match key.code {
                        KeyCode::Esc => {
                            app.prompt_modal = None;
                        }
                        KeyCode::Enter => {
                            let val = buffer.clone();
                            let t = title.clone();
                            app.prompt_modal = None;
                            handle_prompt_confirm(app, &t, &val, terminal)?;
                        }
                        KeyCode::Backspace => {
                            buffer.pop();
                        }
                        KeyCode::Char(c) => {
                            buffer.push(c);
                        }
                        _ => {}
                    }
                    continue;
                }

                // If editing an inline field
                if app.editing {
                    match key.code {
                        KeyCode::Esc => {
                            app.editing = false;
                        }
                        KeyCode::Enter => {
                            apply_edit(app);
                            app.editing = false;
                        }
                        KeyCode::Backspace => {
                            app.edit_buffer.pop();
                        }
                        KeyCode::Char(c) => {
                            app.edit_buffer.push(c);
                        }
                        _ => {}
                    }
                    continue;
                }

                // Global navigation keys
                match key.code {
                    KeyCode::Char('q') if key.modifiers.contains(KeyModifiers::CONTROL) || !app.editing => {
                        return Ok(());
                    }
                    KeyCode::Esc => {
                        return Ok(());
                    }
                    KeyCode::Tab => {
                        app.active_pane = match (app.setting_tab, app.active_pane) {
                            (SettingTab::General, ActivePane::Settings) => ActivePane::MidiList,
                            (SettingTab::General, ActivePane::MidiList) => ActivePane::AudioList,
                            (SettingTab::General, ActivePane::AudioList) => ActivePane::Settings,
                            (SettingTab::Background, ActivePane::Settings) => ActivePane::BgList,
                            (SettingTab::Background, ActivePane::BgList) => ActivePane::Settings,
                            (SettingTab::Visual, ActivePane::Settings) => ActivePane::ColorPalette,
                            (SettingTab::Visual, ActivePane::ColorPalette) => ActivePane::Settings,
                            (SettingTab::Percussion, ActivePane::Settings) => ActivePane::PercTrackList,
                            (SettingTab::Percussion, ActivePane::PercTrackList) => ActivePane::PercMidiList,
                            (SettingTab::Percussion, ActivePane::PercMidiList) => ActivePane::Settings,
                            (SettingTab::Tracks, ActivePane::Settings) => ActivePane::TrackFilterList,
                            (SettingTab::Tracks, ActivePane::TrackFilterList) => ActivePane::Settings,
                            _ => ActivePane::Settings,
                        };
                    }
                    KeyCode::BackTab => {
                        app.active_pane = match (app.setting_tab, app.active_pane) {
                            (SettingTab::General, ActivePane::Settings) => ActivePane::AudioList,
                            (SettingTab::General, ActivePane::AudioList) => ActivePane::MidiList,
                            (SettingTab::General, ActivePane::MidiList) => ActivePane::Settings,
                            (SettingTab::Background, ActivePane::Settings) => ActivePane::BgList,
                            (SettingTab::Background, ActivePane::BgList) => ActivePane::Settings,
                            (SettingTab::Visual, ActivePane::Settings) => ActivePane::ColorPalette,
                            (SettingTab::Visual, ActivePane::ColorPalette) => ActivePane::Settings,
                            (SettingTab::Percussion, ActivePane::Settings) => ActivePane::PercMidiList,
                            (SettingTab::Percussion, ActivePane::PercMidiList) => ActivePane::PercTrackList,
                            (SettingTab::Percussion, ActivePane::PercTrackList) => ActivePane::Settings,
                            (SettingTab::Tracks, ActivePane::Settings) => ActivePane::TrackFilterList,
                            (SettingTab::Tracks, ActivePane::TrackFilterList) => ActivePane::Settings,
                            _ => ActivePane::Settings,
                        };
                    }
                    KeyCode::Char('1') => {
                        app.setting_tab = SettingTab::General;
                        app.active_pane = ActivePane::Settings;
                    }
                    KeyCode::Char('2') => {
                        app.setting_tab = SettingTab::Background;
                        app.active_pane = ActivePane::Settings;
                    }
                    KeyCode::Char('v') | KeyCode::Char('V') => {
                        app.setting_tab = SettingTab::Visual;
                        app.active_pane = ActivePane::Settings;
                    }
                    KeyCode::Char('k') | KeyCode::Char('K') => {
                        app.setting_tab = SettingTab::Percussion;
                        app.active_pane = ActivePane::Settings;
                        app.reload_perc_tracks();
                    }
                    KeyCode::Char('t') | KeyCode::Char('T') => {
                        app.setting_tab = SettingTab::Tracks;
                        app.active_pane = ActivePane::Settings;
                        app.reload_perc_tracks();
                    }
                    KeyCode::Char('3') => {
                        match app.setting_tab {
                            SettingTab::General => app.active_pane = ActivePane::MidiList,
                            SettingTab::Background => app.active_pane = ActivePane::BgList,
                            SettingTab::Percussion => app.active_pane = ActivePane::PercTrackList,
                            SettingTab::Visual => app.active_pane = ActivePane::ColorPalette,
                            SettingTab::Tracks => app.active_pane = ActivePane::TrackFilterList,
                        }
                    }
                    KeyCode::Char('g') | KeyCode::Char('G') if app.setting_tab == SettingTab::Visual => {
                        app.force_reextract_material_colors();
                    }
                    KeyCode::Char('4') => {
                        match app.setting_tab {
                            SettingTab::General => app.active_pane = ActivePane::AudioList,
                            SettingTab::Background => app.active_pane = ActivePane::BgList,
                            SettingTab::Percussion => app.active_pane = ActivePane::PercMidiList,
                            SettingTab::Visual | SettingTab::Tracks => {}
                        }
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') | KeyCode::F(5) => {
                        app.rescan_files();
                    }
                    KeyCode::Char('p') | KeyCode::Char('P') => {
                        // Launch Bevy Preview
                        run_preview(terminal, app)?;
                    }
                    KeyCode::Char('e') | KeyCode::Char('E') => {
                        // Launch Offline Export MP4
                        run_export(terminal, app)?;
                    }
                    KeyCode::Char('d') | KeyCode::Char('D') => {
                        // Dump frame prompt
                        app.prompt_modal = Some((
                            "导出单帧 PNG (输入0开始的帧序号):".into(),
                            "100".into(),
                        ));
                    }
                    KeyCode::Char('i') | KeyCode::Char('I') => {
                        // Inspect MIDI
                        inspect_modal(app);
                    }
                    KeyCode::Char('s') | KeyCode::Char('S') => {
                        let _ = app.save_config();
                    }
                    // Pane-specific keys
                    _ => {
                        match app.active_pane {
                            ActivePane::Settings => handle_settings_keys(app, key.code),
                            ActivePane::MidiList => handle_midi_list_keys(app, key.code),
                            ActivePane::AudioList => handle_audio_list_keys(app, key.code),
                            ActivePane::BgList => handle_bg_list_keys(app, key.code),
                            ActivePane::ColorPalette => handle_color_palette_keys(app, key.code),
                            ActivePane::PercTrackList => handle_perc_track_keys(app, key.code),
                            ActivePane::PercMidiList => handle_perc_midi_keys(app, key.code),
                            ActivePane::TrackFilterList => handle_track_filter_keys(app, key.code),
                        }
                    }
                }
        }
    }
}

fn handle_settings_keys(app: &mut TuiApp, code: KeyCode) {
    match code {
        KeyCode::Up => {
            match app.setting_tab {
                SettingTab::General => {
                    if app.general_field > 0 {
                        app.general_field -= 1;
                    }
                }
                SettingTab::Background => {
                    if app.bg_field > 0 {
                        app.bg_field -= 1;
                    }
                }
                SettingTab::Visual => {
                    if app.visual_field > 0 {
                        app.visual_field -= 1;
                    }
                }
                SettingTab::Percussion => {
                    if app.perc_field > 0 {
                        app.perc_field -= 1;
                    }
                }
                SettingTab::Tracks => {
                    if app.track_field > 0 {
                        app.track_field -= 1;
                    }
                }
            }
        }
        KeyCode::Down => {
            match app.setting_tab {
                SettingTab::General => {
                    if app.general_field < 10 {
                        app.general_field += 1;
                    }
                }
                SettingTab::Background => {
                    if app.bg_field < 4 {
                        app.bg_field += 1;
                    }
                }
                SettingTab::Visual => {
                    if app.visual_field < 10 {
                        app.visual_field += 1;
                    }
                }
                SettingTab::Percussion => {
                    if app.perc_field < 6 {
                        app.perc_field += 1;
                    }
                }
                SettingTab::Tracks => {
                    if app.track_field < 4 {
                        app.track_field += 1;
                    }
                }
            }
        }
        KeyCode::Left => {
            adjust_setting(app, -1);
        }
        KeyCode::Right => {
            adjust_setting(app, 1);
        }
        KeyCode::Enter => {
            if app.setting_tab == SettingTab::General && app.general_field == 0 {
                app.active_pane = ActivePane::MidiList;
                return;
            }
            if app.setting_tab == SettingTab::General && app.general_field == 1 {
                app.active_pane = ActivePane::AudioList;
                return;
            }
            if app.setting_tab == SettingTab::Background && app.bg_field == 1 {
                app.active_pane = ActivePane::BgList;
                return;
            }
            if app.setting_tab == SettingTab::Percussion && app.perc_field == 1 {
                app.active_pane = ActivePane::PercMidiList;
                return;
            }
            start_edit(app);
        }
        _ => {}
    }
}

fn handle_midi_list_keys(app: &mut TuiApp, code: KeyCode) {
    match code {
        KeyCode::Up => {
            if let Some(selected) = app.midi_list_state.selected()
                && selected > 0
            {
                app.midi_list_state.select(Some(selected - 1));
            }
        }
        KeyCode::Down => {
            if let Some(selected) = app.midi_list_state.selected()
                && selected + 1 < app.midi_files.len()
            {
                app.midi_list_state.select(Some(selected + 1));
            }
        }
        KeyCode::Enter => {
            app.load_selected_midi();
        }
        _ => {}
    }
}

fn handle_audio_list_keys(app: &mut TuiApp, code: KeyCode) {
    match code {
        KeyCode::Up => {
            if let Some(selected) = app.audio_list_state.selected()
                && selected > 0
            {
                app.audio_list_state.select(Some(selected - 1));
            }
        }
        KeyCode::Down => {
            let total = app.audio_files.len() + 1;
            if let Some(selected) = app.audio_list_state.selected()
                && selected + 1 < total
            {
                app.audio_list_state.select(Some(selected + 1));
            }
        }
        KeyCode::Enter => {
            app.load_selected_audio();
        }
        _ => {}
    }
}

fn handle_bg_list_keys(app: &mut TuiApp, code: KeyCode) {
    match code {
        KeyCode::Up => {
            if let Some(selected) = app.bg_list_state.selected()
                && selected > 0
            {
                app.bg_list_state.select(Some(selected - 1));
            }
        }
        KeyCode::Down => {
            let total = app.bg_files.len() + 1;
            if let Some(selected) = app.bg_list_state.selected()
                && selected + 1 < total
            {
                app.bg_list_state.select(Some(selected + 1));
            }
        }
        KeyCode::Enter => {
            app.load_selected_bg();
        }
        _ => {}
    }
}

fn handle_perc_track_keys(app: &mut TuiApp, code: KeyCode) {
    match code {
        KeyCode::Up => {
            if let Some(selected) = app.perc_track_state.selected()
                && selected > 0
            {
                app.perc_track_state.select(Some(selected - 1));
            }
        }
        KeyCode::Down => {
            if let Some(selected) = app.perc_track_state.selected()
                && selected + 1 < app.perc_tracks.len()
            {
                app.perc_track_state.select(Some(selected + 1));
            }
        }
        KeyCode::Left => app.step_selected_perc_track(-1),
        KeyCode::Right | KeyCode::Enter => app.step_selected_perc_track(1),
        KeyCode::Char('x') | KeyCode::Char('X') => app.toggle_selected_perc_track_ignored(),
        _ => {}
    }
}

fn handle_track_filter_keys(app: &mut TuiApp, code: KeyCode) {
    match code {
        KeyCode::Up => {
            if let Some(selected) = app.track_filter_state.selected()
                && selected > 0
            {
                app.track_filter_state.select(Some(selected - 1));
            }
        }
        KeyCode::Down => {
            if let Some(selected) = app.track_filter_state.selected()
                && selected + 1 < app.main_tracks.len()
            {
                app.track_filter_state.select(Some(selected + 1));
            }
        }
        KeyCode::Left | KeyCode::Right | KeyCode::Enter | KeyCode::Char(' ') => {
            app.toggle_selected_main_track_ignored();
        }
        KeyCode::Char('a') | KeyCode::Char('A') => {
            app.discard_detected_main_duplicates();
        }
        KeyCode::Char('c') | KeyCode::Char('C') => {
            app.restore_all_main_tracks();
        }
        _ => {}
    }
}

fn handle_perc_midi_keys(app: &mut TuiApp, code: KeyCode) {
    match code {
        KeyCode::Up => {
            if let Some(selected) = app.perc_midi_state.selected()
                && selected > 0
            {
                app.perc_midi_state.select(Some(selected - 1));
            }
        }
        KeyCode::Down => {
            let total = app.midi_files.len() + 1;
            if let Some(selected) = app.perc_midi_state.selected()
                && selected + 1 < total
            {
                app.perc_midi_state.select(Some(selected + 1));
            }
        }
        KeyCode::Enter => {
            app.load_selected_perc_midi();
        }
        _ => {}
    }
}

fn handle_color_palette_keys(app: &mut TuiApp, code: KeyCode) {
    match code {
        KeyCode::Up => {
            if app.color_field > 0 {
                app.color_field -= 1;
            }
        }
        KeyCode::Down => {
            if app.color_field < 6 {
                app.color_field += 1;
            }
        }
        KeyCode::Left => app.nudge_selected_color(-1),
        KeyCode::Right => app.nudge_selected_color(1),
        KeyCode::Enter => {
            app.editing = true;
            app.edit_buffer = app.color_hex_at(app.color_field);
        }
        _ => {}
    }
}

fn cycle_font_path(cur: &Path, available: &[PathBuf], dir: i32) -> PathBuf {
    if available.is_empty() {
        return PathBuf::new();
    }
    let total = available.len() + 1;
    let cur_idx = if cur.as_os_str().is_empty() {
        0
    } else {
        available.iter().position(|p| p == cur).map_or(0, |i| i + 1)
    };
    let next_idx = (cur_idx as isize + dir.signum() as isize).rem_euclid(total as isize) as usize;
    if next_idx == 0 {
        PathBuf::new()
    } else {
        available[next_idx - 1].clone()
    }
}

fn step_rounded(cur: f32, step: f32, dir: i32, scale: f32, min: f32, max: f32) -> f32 {
    let next = cur + (dir as f32) * step;
    ((next * scale).round() / scale).clamp(min, max)
}

fn adjust_setting(app: &mut TuiApp, dir: i32) {
    match app.setting_tab {
        SettingTab::General => match app.general_field {
            2 => {
                // BPM adjustment (+- 5)
                let cur = app.config.general.bpm.unwrap_or(120.0);
                let next = (cur + (dir as f64) * 5.0).clamp(20.0, 400.0);
                app.config.general.bpm = Some(next);
            }
            5 => {
                // Bars per page (1..16)
                let cur = app.config.general.bars_per_page as i32;
                let next = (cur + dir).clamp(1, 16) as u32;
                app.config.general.bars_per_page = next;
            }
            6 => {
                // Aspect ratio preset cycle while preserving current resolution tier
                let (w, h) = (app.config.general.width, app.config.general.height);
                let (cur_aspect, tier) = AspectPreset::infer(w, h);
                let next_aspect = match cur_aspect {
                    Some(a) => a.cycle(dir),
                    None => {
                        if dir >= 0 {
                            AspectPreset::Ratio16x9
                        } else {
                            AspectPreset::Ratio21x9
                        }
                    }
                };
                let (nw, nh) = next_aspect.resolution(tier);
                app.config.general.width = nw;
                app.config.general.height = nh;
            }
            7 => {
                // Quality tier cycle (720p <-> 1080p <-> 2K <-> 4K) while preserving current aspect ratio
                let (w, h) = (app.config.general.width, app.config.general.height);
                let (_, cur_tier) = AspectPreset::infer(w, h);
                let next_tier = cur_tier.cycle(dir);
                let (nw, nh) = scale_dimensions_for_tier(w, h, next_tier);
                app.config.general.width = nw;
                app.config.general.height = nh;
            }
            8 => {
                // FPS preset cycle (30 <-> 60 <-> 120 <-> 144)
                let cur = app.config.general.fps;
                let idx = FPS_PRESETS.iter().position(|&f| f == cur);
                let next_idx = match idx {
                    Some(i) => {
                        let len = FPS_PRESETS.len() as i32;
                        ((i as i32 + dir).rem_euclid(len)) as usize
                    }
                    None => {
                        if dir > 0 {
                            FPS_PRESETS.iter().position(|&f| f > cur).unwrap_or(0)
                        } else {
                            FPS_PRESETS.iter().rposition(|&f| f < cur).unwrap_or(FPS_PRESETS.len() - 1)
                        }
                    }
                };
                app.config.general.fps = FPS_PRESETS[next_idx];
            }
            9 => {
                app.config.general.latin_font_path = cycle_font_path(
                    &app.config.general.latin_font_path,
                    &app.font_files,
                    dir,
                );
            }
            10 => {
                app.config.general.font_path =
                    cycle_font_path(&app.config.general.font_path, &app.font_files, dir);
            }
            _ => {}
        },
        SettingTab::Background => match app.bg_field {
            0 => {
                // Mode
                let modes = [BgMode::Gradient, BgMode::Solid, BgMode::Image, BgMode::Video];
                let idx = modes.iter().position(|&m| m == app.config.background.mode).unwrap_or(0);
                let next_idx = ((idx as i32 + dir).rem_euclid(modes.len() as i32)) as usize;
                app.config.background.mode = modes[next_idx];
                app.refresh_material_track_colors();
            }
            2 => {
                // Fit
                let fits = [Fit::Cover, Fit::Contain, Fit::Stretch];
                let idx = fits.iter().position(|&f| f == app.config.background.fit).unwrap_or(0);
                let next_idx = ((idx as i32 + dir).rem_euclid(fits.len() as i32)) as usize;
                app.config.background.fit = fits[next_idx];
            }
            3 => {
                // Blur radius (adaptive coarse steps above 20 px, up to 200 px)
                let cur = app.config.background.blur_radius;
                let step = if cur > 40.0 || (cur >= 39.9 && dir > 0) {
                    5.0
                } else {
                    2.0
                };
                app.config.background.blur_radius = step_rounded(cur, step, dir, 10.0, 0.0, 200.0);
            }
            4 => {
                // Dim opacity
                app.config.background.dim_opacity = step_rounded(
                    app.config.background.dim_opacity,
                    0.05,
                    dir,
                    100.0,
                    0.0,
                    1.0,
                );
            }
            _ => {}
        },
        SettingTab::Visual => match app.visual_field {
            0 => {
                // Cycle visual animation presets
                let len = VISUAL_PRESETS.len();
                if len > 0 {
                    let next = match app.config.visual.matching_preset() {
                        Some(idx) => {
                            if dir >= 0 {
                                (idx + 1) % len
                            } else {
                                (idx + len - 1) % len
                            }
                        }
                        None => {
                            if dir >= 0 {
                                0
                            } else {
                                len - 1
                            }
                        }
                    };
                    let preset = &VISUAL_PRESETS[next];
                    app.config.visual.apply_preset(preset);
                    app.status = format!("已切换动效预设: {}", preset.name);
                }
            }
            1 => {
                // Note emergence speed multiplier (0.2x .. 10.0x)
                let cur = app.config.visual.note_emerge_speed;
                let step = if (dir > 0 && cur >= 2.0) || (dir < 0 && cur > 2.0) {
                    0.25
                } else {
                    0.1
                };
                app.config.visual.note_emerge_speed = step_rounded(cur, step, dir, 100.0, 0.2, 10.0);
            }
            2 => {
                // Onset pop / snap exponent (0.5 .. 8.0)
                let cur = app.config.visual.note_emerge_snap;
                let step = if (dir > 0 && cur >= 3.0) || (dir < 0 && cur > 3.0) {
                    0.2
                } else {
                    0.1
                };
                app.config.visual.note_emerge_snap = step_rounded(cur, step, dir, 10.0, 0.5, 8.0);
            }
            3 => {
                // Easing tail power (1.0 .. 20.0)
                let cur = app.config.visual.note_emerge_ease;
                let step = if (dir > 0 && cur >= 5.0) || (dir < 0 && cur > 5.0) {
                    0.5
                } else {
                    0.2
                };
                app.config.visual.note_emerge_ease = step_rounded(cur, step, dir, 10.0, 1.0, 20.0);
            }
            4 => {
                // Page exit disappearance duration in beats (0.0 .. 4.0)
                app.config.visual.note_fade_beats = step_rounded(
                    app.config.visual.note_fade_beats,
                    0.05,
                    dir,
                    100.0,
                    0.0,
                    4.0,
                );
            }
            5 => {
                // Page exit horizontal tail sweep ratio (0.0 .. 1.0)
                app.config.visual.note_exit_shrink = step_rounded(
                    app.config.visual.note_exit_shrink,
                    0.1,
                    dir,
                    10.0,
                    0.0,
                    1.0,
                );
            }
            6 => {
                // Active note bar height
                app.config.visual.note_active_height = step_rounded(
                    app.config.visual.note_active_height,
                    0.5,
                    dir,
                    10.0,
                    1.0,
                    20.0,
                );
            }
            7 => {
                // Vertical pitch spacing multiplier (0.40 .. 3.00)
                app.config.visual.note_vertical_spacing = step_rounded(
                    app.config.visual.note_vertical_spacing,
                    0.05,
                    dir,
                    100.0,
                    0.4,
                    3.0,
                );
            }
            8 => {
                // Bloom intensity
                app.config.visual.bloom_intensity = step_rounded(
                    app.config.visual.bloom_intensity,
                    0.05,
                    dir,
                    100.0,
                    0.0,
                    1.0,
                );
            }
            9 => {
                // Auto track colors toggle
                app.config.visual.auto_track_colors = !app.config.visual.auto_track_colors;
                if app.config.visual.auto_track_colors {
                    app.force_reextract_material_colors();
                } else {
                    app.status = "已切换为自定义色板（保留当前十六进制轨道色）".into();
                }
            }
            10 => {
                // Cycle Material 3 palette style and re-extract from background
                app.config.visual.material_style = app.config.visual.material_style.cycle(dir);
                app.force_reextract_material_colors();
            }
            _ => {}
        },
        SettingTab::Percussion => match app.perc_field {
            0 => {
                app.config.percussion.source = match app.config.percussion.source {
                    PercussionSource::Main => PercussionSource::Separate,
                    PercussionSource::Separate => PercussionSource::Main,
                };
                app.reload_perc_tracks();
            }
            2 => {
                app.config.percussion.auto_ch10 = !app.config.percussion.auto_ch10;
                app.recompute_track_duplicates_in_memory();
            }
            3 => {
                app.config.percussion.width_mode = match app.config.percussion.width_mode {
                    PercussionWidthMode::Rhythm => PercussionWidthMode::Note,
                    PercussionWidthMode::Note => PercussionWidthMode::Rhythm,
                };
            }
            4 => {
                app.config.percussion.trigger_mode = match app.config.percussion.trigger_mode {
                    PercussionTriggerMode::Onset => PercussionTriggerMode::Anticipate,
                    PercussionTriggerMode::Anticipate => PercussionTriggerMode::Onset,
                };
            }
            5 => {
                app.config.percussion.hide_mapped_in_roll =
                    !app.config.percussion.hide_mapped_in_roll;
            }
            6 => {
                app.config.percussion.stroke_width = step_rounded(
                    app.config.percussion.stroke_width,
                    0.1,
                    dir,
                    10.0,
                    0.5,
                    4.0,
                );
            }
            _ => {}
        },
        SettingTab::Tracks => match app.track_field {
            0 => {
                app.dup_threshold = step_rounded(app.dup_threshold, 0.05, dir, 100.0, 0.50, 1.00);
                app.recompute_track_duplicates_in_memory();
                app.status = format!("分组重叠判定灵敏度已设为: {:.0}%", app.dup_threshold * 100.0);
            }
            1 if dir > 0 => {
                app.discard_detected_group_duplicates(false);
            }
            2 if dir > 0 => {
                app.discard_detected_group_duplicates(true);
            }
            3 if dir > 0 => {
                app.discard_detected_main_duplicates();
            }
            4 if dir > 0 => {
                app.restore_all_main_tracks();
            }
            _ => {}
        },
    }
}

fn start_edit(app: &mut TuiApp) {
    match app.setting_tab {
        SettingTab::General => {
            match app.general_field {
                0 => {
                    app.active_pane = ActivePane::MidiList;
                }
                1 => {
                    app.active_pane = ActivePane::AudioList;
                }
                2 => {
                    app.editing = true;
                    app.edit_buffer = app.config.general.bpm.map_or("auto".into(), |b| format!("{b:.1}"));
                }
                3 => {
                    app.editing = true;
                    app.edit_buffer = app.config.general.title.clone();
                }
                4 => {
                    app.editing = true;
                    app.edit_buffer = app.config.general.artist.clone();
                }
                5 => {
                    app.editing = true;
                    app.edit_buffer = app.config.general.bars_per_page.to_string();
                }
                6 => {
                    app.editing = true;
                    let (aspect, _) =
                        AspectPreset::infer(app.config.general.width, app.config.general.height);
                    app.edit_buffer = aspect
                        .map(|a| a.short_tag().to_string())
                        .unwrap_or_else(|| {
                            format!("{}:{}", app.config.general.width, app.config.general.height)
                        });
                }
                7 => {
                    app.editing = true;
                    app.edit_buffer = format!("{}x{}", app.config.general.width, app.config.general.height);
                }
                8 => {
                    app.editing = true;
                    app.edit_buffer = app.config.general.fps.to_string();
                }
                9 => {
                    app.editing = true;
                    app.edit_buffer = if app.config.general.latin_font_path.as_os_str().is_empty() {
                        "auto".into()
                    } else {
                        app.config.general.latin_font_path.to_string_lossy().into_owned()
                    };
                }
                10 => {
                    app.editing = true;
                    app.edit_buffer = if app.config.general.font_path.as_os_str().is_empty() {
                        "auto".into()
                    } else {
                        app.config.general.font_path.to_string_lossy().into_owned()
                    };
                }
                _ => {}
            }
        }
        SettingTab::Background => {
            match app.bg_field {
                1 => {
                    app.active_pane = ActivePane::BgList;
                }
                3 => {
                    app.editing = true;
                    app.edit_buffer = format!("{:.1}", app.config.background.blur_radius);
                }
                4 => {
                    app.editing = true;
                    app.edit_buffer = format!("{:.2}", app.config.background.dim_opacity);
                }
                _ => {
                    adjust_setting(app, 1);
                }
            }
        }
        SettingTab::Visual => {
            match app.visual_field {
                0 => {
                    adjust_setting(app, 1);
                }
                1 => {
                    app.editing = true;
                    app.edit_buffer = format!("{:.2}", app.config.visual.note_emerge_speed);
                }
                2 => {
                    app.editing = true;
                    app.edit_buffer = format!("{:.2}", app.config.visual.note_emerge_snap);
                }
                3 => {
                    app.editing = true;
                    app.edit_buffer = format!("{:.2}", app.config.visual.note_emerge_ease);
                }
                4 => {
                    app.editing = true;
                    app.edit_buffer = format!("{:.2}", app.config.visual.note_fade_beats);
                }
                5 => {
                    app.editing = true;
                    app.edit_buffer = format!("{:.2}", app.config.visual.note_exit_shrink);
                }
                6 => {
                    app.editing = true;
                    app.edit_buffer = format!("{:.1}", app.config.visual.note_active_height);
                }
                7 => {
                    app.editing = true;
                    app.edit_buffer = format!("{:.2}", app.config.visual.note_vertical_spacing);
                }
                8 => {
                    app.editing = true;
                    app.edit_buffer = format!("{:.2}", app.config.visual.bloom_intensity);
                }
                9 | 10 => {
                    adjust_setting(app, 1);
                }
                _ => {}
            }
        }
        SettingTab::Percussion => match app.perc_field {
            1 => {
                app.active_pane = ActivePane::PercMidiList;
            }
            6 => {
                app.editing = true;
                app.edit_buffer = format!("{:.1}", app.config.percussion.stroke_width);
            }
            _ => adjust_setting(app, 1),
        },
        SettingTab::Tracks => match app.track_field {
            0 => {
                app.active_pane = ActivePane::TrackFilterList;
            }
            1 => {
                app.discard_detected_group_duplicates(false);
            }
            2 => {
                app.discard_detected_group_duplicates(true);
            }
            3 => {
                app.discard_detected_main_duplicates();
            }
            4 => {
                app.restore_all_main_tracks();
            }
            _ => {}
        },
    }
}

fn apply_edit(app: &mut TuiApp) {
    if app.active_pane == ActivePane::ColorPalette {
        let raw = app.edit_buffer.clone();
        app.apply_hex_color(app.color_field, &raw);
        return;
    }
    let buf = app.edit_buffer.trim();
    match app.setting_tab {
        SettingTab::General => match app.general_field {
            0 => {
                app.config.general.midi = PathBuf::from(buf);
                app.reload_perc_tracks();
            }
            1 => app.config.general.audio = PathBuf::from(buf),
            2 => {
                if buf.eq_ignore_ascii_case("auto") || buf.is_empty() {
                    app.config.general.bpm = None;
                } else if let Ok(b) = buf.parse::<f64>()
                    && b > 0.0
                {
                    app.config.general.bpm = Some(b);
                }
            }
            3 => app.config.general.title = buf.to_string(),
            4 => app.config.general.artist = buf.to_string(),
            5 => {
                if let Ok(v) = buf.parse::<u32>() {
                    app.config.general.bars_per_page = v.clamp(1, 16);
                }
            }
            6 => {
                let (_, tier) =
                    AspectPreset::infer(app.config.general.width, app.config.general.height);
                if let Some(aspect) = AspectPreset::from_str_flexible(buf) {
                    let (nw, nh) = aspect.resolution(tier);
                    app.config.general.width = nw;
                    app.config.general.height = nh;
                } else {
                    let parts: Vec<&str> = buf
                        .split([':', '/', 'x', 'X', ' '])
                        .filter(|s| !s.is_empty())
                        .collect();
                    if parts.len() == 2
                        && let (Ok(rw), Ok(rh)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>())
                        && let Some((nw, nh)) = dimensions_for_ratio_pair(rw, rh, tier)
                    {
                        app.config.general.width = nw;
                        app.config.general.height = nh;
                    }
                }
            }
            7 => {
                let (w, h) = (app.config.general.width, app.config.general.height);
                let (cur_aspect, cur_tier) = AspectPreset::infer(w, h);
                let lower = buf.to_ascii_lowercase();
                if let Some(aspect) = AspectPreset::from_str_flexible(buf) {
                    let (nw, nh) = aspect.resolution(cur_tier);
                    app.config.general.width = nw;
                    app.config.general.height = nh;
                } else if lower.contains("4k") || lower == "2160" || lower == "2160p" {
                    let (nw, nh) = cur_aspect.map_or_else(
                        || scale_dimensions_for_tier(w, h, ResolutionTier::K4),
                        |a| a.resolution(ResolutionTier::K4),
                    );
                    app.config.general.width = nw;
                    app.config.general.height = nh;
                } else if lower.contains("2k") || lower == "1440" || lower == "1440p" || lower == "qhd" {
                    let (nw, nh) = cur_aspect.map_or_else(
                        || scale_dimensions_for_tier(w, h, ResolutionTier::K2),
                        |a| a.resolution(ResolutionTier::K2),
                    );
                    app.config.general.width = nw;
                    app.config.general.height = nh;
                } else if lower.contains("1080") || lower == "fhd" {
                    let (nw, nh) = cur_aspect.map_or_else(
                        || scale_dimensions_for_tier(w, h, ResolutionTier::P1080),
                        |a| a.resolution(ResolutionTier::P1080),
                    );
                    app.config.general.width = nw;
                    app.config.general.height = nh;
                } else if lower.contains("720") || lower == "hd" {
                    let (nw, nh) = cur_aspect.map_or_else(
                        || scale_dimensions_for_tier(w, h, ResolutionTier::P720),
                        |a| a.resolution(ResolutionTier::P720),
                    );
                    app.config.general.width = nw;
                    app.config.general.height = nh;
                } else {
                    let parts: Vec<&str> = buf
                        .split(['x', 'X', '*', ' ', ','])
                        .filter(|s| !s.is_empty())
                        .collect();
                    if parts.len() == 2
                        && let (Ok(pw), Ok(ph)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>())
                        && pw >= 320
                        && ph >= 240
                    {
                        app.config.general.width = round_even_dimension(pw);
                        app.config.general.height = round_even_dimension(ph);
                    }
                }
            }
            8 => {
                if let Ok(v) = buf.parse::<u32>() {
                    app.config.general.fps = v.clamp(15, 240);
                }
            }
            9 | 10 => {
                let raw = buf.trim_matches('"').trim_matches('\'').trim();
                let target = if app.general_field == 9 {
                    &mut app.config.general.latin_font_path
                } else {
                    &mut app.config.general.font_path
                };
                if raw.is_empty() || raw.eq_ignore_ascii_case("auto") {
                    *target = PathBuf::new();
                } else {
                    let candidate = PathBuf::from(raw);
                    let valid_ext = candidate
                        .extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("ttf") || e.eq_ignore_ascii_case("otf"));
                    if valid_ext {
                        *target = candidate;
                    } else {
                        app.status = "字体路径需为 .ttf 或 .otf 文件（输入 auto 恢复默认字体）".into();
                    }
                }
            }
            _ => {}
        },
        SettingTab::Background => match app.bg_field {
            1 => {
                app.config.background.source = PathBuf::from(buf);
                app.refresh_material_track_colors();
            }
            3 => {
                if let Ok(v) = buf.parse::<f32>()
                    && v.is_finite()
                {
                    app.config.background.blur_radius = v.clamp(0.0, 200.0);
                }
            }
            4 => {
                if let Ok(v) = buf.parse::<f32>()
                    && v.is_finite()
                {
                    app.config.background.dim_opacity = v.clamp(0.0, 1.0);
                }
            }
            _ => {}
        },
        SettingTab::Visual => match app.visual_field {
            1 => {
                if let Ok(v) = buf.trim_end_matches(['x', 'X']).trim().parse::<f32>()
                    && v.is_finite()
                    && v > 0.0
                {
                    app.config.visual.note_emerge_speed = v.clamp(0.1, 20.0);
                }
            }
            2 => {
                if let Ok(v) = buf.parse::<f32>()
                    && v.is_finite()
                    && v > 0.0
                {
                    app.config.visual.note_emerge_snap = v.clamp(0.2, 12.0);
                }
            }
            3 => {
                if let Ok(v) = buf.parse::<f32>()
                    && v.is_finite()
                    && v > 0.0
                {
                    app.config.visual.note_emerge_ease = v.clamp(0.2, 30.0);
                }
            }
            4 => {
                let raw = buf
                    .trim_end_matches("beats")
                    .trim_end_matches("beat")
                    .trim_end_matches('拍')
                    .trim();
                if let Ok(v) = raw.parse::<f32>()
                    && v.is_finite()
                    && v >= 0.0
                {
                    app.config.visual.note_fade_beats = v.clamp(0.0, 8.0);
                }
            }
            5 => {
                let parsed = if let Some(pct) = buf.strip_suffix('%') {
                    pct.trim().parse::<f32>().map(|v| v / 100.0)
                } else {
                    buf.parse::<f32>()
                };
                if let Ok(v) = parsed
                    && v.is_finite()
                {
                    app.config.visual.note_exit_shrink = v.clamp(0.0, 1.0);
                }
            }
            6 => {
                if let Ok(v) = buf.trim_end_matches("px").trim().parse::<f32>()
                    && v.is_finite()
                    && v > 0.0
                {
                    app.config.visual.note_active_height = v.clamp(0.5, 30.0);
                }
            }
            7 => {
                let raw = buf
                    .trim_end_matches(['x', 'X'])
                    .trim_end_matches('倍')
                    .trim();
                if let Ok(v) = raw.parse::<f32>()
                    && v.is_finite()
                    && v > 0.0
                {
                    app.config.visual.note_vertical_spacing = v.clamp(0.4, 3.5);
                }
            }
            8 => {
                if let Ok(v) = buf.parse::<f32>()
                    && v.is_finite()
                {
                    app.config.visual.bloom_intensity = v.clamp(0.0, 2.0);
                }
            }
            _ => {}
        },
        SettingTab::Percussion => {
            if app.perc_field == 6
                && let Ok(v) = buf.trim_end_matches("px").trim().parse::<f32>()
                && v.is_finite()
                && v > 0.0
            {
                app.config.percussion.stroke_width = v.clamp(0.4, 6.0);
            }
        }
        SettingTab::Tracks => {}
    }
}

fn inspect_modal(app: &mut TuiApp) {
    if app.config.general.midi.as_os_str().is_empty() {
        app.status = "请先在右侧选择或在设置中指定 MIDI 文件！".into();
        return;
    }
    match MidiSong::load_with_bpm(
        &app.config.general.midi,
        app.config.general.ignore_percussion_ch10,
        app.config.general.bpm,
    ) {
        Ok(song) => {
            let mut lines = Vec::new();
            lines.push(format!("文件路径: {}", app.config.general.midi.display()));
            lines.push(format!("SMF 格式: SMF {}", song.format));
            lines.push(format!("歌曲时长: {:.2} 秒 ({} ticks)", song.duration_sec, song.end_tick));
            lines.push(format!("音符总数: {}  |  事件总数: {}", song.notes.len(), song.events.len()));
            lines.push(format!("音轨数量: {} 条 (有效演奏轨: {} 条)", song.tracks.len(), song.tracks.iter().filter(|t| t.is_effective()).count()));
            lines.push(format!("全曲音域: {:?}", song.pitch_range));
            if let Some(bpm) = app.config.general.bpm {
                lines.push(format!("自定义 BPM: {:.1} BPM", bpm));
            } else if let Some(first_tempo) = song.timing.tempos.first() {
                lines.push(format!("原始基准 BPM: {:.1} BPM", 60_000_000.0 / first_tempo.micros_per_quarter as f64));
            }
            lines.push(format!("单版小节数: {} 小节", app.config.general.bars_per_page));
            lines.push(format!(
                "画面比例: {}",
                aspect_display(app.config.general.width, app.config.general.height)
            ));
            lines.push(format!("输出画质规格: {} @ {} fps", resolution_label(app.config.general.width, app.config.general.height), app.config.general.fps));
            if !app.config.general.ignored_tracks.is_empty() {
                let tags: Vec<String> = app
                    .config
                    .general
                    .ignored_tracks
                    .iter()
                    .map(|t| format!("Track {t:02}"))
                    .collect();
                lines.push(format!("手动舍弃轨道: {}", tags.join(", ")));
            }
            lines.push("".into());
            lines.push("音轨列表:".into());
            for (i, t) in song.tracks.iter().enumerate() {
                let mark = if app.config.is_track_ignored(i) {
                    " [已舍弃]"
                } else {
                    ""
                };
                lines.push(format!("  [{:02}] {} ({} 个事件){mark}", i + 1, if t.name.is_empty() { "(未命名音轨)" } else { &t.name }, t.event_count));
            }
            lines.push("".into());
            lines.push("按 [Enter] 或 [Esc] 关闭此弹窗".into());
            app.info_modal = Some(("MIDI 详细结构与时钟分析".into(), lines));
        }
        Err(e) => {
            app.status = format!("分析失败: {e}");
        }
    }
}

fn spawn_subcommand(cfg: &Config, subcmd: &str, extra_args: &[&str]) -> Result<std::process::ExitStatus> {
    let exe = std::env::current_exe()?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let tmp_file = PathBuf::from(format!(".midi_unfolder_run_{}_{}.toml", std::process::id(), nonce));
    let toml_str = toml::to_string_pretty(cfg)?;
    fs::write(&tmp_file, toml_str)?;

    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--config").arg(&tmp_file).arg(subcmd);
    for arg in extra_args {
        cmd.arg(arg);
    }
    let status = cmd.status();
    let _ = fs::remove_file(&tmp_file);
    status.context("run MidiUnfolder subprocess")
}

fn handle_prompt_confirm(
    app: &mut TuiApp,
    title: &str,
    val: &str,
    terminal: &mut TuiTerminal,
) -> Result<()> {
    if (title.contains("Dump Frame") || title.contains("导出单帧"))
        && let Ok(idx) = val.trim().parse::<u64>()
    {
        let out_file = PathBuf::from(format!("frame_{idx:04}.png"));
        let idx_str = idx.to_string();
        let out_str = out_file.to_string_lossy().into_owned();

        // Temporarily suspend terminal
        disable_raw_mode()?;
        execute!(io::stdout(), LeaveAlternateScreen)?;
        println!("\n正在导出第 #{idx} 帧至 {} ...", out_file.display());

        let res = spawn_subcommand(
            &app.config,
            "export",
            &["--dump-frame", &idx_str, "--output", &out_str],
        );

        println!("\n按回车键返回 TUI 界面...");
        let mut line = String::new();
        let _ = io::stdin().read_line(&mut line);
        enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen)?;
        terminal.clear()?;

        match res {
            Ok(status) if status.success() => {
                app.status = format!("单帧已成功保存至 {}", out_file.display());
            }
            Ok(status) => {
                app.status = format!("单帧导出失败，退出代码: {status}");
            }
            Err(e) => {
                app.status = format!("单帧导出错误: {e}");
            }
        }
    }
    Ok(())
}

fn run_preview(
    terminal: &mut TuiTerminal,
    app: &mut TuiApp,
) -> Result<()> {
    if app.config.general.midi.as_os_str().is_empty() {
        app.status = "请先在右侧选择或在设置中指定 MIDI 文件！".into();
        return Ok(());
    }

    disable_raw_mode()?;
    execute!(io::stdout(), LeaveAlternateScreen)?;

    println!("\n>>> 正在启动 Bevy 实时渲染预览窗口 ({}x{} @ {}fps)...", app.config.general.width, app.config.general.height, app.config.general.fps);
    println!(">>> (快捷键: 空格键 播放/暂停, ←/→ 快退/快进 5秒, R 重播, Esc 退出预览返回终端)\n");

    let res = spawn_subcommand(&app.config, "preview", &[]);

    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    terminal.clear()?;
    app.rescan_files();

    match res {
        Ok(status) if status.success() => {
            app.status = "实时预览结束，已安全返回终端。".into();
        }
        Ok(status) => {
            app.status = format!("实时预览已退出 (代码: {status})");
        }
        Err(e) => {
            app.status = format!("预览启动失败: {e}");
        }
    }
    Ok(())
}

fn run_export(
    terminal: &mut TuiTerminal,
    app: &mut TuiApp,
) -> Result<()> {
    if app.config.general.midi.as_os_str().is_empty() {
        app.status = "请先在右侧选择或在设置中指定 MIDI 文件！".into();
        return Ok(());
    }

    disable_raw_mode()?;
    execute!(io::stdout(), LeaveAlternateScreen)?;

    let mut cfg = app.config.clone();
    if cfg.export.output.as_os_str().is_empty() {
        cfg.export.output = PathBuf::from(format!("{}.mp4", cfg.general.display_title()));
    }
    let out_str = cfg.export.output.to_string_lossy().into_owned();
    println!("\n>>> 开始离线 {}fps 高保真渲染 ({}x{}) 并导出 MP4 视频至 {} ...", cfg.general.fps, cfg.general.width, cfg.general.height, cfg.export.output.display());

    let res = spawn_subcommand(&cfg, "export", &["--output", &out_str]);

    println!("\n按回车键返回 TUI 界面...");
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);

    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    terminal.clear()?;
    app.rescan_files();

    match res {
        Ok(status) if status.success() => {
            app.status = "离线 MP4 视频导出成功！".into();
        }
        Ok(status) => {
            app.status = format!("导出失败，退出代码: {status}");
        }
        Err(e) => {
            app.status = format!("导出失败: {e}");
        }
    }
    Ok(())
}

fn ui(f: &mut ratatui::Frame, app: &TuiApp) {
    let size = f.area();

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),  // Header
            Constraint::Min(12),    // Body
            Constraint::Length(3),  // Status
            Constraint::Length(3),  // Keybar
        ])
        .split(size);

    // 1. Header
    let header_text = vec![
        Line::from(vec![
            Span::styled(" MidiUnfolder ", Style::default().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD)),
            Span::raw("  浮现式 MIDI 钢琴卷帘可视化与视频导出工具"),
            Span::styled(
                concat!("  [v", env!("CARGO_PKG_VERSION"), "]"),
                Style::default().fg(Color::DarkGray),
            ),
        ]),
    ];
    let header = Paragraph::new(header_text)
        .block(Block::default().borders(Borders::ALL).border_type(BorderType::Rounded).border_style(Style::default().fg(Color::Cyan)));
    f.render_widget(header, chunks[0]);

    // 2. Body: Left = Settings Tabs, Right = MIDI & Audio File Libraries
    let body_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(chunks[1]);

    render_settings_pane(f, app, body_chunks[0]);
    render_right_pane(f, app, body_chunks[1]);

    // 3. Status Bar
    let status_para = Paragraph::new(Line::from(vec![
        Span::styled(" 状态提示: ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
        Span::styled(&app.status, Style::default().fg(Color::White)),
    ]))
    .block(Block::default().borders(Borders::ALL).border_type(BorderType::Rounded).border_style(Style::default().fg(Color::DarkGray)));
    f.render_widget(status_para, chunks[2]);

    // 4. Action Bar
    let keybar_text = vec![
        Line::from(vec![
            Span::styled("[P] ", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
            Span::raw("实时预览  "),
            Span::styled("[E] ", Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD)),
            Span::raw("导出MP4  "),
            Span::styled("[R] ", Style::default().fg(Color::LightGreen).add_modifier(Modifier::BOLD)),
            Span::raw("刷新目录  "),
            Span::styled("[D] ", Style::default().fg(Color::LightBlue).add_modifier(Modifier::BOLD)),
            Span::raw("截取单帧  "),
            Span::styled("[I] ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
            Span::raw("详细分析  "),
            Span::styled("[S] ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
            Span::raw("保存配置  "),
            Span::styled("[Tab] ", Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
            Span::raw("切换面板  "),
            Span::styled("[Q/Esc] ", Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)),
            Span::raw("退出"),
        ])
    ];
    let keybar = Paragraph::new(keybar_text)
        .alignment(Alignment::Center)
        .block(Block::default().borders(Borders::ALL).border_type(BorderType::Rounded).border_style(Style::default().fg(Color::DarkGray)));
    f.render_widget(keybar, chunks[3]);

    // Modals if active
    if let Some((title, content)) = &app.info_modal {
        render_info_modal(f, size, title, content);
    }
    if let Some((title, buffer)) = &app.prompt_modal {
        render_prompt_modal(f, size, title, buffer);
    }
}

fn render_settings_pane(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let is_focused = app.active_pane == ActivePane::Settings;
    let border_color = if is_focused { Color::Cyan } else { Color::DarkGray };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color));
    f.render_widget(block, area);

    let inner = area.inner(ratatui::layout::Margin { horizontal: 1, vertical: 1 });
    let pane_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(5)])
        .split(inner);

    let titles = vec![
        " [1] 常规 ",
        " [2] 背景 ",
        " [V] 视觉 ",
        " [K] 打击乐 ",
        " [T] 轨道筛选 ",
    ];
    let tabs = Tabs::new(titles)
        .select(match app.setting_tab {
            SettingTab::General => 0,
            SettingTab::Background => 1,
            SettingTab::Visual => 2,
            SettingTab::Percussion => 3,
            SettingTab::Tracks => 4,
        })
        .block(Block::default().borders(Borders::BOTTOM))
        .style(Style::default().fg(Color::White))
        .highlight_style(Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD));
    f.render_widget(tabs, pane_chunks[0]);

    match app.setting_tab {
        SettingTab::General => render_general_tab(f, app, pane_chunks[1]),
        SettingTab::Background => render_bg_tab(f, app, pane_chunks[1]),
        SettingTab::Visual => render_visual_tab(f, app, pane_chunks[1]),
        SettingTab::Percussion => render_percussion_tab(f, app, pane_chunks[1]),
        SettingTab::Tracks => render_tracks_tab(f, app, pane_chunks[1]),
    }
}

fn font_display_label(path: &Path, default_name: &str) -> String {
    if path.as_os_str().is_empty() {
        format!("默认自动 ({default_name})")
    } else {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let dir = path.parent().and_then(|p| p.to_str()).filter(|s| !s.is_empty()).unwrap_or(".");
        format!("{name}  [{dir}/]")
    }
}

fn render_general_tab(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let mut lines = Vec::new();

    let midi_display = if app.config.general.midi.as_os_str().is_empty() {
        "(未选择 - 按 Enter 跳转选择)".into()
    } else {
        let name = app.config.general.midi.file_name().unwrap_or_default().to_string_lossy();
        let dir = app.config.general.midi.parent().and_then(|p| p.to_str()).unwrap_or(".");
        format!("{name}  [{dir}/] (按 Enter 切换)")
    };

    let audio_display = if app.config.general.audio.as_os_str().is_empty() {
        "(无伴奏 / 默认时钟 - 按 Enter 选择)".into()
    } else {
        let name = app.config.general.audio.file_name().unwrap_or_default().to_string_lossy();
        let dir = app.config.general.audio.parent().and_then(|p| p.to_str()).unwrap_or(".");
        format!("{name}  [{dir}/] (按 Enter 切换)")
    };

    let aspect_label = aspect_display(app.config.general.width, app.config.general.height);
    let res_display = resolution_label(app.config.general.width, app.config.general.height);
    let latin_font_display = font_display_label(&app.config.general.latin_font_path, "Nunito");
    let cjk_font_display = font_display_label(&app.config.general.font_path, "MiSans");
    let fields = [
        ("MIDI 文件", midi_display),
        ("音频伴奏", audio_display),
        (
            "曲速 BPM",
            app.config.general.bpm.map_or("原始曲速 (Auto)".into(), |b| format!("{b:.1} BPM [已自定义]")),
        ),
        ("曲目标题", app.config.general.title.clone()),
        ("艺术家 / 作者", app.config.general.artist.clone()),
        ("单版小节数", format!("{} 小节", app.config.general.bars_per_page)),
        ("画面比例", aspect_label),
        ("画质分辨率", res_display),
        ("渲染/导出帧率", format!("{} fps", app.config.general.fps)),
        ("西欧字体", latin_font_display),
        ("中日文字体", cjk_font_display),
    ];

    for (i, (label, val)) in fields.iter().enumerate() {
        let is_selected = app.active_pane == ActivePane::Settings && app.general_field == i;
        let prefix = if is_selected { "> " } else { "  " };

        let display_val = if is_selected && app.editing {
            format!("{}_", app.edit_buffer)
        } else if val.is_empty() {
            "(未设置)".into()
        } else {
            val.clone()
        };

        let style = if is_selected {
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::White)
        };

        lines.push(Line::from(vec![
            Span::styled(format!("{prefix}{label:12}: "), style),
            Span::styled(display_val, if is_selected { Style::default().fg(Color::Green) } else { Style::default().fg(Color::LightCyan) }),
        ]));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled("操作提示: ", Style::default().fg(Color::DarkGray)),
        Span::raw("在 [画面比例] 按 [←]/[→] 切换比例或直接输入；[西欧字体]/[中日文字体] 支持 [←]/[→] 切换 fonts/ 字体或 [Enter] 输入路径（auto 恢复默认 Nunito/MiSans）。"),
    ]));

    let visible_h = area.height as usize;
    let scroll = if app.active_pane == ActivePane::Settings
        && visible_h > 0
        && app.general_field + 1 > visible_h
    {
        (app.general_field + 1 - visible_h) as u16
    } else {
        0
    };
    let p = Paragraph::new(lines)
        .scroll((scroll, 0))
        .wrap(Wrap { trim: true });
    f.render_widget(p, area);
}

fn render_bg_tab(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let mut lines = Vec::new();
    let mode_str = match app.config.background.mode {
        BgMode::Gradient => "渐变 (Gradient)",
        BgMode::Solid => "纯色 (Solid)",
        BgMode::Image => "静态图片 (Image)",
        BgMode::Video => "动态视频 (Video)",
    };
    let fit_str = match app.config.background.fit {
        Fit::Cover => "等比填充 (Cover)",
        Fit::Contain => "完整包含 (Contain)",
        Fit::Stretch => "拉伸变形 (Stretch)",
    };

    let bg_source_display = if app.config.background.source.as_os_str().is_empty() {
        "(默认暗色渐变 - 按 Enter 跳转选择素材)".into()
    } else {
        let name = app.config.background.source.file_name().unwrap_or_default().to_string_lossy();
        let dir = app.config.background.source.parent().and_then(|p| p.to_str()).unwrap_or("background");
        format!("{name}  [{dir}/] (按 Enter 切换)")
    };

    let fields = [
        ("背景模式", mode_str.to_string()),
        ("背景素材", bg_source_display),
        ("画面适配", fit_str.to_string()),
        ("高斯模糊半径", format!("{:.1} px", app.config.background.blur_radius)),
        ("暗部压暗程度", format!("{:.2}", app.config.background.dim_opacity)),
    ];

    for (i, (label, val)) in fields.iter().enumerate() {
        let is_selected = app.active_pane == ActivePane::Settings && app.bg_field == i;
        let prefix = if is_selected { "> " } else { "  " };

        let display_val = if is_selected && app.editing && (i == 3 || i == 4) {
            format!("{}_", app.edit_buffer)
        } else {
            val.clone()
        };

        let style = if is_selected {
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::White)
        };

        lines.push(Line::from(vec![
            Span::styled(format!("{prefix}{label:12}: "), style),
            Span::styled(display_val, if is_selected { Style::default().fg(Color::Green) } else { Style::default().fg(Color::LightCyan) }),
        ]));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled("操作提示: ", Style::default().fg(Color::DarkGray)),
        Span::raw("在 [背景素材] 按 [Enter] 可跳至右侧素材库选择；按 [←]/[→] 可快速调整模式与数值。"),
    ]));

    let p = Paragraph::new(lines).wrap(Wrap { trim: true });
    f.render_widget(p, area);
}

fn emerge_speed_label(speed: f32, end_factor: f32) -> String {
    if (speed - 1.0).abs() < 0.01 {
        format!("{speed:.2}x [默认 · 随版面结束对齐]")
    } else if speed > 1.0 {
        format!("{speed:.2}x [加速 · 提前于 {:.0}% 处到位]", 100.0 / speed)
    } else {
        format!("{speed:.2}x [偏慢 · 翻页时展开 {:.1}%]", end_factor * 100.0)
    }
}

fn emerge_snap_label(snap: f32) -> String {
    let tag = if snap < 0.95 {
        "柔缓渐入"
    } else if (snap - 1.0).abs() <= 0.05 {
        "平顺起步"
    } else if snap < 2.2 {
        "轻微快弹"
    } else if snap < 3.4 {
        "干脆平衡"
    } else {
        "瞬发强弹"
    };
    format!("{snap:.2} [{tag}]")
}

fn emerge_ease_label(ease: f32) -> String {
    let tag = if (ease - 1.0).abs() < 0.05 {
        "匀速线性"
    } else if ease < 1.0 {
        "先慢后快"
    } else if ease < 2.4 {
        "柔和减速"
    } else if ease < 3.0 {
        "自然均衡"
    } else if ease < 5.5 {
        "明显缓出"
    } else if ease < 9.5 {
        "急速收尾"
    } else {
        "极陡收尾"
    };
    format!("{ease:.2} [{tag}]")
}

fn exit_fade_label(beats: f32) -> String {
    if beats <= 1e-4 {
        "0.00 拍 [翻页立即清除]".into()
    } else if (beats - 0.75).abs() < 0.03 {
        format!("{beats:.2} 拍 [标准收拢]")
    } else if beats < 0.5 {
        format!("{beats:.2} 拍 [快速收拢]")
    } else if beats < 0.95 {
        format!("{beats:.2} 拍 [柔顺收拢]")
    } else {
        format!("{beats:.2} 拍 [舒缓长收拢]")
    }
}

fn exit_shrink_label(shrink: f32) -> String {
    if shrink <= 0.01 {
        "0.00 [原地纯变细收拢]".into()
    } else if (shrink - 1.0).abs() < 0.01 {
        "1.00 [变细并完全向右收缩]".into()
    } else {
        format!("{shrink:.2} [变细并局部向右收缩]")
    }
}

fn note_spacing_label(spacing: f32) -> String {
    let tag = if (spacing - 1.0).abs() < 0.03 {
        "基础贴合"
    } else if spacing < 0.97 {
        "密集压缩"
    } else if spacing <= 1.35 {
        "适中舒展"
    } else if spacing <= 1.85 {
        "宽松拉开"
    } else {
        "大幅放大"
    };
    format!("{spacing:.2}x [{tag}]")
}

fn render_visual_tab(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let v = &app.config.visual;
    let preset_label = match v.matching_preset() {
        Some(idx) => format!("[{}] {}", idx + 1, VISUAL_PRESETS[idx].name),
        None => "自定义参数 (按 ←/→ 切换预设)".into(),
    };
    let fields = [
        ("动效风格预设", preset_label),
        ("音符浮现速度", emerge_speed_label(v.note_emerge_speed, v.emerge_factor(1.0))),
        ("起始弹出强度", emerge_snap_label(v.note_emerge_snap)),
        ("展开缓动曲率", emerge_ease_label(v.note_emerge_ease)),
        ("翻页退场时长", exit_fade_label(v.note_fade_beats)),
        ("退场向右收缩", exit_shrink_label(v.note_exit_shrink)),
        ("音符线条高度", format!("{:.1} px", v.note_active_height)),
        ("音符垂直间距", note_spacing_label(v.note_vertical_spacing)),
        ("辉光泛光强度", format!("{:.2}", v.bloom_intensity)),
        (
            "背景自动取色",
            if v.auto_track_colors {
                "开启 (跟随背景 Material 取色)".into()
            } else {
                "关闭 (自定义 / 手动微调色号)".into()
            },
        ),
        (
            "Material 风格",
            format!(
                "[{}/{}] {}",
                v.material_style.index() + 1,
                MaterialStyle::ALL.len(),
                v.material_style.label()
            ),
        ),
    ];

    let mut lines = Vec::new();
    for (i, (label, val)) in fields.iter().enumerate() {
        let is_selected = app.active_pane == ActivePane::Settings && app.visual_field == i;
        let prefix = if is_selected { "> " } else { "  " };
        let display_val = if is_selected && app.editing && (1..=8).contains(&i) {
            format!("{}_", app.edit_buffer)
        } else {
            val.clone()
        };
        let style = if is_selected {
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::White)
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{prefix}{label:12}: "), style),
            Span::styled(
                display_val,
                if is_selected {
                    Style::default().fg(Color::Green)
                } else {
                    Style::default().fg(Color::LightCyan)
                },
            ),
        ]));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled("动效说明: ", Style::default().fg(Color::Cyan)),
        Span::raw("音符仅在触发时向右展开、翻页时统一变细并收缩消失。调低或关闭[背景自动取色]或进入右下方[3]微调色号均可保存自定义配色。"),
    ]));
    lines.push(Line::from(vec![
        Span::styled("操作提示: ", Style::default().fg(Color::DarkGray)),
        Span::raw("[↑/↓] 选行，[←/→] 切换预设/微调，[Tab/3] 编辑右下方色板，[G] 重新从背景取色，[S] 保存。"),
    ]));

    let visible_h = area.height as usize;
    let scroll = if app.active_pane == ActivePane::Settings
        && visible_h > 0
        && app.visual_field + 1 > visible_h
    {
        (app.visual_field + 1 - visible_h) as u16
    } else {
        0
    };
    let p = Paragraph::new(lines)
        .scroll((scroll, 0))
        .wrap(Wrap { trim: true });
    f.render_widget(p, area);
}

fn render_percussion_tab(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let p = &app.config.percussion;
    let source_label = match p.source {
        PercussionSource::Main => "主 MIDI 选轨 (从当前曲目指定鼓轨)".into(),
        PercussionSource::Separate => "独立鼓 MIDI (外挂专用鼓点文件)".into(),
    };
    let midi_display = if p.midi.as_os_str().is_empty() {
        "(未挂载 - 按 Enter 到右下 [4] 选择)".into()
    } else {
        let name = p.midi.file_name().unwrap_or_default().to_string_lossy();
        let dir = p.midi.parent().and_then(|d| d.to_str()).unwrap_or("midi");
        format!("{name}  [{dir}/] (按 Enter 切换)")
    };
    let fields = [
        ("打击乐数据源", source_label),
        ("独立鼓 MIDI", midi_display),
        (
            "Ch10 自动分层",
            if p.auto_ch10 {
                "开启 (标准鼓通道按 GM 音高分 4 档)".into()
            } else {
                "关闭 (仅渲染下方手动指定轨道)".into()
            },
        ),
        (
            "宽度节奏规则",
            match p.width_mode {
                PercussionWidthMode::Rhythm => "智能步长占宽 (贴合整拍/半拍/切分)".into(),
                PercussionWidthMode::Note => "严格音符时值 (按 Note On~Off 映射)".into(),
            },
        ),
        (
            "动画触发时机",
            match p.trigger_mode {
                PercussionTriggerMode::Onset => "严格触发弹出 (到达拍点展开)".into(),
                PercussionTriggerMode::Anticipate => "拍前微预弹出 (提前约 80ms)".into(),
            },
        ),
        (
            "隐藏主卷帘鼓轨",
            if p.hide_mapped_in_roll {
                "开启 (已映射轨仅在 Beat 右侧显示)".into()
            } else {
                "关闭 (主钢琴卷帘同时保留绘制)".into()
            },
        ),
        ("线框描边粗细", format!("{:.1} px", p.stroke_width)),
    ];

    let mut lines = Vec::new();
    for (i, (label, val)) in fields.iter().enumerate() {
        let is_selected = app.active_pane == ActivePane::Settings && app.perc_field == i;
        let prefix = if is_selected { "> " } else { "  " };
        let display_val = if is_selected && app.editing && i == 6 {
            format!("{}_", app.edit_buffer)
        } else {
            val.clone()
        };
        let style = if is_selected {
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::White)
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{prefix}{label:12}: "), style),
            Span::styled(
                display_val,
                if is_selected {
                    Style::default().fg(Color::Green)
                } else {
                    Style::default().fg(Color::LightCyan)
                },
            ),
        ]));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled("高度图例: ", Style::default().fg(Color::Cyan)),
        Span::raw("全高大框(Kick) / 中高主框(Snare) / 扁平中框(Hi-Hat) / 顶部薄框(Crash)。"),
    ]));
    lines.push(Line::from(vec![
        Span::styled("轨道指派: ", Style::default().fg(Color::DarkGray)),
        Span::raw("按 [Tab] 或 [3] 进入右上角轨道列表，[←]/[→] 为每条轨道选定矩形高度；按 [4] 可挂载独立鼓 MIDI。"),
    ]));

    let para = Paragraph::new(lines).wrap(Wrap { trim: true });
    f.render_widget(para, area);
}

fn render_tracks_tab(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let total = app.main_tracks.len();
    let discarded = app
        .main_tracks
        .iter()
        .filter(|e| app.config.is_track_ignored(e.track_idx))
        .count();
    let kept = total.saturating_sub(discarded);
    let melodic_total = app.main_tracks.iter().filter(|e| !e.is_drum).count();
    let melodic_dup = app
        .main_tracks
        .iter()
        .filter(|e| !e.is_drum && e.dup.is_some())
        .count();
    let drum_total = app.main_tracks.iter().filter(|e| e.is_drum).count();
    let drum_dup = app
        .main_tracks
        .iter()
        .filter(|e| e.is_drum && e.dup.is_some())
        .count();
    let suggested = melodic_dup + drum_dup;

    let fields = [
        (
            "分组重叠判定阈值",
            format!("{:.0}% (正常/鼓组独立比对)", app.dup_threshold * 100.0),
        ),
        (
            "舍弃正常音轨组重复",
            if melodic_dup == 0 {
                format!("正常组 ({melodic_total}轨) 无高度重合轨")
            } else {
                format!("按 [Enter] 将正常组 {melodic_dup} 条重合轨标为 [舍弃]")
            },
        ),
        (
            "舍弃打击乐组叠层",
            if drum_dup == 0 {
                format!("打击乐组 ({drum_total}轨) 无同拍叠层轨")
            } else {
                format!("按 [Enter] 将打击乐 {drum_dup} 条叠层轨标为 [舍弃]")
            },
        ),
        (
            "一键舍弃全部分组推荐",
            if suggested == 0 {
                "当前阈值下两组均未发现重复轨".into()
            } else {
                format!("按 [Enter] 合并标弃 {suggested} 条推荐轨")
            },
        ),
        (
            "恢复全部轨道为保留",
            if discarded == 0 {
                "当前所有轨道均处于保留状态".into()
            } else {
                format!("按 [Enter] 取消全部 {discarded} 条舍弃标记")
            },
        ),
    ];

    let mut lines = Vec::new();
    for (i, (label, val)) in fields.iter().enumerate() {
        let is_selected = app.active_pane == ActivePane::Settings && app.track_field == i;
        let prefix = if is_selected { "> " } else { "  " };
        let style = if is_selected {
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::White)
        };
        lines.push(Line::from(vec![
            Span::styled(format!("{prefix}{label:16}: "), style),
            Span::styled(
                val.clone(),
                if is_selected {
                    Style::default().fg(Color::Green)
                } else {
                    Style::default().fg(Color::LightCyan)
                },
            ),
        ]));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled("分组统计: ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::raw(format!(
            "正常音轨 {melodic_total}条(疑似{melodic_dup}) | 打击乐 {drum_total}条(疑似{drum_dup}) | 保留 {kept}/{total}"
        )),
    ]));
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled("分组隔离规则: ", Style::default().fg(Color::Yellow)),
        Span::raw(
            "正常音轨组与打击乐组严格隔离比对（不会因 Bass 与 Kick 同拍踩点而误判）；正常组只比对同音高+同拍点重合，打击乐组额外比对同拍点叠层，最终保留与否完全由你决定。",
        ),
    ]));
    lines.push(Line::from(vec![
        Span::styled("操作提示: ", Style::default().fg(Color::DarkGray)),
        Span::raw(
            "按 [Tab/3] 切入右侧列表，[Space/Enter] 逐条切换 [保留/舍弃]；列表内 [A] 舍弃全部推荐，[C] 恢复全部。",
        ),
    ]));

    let visible_h = area.height as usize;
    let scroll = if app.active_pane == ActivePane::Settings
        && visible_h > 0
        && app.track_field + 1 > visible_h
    {
        (app.track_field + 1 - visible_h) as u16
    } else {
        0
    };
    let para = Paragraph::new(lines)
        .scroll((scroll, 0))
        .wrap(Wrap { trim: true });
    f.render_widget(para, area);
}

fn render_right_pane(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    match app.setting_tab {
        SettingTab::General => {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
                .split(area);

            render_midi_list(f, app, chunks[0]);
            render_audio_list(f, app, chunks[1]);
        }
        SettingTab::Background => {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
                .split(area);

            render_bg_list(f, app, chunks[0]);
            render_bg_info_pane(f, app, chunks[1]);
        }
        SettingTab::Visual => {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(38), Constraint::Percentage(62)])
                .split(area);

            render_visual_curve_pane(f, app, chunks[0]);
            render_visual_color_pane(f, app, chunks[1]);
        }
        SettingTab::Percussion => {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
                .split(area);

            render_perc_track_list(f, app, chunks[0]);
            render_perc_midi_list(f, app, chunks[1]);
        }
        SettingTab::Tracks => {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(64), Constraint::Percentage(36)])
                .split(area);

            render_tracks_list(f, app, chunks[0]);
            render_track_detail_pane(f, app, chunks[1]);
        }
    }
}

fn render_perc_track_list(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let is_focused = app.active_pane == ActivePane::PercTrackList;
    let border_color = if is_focused { Color::Cyan } else { Color::DarkGray };

    let items: Vec<ListItem> = if app.perc_tracks.is_empty() {
        let msg = match app.config.percussion.source {
            PercussionSource::Main => "  (请先在 [1] 常规设置 选中主 MIDI 文件)",
            PercussionSource::Separate => "  (请在下方 [4] 选择一个独立鼓点 MIDI 文件)",
        };
        vec![ListItem::new(vec![Line::from(Span::styled(
            msg,
            Style::default().fg(Color::DarkGray),
        ))])]
    } else {
        app.perc_tracks
            .iter()
            .map(|entry| {
                let is_ignored = match app.config.percussion.source {
                    PercussionSource::Main => app.config.is_track_ignored(entry.track_idx),
                    PercussionSource::Separate => app.config.percussion.is_sep_track_ignored(entry.track_idx),
                };
                let explicit = app.config.percussion.explicit_shape(entry.track_idx);
                let (tag, color) = if is_ignored {
                    ("✕ 已整轨舍弃 [X恢复]".into(), Color::Red)
                } else {
                    match explicit {
                        Some(DrumShape::Off) => ("关闭 [手动覆盖]".into(), Color::DarkGray),
                        Some(shape) => (format!("[{}]", shape.label()), Color::Green),
                        None if entry.has_ch10 && app.config.percussion.auto_ch10 => {
                            ("[自动: Ch10->GM]".into(), Color::Yellow)
                        }
                        None => ("未启用".into(), Color::DarkGray),
                    }
                };
                let dup_hint = entry.dup.as_ref().map_or_else(String::new, |d| {
                    let kind = match d.kind {
                        OverlapKind::PitchAndRhythm => "叠层",
                        OverlapKind::RhythmLayer => "同拍",
                    };
                    format!("  ⚠{kind}{:.0}%≈T{:02}", d.overlap_ratio * 100.0, d.matches_track + 1)
                });
                let tr_name = if entry.name.is_empty() {
                    "(无轨名)".to_string()
                } else {
                    entry.name.clone()
                };
                ListItem::new(vec![Line::from(vec![
                    Span::styled(
                        format!("Track {:02} ", entry.track_idx + 1),
                        Style::default()
                            .fg(if is_ignored { Color::DarkGray } else { Color::White })
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{tr_name:<12} ({}音)  ", entry.note_count),
                        Style::default().fg(Color::Gray),
                    ),
                    Span::styled(tag, Style::default().fg(color).add_modifier(Modifier::BOLD)),
                    Span::styled(dup_hint, Style::default().fg(Color::Yellow)),
                ])])
            })
            .collect()
    };

    let source_tag = match app.config.percussion.source {
        PercussionSource::Main => "主MIDI",
        PercussionSource::Separate => "独立MIDI",
    };
    let title = format!(
        " [3] 轨道图形分配 ({} / {}轨) [←/→切换高度  X整轨舍弃] ",
        source_tag,
        app.perc_tracks.len()
    );
    let list = List::new(items)
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(border_color)),
        )
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(40, 50, 70))
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");

    let mut state = app.perc_track_state;
    f.render_stateful_widget(list, area, &mut state);
}

fn render_tracks_list(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let is_focused = app.active_pane == ActivePane::TrackFilterList;
    let border_color = if is_focused { Color::Cyan } else { Color::DarkGray };

    let items: Vec<ListItem> = if app.main_tracks.is_empty() {
        vec![ListItem::new(vec![Line::from(Span::styled(
            "  (请先在 [1] 常规 设置选中主 MIDI 文件)",
            Style::default().fg(Color::DarkGray),
        ))])]
    } else {
        app.main_tracks
            .iter()
            .map(|entry| {
                let ignored = app.config.is_track_ignored(entry.track_idx);
                let role_tag = if entry.is_drum { "[鼓]" } else { "[音]" };
                let role_col = if entry.is_drum { Color::Magenta } else { Color::Cyan };
                let (state_tag, state_col) = if ignored {
                    ("✕ 舍弃", Color::Red)
                } else {
                    ("✓ 保留", Color::Green)
                };
                let tr_name = if entry.name.is_empty() {
                    "(无轨名)".to_string()
                } else {
                    entry.name.clone()
                };
                let dup_span = match &entry.dup {
                    Some(d) => {
                        let k = match d.kind {
                            OverlapKind::PitchAndRhythm => "重合",
                            OverlapKind::RhythmLayer => "同拍",
                        };
                        Span::styled(
                            format!("  ⚠ {k}{:.0}%->T{:02}", d.overlap_ratio * 100.0, d.matches_track + 1),
                            Style::default().fg(if ignored { Color::DarkGray } else { Color::Yellow }),
                        )
                    }
                    None => Span::raw(""),
                };
                ListItem::new(vec![Line::from(vec![
                    Span::styled(
                        format!("[{state_tag}] "),
                        Style::default().fg(state_col).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("Track {:02} ", entry.track_idx + 1),
                        Style::default()
                            .fg(if ignored { Color::DarkGray } else { Color::White })
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{role_tag} "),
                        Style::default().fg(if ignored { Color::DarkGray } else { role_col }),
                    ),
                    Span::styled(
                        format!("{tr_name:<18} ({:>4}音)", entry.note_count),
                        Style::default().fg(if ignored { Color::DarkGray } else { Color::Gray }),
                    ),
                    dup_span,
                ])])
            })
            .collect()
    };

    let kept = app
        .main_tracks
        .iter()
        .filter(|e| !app.config.is_track_ignored(e.track_idx))
        .count();
    let title = format!(
        " [3] 主 MIDI 轨道筛选 ({kept}/{} 保留) [Space切换  A一键舍弃重复  C恢复] ",
        app.main_tracks.len()
    );
    let list = List::new(items)
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(border_color)),
        )
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(40, 50, 70))
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");

    let mut state = app.track_filter_state;
    f.render_stateful_widget(list, area, &mut state);
}

fn render_track_detail_pane(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let block = Block::default()
        .title(" 轨道详情与重叠对比分析 ")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::DarkGray));

    let lines = if let Some(sel) = app.track_filter_state.selected()
        && let Some(entry) = app.main_tracks.get(sel)
    {
        let ignored = app.config.is_track_ignored(entry.track_idx);
        let pitch_str = entry.pitch_range.map_or_else(
            || "无音符".into(),
            |(lo, hi)| {
                if lo == hi {
                    format!("{} ({lo})", note_name(lo))
                } else {
                    format!("{}..{} ({lo}..{hi}, 共 {} 种音高)", note_name(lo), note_name(hi), entry.distinct_pitches)
                }
            },
        );
        let dup_line = match &entry.dup {
            Some(d) => {
                let master_name = app
                    .main_tracks
                    .iter()
                    .find(|m| m.track_idx == d.matches_track)
                    .map(|m| m.name.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(未命名)");
                let kind_desc = match d.kind {
                    OverlapKind::PitchAndRhythm => "同组音高 + 节奏重合",
                    OverlapKind::RhythmLayer => "同组打击乐同拍叠层",
                };
                let grp_name = if entry.is_drum { "打击乐组" } else { "正常音轨组" };
                Line::from(vec![
                    Span::styled("重叠检测: ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
                    Span::styled(
                        format!(
                            "与{grp_name} Track {:02} [{}] 匹配度 {:.1}% ({kind_desc}) — 可按需舍弃",
                            d.matches_track + 1,
                            master_name,
                            d.overlap_ratio * 100.0
                        ),
                        Style::default().fg(Color::Yellow),
                    ),
                ])
            }
            None => Line::from(vec![
                Span::styled("重叠检测: ", Style::default().fg(Color::Green)),
                Span::raw(format!(
                    "所在[{}]内为独立演奏内容（未达到当前阈值，不跨组对比）",
                    if entry.is_drum { "打击乐组" } else { "正常音轨组" }
                )),
            ]),
        };
        let tr_title = if entry.name.is_empty() { "(未命名音轨)" } else { &entry.name };
        vec![
            Line::from(vec![
                Span::styled(format!("Track {:02}: ", entry.track_idx + 1), Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
                Span::styled(format!("{tr_title}  "), Style::default().fg(Color::White)),
                Span::styled(
                    if ignored { "[当前状态: ✕ 舍弃]" } else { "[当前状态: ✓ 保留]" },
                    Style::default().fg(if ignored { Color::Red } else { Color::Green }).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("音域统计: ", Style::default().fg(Color::DarkGray)),
                Span::styled(format!("{pitch_str}  |  音符数: {}", entry.note_count), Style::default().fg(Color::LightCyan)),
            ]),
            dup_line,
        ]
    } else {
        vec![Line::from(Span::styled(
            "未选择有效轨道，按 [Tab/3] 可查看与切换轨道状态。",
            Style::default().fg(Color::DarkGray),
        ))]
    };

    let p = Paragraph::new(lines).block(block).wrap(Wrap { trim: true });
    f.render_widget(p, area);
}

fn render_perc_midi_list(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let is_focused = app.active_pane == ActivePane::PercMidiList;
    let border_color = if is_focused { Color::Cyan } else { Color::DarkGray };

    let mut items: Vec<ListItem> = Vec::with_capacity(app.midi_files.len() + 1);
    let no_sep = app.config.percussion.midi.as_os_str().is_empty()
        || app.config.percussion.source == PercussionSource::Main;
    items.push(ListItem::new(vec![Line::from(vec![
        Span::styled(
            if no_sep { "★ 当前 " } else { "  " },
            Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "[使用主 MIDI 轨道] 无需单独鼓点文件",
            Style::default().fg(Color::Yellow),
        ),
    ])]));

    for path in &app.midi_files {
        let is_selected = app.config.percussion.source == PercussionSource::Separate
            && path == &app.config.percussion.midi;
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("?");
        let parent = path.parent().and_then(|p| p.to_str()).unwrap_or(".");
        items.push(ListItem::new(vec![Line::from(vec![
            Span::styled(
                if is_selected { "★ 已挂载 " } else { "  " },
                Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
            ),
            Span::styled(name, Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
            Span::styled(format!("  ({parent}/)"), Style::default().fg(Color::DarkGray)),
        ])]));
    }

    let title = format!(
        " [4] 独立打击乐 MIDI 库 ({}) [Enter 挂载] ",
        app.midi_files.len()
    );
    let list = List::new(items)
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(border_color)),
        )
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(40, 50, 70))
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");

    let mut state = app.perc_midi_state;
    f.render_stateful_widget(list, area, &mut state);
}

fn render_visual_curve_pane(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let block = Block::default()
        .title(" 音符浮现进度曲线实时预览 ")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan));
    let inner = block.inner(area);
    f.render_widget(block, area);

    if inner.width < 16 || inner.height < 5 {
        return;
    }

    let v = &app.config.visual;
    let plot_h = (inner.height as usize).saturating_sub(3).clamp(3, 8);
    let plot_w = (inner.width as usize).saturating_sub(7).clamp(10, 64);
    let mut grid = vec![vec![' '; plot_w]; plot_h];

    // Subtle horizontal reference guides at 100% (top) and 50% (middle)
    let mid_row = plot_h / 2;
    for col in 0..plot_w {
        grid[0][col] = '.';
        if mid_row > 0 && mid_row < plot_h {
            grid[mid_row][col] = '.';
        }
    }

    let mut prev_row = plot_h - 1;
    for col in 0..plot_w {
        let t = if plot_w <= 1 {
            1.0
        } else {
            col as f32 / (plot_w - 1) as f32
        };
        let factor = v.emerge_factor(t).clamp(0.0, 1.0);
        let row = ((1.0 - factor) * (plot_h - 1) as f32).round() as usize;
        let row = row.min(plot_h - 1);
        if col > 0 {
            let (lo, hi) = if row < prev_row {
                (row + 1, prev_row)
            } else {
                (prev_row + 1, row)
            };
            for row_cells in grid.iter_mut().take(hi.min(plot_h - 1) + 1).skip(lo) {
                if row_cells[col] != '*' {
                    row_cells[col] = ':';
                }
            }
        }
        grid[row][col] = '*';
        prev_row = row;
    }

    let mut lines = Vec::with_capacity(plot_h + 3);
    for (r, row_chars) in grid.iter().enumerate() {
        let label = if r == 0 {
            "100% |"
        } else if r == mid_row {
            " 50% |"
        } else if r == plot_h - 1 {
            "  0% |"
        } else {
            "     |"
        };
        let mut spans = vec![Span::styled(label, Style::default().fg(Color::DarkGray))];
        for &ch in row_chars {
            let style = match ch {
                '*' => Style::default().fg(Color::LightCyan).add_modifier(Modifier::BOLD),
                ':' => Style::default().fg(Color::Cyan),
                '.' => Style::default().fg(Color::Rgb(55, 65, 80)),
                _ => Style::default(),
            };
            spans.push(Span::styled(ch.to_string(), style));
        }
        lines.push(Line::from(spans));
    }

    let axis = format!("     +{}", "-".repeat(plot_w));
    lines.push(Line::from(Span::styled(axis, Style::default().fg(Color::DarkGray))));

    let p03 = v.emerge_factor(0.03) * 100.0;
    let p25 = v.emerge_factor(0.25) * 100.0;
    let p50 = v.emerge_factor(0.50) * 100.0;
    let (h50, _) = v.exit_factors(0.50);
    lines.push(Line::from(vec![
        Span::styled("采样: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!(
                "3%->{p03:.0}% 25%->{p25:.0}% 50%->{p50:.0}% | {:.2}拍半程细{:.0}% | 高{:.1}px 距{:.2}x",
                v.note_fade_beats,
                h50 * 100.0,
                v.note_active_height,
                v.note_vertical_spacing
            ),
            Style::default().fg(Color::LightCyan),
        ),
    ]));

    f.render_widget(Paragraph::new(lines), inner);
}

fn color_swatch_span(hex: &str, width: usize) -> Span<'static> {
    let spaces = " ".repeat(width);
    if let Some([r, g, b]) = parse_hex_rgb(hex) {
        Span::styled(spaces, Style::default().bg(Color::Rgb(r, g, b)))
    } else {
        Span::styled(spaces, Style::default().bg(Color::DarkGray))
    }
}

fn render_visual_color_pane(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let is_focused = app.active_pane == ActivePane::ColorPalette;
    let border_color = if is_focused { Color::Cyan } else { Color::DarkGray };
    let v = &app.config.visual;
    let mode_tag = if v.auto_track_colors {
        format!("自动 · {}", v.material_style.label())
    } else {
        "自定义 / 手动微调".into()
    };
    let title = format!(" [3] Material 色板预览与自定义微调 ({mode_tag}) ");

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color));
    let inner = block.inner(area);
    f.render_widget(block, area);

    if inner.width < 12 || inner.height < 3 {
        return;
    }

    let mut lines = Vec::new();

    // Top color swatch strip showing all 6 track colors side-by-side as visual blocks
    let mut strip = vec![Span::styled("色块预览: ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD))];
    for slot in 0..6 {
        let hex = app.color_hex_at(slot);
        strip.push(color_swatch_span(&hex, 4));
        strip.push(Span::raw(" "));
    }
    lines.push(Line::from(strip));

    let bg_desc = if !v.auto_track_colors {
        "当前为手动自定义十六进制色号（按 [G] 或在左侧切 Material 风格可重新取色）".to_string()
    } else {
        let bg = &app.config.background;
        let src_name = match bg.mode {
            BgMode::Image | BgMode::Video if !bg.source.as_os_str().is_empty() => bg
                .source
                .file_name()
                .map_or_else(|| "背景文件".into(), |s| s.to_string_lossy().into_owned()),
            BgMode::Solid => format!("纯色 {}", bg.solid_color),
            _ => format!("渐变 {}~{}", bg.gradient_top, bg.gradient_bottom),
        };
        format!("取自 {src_name} · {}", v.material_style.desc())
    };
    lines.push(Line::from(vec![
        Span::styled("取色说明: ", Style::default().fg(Color::DarkGray)),
        Span::styled(bg_desc, Style::default().fg(Color::Gray)),
    ]));

    for slot in 0..=6usize {
        let is_selected = is_focused && app.color_field == slot;
        let prefix = if is_selected { "> " } else { "  " };
        let hex = app.color_hex_at(slot);
        let name = if slot == 6 {
            "进度条色".to_string()
        } else {
            format!("轨道色 {:02}", slot + 1)
        };
        let display_hex = if is_selected && app.editing {
            format!("{}_", app.edit_buffer)
        } else {
            hex.clone()
        };
        let preview_hex = if is_selected && app.editing {
            normalize_hex_rgb(&app.edit_buffer).unwrap_or_else(|| hex.clone())
        } else {
            hex.clone()
        };
        let label_style = if is_selected {
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::White)
        };
        let hex_style = if is_selected {
            Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::LightCyan)
        };
        lines.push(Line::from(vec![
            Span::styled(prefix, label_style),
            color_swatch_span(&preview_hex, 3),
            Span::raw(" "),
            Span::styled(format!("{name}: "), label_style),
            Span::styled(format!("{display_hex:<9}"), hex_style),
            Span::styled(format!(" {}", oklch_summary(&preview_hex)), Style::default().fg(Color::DarkGray)),
        ]));
    }

    lines.push(Line::from(vec![
        Span::styled("操作: ", Style::default().fg(Color::DarkGray)),
        Span::raw("[Tab/3] 聚焦色板  [Enter] 填16进制色号  [←/→] 明暗微调  [G] 重新取色"),
    ]));

    let visible_h = inner.height as usize;
    let active_row = 2 + app.color_field;
    let scroll = if is_focused && visible_h > 0 && active_row + 1 > visible_h {
        (active_row + 1 - visible_h) as u16
    } else {
        0
    };
    f.render_widget(Paragraph::new(lines).scroll((scroll, 0)), inner);
}

fn render_bg_list(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let is_focused = app.active_pane == ActivePane::BgList;
    let border_color = if is_focused { Color::Cyan } else { Color::DarkGray };

    let mut items: Vec<ListItem> = Vec::with_capacity(app.bg_files.len() + 1);

    // Option 0: No background file / default gradient
    let no_bg_selected = app.config.background.source.as_os_str().is_empty();
    let mut no_bg_spans = Vec::new();
    if no_bg_selected {
        no_bg_spans.push(Span::styled("★ 已选 ", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)));
    } else {
        no_bg_spans.push(Span::raw("  "));
    }
    no_bg_spans.push(Span::styled("[默认渐变/纯色] 无外部素材文件", Style::default().fg(Color::Yellow)));
    items.push(ListItem::new(vec![Line::from(no_bg_spans)]));

    if app.bg_files.is_empty() {
        items.push(ListItem::new(vec![Line::from(vec![
            Span::styled("  (background/ 目录暂无素材，请放入图片/视频后按 R 刷新)", Style::default().fg(Color::DarkGray)),
        ])]));
    } else {
        for path in &app.bg_files {
            let is_selected = path == &app.config.background.source
                || path.file_name() == app.config.background.source.file_name();
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("?");
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
            let is_video = ["mp4", "mkv", "mov", "webm", "avi"].iter().any(|&e| e == ext);
            let type_tag = if is_video { "[视频]" } else { "[图片]" };
            let type_color = if is_video { Color::Magenta } else { Color::Cyan };

            let mut spans = Vec::new();
            if is_selected {
                spans.push(Span::styled("★ 已选 ", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)));
            } else {
                spans.push(Span::raw("  "));
            }
            spans.push(Span::styled(format!("{type_tag} "), Style::default().fg(type_color)));
            spans.push(Span::styled(name, Style::default().fg(Color::White).add_modifier(Modifier::BOLD)));
            spans.push(Span::styled("  (background/)", Style::default().fg(Color::DarkGray)));
            items.push(ListItem::new(vec![Line::from(spans)]));
        }
    }

    let title = format!(" [3] 背景素材库 ({}) [按 Enter 选中并切换模式] ", app.bg_files.len());
    let list = List::new(items)
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(border_color)),
        )
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(40, 50, 70))
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");

    let mut state = app.bg_list_state;
    f.render_stateful_widget(list, area, &mut state);
}

fn render_bg_info_pane(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let block = Block::default()
        .title(" 背景属性与使用提示 ")
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::DarkGray));

    let mode_desc = match app.config.background.mode {
        BgMode::Gradient => "暗色渐变渲染（最省 GPU 资源）",
        BgMode::Solid => "纯色背景",
        BgMode::Image => "静态图片渲染（支持高斯模糊与暗部压暗）",
        BgMode::Video => "动态视频背景循环播放",
    };

    let fit_desc = match app.config.background.fit {
        Fit::Cover => "等比填充裁剪 (Cover)",
        Fit::Contain => "完整画面居中包含 (Contain)",
        Fit::Stretch => "画面拉伸填满窗口 (Stretch)",
    };

    let lines = vec![
        Line::from(vec![
            Span::styled("当前模式: ", Style::default().fg(Color::DarkGray)),
            Span::styled(format!("{:?} - {mode_desc}", app.config.background.mode), Style::default().fg(Color::Yellow)),
        ]),
        Line::from(vec![
            Span::styled("画面适配: ", Style::default().fg(Color::DarkGray)),
            Span::styled(fit_desc, Style::default().fg(Color::LightCyan)),
        ]),
        Line::from(vec![
            Span::styled("模糊/暗度: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("{:.1}px 模糊  /  {:.0}% 压暗", app.config.background.blur_radius, app.config.background.dim_opacity * 100.0),
                Style::default().fg(Color::White),
            ),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("提示 1: ", Style::default().fg(Color::Cyan)),
            Span::raw("支持在 background/ 放入 png/jpg/webp 图片或 mp4/mkv 视频。"),
        ]),
        Line::from(vec![
            Span::styled("提示 2: ", Style::default().fg(Color::Cyan)),
            Span::raw("在上方列表按 [Enter] 会自动识别扩展名并切换到对应模式。"),
        ]),
        Line::from(vec![
            Span::styled("提示 3: ", Style::default().fg(Color::Cyan)),
            Span::raw("在左侧按 [←]/[→] 可随时微调背景模式、适配方式与模糊压暗。"),
        ]),
    ];

    let p = Paragraph::new(lines).block(block).wrap(Wrap { trim: true });
    f.render_widget(p, area);
}

fn render_midi_list(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let is_focused = app.active_pane == ActivePane::MidiList;
    let border_color = if is_focused { Color::Cyan } else { Color::DarkGray };

    let items: Vec<ListItem> = if app.midi_files.is_empty() {
        vec![ListItem::new(vec![Line::from(vec![
            Span::styled("  (midi/ 目录暂无 MIDI 文件，请放入 .mid 文件后按 R 刷新)", Style::default().fg(Color::DarkGray)),
        ])])]
    } else {
        app.midi_files
            .iter()
            .map(|path| {
                let is_selected = path == &app.config.general.midi;
                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("?");
                let parent = path.parent().and_then(|p| p.to_str()).unwrap_or(".");
                let mut spans = Vec::new();
                if is_selected {
                    spans.push(Span::styled("★ 已选 ", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)));
                } else {
                    spans.push(Span::raw("  "));
                }
                spans.push(Span::styled(name, Style::default().fg(Color::White).add_modifier(Modifier::BOLD)));
                spans.push(Span::styled(format!("  ({parent}/)"), Style::default().fg(Color::DarkGray)));
                ListItem::new(vec![Line::from(spans)])
            })
            .collect()
    };

    let title = format!(" [3] MIDI 文件库 ({}) [Enter 载入并关联伴奏] ", app.midi_files.len());
    let list = List::new(items)
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(border_color)),
        )
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(40, 50, 70))
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");

    let mut state = app.midi_list_state;
    f.render_stateful_widget(list, area, &mut state);
}

fn render_audio_list(f: &mut ratatui::Frame, app: &TuiApp, area: Rect) {
    let is_focused = app.active_pane == ActivePane::AudioList;
    let border_color = if is_focused { Color::Cyan } else { Color::DarkGray };

    let mut items: Vec<ListItem> = Vec::with_capacity(app.audio_files.len() + 1);

    // Option 0: No audio companion
    let no_audio_selected = app.config.general.audio.as_os_str().is_empty();
    let mut no_audio_spans = Vec::new();
    if no_audio_selected {
        no_audio_spans.push(Span::styled("★ 已选 ", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)));
    } else {
        no_audio_spans.push(Span::raw("  "));
    }
    no_audio_spans.push(Span::styled("[无伴奏] 仅播放 MIDI / 默认时钟", Style::default().fg(Color::Yellow)));
    items.push(ListItem::new(vec![Line::from(no_audio_spans)]));

    // Audio files from audio/
    for path in &app.audio_files {
        let is_selected = path == &app.config.general.audio;
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("?");
        let parent = path.parent().and_then(|p| p.to_str()).unwrap_or(".");
        let mut spans = Vec::new();
        if is_selected {
            spans.push(Span::styled("★ 已选 ", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)));
        } else {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(name, Style::default().fg(Color::White).add_modifier(Modifier::BOLD)));
        spans.push(Span::styled(format!("  ({parent}/)"), Style::default().fg(Color::DarkGray)));
        items.push(ListItem::new(vec![Line::from(spans)]));
    }

    let title = format!(" [4] 音频伴奏库 ({}) [Enter 绑定伴奏] ", app.audio_files.len());
    let list = List::new(items)
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(border_color)),
        )
        .highlight_style(
            Style::default()
                .bg(Color::Rgb(40, 50, 70))
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");

    let mut state = app.audio_list_state;
    f.render_stateful_widget(list, area, &mut state);
}

fn render_info_modal(f: &mut ratatui::Frame, area: Rect, title: &str, content: &[String]) {
    let popup = centered_rect(60, 70, area);
    f.render_widget(Clear, popup);

    let block = Block::default()
        .title(format!(" {title} "))
        .borders(Borders::ALL)
        .border_type(BorderType::Thick)
        .border_style(Style::default().fg(Color::Yellow));

    let text: Vec<Line> = content.iter().map(|s| Line::from(s.as_str())).collect();
    let p = Paragraph::new(text).block(block).wrap(Wrap { trim: true });
    f.render_widget(p, popup);
}

fn render_prompt_modal(f: &mut ratatui::Frame, area: Rect, title: &str, buffer: &str) {
    let popup = centered_rect(50, 20, area);
    f.render_widget(Clear, popup);

    let block = Block::default()
        .title(format!(" {title} "))
        .borders(Borders::ALL)
        .border_type(BorderType::Thick)
        .border_style(Style::default().fg(Color::Cyan));

    let text = vec![
        Line::from(""),
        Line::from(vec![
            Span::styled(" 输入值 > ", Style::default().fg(Color::Yellow)),
            Span::styled(format!("{buffer}_"), Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("按 [Enter] 确认导出，按 [Esc] 取消返回", Style::default().fg(Color::DarkGray)),
        ]),
    ];
    let p = Paragraph::new(text).block(block);
    f.render_widget(p, popup);
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DEFAULT_TOML, Overrides};
    use ratatui::backend::TestBackend;

    fn test_app() -> TuiApp {
        let cfg = Config::from_toml(DEFAULT_TOML, Path::new(""), Overrides::default()).unwrap();
        TuiApp {
            config: cfg,
            active_pane: ActivePane::Settings,
            setting_tab: SettingTab::Visual,
            general_field: 0,
            bg_field: 0,
            visual_field: 0,
            perc_field: 0,
            track_field: 0,
            color_field: 0,
            dup_threshold: 0.85,
            editing: false,
            edit_buffer: String::new(),
            midi_files: vec![],
            midi_list_state: ListState::default(),
            audio_files: vec![],
            audio_list_state: ListState::default(),
            bg_files: vec![],
            bg_list_state: ListState::default(),
            font_files: vec![],
            main_tracks: vec![],
            track_filter_state: ListState::default(),
            perc_tracks: vec![],
            perc_track_state: ListState::default(),
            perc_midi_state: ListState::default(),
            status: String::new(),
            prompt_modal: None,
            info_modal: None,
            cached_main_midi: None,
            cached_sep_midi: None,
            cached_bg_thumb: None,
        }
    }

    #[test]
    fn visual_emergence_controls_step_parse_and_render() {
        let mut app = test_app();
        assert_eq!(app.config.visual.note_emerge_speed, 1.0);
        assert!((app.config.visual.note_emerge_snap - 2.9).abs() < 1e-6);
        assert!((app.config.visual.note_emerge_ease - 2.6).abs() < 1e-6);
        assert!((app.config.visual.note_fade_beats - 0.75).abs() < 1e-6);
        assert!((app.config.visual.note_exit_shrink - 1.0).abs() < 1e-6);
        assert!((app.config.visual.note_vertical_spacing - 1.0).abs() < 1e-6);
        assert_eq!(app.config.visual.matching_preset(), Some(0));

        // Cycle presets left/right at visual_field 0
        app.visual_field = 0;
        adjust_setting(&mut app, 1);
        assert_eq!(app.config.visual.matching_preset(), Some(1));
        adjust_setting(&mut app, -1);
        assert_eq!(app.config.visual.matching_preset(), Some(0));

        // Step speed right from 1.0 -> 2.0 -> 2.25, then left back to 1.9
        app.visual_field = 1;
        for _ in 0..10 {
            adjust_setting(&mut app, 1);
        }
        assert_eq!(app.config.visual.note_emerge_speed, 2.0);
        adjust_setting(&mut app, 1);
        assert_eq!(app.config.visual.note_emerge_speed, 2.25);
        adjust_setting(&mut app, -1);
        assert_eq!(app.config.visual.note_emerge_speed, 2.0);
        adjust_setting(&mut app, -1);
        assert_eq!(app.config.visual.note_emerge_speed, 1.9);

        // Parse speed with suffix & ignore invalid non-positive values
        app.edit_buffer = "3.5x".into();
        apply_edit(&mut app);
        assert_eq!(app.config.visual.note_emerge_speed, 3.5);
        app.edit_buffer = "0".into();
        apply_edit(&mut app);
        assert_eq!(app.config.visual.note_emerge_speed, 3.5);

        // Step & edit onset snap
        app.visual_field = 2;
        adjust_setting(&mut app, 1);
        assert!((app.config.visual.note_emerge_snap - 3.0).abs() < 1e-6);
        app.edit_buffer = "3.8".into();
        apply_edit(&mut app);
        assert!((app.config.visual.note_emerge_snap - 3.8).abs() < 1e-6);

        // Step & edit easing aggressiveness
        app.visual_field = 3;
        adjust_setting(&mut app, 1);
        assert!((app.config.visual.note_emerge_ease - 2.8).abs() < 1e-6);
        app.edit_buffer = "10.0".into();
        apply_edit(&mut app);
        assert_eq!(app.config.visual.note_emerge_ease, 10.0);

        // Step & edit fade beats and exit shrink
        app.visual_field = 4;
        adjust_setting(&mut app, -1);
        assert!((app.config.visual.note_fade_beats - 0.70).abs() < 1e-6);
        app.edit_buffer = "0.55拍".into();
        apply_edit(&mut app);
        assert!((app.config.visual.note_fade_beats - 0.55).abs() < 1e-6);

        app.visual_field = 5;
        adjust_setting(&mut app, -1);
        assert!((app.config.visual.note_exit_shrink - 0.9).abs() < 1e-6);
        app.edit_buffer = "50%".into();
        apply_edit(&mut app);
        assert!((app.config.visual.note_exit_shrink - 0.5).abs() < 1e-6);

        // Step & edit vertical spacing (visual_field 7), shifted bloom (8), auto_track_colors (9)
        app.visual_field = 7;
        adjust_setting(&mut app, 1);
        assert!((app.config.visual.note_vertical_spacing - 1.05).abs() < 1e-6);
        adjust_setting(&mut app, -1);
        assert!((app.config.visual.note_vertical_spacing - 1.00).abs() < 1e-6);
        app.edit_buffer = "1.65x".into();
        apply_edit(&mut app);
        assert!((app.config.visual.note_vertical_spacing - 1.65).abs() < 1e-6);
        app.edit_buffer = "1.5倍".into();
        apply_edit(&mut app);
        assert!((app.config.visual.note_vertical_spacing - 1.50).abs() < 1e-6);
        app.edit_buffer = "0".into();
        apply_edit(&mut app);
        assert!((app.config.visual.note_vertical_spacing - 1.50).abs() < 1e-6);

        app.visual_field = 8;
        adjust_setting(&mut app, 1);
        assert!((app.config.visual.bloom_intensity - 0.20).abs() < 1e-6);
        app.visual_field = 9;
        let prev_auto = app.config.visual.auto_track_colors;
        adjust_setting(&mut app, 1);
        assert_eq!(app.config.visual.auto_track_colors, !prev_auto);

        // Cycle Material style preset (visual_field 10) -> re-enables auto_track_colors and extracts 6 hex colors
        app.visual_field = 10;
        adjust_setting(&mut app, 1);
        assert!(app.config.visual.auto_track_colors);
        assert_eq!(app.config.visual.material_style, MaterialStyle::Vibrant);
        assert_eq!(app.config.visual.track_colors.len(), 6);

        // Switch focus to ColorPalette pane: enter hex code & nudge lightness -> flips auto_track_colors false
        app.active_pane = ActivePane::ColorPalette;
        app.color_field = 1;
        app.edit_buffer = "38bdf8".into();
        apply_edit(&mut app);
        assert_eq!(app.config.visual.track_colors[1], "#38BDF8");
        assert!(!app.config.visual.auto_track_colors);

        // Invalid hex leaves existing value intact
        app.edit_buffer = "nothex".into();
        apply_edit(&mut app);
        assert_eq!(app.config.visual.track_colors[1], "#38BDF8");

        // Nudge lightness via Left/Right
        handle_color_palette_keys(&mut app, KeyCode::Right);
        assert_ne!(app.config.visual.track_colors[1], "#38BDF8");

        // Re-extract via force_reextract_material_colors restores auto_track_colors
        app.force_reextract_material_colors();
        assert!(app.config.visual.auto_track_colors);
        assert_eq!(app.config.visual.track_colors.len(), 6);

        // Render Visual tab and ColorPalette pane cleanly at standard & compact sizes
        for pane in [ActivePane::Settings, ActivePane::ColorPalette] {
            app.active_pane = pane;
            for (w, h) in [(120, 32), (80, 24)] {
                let backend = TestBackend::new(w, h);
                let mut terminal = Terminal::new(backend).unwrap();
                terminal.draw(|f| ui(f, &app)).unwrap();
            }
        }
    }

    #[test]
    fn percussion_tab_tracks_controls_and_render() {
        let mut app = test_app();
        app.setting_tab = SettingTab::Percussion;
        app.perc_tracks = vec![
            PercTrackEntry {
                track_idx: 8,
                name: "Drum".into(),
                note_count: 638,
                has_ch10: false,
                dup: None,
            },
            PercTrackEntry {
                track_idx: 9,
                name: "Drum #2".into(),
                note_count: 563,
                has_ch10: true,
                dup: Some(TrackDuplicateMatch {
                    track: 9,
                    matches_track: 8,
                    overlap_ratio: 0.96,
                    kind: OverlapKind::RhythmLayer,
                }),
            },
        ];
        app.perc_track_state.select(Some(0));
        app.midi_files = vec![PathBuf::from("midi/drums.mid")];
        app.perc_midi_state.select(Some(1));

        // Step Track 09 shape: Off -> Full -> Tall -> Mid -> Slim -> Auto -> Off
        app.step_selected_perc_track(1);
        assert_eq!(app.config.percussion.shape_for_track(8), DrumShape::Full);
        app.step_selected_perc_track(1);
        assert_eq!(app.config.percussion.shape_for_track(8), DrumShape::Tall);

        // Ch10 track suppresses explicitly to Off instead of removing override when cycled around
        app.perc_track_state.select(Some(1));
        app.step_selected_perc_track(-1);
        assert_eq!(app.config.percussion.shape_for_track(9), DrumShape::Auto);
        app.step_selected_perc_track(1);
        assert_eq!(
            app.config.percussion.explicit_shape(9),
            Some(DrumShape::Off)
        );
        assert_eq!(app.config.percussion.effective_shape(9, 9), DrumShape::Off);

        // Toggle settings and edit stroke width
        app.perc_field = 3;
        adjust_setting(&mut app, 1);
        assert_eq!(app.config.percussion.width_mode, PercussionWidthMode::Note);
        app.perc_field = 4;
        adjust_setting(&mut app, 1);
        assert_eq!(
            app.config.percussion.trigger_mode,
            PercussionTriggerMode::Anticipate
        );
        app.perc_field = 6;
        app.edit_buffer = "1.8px".into();
        apply_edit(&mut app);
        assert!((app.config.percussion.stroke_width - 1.8).abs() < 1e-6);

        // Mount separate drum MIDI from list and verify track shapes serialize to TOML
        app.load_selected_perc_midi();
        assert_eq!(app.config.percussion.source, PercussionSource::Separate);
        assert_eq!(app.config.percussion.midi, Path::new("midi/drums.mid"));
        assert!(toml::to_string_pretty(&app.config).is_ok());

        for (w, h) in [(120, 32), (80, 24)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| ui(f, &app)).unwrap();
        }
    }

    #[test]
    fn general_aspect_and_resolution_presets_switch_cleanly_and_render() {
        let mut app = test_app();
        app.setting_tab = SettingTab::General;
        assert_eq!((app.config.general.width, app.config.general.height), (1920, 1080));

        // Cycle aspect ratio 16:9 -> 9:16 -> 3:4 keeping 1080p tier
        app.general_field = 6;
        adjust_setting(&mut app, 1);
        assert_eq!((app.config.general.width, app.config.general.height), (1080, 1920));
        adjust_setting(&mut app, 1);
        assert_eq!((app.config.general.width, app.config.general.height), (1080, 1440));

        // Cycle quality tier inside 3:4 -> 2K (1440x1920) -> 4K (2160x2880)
        app.general_field = 7;
        adjust_setting(&mut app, 1);
        assert_eq!((app.config.general.width, app.config.general.height), (1440, 1920));
        adjust_setting(&mut app, 1);
        assert_eq!((app.config.general.width, app.config.general.height), (2160, 2880));

        // Edit aspect ratio directly (including ultrawide 21:9 and custom 5:4)
        app.general_field = 6;
        app.edit_buffer = "21:9".into();
        apply_edit(&mut app);
        assert_eq!((app.config.general.width, app.config.general.height), (3840, 1646));

        app.general_field = 7;
        app.edit_buffer = "1080p".into();
        apply_edit(&mut app);
        assert_eq!((app.config.general.width, app.config.general.height), (2560, 1080));

        app.general_field = 6;
        app.edit_buffer = "5:4".into();
        apply_edit(&mut app);
        assert_eq!((app.config.general.width, app.config.general.height), (1350, 1080));

        app.general_field = 8;
        adjust_setting(&mut app, 1);
        assert_eq!(app.config.general.fps, 120);

        // Cycle & edit custom Western/CJK font fields
        app.font_files = vec![
            PathBuf::from("fonts/Inter-Light.ttf"),
            PathBuf::from("fonts/SourceHanSans.otf"),
        ];
        app.general_field = 9;
        adjust_setting(&mut app, 1);
        assert_eq!(
            app.config.general.latin_font_path,
            PathBuf::from("fonts/Inter-Light.ttf")
        );
        app.edit_buffer = "auto".into();
        apply_edit(&mut app);
        assert!(app.config.general.latin_font_path.as_os_str().is_empty());

        app.general_field = 10;
        app.edit_buffer = "\"fonts/CustomCJK.otf\"".into();
        apply_edit(&mut app);
        assert_eq!(
            app.config.general.font_path,
            PathBuf::from("fonts/CustomCJK.otf")
        );
        app.edit_buffer = "invalid.txt".into();
        apply_edit(&mut app);
        assert_eq!(
            app.config.general.font_path,
            PathBuf::from("fonts/CustomCJK.otf")
        );
        app.edit_buffer = "".into();
        apply_edit(&mut app);
        assert!(app.config.general.font_path.as_os_str().is_empty());

        for (w, h) in [(120, 32), (80, 24)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| ui(f, &app)).unwrap();
        }
    }

    #[test]
    fn tracks_filter_duplicate_detection_toggle_and_render() {
        let mut app = test_app();
        app.setting_tab = SettingTab::Tracks;
        app.main_tracks = vec![
            TrackInspectEntry {
                track_idx: 1,
                name: "Kick #1".into(),
                note_count: 384,
                pitch_range: Some((60, 60)),
                distinct_pitches: 1,
                has_ch10: false,
                is_drum: true,
                dup: None,
            },
            TrackInspectEntry {
                track_idx: 3,
                name: "Kick #2".into(),
                note_count: 363,
                pitch_range: Some((60, 60)),
                distinct_pitches: 1,
                has_ch10: false,
                is_drum: true,
                dup: Some(TrackDuplicateMatch {
                    track: 3,
                    matches_track: 1,
                    overlap_ratio: 1.0,
                    kind: OverlapKind::RhythmLayer,
                }),
            },
            TrackInspectEntry {
                track_idx: 17,
                name: "Pluck-High".into(),
                note_count: 449,
                pitch_range: Some((53, 84)),
                distinct_pitches: 12,
                has_ch10: false,
                is_drum: false,
                dup: None,
            },
            TrackInspectEntry {
                track_idx: 18,
                name: "Pluck-High #2".into(),
                note_count: 258,
                pitch_range: Some((53, 84)),
                distinct_pitches: 10,
                has_ch10: false,
                is_drum: false,
                dup: Some(TrackDuplicateMatch {
                    track: 18,
                    matches_track: 17,
                    overlap_ratio: 1.0,
                    kind: OverlapKind::PitchAndRhythm,
                }),
            },
        ];
        app.track_filter_state.select(Some(1));

        // Initially nothing is discarded automatically; the user decides explicitly.
        assert!(app.config.general.ignored_tracks.is_empty());

        // Toggle highlighted Track 04 (index 3) manually
        app.toggle_selected_main_track_ignored();
        assert_eq!(app.config.general.ignored_tracks, vec![4]);
        app.toggle_selected_main_track_ignored();
        assert!(app.config.general.ignored_tracks.is_empty());

        // Per-group batch discard only touches tracks in the chosen group
        assert_eq!(app.discard_detected_group_duplicates(true), 1);
        assert_eq!(app.config.general.ignored_tracks, vec![4]);
        assert_eq!(app.discard_detected_group_duplicates(false), 1);
        assert_eq!(app.config.general.ignored_tracks, vec![4, 19]);

        app.restore_all_main_tracks();
        assert!(app.config.general.ignored_tracks.is_empty());

        // Trigger batch discard of all grouped recommendations via [A]
        let added = app.discard_detected_main_duplicates();
        assert_eq!(added, 2);
        assert_eq!(app.config.general.ignored_tracks, vec![4, 19]);

        // Threshold adjustment works cleanly
        adjust_setting(&mut app, -1);
        assert!((app.dup_threshold - 0.80).abs() < 1e-6);

        // Render Tracks tab + TrackFilterList cleanly across terminal sizes
        for pane in [ActivePane::Settings, ActivePane::TrackFilterList] {
            app.active_pane = pane;
            for (w, h) in [(120, 32), (80, 24)] {
                let backend = TestBackend::new(w, h);
                let mut terminal = Terminal::new(backend).unwrap();
                terminal.draw(|f| ui(f, &app)).unwrap();
            }
        }

        // Restore all clears ignored_tracks
        app.restore_all_main_tracks();
        assert!(app.config.general.ignored_tracks.is_empty());
    }
}
