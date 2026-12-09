// SPDX-FileCopyrightText: 2026 Mussie contributors, based on Amberol by Emmanuele Bassi
// SPDX-License-Identifier: GPL-3.0-or-later

//! Iced application state, update loop and views.

use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use iced::{
    alignment::{Horizontal, Vertical},
    keyboard::{self, key::Named},
    mouse,
    widget::{
        self, button, canvas, container, image, mouse_area, pick_list, scrollable, slider,
        space, text_input, toggler, Stack,
    },
    Alignment, Background, Border, Color, ContentFit, Element, Font, Length, Padding,
    Shadow, Subscription, Task, Theme, Vector,
};

use crate::{
    audio::{self, AudioCommand},
    carousel::{
        self, CardData, CarouselProgram, Orientation, CAROUSEL_HEIGHT,
        CAROUSEL_SIDE_WIDTH,
    },
    cover::{self, Cover, Palette},
    events::{self, AudioEvent, Event, MprisAction},
    lyrics::{self, Lyrics},
    model::{RepeatMode, Track},
    mpris, playlists, settings, storage,
    ytmusic::{self, Entry, SearchFilter},
};

const BACKGROUND: Color = Color::from_rgb(0.035, 0.039, 0.052);
const TEXT: Color = Color::from_rgb(0.94, 0.94, 0.96);
const MUTED: Color = Color::from_rgb(0.58, 0.60, 0.67);
const SOFT: Color = Color::from_rgb(0.84, 0.86, 0.92);
const GLASS_ACCENT: Color = Color::from_rgb8(0xd6, 0xdc, 0xe6);

#[derive(Debug, Clone)]
pub enum Message {
    Event(Event),
    Tick,
    LyricsTick,
    YtDebounce(u64),
    WindowFound(Option<iced::window::Id>),
    Resized(f32, f32),
    CloseRequested(iced::window::Id),
    Quit,

    PlayPause,
    PlayPosition(usize),
    Next,
    Previous,
    SeekRelative(f64),
    VolumeChanged(f64),
    VolumeReleased,
    ToggleMute,

    ToggleShuffle,
    ShuffleNow,
    CycleRepeat,
    ClearQueue,
    RemoveTrack(usize),
    Rescan,

    ToggleLyrics,
    ToggleQueue,
    TogglePlaylists,
    PlaylistOpen(u64),
    PlaylistTracksOpen(u64),
    PlaylistTracksClose,
    PlaylistTransferToggle(String),
    PlaylistTransferSelectAll,
    PlaylistTransferTarget(u64),
    PlaylistTransferCommit,
    PlaylistNew,
    PlaylistEdit(u64),
    PlaylistNameChanged(String),
    PlaylistCopyCurrent(bool),
    PlaylistEditorSave,
    PlaylistEditorCancel,
    PlaylistDelete(u64),
    PlaylistDeleteConfirm(u64),
    PlaylistDeleteCancel,
    ToggleQueueSearch,
    ToggleSelection,
    ToggleTrackSelected(String),
    SelectAllTracks,
    RemoveSelectedTracks,
    ToggleSettings,
    CopyCurrentTrack,
    OpenCurrentFolder,
    RequestDeleteCurrentTrack,
    ConfirmDeleteCurrentTrack,
    CancelDeleteCurrentTrack,
    ToggleYoutube,
    ToggleAddPath,
    ToggleCsvImport,
    QueueQuery(String),
    CloseOverlay,
    AddPathChanged(String),
    AddPathSubmit,
    TracksAdded(Vec<Track>),
    CsvImportFinished(Result<(Vec<Track>, usize), String>),

    CoverBackground(bool),
    Recoloring(bool),
    PlaylistHoverOpen(bool),
    PlaylistHover,
    BackgroundOpacity(f64),
    BackgroundOpacityDone,
    PanelBlur(f64),
    PanelBlurDone,
    CarouselPositionChanged(settings::CarouselPosition),
    LyricsFontSize(u32),
    LyricsFontSizeDone,
    LyricsOffset(f64),
    LyricsOffsetDone,
    LyricsGradient(bool),
    LyricsGlow(bool),
    LyricsSmoothScroll(bool),
    LyricsHideMissing(bool),
    LyricsNearScale(u32),
    LyricsNearScaleDone,
    BassChanged(f64),
    BassDone,
    RateChanged(f64),
    RateDone,
    ReplayGain(i32),
    LyricsActiveScale(u32),
    LyricsActiveScaleDone,
    CoverSize(u32),
    CoverSizeDone,
    ButtonSize(u32),
    ButtonSizeDone,
    ToggleSpeed,

    YtQuery(String),
    YtSubmit,
    YtMore,
    YtDownload(String),
    YtProgress(String, ytmusic::Progress),
    ThumbDecoded(String, Option<iced::widget::image::Handle>),
    DownloadsTrayExpire(u64),
    DownloadsTrayHide,

    Carousel(carousel::Message),
    PlayFocused,
    Waveform(crate::waveform_view::Message),
    SkipSplash,
    DismissStatus,
    StatusExpired(u64),
    DemoScroll(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaybackState {
    Stopped,
    Playing,
    Paused,
}

impl PlaybackState {
    fn to_mpris(self) -> i32 {
        match self {
            Self::Playing => 0,
            Self::Paused => 1,
            Self::Stopped => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DownloadState {
    Downloading,
    Done,
    Failed,
}

#[derive(Debug, Clone)]
struct PlaylistEditor {
    /// `None` while creating a new playlist, `Some(id)` while renaming.
    id: Option<u64>,
    name: String,
    copy_current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PlaylistChoice {
    id: u64,
    name: String,
}

impl std::fmt::Display for PlaylistChoice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.name)
    }
}

pub struct App {
    settings: settings::Settings,
    audio: async_channel::Sender<AudioCommand>,
    queue: crate::model::Queue,
    playlists: playlists::Store,
    playlist_anim: f32,
    playlist_target: f32,
    show_playlists: bool,
    playlist_editor: Option<PlaylistEditor>,
    playlist_delete: Option<u64>,
    playlist_detail: Option<u64>,
    playlist_detail_tracks: Vec<Track>,
    playlist_transfer_selected: HashSet<String>,
    playlist_transfer_target: Option<u64>,
    covers: HashMap<String, Arc<Cover>>,
    cover_loading: HashSet<String>,
    cards: HashMap<String, Arc<crate::card::CardTexture>>,
    card_loading: HashSet<String>,
    empty_card: Arc<crate::card::CardTexture>,
    placeholder: Arc<Cover>,
    scanning: bool,
    splash_dismissed: bool,
    status: Option<String>,
    /// Bumped whenever a new toast appears, so an older expiry timer cannot
    /// hide a newer message.
    status_generation: u64,

    waveform: Option<Arc<crate::waveform::Peaks>>,
    waveform_loading: HashSet<String>,

    playback: PlaybackState,
    position: f64,
    duration: f64,
    seek_preview: Option<f64>,
    rate_draft: f64,

    carousel_offset: f32,
    carousel_target: f32,
    carousel_animating: bool,
    /// Counts ticks after the last wheel event so a fractional target can
    /// settle softly onto the nearest card.
    carousel_snap_ticks: u16,

    settings_anim: f32,
    settings_target: f32,
    queue_anim: f32,
    queue_target: f32,
    speed_anim: f32,
    speed_target: f32,
    show_speed: bool,
    youtube_anim: f32,
    youtube_target: f32,

    lyrics_scroll: f32,
    lyrics_scroll_target: f32,
    lyrics_animating: bool,
    lyrics_clock: f64,

    lyrics: Option<Lyrics>,
    lyrics_loading: bool,
    lyrics_cache: HashMap<String, Option<Lyrics>>,
    lyrics_loading_ids: HashSet<String>,

    window_id: Option<iced::window::Id>,
    show_settings: bool,
    confirm_delete_current: bool,
    show_youtube: bool,
    show_add_path: bool,
    add_path_is_csv: bool,
    add_path: String,
    queue_query: String,
    queue_search_open: bool,
    selection_mode: bool,
    selected_tracks: HashSet<String>,

    yt_query: String,
    yt_results: Vec<Entry>,
    yt_continuation: Option<String>,
    yt_loading: bool,
    yt_error: Option<String>,
    yt_request: u64,
    yt_debounce_generation: u64,
    yt_feedback: Option<String>,
    yt_downloads: HashMap<String, DownloadState>,
    /// Latest yt-dlp progress for each running download.
    yt_progress: HashMap<String, ytmusic::Progress>,
    /// Title and subtitle shown for a download in the tray.
    yt_download_titles: HashMap<String, (String, String)>,
    yt_download_errors: HashMap<String, String>,
    /// Downloads shown in the floating tray, oldest first.
    downloads_order: Vec<String>,
    downloads_tray_hidden: bool,
    downloads_generation: u64,
    yt_thumbs: HashMap<String, iced::widget::image::Handle>,
    yt_thumbs_loading: HashSet<String>,
}

impl App {
    pub fn boot() -> (Self, Task<Message>) {
        let mut settings = settings::Settings::load();
        settings.bass_boost = settings.bass_boost.clamp(0.0, 2.0);
        let audio = audio::spawn();
        mpris::spawn();

        let placeholder = Arc::new(Cover::placeholder("amberol"));
        let playlists = playlists::Store::load();
        let boot_playlist_paths = playlists.boot_paths();
        let mut app = Self {
            rate_draft: settings.playback_rate,
            playback: PlaybackState::Stopped,
            audio,
            queue: crate::model::Queue::new(),
            playlists,
            playlist_anim: 0.0,
            playlist_target: 0.0,
            show_playlists: false,
            playlist_editor: None,
            playlist_delete: None,
            playlist_detail: None,
            playlist_detail_tracks: Vec::new(),
            playlist_transfer_selected: HashSet::new(),
            playlist_transfer_target: None,
            covers: HashMap::new(),
            cover_loading: HashSet::new(),
            cards: HashMap::new(),
            card_loading: HashSet::new(),
            empty_card: Arc::new(crate::card::CardTexture::placeholder()),
            placeholder,
            scanning: true,
            splash_dismissed: false,
            status: None,
            status_generation: 0,
            waveform: None,
            waveform_loading: HashSet::new(),
            position: 0.0,
            duration: 0.0,
            seek_preview: None,
            carousel_offset: 0.0,
            carousel_target: 0.0,
            carousel_animating: false,
            carousel_snap_ticks: 0,
            settings_anim: 0.0,
            settings_target: 0.0,
            queue_anim: 0.0,
            queue_target: 0.0,
            speed_anim: 0.0,
            speed_target: 0.0,
            show_speed: false,
            youtube_anim: 0.0,
            youtube_target: 0.0,
            lyrics_scroll: 0.0,
            lyrics_scroll_target: 0.0,
            lyrics_animating: false,
            lyrics_clock: 0.0,
            lyrics: None,
            lyrics_loading: false,
            lyrics_cache: HashMap::new(),
            lyrics_loading_ids: HashSet::new(),
            window_id: None,
            show_settings: false,
            confirm_delete_current: false,
            show_youtube: false,
            show_add_path: false,
            add_path_is_csv: false,
            add_path: storage::default_music_folder().display().to_string(),
            queue_query: String::new(),
            queue_search_open: false,
            selection_mode: false,
            selected_tracks: HashSet::new(),
            yt_query: String::new(),
            yt_results: Vec::new(),
            yt_continuation: None,
            yt_loading: false,
            yt_error: None,
            yt_request: 0,
            yt_debounce_generation: 0,
            yt_feedback: None,
            yt_downloads: HashMap::new(),
            yt_progress: HashMap::new(),
            yt_download_titles: HashMap::new(),
            yt_download_errors: HashMap::new(),
            downloads_order: Vec::new(),
            downloads_tray_hidden: false,
            downloads_generation: 0,
            yt_thumbs: HashMap::new(),
            yt_thumbs_loading: HashSet::new(),
            settings,
        };

        app.apply_demo_env();
        app.send_audio(AudioCommand::SetVolume(app.settings.volume));
        app.send_audio(AudioCommand::SetRate(app.settings.playback_rate));
        app.send_audio(AudioCommand::SetBassBoost(app.settings.bass_boost));
        app.send_audio(AudioCommand::SetReplayGain(app.settings.replay_gain));

        let demo_scroll = std::env::var("MUSSIE_DEMO").ok().and_then(|spec| {
            spec.split(',')
                .find_map(|item| item.strip_prefix("scroll="))
                .and_then(|value| value.parse::<f32>().ok())
        });
        let mut tasks = vec![
            scan_task(boot_playlist_paths),
            iced::window::latest().map(Message::WindowFound),
        ];
        if let Some(y) = demo_scroll {
            tasks.push(Task::perform(
                async { async_io::Timer::after(Duration::from_secs(6)).await },
                move |_| Message::DemoScroll(y),
            ));
        }
        if !app.yt_query.is_empty() {
            tasks.push(Task::perform(
                async { async_io::Timer::after(Duration::from_secs(3)).await },
                |_| Message::YtSubmit,
            ));
        }
        let task = Task::batch(tasks);
        (app, task)
    }

    /// Test hook: `MUSSIE_DEMO=settings,youtube,carousel=left,status=…,
    /// download=…` opens panels at startup so screenshots can be taken without
    /// driving the pointer. Nothing here is persisted.
    fn apply_demo_env(&mut self) {
        let Ok(spec) = std::env::var("MUSSIE_DEMO") else {
            return;
        };
        for item in spec.split(',') {
            let (key, value) = item.split_once('=').unwrap_or((item, ""));
            match key.trim() {
                "settings" => {
                    self.show_settings = true;
                    self.settings_target = 1.0;
                    self.settings_anim = 1.0;
                }
                "youtube" => {
                    self.show_youtube = true;
                    self.youtube_target = 1.0;
                    self.youtube_anim = 1.0;
                    self.yt_query = value.to_string();
                }
                "carousel" => {
                    self.settings.carousel_position = match value {
                        "left" => settings::CarouselPosition::Left,
                        "right" => settings::CarouselPosition::Right,
                        "side-left" => settings::CarouselPosition::SideLeft,
                        "side-right" => settings::CarouselPosition::SideRight,
                        _ => settings::CarouselPosition::Center,
                    };
                }
                "status" => self.status = Some(value.to_string()),
                "lyrics" => self.settings.lyrics_open = true,
                "nolyrics" => self.settings.lyrics_open = false,
                "playlists" => {
                    self.show_playlists = true;
                    self.playlist_target = 1.0;
                    self.playlist_anim = 1.0;
                }
                "downloads" => {
                    let fake = [
                        ("demo-a", "NA MIRA", "nightfxrce", Some(ytmusic::Progress::Downloading {
                            fraction: Some(0.42),
                            speed: Some(2_450_000.0),
                            eta: Some(7),
                            title: None,
                        })),
                        ("demo-b", "TRAKELLA", "Bushido", Some(ytmusic::Progress::Converting)),
                        ("demo-c", "MONTERO (Call Me By Your Name)", "Lil Nas X", None),
                        ("demo-d", "Плакала", "KAZKA", None),
                    ];
                    for (index, (id, title, artist, progress)) in fake.into_iter().enumerate() {
                        let state = match (index, &progress) {
                            (_, Some(_)) => DownloadState::Downloading,
                            (2, None) => DownloadState::Done,
                            _ => DownloadState::Failed,
                        };
                        self.yt_downloads.insert(id.into(), state);
                        if let Some(progress) = progress {
                            self.yt_progress.insert(id.into(), progress);
                        }
                        if state == DownloadState::Failed {
                            self.yt_download_errors
                                .insert(id.into(), "HTTP Error 403: Forbidden".into());
                        }
                        self.yt_download_titles
                            .insert(id.into(), (title.into(), artist.into()));
                        self.downloads_order.push(id.into());
                        self.yt_results.push(Entry {
                            video_id: id.into(),
                            title: title.into(),
                            subtitle: format!("{artist} · Песня · 3:12"),
                            ..Default::default()
                        });
                    }
                    self.yt_results.push(Entry {
                        video_id: "demo-e".into(),
                        title: "pandora".into(),
                        subtitle: "gunbaou, DJ DINXX · Песня · 1:54".into(),
                        ..Default::default()
                    });
                }
                _ => {}
            }
        }
    }

    pub fn theme(&self) -> Theme {
        let accent = self.accent();
        Theme::custom(
            "Mussie Dark",
            iced::theme::Palette {
                background: BACKGROUND,
                text: TEXT,
                primary: accent,
                success: Color::from_rgb(0.35, 0.82, 0.55),
                warning: Color::from_rgb(0.95, 0.72, 0.32),
                danger: Color::from_rgb(0.92, 0.36, 0.38),
            },
        )
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            events::subscription().map(Message::Event),
            iced::window::resize_events().map(|(_, size)| Message::Resized(size.width, size.height)),
            iced::window::close_requests().map(Message::CloseRequested),
            iced::window::open_events().map(|id| Message::WindowFound(Some(id))),
            keyboard_subscription(),
        ];
        if self.animation_running() {
            subscriptions.push(
                iced::time::every(Duration::from_millis(8)).map(|_| Message::Tick),
            );
        }
        if self.settings.lyrics_open
            && self.playback == PlaybackState::Playing
            && self.lyrics.as_ref().is_some_and(|lyrics| !lyrics.synced.is_empty())
        {
            subscriptions.push(
                iced::time::every(Duration::from_millis(33))
                    .map(|_| Message::LyricsTick),
            );
        }
        Subscription::batch(subscriptions)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let previous = self.status.clone();
        let task = self.update_inner(message);
        if self.status.is_some() && self.status != previous {
            self.status_generation = self.status_generation.wrapping_add(1);
            let generation = self.status_generation;
            let seconds = match self.status.as_deref().map(toast_kind) {
                Some(ToastKind::Error) => 7,
                _ => 4,
            };
            let expire = Task::perform(
                async move {
                    async_io::Timer::after(Duration::from_secs(seconds)).await;
                },
                move |_| Message::StatusExpired(generation),
            );
            return Task::batch([task, expire]);
        }
        task
    }

    fn update_inner(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Event(event) => return self.handle_event(event),
            Message::Tick => {
                self.tick_animations();
                return self.lyrics_scroll_task();
            }
            Message::YtDebounce(generation) => {
                if generation == self.yt_debounce_generation
                    && self.show_youtube
                    && self.yt_query.trim().chars().count() >= 2
                    && !ytmusic::is_youtube_url(self.yt_query.trim())
                {
                    return self.submit_youtube();
                }
            }
            Message::LyricsTick => {
                self.advance_lyrics_clock();
                self.refresh_lyrics_scroll();
                return self.lyrics_scroll_task();
            }
            Message::WindowFound(id) => {
                if id.is_some() {
                    self.window_id = id;
                }
            }
            Message::Resized(width, height) => {
                if width >= 900.0 && height >= 620.0 {
                    self.settings.window_width = width.round() as u32;
                    self.settings.window_height = height.round() as u32;
                }
            }
            Message::CloseRequested(id) => {
                self.save_all();
                return iced::window::close(id);
            }
            Message::Quit => {
                self.save_all();
                return iced::exit();
            }

            Message::PlayPause => self.toggle_play(),
            Message::PlayPosition(position) => self.play_position(position),
            Message::Next => self.next_track(true),
            Message::Previous => self.previous_track(),
            Message::SeekRelative(offset) => {
                let value = (self.position + offset).clamp(0.0, self.duration.max(0.0));
                self.seek_to(value);
            }
            Message::VolumeChanged(volume) => {
                self.settings.volume = volume.clamp(0.0, 1.0);
                self.send_audio(AudioCommand::SetVolume(self.settings.volume));
                mpris::send(mpris::Command::Volume(self.settings.volume));
            }
            Message::VolumeReleased => {
                self.settings.save_session_state();
            }
            Message::ToggleMute => {
                if self.settings.volume > 0.0 {
                    self.settings.volume = 0.0;
                } else {
                    self.settings.volume = 0.8;
                }
                self.send_audio(AudioCommand::SetVolume(self.settings.volume));
                mpris::send(mpris::Command::Volume(self.settings.volume));
            }

            Message::ToggleShuffle => {
                let shuffle = !self.queue.is_shuffled();
                self.queue.set_shuffled(shuffle);
                self.settings.shuffle = shuffle;
                self.settings.repeat = self.queue.repeat_mode().to_gsettings();
                mpris::send(mpris::Command::Shuffle(shuffle));
                self.sync_carousel_to_current();
                self.save_queue();
            }
            Message::ShuffleNow => {
                self.queue.shuffle_now();
                self.settings.shuffle = true;
                self.play_position(0);
                self.save_queue();
            }
            Message::CycleRepeat => {
                let mode = self.queue.repeat_mode().next();
                self.set_repeat(mode);
            }
            Message::ClearQueue => {
                self.send_audio(AudioCommand::Stop);
                self.queue.clear();
                self.selected_tracks.clear();
                self.selection_mode = false;
                self.playback = PlaybackState::Stopped;
                self.position = 0.0;
                self.duration = 0.0;
                self.lyrics = None;
                self.carousel_offset = 0.0;
                self.carousel_target = 0.0;
                self.save_queue();
            }
            Message::RemoveTrack(position) => {
                let was_current = self.queue.current_pos() == Some(position);
                if let Some(next) = self.queue.remove_pos(position) {
                    if was_current {
                        self.start_position(next);
                    }
                } else if was_current {
                    self.send_audio(AudioCommand::Stop);
                    self.playback = PlaybackState::Stopped;
                    self.position = 0.0;
                    self.duration = 0.0;
                    self.lyrics = None;
                }
                self.sync_carousel_to_current();
                self.save_queue();
            }
            Message::Rescan => {
                self.scanning = true;
                return scan_task(None);
            }

            Message::ToggleLyrics => {
                self.settings.lyrics_open = !self.settings.lyrics_open;
                if self.settings.lyrics_open {
                    self.lyrics_clock = self.position;
                    self.refresh_lyrics_scroll();
                }
                self.settings.save_session_state();
                if self.settings.lyrics_open {
                    return self.lyrics_scroll_task();
                }
            }
            Message::TogglePlaylists => {
                let open = !self.show_playlists;
                self.show_playlists = open;
                self.playlist_target = if open { 1.0 } else { 0.0 };
                self.playlist_editor = None;
                self.playlist_delete = None;
                self.playlist_detail = None;
                self.playlist_detail_tracks.clear();
                self.playlist_transfer_selected.clear();
                self.playlist_transfer_target = None;
                if open {
                    self.show_settings = false;
                    self.settings_target = 0.0;
                    self.show_youtube = false;
                    self.youtube_target = 0.0;
                    self.show_add_path = false;
                    self.show_speed = false;
                    self.speed_target = 0.0;
                    self.settings.queue_open = false;
                    self.queue_target = 0.0;
                    self.queue_search_open = false;
                }
            }
            Message::PlaylistOpen(id) => {
                self.activate_playlist(id);
            }
            Message::PlaylistTracksOpen(id) => {
                let Some(playlist) = self.playlists.find(id) else {
                    return Task::none();
                };
                let paths = playlist.paths.clone();
                self.playlist_detail = Some(id);
                self.playlist_detail_tracks = playlists::resolve(&paths);
                self.ensure_playlist_detail_covers();
                self.playlist_transfer_selected.clear();
                self.playlist_transfer_target = None;
                self.show_playlists = true;
                self.playlist_target = 1.0;
                self.playlist_editor = None;
                self.playlist_delete = None;
                self.show_settings = false;
                self.settings_target = 0.0;
                self.show_youtube = false;
                self.youtube_target = 0.0;
                self.show_add_path = false;
                self.show_speed = false;
                self.speed_target = 0.0;
                self.settings.queue_open = false;
                self.queue_target = 0.0;
                self.queue_search_open = false;
            }
            Message::PlaylistTracksClose => {
                self.playlist_detail = None;
                self.playlist_detail_tracks.clear();
                self.playlist_transfer_selected.clear();
                self.playlist_transfer_target = None;
            }
            Message::PlaylistTransferToggle(path) => {
                if !self.playlist_transfer_selected.remove(&path) {
                    self.playlist_transfer_selected.insert(path);
                }
            }
            Message::PlaylistTransferSelectAll => {
                let all: HashSet<String> = self
                    .playlist_detail
                    .and_then(|id| self.playlists.find(id))
                    .map(|playlist| {
                        playlist
                            .paths
                            .iter()
                            .map(|path| path.to_string_lossy().to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                if self.playlist_transfer_selected == all {
                    self.playlist_transfer_selected.clear();
                } else {
                    self.playlist_transfer_selected = all;
                }
            }
            Message::PlaylistTransferTarget(id) => {
                self.playlist_transfer_target = Some(id);
            }
            Message::PlaylistTransferCommit => {
                return self.commit_playlist_transfer();
            }
            Message::PlaylistNew => {
                self.playlist_delete = None;
                self.playlist_editor = Some(PlaylistEditor {
                    id: None,
                    name: format!("Плейлист {}", self.playlists.playlists.len() + 1),
                    copy_current: true,
                });
                return focus_playlist_name();
            }
            Message::PlaylistEdit(id) => {
                let Some(name) = self.playlists.find(id).map(|list| list.name.clone()) else {
                    return Task::none();
                };
                self.playlist_delete = None;
                self.playlist_editor = Some(PlaylistEditor {
                    id: Some(id),
                    name,
                    copy_current: false,
                });
                return focus_playlist_name();
            }
            Message::PlaylistNameChanged(value) => {
                if let Some(editor) = &mut self.playlist_editor {
                    editor.name = value;
                }
            }
            Message::PlaylistCopyCurrent(value) => {
                if let Some(editor) = &mut self.playlist_editor {
                    editor.copy_current = value;
                }
            }
            Message::PlaylistEditorSave => {
                let Some(editor) = self.playlist_editor.take() else {
                    return Task::none();
                };
                let name = editor.name.trim().to_string();
                if name.is_empty() {
                    self.playlist_editor = Some(editor);
                    self.status = Some("Введите имя плейлиста".into());
                    return dismiss_status_task();
                }
                if let Some(id) = editor.id {
                    self.playlists.rename(id, name.clone());
                    self.playlists.save();
                    self.status = Some(format!("Плейлист «{name}» переименован"));
                    return dismiss_status_task();
                }

                let copied = editor.copy_current;
                let paths = if copied {
                    playlists::paths_from_tracks(self.queue.source_songs())
                } else {
                    Vec::new()
                };
                let id = self.playlists.create(name.clone(), paths);
                self.playlists.set_active(id);
                if copied {
                    self.save_queue();
                    self.status = Some(format!("Плейлист «{name}» создан"));
                } else {
                    self.playlists.save();
                    self.clear_for_playlist();
                    self.status = Some(format!("Плейлист «{name}» создан"));
                }
                return dismiss_status_task();
            }
            Message::PlaylistEditorCancel => {
                self.playlist_editor = None;
            }
            Message::PlaylistDelete(id) => {
                self.playlist_editor = None;
                self.playlist_delete = Some(id);
            }
            Message::PlaylistDeleteCancel => {
                self.playlist_delete = None;
            }
            Message::PlaylistDeleteConfirm(id) => {
                self.playlist_delete = None;
                let was_active = self.playlists.active == Some(id);
                let removed = self.playlists.remove(id);
                let Some(removed) = removed else {
                    return Task::none();
                };
                if self.playlist_detail == Some(id) {
                    self.playlist_detail = None;
                    self.playlist_detail_tracks.clear();
                    self.playlist_transfer_selected.clear();
                    self.playlist_transfer_target = None;
                }
                if self.playlists.playlists.is_empty() {
                    let paths = playlists::paths_from_tracks(self.queue.source_songs());
                    let new_id = self.playlists.create("Моя музыка".into(), paths);
                    self.playlists.set_active(new_id);
                    self.playlists.save();
                    self.status = Some(format!("Плейлист «{}» удалён", removed.name));
                    return dismiss_status_task();
                }
                if was_active {
                    self.load_active_playlist();
                } else {
                    self.playlists.save();
                }
                self.status = Some(format!("Плейлист «{}» удалён", removed.name));
                return dismiss_status_task();
            }
            Message::ToggleQueue => {
                self.show_playlists = false;
                self.playlist_target = 0.0;
                self.playlist_editor = None;
                self.playlist_delete = None;
                self.settings.queue_open = !self.settings.queue_open;
                self.queue_target = if self.settings.queue_open { 1.0 } else { 0.0 };
                if self.settings.queue_open {
                    self.show_settings = false;
                    self.settings_target = 0.0;
                    self.show_youtube = false;
                    self.youtube_target = 0.0;
                    self.show_speed = false;
                    self.speed_target = 0.0;
                } else {
                    self.queue_search_open = false;
                }
                self.settings.save_session_state();
            }
            Message::ToggleQueueSearch => {
                self.show_playlists = false;
                self.playlist_target = 0.0;
                self.playlist_editor = None;
                self.playlist_delete = None;
                self.show_settings = false;
                self.settings_target = 0.0;
                self.show_youtube = false;
                self.youtube_target = 0.0;
                self.show_add_path = false;
                self.show_speed = false;
                self.speed_target = 0.0;
                self.settings.queue_open = true;
                self.queue_target = 1.0;
                self.queue_search_open = !self.queue_search_open;
                if self.queue_search_open {
                    return iced::advanced::widget::operate(
                        iced::advanced::widget::operation::focusable::focus(
                            iced::widget::Id::new("queue-search"),
                        ),
                    );
                }
            }
            Message::ToggleSelection => {
                self.show_playlists = false;
                self.playlist_target = 0.0;
                self.playlist_editor = None;
                self.playlist_delete = None;
                self.selection_mode = !self.selection_mode;
                self.selected_tracks.clear();
                if self.selection_mode {
                    self.settings.queue_open = true;
                    self.queue_target = 1.0;
                    self.show_settings = false;
                    self.settings_target = 0.0;
                    self.show_youtube = false;
                    self.youtube_target = 0.0;
                    self.show_add_path = false;
                }
            }
            Message::ToggleTrackSelected(track_id) => {
                if !self.selected_tracks.remove(&track_id) {
                    self.selected_tracks.insert(track_id);
                }
            }
            Message::SelectAllTracks => {
                self.selected_tracks = self
                    .queue
                    .songs()
                    .iter()
                    .map(|track| track.id.clone())
                    .collect();
            }
            Message::RemoveSelectedTracks => {
                let current_id = self.current_track().map(|track| track.id.clone());
                let mut removed_current = false;
                for position in (0..self.queue.len()).rev() {
                    let Some(track) = self.queue.track_at(position) else {
                        continue;
                    };
                    if self.selected_tracks.contains(&track.id) {
                        if current_id.as_deref() == Some(track.id.as_str()) {
                            removed_current = true;
                        }
                        self.queue.remove_pos(position);
                    }
                }
                self.selected_tracks.clear();
                self.selection_mode = false;
                if self.queue.is_empty() {
                    self.send_audio(AudioCommand::Stop);
                    self.playback = PlaybackState::Stopped;
                    self.position = 0.0;
                    self.duration = 0.0;
                    self.lyrics = None;
                    self.carousel_offset = 0.0;
                    self.carousel_target = 0.0;
                } else if removed_current {
                    self.start_position(self.queue.current_pos().unwrap_or(0));
                }
                self.sync_carousel_to_current();
                self.save_queue();
            }
            Message::ToggleSettings => {
                self.show_add_path = false;
                self.show_playlists = false;
                self.playlist_target = 0.0;
                self.playlist_editor = None;
                self.playlist_delete = None;
                self.show_settings = !self.show_settings;
                self.confirm_delete_current = false;
                self.settings_target = if self.show_settings { 1.0 } else { 0.0 };
                if self.show_settings {
                    self.settings.queue_open = false;
                    self.queue_target = 0.0;
                    self.show_youtube = false;
                    self.youtube_target = 0.0;
                    self.show_speed = false;
                    self.speed_target = 0.0;
                }
            }
            Message::CopyCurrentTrack => {
                if let Some(track) = self.current_track() {
                    let text = format!("{} — {}", track.artist, track.title);
                    self.status = Some(match copy_to_clipboard(&text) {
                        Ok(()) => "Название скопировано".to_string(),
                        Err(error) => format!("Не удалось скопировать: {error}"),
                    });
                } else {
                    self.status = Some("Сейчас ничего не воспроизводится".into());
                }
                return dismiss_status_task();
            }
            Message::OpenCurrentFolder => {
                self.status = Some(match self.current_track() {
                    Some(track) => open_parent_folder(&track.path)
                        .map(|()| "Открыта папка с треком".to_string())
                        .unwrap_or_else(|error| format!("Не удалось открыть папку: {error}")),
                    None => "Сейчас ничего не воспроизводится".into(),
                });
                return dismiss_status_task();
            }
            Message::RequestDeleteCurrentTrack => {
                self.confirm_delete_current = self.current_track().is_some();
            }
            Message::CancelDeleteCurrentTrack => self.confirm_delete_current = false,
            Message::ConfirmDeleteCurrentTrack => {
                self.confirm_delete_current = false;
                let Some(position) = self.queue.current_pos() else {
                    return Task::none();
                };
                let path = self.queue.current().map(|track| track.path.clone());
                let Some(path) = path else {
                    return Task::none();
                };
                self.send_audio(AudioCommand::Stop);
                match std::fs::remove_file(&path) {
                    Ok(()) => {
                        self.queue.remove_pos(position);
                        if let Some(next) = self.queue.current_pos() {
                            self.start_position(next);
                        } else {
                            self.playback = PlaybackState::Stopped;
                            self.position = 0.0;
                            self.duration = 0.0;
                            self.lyrics = None;
                        }
                        self.sync_carousel_to_current();
                        self.save_queue();
                        self.status = Some("Трек удалён с диска".into());
                    }
                    Err(error) => {
                        self.start_position(position);
                        self.status = Some(format!("Не удалось удалить файл: {error}"));
                    }
                }
                return dismiss_status_task();
            }
            Message::ToggleAddPath => {
                self.show_playlists = false;
                self.playlist_target = 0.0;
                self.playlist_editor = None;
                self.playlist_delete = None;
                self.add_path_is_csv = false;
                if self.add_path.trim().is_empty() {
                    self.add_path = storage::default_music_folder().display().to_string();
                }
                self.show_settings = false;
                self.settings_target = 0.0;
                self.show_youtube = false;
                self.youtube_target = 0.0;
                self.show_speed = false;
                self.speed_target = 0.0;
                self.settings.queue_open = false;
                self.queue_target = 0.0;
                self.show_add_path = !self.show_add_path;
                if self.show_add_path {
                    return iced::advanced::widget::operate(
                        iced::advanced::widget::operation::focusable::focus(
                            iced::widget::Id::new("add-path"),
                        ),
                    );
                }
            }
            Message::ToggleCsvImport => {
                self.show_playlists = false;
                self.playlist_target = 0.0;
                self.playlist_editor = None;
                self.playlist_delete = None;
                self.show_settings = false;
                self.settings_target = 0.0;
                self.show_youtube = false;
                self.youtube_target = 0.0;
                self.show_speed = false;
                self.speed_target = 0.0;
                self.settings.queue_open = false;
                self.queue_target = 0.0;
                self.add_path_is_csv = true;
                self.add_path.clear();
                self.show_add_path = true;
                return iced::advanced::widget::operate(
                    iced::advanced::widget::operation::focusable::focus(
                        iced::widget::Id::new("add-path"),
                    ),
                );
            }
            Message::QueueQuery(value) => self.queue_query = value,
            Message::AddPathChanged(value) => self.add_path = value,
            Message::AddPathSubmit => {
                let path = PathBuf::from(self.add_path.trim());
                if self.add_path_is_csv {
                    if !path.is_file() {
                        self.status = Some(format!("Файл не найден: {}", path.display()));
                        return dismiss_status_task();
                    }
                    let (sender, receiver) = futures::channel::oneshot::channel();
                    std::thread::spawn(move || {
                        let _ = sender.send(import_csv_file(path));
                    });
                    return Task::perform(
                        async move {
                            receiver.await.unwrap_or_else(|_| {
                                Err("Не удалось завершить импорт CSV".to_string())
                            })
                        },
                        Message::CsvImportFinished,
                    );
                }
                if !path.exists() {
                    self.status = Some(format!("Путь не найден: {}", path.display()));
                    return dismiss_status_task();
                }
                return Task::perform(
                    async move {
                        let tracks = if path.is_dir() {
                            crate::model::scan_folder(&path)
                        } else {
                            crate::model::Track::from_path(&path).into_iter().collect()
                        };
                        tracks
                    },
                    Message::TracksAdded,
                );
            }
            Message::TracksAdded(tracks) => {
                let count = self.queue.add(tracks.clone());
                if count == 0 {
                    self.status = Some("Эти треки уже есть в очереди".into());
                } else {
                    for track in tracks.iter().take(8) {
                        self.ensure_cover(track);
                    }
                    if self.queue.current_pos().is_none() {
                        self.play_position(0);
                    }
                    self.status = Some(format!("Добавлено {}", plural_tracks(count)));
                    self.save_queue();
                }
                self.show_add_path = false;
                self.add_path = storage::default_music_folder().display().to_string();
                return dismiss_status_task();
            }
            Message::CsvImportFinished(result) => {
                self.show_add_path = false;
                self.add_path_is_csv = false;
                self.add_path = storage::default_music_folder().display().to_string();
                match result {
                    Ok((tracks, failed)) => {
                        let count = self.queue.add(tracks.clone());
                        for track in tracks.iter().take(16) {
                            self.ensure_cover(track);
                        }
                        if self.queue.current_pos().is_none() && !self.queue.is_empty() {
                            self.play_position(0);
                        }
                        self.save_queue();
                        self.status = Some(format!(
                            "Импортировано: {count}, пропущено: {failed}"
                        ));
                    }
                    Err(error) => self.status = Some(error),
                }
                return dismiss_status_task();
            }
            Message::ToggleYoutube => {
                self.show_playlists = false;
                self.playlist_target = 0.0;
                self.playlist_editor = None;
                self.playlist_delete = None;
                self.show_settings = false;
                self.settings_target = 0.0;
                self.yt_debounce_generation = self.yt_debounce_generation.wrapping_add(1);
                self.yt_request = self.yt_request.wrapping_add(1);
                self.yt_loading = false;
                self.show_youtube = !self.show_youtube;
                self.youtube_target = if self.show_youtube { 1.0 } else { 0.0 };
                self.show_speed = false;
                self.speed_target = 0.0;
                self.settings.queue_open = false;
                self.queue_target = 0.0;
                if self.show_youtube {
                    let focus = iced::advanced::widget::operate(
                        iced::advanced::widget::operation::focusable::focus(
                            iced::widget::Id::new("yt-search"),
                        ),
                    );
                    let search = if self.yt_query.trim().chars().count() >= 2
                        && !ytmusic::is_youtube_url(self.yt_query.trim())
                        && self.yt_results.is_empty()
                        && self.yt_error.is_none()
                        && self.yt_feedback.is_none()
                    {
                        self.submit_youtube()
                    } else {
                        Task::none()
                    };
                    return Task::batch([focus, search]);
                }
            }
            Message::CloseOverlay => {
                self.show_settings = false;
                self.settings_target = 0.0;
                self.show_youtube = false;
                self.youtube_target = 0.0;
                self.show_add_path = false;
                self.add_path_is_csv = false;
                self.show_speed = false;
                self.speed_target = 0.0;
                self.show_playlists = false;
                self.playlist_target = 0.0;
                self.playlist_editor = None;
                self.playlist_delete = None;
                self.playlist_detail = None;
                self.playlist_detail_tracks.clear();
                self.playlist_transfer_selected.clear();
                self.playlist_transfer_target = None;
                self.settings.queue_open = false;
                self.queue_target = 0.0;
                self.settings.save_session_state();
            }
            Message::ToggleSpeed => {
                self.show_playlists = false;
                self.playlist_target = 0.0;
                self.playlist_editor = None;
                self.playlist_delete = None;
                self.show_speed = !self.show_speed;
                self.speed_target = if self.show_speed { 1.0 } else { 0.0 };
                if self.show_speed {
                    self.show_settings = false;
                    self.settings_target = 0.0;
                    self.show_youtube = false;
                    self.youtube_target = 0.0;
                    self.show_add_path = false;
                    self.settings.queue_open = false;
                    self.queue_target = 0.0;
                }
            }

            Message::CoverBackground(value) => {
                self.settings.cover_background = value;
                self.settings.set_bool("cover-background", value);
            }
            Message::Recoloring(value) => {
                self.settings.enable_recoloring = value;
                self.settings.set_bool("enable-recoloring", value);
            }
            Message::PlaylistHoverOpen(value) => {
                self.settings.playlist_hover_open = value;
                self.settings.set_bool("playlist-hover-open", value);
            }
            Message::PlaylistHover => {
                if self.settings.playlist_hover_open
                    && !self.show_playlists
                    && !self.settings.queue_open
                    && !self.show_settings
                    && !self.show_youtube
                    && !self.show_add_path
                {
                    self.show_playlists = true;
                    self.playlist_target = 1.0;
                    self.playlist_editor = None;
                    self.playlist_delete = None;
                    self.show_speed = false;
                    self.speed_target = 0.0;
                }
            }
            Message::BackgroundOpacity(value) => {
                self.settings.background_opacity = value;
            }
            Message::BackgroundOpacityDone => {
                self.settings
                    .set_double("background-opacity", self.settings.background_opacity);
            }
            Message::PanelBlur(value) => {
                self.settings.panel_blur = value.clamp(0.0, 100.0);
            }
            Message::PanelBlurDone => {
                self.settings.save_session_state();
            }
            Message::CarouselPositionChanged(position) => {
                self.settings.carousel_position = position;
                self.settings.save_session_state();
            }
            Message::LyricsFontSize(value) => {
                self.settings.lyrics_font_size = value.clamp(9, 42);
            }
            Message::LyricsFontSizeDone => {
                self.settings
                    .set_int("lyrics-font-size", self.settings.lyrics_font_size as i32);
            }
            Message::LyricsOffset(value) => {
                self.settings.lyrics_offset_ms = value.round() as i32;
                self.refresh_lyrics_scroll();
            }
            Message::LyricsOffsetDone => {
                self.settings
                    .set_int("lyrics-offset-ms", self.settings.lyrics_offset_ms);
            }
            Message::LyricsGradient(value) => {
                self.settings.lyrics_gradient = value;
                self.settings.set_bool("lyrics-gradient", value);
            }
            Message::LyricsGlow(value) => {
                self.settings.lyrics_glow = value;
                self.settings.set_bool("lyrics-glow", value);
            }
            Message::LyricsSmoothScroll(value) => {
                self.settings.lyrics_smooth_scroll = value;
                self.settings.set_bool("lyrics-smooth-scroll", value);
                self.refresh_lyrics_scroll();
                return self.lyrics_scroll_task();
            }
            Message::LyricsHideMissing(value) => {
                self.settings.lyrics_hide_when_missing = value;
                self.settings.set_bool("lyrics-hide-when-missing", value);
            }
            Message::BassChanged(value) => {
                let value = value.clamp(0.0, 2.0);
                self.settings.bass_boost = value;
                self.send_audio(AudioCommand::SetBassBoost(value));
            }
            Message::BassDone => {
                self.settings
                    .set_double("bass-boost", self.settings.bass_boost);
            }
            Message::RateChanged(value) => self.apply_rate(value),
            Message::RateDone => {
                self.settings
                    .set_double("playback-rate", self.settings.playback_rate);
            }
            Message::LyricsActiveScale(value) => {
                self.settings.lyrics_active_scale = value.clamp(90, 180);
            }
            Message::LyricsActiveScaleDone => {
                self.settings
                    .set_int("lyrics-active-scale", self.settings.lyrics_active_scale as i32);
            }
            Message::LyricsNearScale(value) => {
                self.settings.lyrics_near_scale = value.clamp(90, 140);
            }
            Message::LyricsNearScaleDone => {
                self.settings
                    .set_int("lyrics-near-scale", self.settings.lyrics_near_scale as i32);
                self.refresh_lyrics_scroll();
            }
            Message::CoverSize(value) => {
                self.settings.cover_size = value.clamp(96, 360);
            }
            Message::CoverSizeDone => {
                self.settings
                    .set_int("cover-size", self.settings.cover_size as i32);
            }
            Message::ButtonSize(value) => {
                self.settings.button_size = value.clamp(32, 80);
            }
            Message::ButtonSizeDone => {
                self.settings
                    .set_int("button-size", self.settings.button_size as i32);
            }
            Message::ReplayGain(mode) => {
                self.settings.replay_gain = mode.clamp(0, 2);
                self.send_audio(AudioCommand::SetReplayGain(self.settings.replay_gain));
                self.settings
                    .set_replay_gain(self.settings.replay_gain);
            }

            Message::YtQuery(query) => {
                self.yt_query = query;
                self.yt_debounce_generation = self.yt_debounce_generation.wrapping_add(1);
                let generation = self.yt_debounce_generation;
                self.yt_request = self.yt_request.wrapping_add(1);
                self.yt_loading = false;
                self.yt_results.clear();
                self.yt_continuation = None;
                self.yt_error = None;
                self.yt_feedback = None;
                if self.yt_query.trim().chars().count() < 2
                    || ytmusic::is_youtube_url(self.yt_query.trim())
                {
                    return Task::none();
                }
                return Task::perform(
                    async move {
                        async_io::Timer::after(Duration::from_millis(180)).await;
                        generation
                    },
                    Message::YtDebounce,
                );
            }
            Message::YtSubmit => return self.submit_youtube(),
            Message::YtMore => return self.more_youtube(),
            Message::YtDownload(video_id) => return self.start_download(video_id),
            Message::ThumbDecoded(video_id, handle) => {
                self.yt_thumbs_loading.remove(&video_id);
                if let Some(handle) = handle {
                    self.yt_thumbs.insert(video_id, handle);
                }
            }
            Message::YtProgress(video_id, progress) => {
                if self.yt_downloads.get(&video_id) != Some(&DownloadState::Downloading) {
                    return Task::none();
                }
                let progress = match (progress, self.yt_progress.get(&video_id)) {
                    // Fragments finish out of order; never let the bar run back.
                    (
                        ytmusic::Progress::Downloading {
                            fraction,
                            speed,
                            eta,
                            title,
                        },
                        Some(ytmusic::Progress::Downloading {
                            fraction: previous, ..
                        }),
                    ) => ytmusic::Progress::Downloading {
                        fraction: match (fraction, *previous) {
                            (Some(new), Some(old)) => Some(new.max(old)),
                            (new, old) => new.or(old),
                        },
                        speed,
                        eta,
                        title,
                    },
                    (ytmusic::Progress::Downloading { .. }, Some(ytmusic::Progress::Converting)) => {
                        return Task::none();
                    }
                    (progress, _) => progress,
                };
                if let ytmusic::Progress::Downloading {
                    title: Some(title), ..
                } = &progress
                {
                    if let Some(entry) = self.yt_download_titles.get_mut(&video_id) {
                        if entry.0 == "Ссылка YouTube" || entry.0 == "YouTube Music" {
                            entry.0 = title.clone();
                        }
                    }
                }
                self.yt_progress.insert(video_id, progress);
            }
            Message::DownloadsTrayExpire(generation) => {
                if generation == self.downloads_generation && self.active_downloads() == 0 {
                    self.downloads_order.clear();
                }
            }
            Message::DownloadsTrayHide => {
                self.downloads_tray_hidden = true;
                let downloads = &self.yt_downloads;
                self.downloads_order
                    .retain(|id| downloads.get(id) == Some(&DownloadState::Downloading));
            }

            Message::Carousel(carousel::Message::Scrolled(steps)) => {
                let maximum = self.queue.len().saturating_sub(1) as f32;
                if self.queue.is_empty() {
                    return Task::none();
                }
                self.carousel_target =
                    (self.carousel_target + steps).clamp(0.0, maximum);
                self.carousel_animating = true;
                // Wait a few frames before snapping to the nearest card.
                self.carousel_snap_ticks = 1;
                self.ensure_carousel_covers();
            }
            Message::Carousel(carousel::Message::Selected(position)) => {
                self.play_position(position);
            }
            Message::PlayFocused => {
                let position = self.carousel_target.round().max(0.0) as usize;
                self.play_position(position);
            }
            Message::Waveform(crate::waveform_view::Message::Preview(value)) => {
                self.seek_preview = Some(value.clamp(0.0, self.duration.max(0.0)));
            }
            Message::Waveform(crate::waveform_view::Message::Commit(value)) => {
                self.seek_preview = None;
                self.seek_to(value);
            }
            Message::SkipSplash => self.splash_dismissed = true,
            Message::DismissStatus => self.status = None,
            Message::StatusExpired(generation) => {
                if generation == self.status_generation {
                    self.status = None;
                }
            }
            Message::DemoScroll(y) => {
                return iced::advanced::widget::operate(
                    iced::advanced::widget::operation::scrollable::scroll_to(
                        iced::widget::Id::new("settings-scroll"),
                        iced::advanced::widget::operation::scrollable::AbsoluteOffset {
                            x: Some(0.0),
                            y: Some(y),
                        },
                    ),
                );
            }
        }
        Task::none()
    }

    fn handle_event(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::Audio(AudioEvent::Position(position)) => {
                self.position = position.max(0.0);
                let difference = self.position - self.lyrics_clock;
                if difference.abs() > 0.35 {
                    self.lyrics_clock = self.position;
                } else {
                    self.lyrics_clock += difference * 0.35;
                }
                self.refresh_lyrics_scroll();
                return self.lyrics_scroll_task();
            }
            Event::Audio(AudioEvent::SeekDone(position)) => {
                self.position = position.max(0.0);
                self.lyrics_clock = self.position;
                self.seek_preview = None;
                self.refresh_lyrics_scroll();
                return self.lyrics_scroll_task();
            }
            Event::Audio(AudioEvent::Duration(duration)) => {
                if duration > 0.0 {
                    self.duration = duration;
                    self.queue.set_duration(duration);
                }
            }
            Event::Audio(AudioEvent::EndOfStream) => return self.on_end_of_stream(),
            Event::Audio(AudioEvent::Error(error)) => {
                self.status = Some(error);
                self.playback = PlaybackState::Stopped;
                self.update_mpris_status();
            }
            Event::Audio(AudioEvent::StateChanged(playing)) => {
                if playing {
                    self.playback = PlaybackState::Playing;
                    self.update_mpris_status();
                } else if self.playback == PlaybackState::Playing {
                    self.playback = PlaybackState::Paused;
                    self.lyrics_clock = self.position;
                    self.update_mpris_status();
                }
            }
            Event::ScanFinished(tracks) => {
                self.scanning = false;
                self.start_library(tracks);
                self.ensure_visible_cover_tasks();
                return dismiss_status_task();
            }
            Event::ScanFailed(error) => {
                self.scanning = false;
                self.status = Some(error);
            }
            Event::CoverLoaded { track_id, cover } => {
                self.cover_loading.remove(&track_id);
                match cover {
                    Ok(cover) => {
                        self.covers.insert(track_id.clone(), cover);
                        if self.current_track().map(|track| track.id.as_str())
                            == Some(track_id.as_str())
                        {
                            self.update_mpris_metadata();
                        }
                    }
                    Err(error) => {
                        log::debug!("Cover unavailable: {error}");
                    }
                }
            }
            Event::CardReady { track_id, card } => {
                self.card_loading.remove(&track_id);
                self.cards.insert(track_id, card);
            }
            Event::WaveformReady { track_id, peaks } => {
                self.waveform_loading.remove(&track_id);
                if self.current_track().map(|track| track.id.as_str()) == Some(track_id.as_str()) {
                    self.waveform = Some(peaks);
                }
            }
            Event::LyricsLoaded { track_id, lyrics } => {
                self.lyrics_loading_ids.remove(&track_id);
                self.lyrics_cache.insert(track_id.clone(), lyrics.clone());
                if self.current_track().map(|track| track.id.as_str()) == Some(track_id.as_str()) {
                    self.lyrics = lyrics;
                    self.lyrics_scroll = 0.0;
                    self.lyrics_scroll_target = 0.0;
                    self.lyrics_animating = self.settings.lyrics_smooth_scroll;
                    self.refresh_lyrics_scroll();
                    self.lyrics_loading = false;
                    self.prefetch_lyrics();
                    return self.lyrics_scroll_task();
                }
            }
            Event::LyricsPrefetched { track_id, lyrics } => {
                self.lyrics_loading_ids.remove(&track_id);
                self.lyrics_cache.insert(track_id, lyrics);
            }
            Event::YtSearchFinished {
                request,
                query,
                result,
            } => {
                if request != self.yt_request {
                    return Task::none();
                }
                self.yt_loading = false;
                match result {
                    Ok(page) => {
                        self.yt_results = ytmusic::prepare_results(&page.entries, &query);
                        self.yt_continuation = page.continuation;
                        self.yt_error = None;
                        self.yt_feedback = if self.yt_results.is_empty() {
                            Some("Ничего не найдено. Попробуйте изменить запрос.".into())
                        } else {
                            Some(format!(
                                "Найдено {}",
                                plural_tracks(self.yt_results.len())
                            ))
                        };
                        return self.load_thumbnails();
                    }
                    Err(error) => {
                        self.yt_error = Some(error.clone());
                        self.yt_feedback = Some(format!("Ошибка поиска: {error}"));
                    }
                }
            }
            Event::YtMoreFinished { request, result } => {
                if request != self.yt_request {
                    return Task::none();
                }
                self.yt_loading = false;
                match result {
                    Ok(page) => {
                        let existing = self
                            .yt_results
                            .iter()
                            .map(|entry| entry.video_id.clone())
                            .collect::<HashSet<_>>();
                        let more = ytmusic::prepare_results(&page.entries, &self.yt_query)
                            .into_iter()
                            .filter(|entry| !existing.contains(&entry.video_id));
                        self.yt_results.extend(more);
                        self.yt_continuation = page.continuation;
                        self.yt_feedback = Some(format!(
                            "Найдено {}",
                            plural_tracks(self.yt_results.len())
                        ));
                        return self.load_thumbnails();
                    }
                    Err(error) => {
                        self.yt_error = Some(error.clone());
                        self.yt_feedback = Some(format!("Ошибка загрузки: {error}"));
                    }
                }
            }
            Event::YtDownloadFinished { video_id, result } => {
                self.yt_progress.remove(&video_id);
                let expire = match &result {
                    Ok(_) => {
                        self.yt_downloads
                            .insert(video_id.clone(), DownloadState::Done);
                        self.schedule_tray_expiry()
                    }
                    Err(error) => {
                        self.yt_downloads
                            .insert(video_id.clone(), DownloadState::Failed);
                        self.yt_download_errors.insert(video_id.clone(), error.clone());
                        self.schedule_tray_expiry()
                    }
                };
                match result {
                    Ok(path) => {
                        if let Some(track) = Track::from_path(&path) {
                            let title = track.title.clone();
                            if let Some(entry) = self.yt_download_titles.get_mut(&video_id) {
                                entry.0 = title.clone();
                                if !track.artist.trim().is_empty() {
                                    entry.1 = track.artist.clone();
                                }
                            }
                            let was_empty = self.queue.is_empty();
                            self.queue.add([track.clone()]);
                            self.ensure_cover(&track);
                            self.save_queue();
                            self.status = Some(format!("Скачано: {title}"));
                            self.yt_feedback = Some(format!("Добавлено в очередь: {title}"));
                            if was_empty {
                                self.play_position(0);
                            }
                        }
                    }
                    Err(error) => {
                        self.yt_feedback = Some(format!("Не удалось скачать: {error}"));
                        self.status = Some(format!("Не удалось скачать: {error}"));
                    }
                }
                return expire;
            }
            Event::Mpris(action) => return self.handle_mpris(action),
        }
        Task::none()
    }

    fn handle_mpris(&mut self, action: MprisAction) -> Task<Message> {
        match action {
            MprisAction::Play => self.play_audio(),
            MprisAction::Pause => self.pause_audio(),
            MprisAction::PlayPause => self.toggle_play(),
            MprisAction::Stop => {
                self.send_audio(AudioCommand::Stop);
                self.playback = PlaybackState::Stopped;
                self.update_mpris_status();
            }
            MprisAction::Next => self.next_track(true),
            MprisAction::Previous => self.previous_track(),
            MprisAction::SeekRelative(micros) => {
                let value = (self.position + micros as f64 / 1_000_000.0)
                    .clamp(0.0, self.duration.max(0.0));
                self.seek_to(value);
            }
            MprisAction::SetPosition(micros) => {
                let value = (micros as f64 / 1_000_000.0).max(0.0);
                self.seek_to(value);
            }
            MprisAction::SetVolume(volume) => {
                self.settings.volume = volume.clamp(0.0, 1.0);
                self.send_audio(AudioCommand::SetVolume(self.settings.volume));
                mpris::send(mpris::Command::Volume(self.settings.volume));
            }
            MprisAction::SetLoop(mode) => {
                self.set_repeat(RepeatMode::from_gsettings(mode));
            }
            MprisAction::SetShuffle(shuffle) => {
                self.queue.set_shuffled(shuffle);
                self.settings.shuffle = shuffle;
                self.sync_carousel_to_current();
                self.save_queue();
            }
            MprisAction::SetRate(rate) => {
                self.rate_draft = rate.clamp(0.5, 2.0);
                self.settings.playback_rate = self.rate_draft;
                self.send_audio(AudioCommand::SetRate(self.rate_draft));
                self.settings
                    .set_double("playback-rate", self.settings.playback_rate);
            }
            MprisAction::Raise => {
                if let Some(id) = self.window_id {
                    return iced::window::gain_focus(id);
                }
            }
            MprisAction::Quit => {
                self.save_all();
                return iced::exit();
            }
        }
        Task::none()
    }

    fn start_library(&mut self, tracks: Vec<Track>) {
        if tracks.is_empty() {
            let (name, has_paths) = self
                .playlists
                .active()
                .map(|playlist| (playlist.name.clone(), !playlist.paths.is_empty()))
                .unwrap_or_else(|| ("Моя музыка".into(), false));
            self.status = Some(if has_paths {
                format!("В плейлисте «{name}» не найдены доступные треки")
            } else {
                format!("Плейлист «{name}» пуст — добавьте музыку")
            });
            return;
        }
        self.queue.replace(tracks);
        self.queue
            .set_repeat_mode(RepeatMode::from_gsettings(self.settings.repeat));
        // Amberol reshuffles at every start. This keeps the first track
        // different instead of always resuming the alphabetically first file.
        if self.queue.len() > 1 {
            self.queue.shuffle_now();
            self.settings.shuffle = true;
        } else {
            self.queue.set_current(0);
        }
        self.settings.queue_pos = Some(0);
        self.save_queue();
        self.status = Some(format!("Добавлено {}", plural_tracks(self.queue.len())));
        self.play_position(0);
        self.send_audio(AudioCommand::Pause);
        self.playback = PlaybackState::Stopped;
        self.update_mpris_status();
        self.carousel_offset = 0.0;
        self.carousel_target = 0.0;
        self.carousel_animating = false;
    }

    fn play_audio(&self) {
        self.send_audio(AudioCommand::Play);
    }

    fn pause_audio(&self) {
        self.send_audio(AudioCommand::Pause);
    }

    fn toggle_play(&mut self) {
        if self.queue.is_empty() {
            if self.scanning {
                return;
            }
            self.status = Some("Add music to your library to start playing".into());
            return;
        }
        match self.playback {
            PlaybackState::Playing => {
                self.send_audio(AudioCommand::Pause);
                self.playback = PlaybackState::Paused;
                self.update_mpris_status();
            }
            PlaybackState::Paused => {
                self.send_audio(AudioCommand::Play);
                self.playback = PlaybackState::Playing;
                self.update_mpris_status();
            }
            PlaybackState::Stopped => {
                if self.duration > 0.0 && self.position >= self.duration - 0.5 {
                    self.seek_to(0.0);
                }
                self.play_audio();
                self.playback = PlaybackState::Playing;
                self.update_mpris_status();
            }
        }
    }

    fn play_position(&mut self, position: usize) {
        if position >= self.queue.len() {
            return;
        }
        if self.queue.current_pos() == Some(position) {
            if self.playback != PlaybackState::Playing {
                self.play_audio();
                self.playback = PlaybackState::Playing;
                self.update_mpris_status();
            }
            self.carousel_target = position as f32;
            self.carousel_animating = true;
            return;
        }

        self.start_position(position);
    }

    /// Load and start `position` even when it is already the queue's current
    /// item.  `advance()`/`retreat()` update the queue before returning, so the
    /// public `play_position` guard (used by a click on the current card) must
    /// not swallow a real next/previous transition.
    fn start_position(&mut self, position: usize) {
        if position >= self.queue.len() {
            return;
        }
        self.queue.set_current(position);
        let Some(track) = self.queue.current().cloned() else {
            return;
        };
        self.position = 0.0;
        self.duration = track.duration;
        self.seek_preview = None;
        self.lyrics = None;
        self.lyrics_loading = false;
        self.lyrics_clock = 0.0;
        self.lyrics_scroll = 0.0;
        self.lyrics_scroll_target = 0.0;
        self.lyrics_animating = self.settings.lyrics_smooth_scroll;
        self.carousel_snap_ticks = 0;
        self.carousel_target = position as f32;
        self.carousel_animating = (self.carousel_offset - self.carousel_target).abs() > 0.001;
        self.ensure_cover(&track);
        self.ensure_carousel_covers();
        self.request_waveform(&track);
        self.request_lyrics(&track);
        self.prefetch_lyrics();
        self.update_mpris_metadata();
        self.send_audio(AudioCommand::SetUri(track.uri.clone()));
        self.send_audio(AudioCommand::Play);
        self.playback = PlaybackState::Playing;
        self.update_mpris_status();
        self.settings.queue_pos = Some(position);
        self.settings.save_session_state();
    }

    fn animation_running(&self) -> bool {
        self.carousel_animating
            || self.carousel_snap_ticks > 0
            || (self.settings_anim - self.settings_target).abs() > 0.001
            || (self.queue_anim - self.queue_target).abs() > 0.001
            || (self.playlist_anim - self.playlist_target).abs() > 0.001
            || (self.speed_anim - self.speed_target).abs() > 0.001
            || (self.youtube_anim - self.youtube_target).abs() > 0.001
            || self.lyrics_animating
    }

    fn tick_animations(&mut self) {
        // The wheel moves the target fractionally.  Once it has been quiet for
        // about 180 ms, settle onto the nearest card without a visible jump.
        if self.carousel_snap_ticks > 0 {
            self.carousel_snap_ticks = self.carousel_snap_ticks.saturating_add(1);
            if self.carousel_snap_ticks > 22 {
                let max = self.carousel_max();
                self.carousel_target = self.carousel_target.round().clamp(0.0, max);
                self.carousel_snap_ticks = 0;
            }
        }

        let difference = self.carousel_target - self.carousel_offset;
        if difference.abs() < 0.0015 {
            self.carousel_offset = self.carousel_target;
        } else {
            // A frame-clock style exponential approach; the target can keep
            // moving under the wheel without restarting the animation.
            self.carousel_offset += difference * 0.12;
        }
        self.carousel_animating = (self.carousel_target - self.carousel_offset).abs() > 0.0015;

        let settings_difference = self.settings_target - self.settings_anim;
        if settings_difference.abs() < 0.0015 {
            self.settings_anim = self.settings_target;
        } else {
            self.settings_anim += settings_difference * 0.14;
        }

        let queue_difference = self.queue_target - self.queue_anim;
        if queue_difference.abs() < 0.0015 {
            self.queue_anim = self.queue_target;
        } else {
            self.queue_anim += queue_difference * 0.14;
        }

        let playlist_difference = self.playlist_target - self.playlist_anim;
        if playlist_difference.abs() < 0.0015 {
            self.playlist_anim = self.playlist_target;
        } else {
            self.playlist_anim += playlist_difference * 0.14;
        }

        let speed_difference = self.speed_target - self.speed_anim;
        if speed_difference.abs() < 0.0015 {
            self.speed_anim = self.speed_target;
        } else {
            self.speed_anim += speed_difference * 0.11;
        }

        let youtube_difference = self.youtube_target - self.youtube_anim;
        if youtube_difference.abs() < 0.0015 {
            self.youtube_anim = self.youtube_target;
        } else {
            self.youtube_anim += youtube_difference * 0.16;
        }

        if self.lyrics_animating {
            let lyrics_difference = self.lyrics_scroll_target - self.lyrics_scroll;
            if lyrics_difference.abs() < 0.35 {
                self.lyrics_scroll = self.lyrics_scroll_target;
                self.lyrics_animating = false;
            } else {
                // A slower ease-out keeps each new line from feeling like a
                // jump while still settling before the next lyric change.
                self.lyrics_scroll += lyrics_difference * 0.06;
            }
        }
    }

    /// Bottom/left/right padding for the toast: above the bottom strip, or
    /// centred in the space next to a side column.
    fn toast_placement(&self) -> (f32, f32, f32) {
        if self.queue.is_empty() {
            return (34.0, 24.0, 24.0);
        }
        let rail = self.carousel_side_width() + 34.0;
        match self.settings.carousel_position {
            settings::CarouselPosition::SideLeft => (24.0, rail, 20.0),
            settings::CarouselPosition::SideRight => (24.0, 20.0, rail),
            // Over the "Список воспроизведения" caption, just above the cards:
            // the only strip of the window that is never interactive.
            _ => (CAROUSEL_HEIGHT - 2.0, 24.0, 24.0),
        }
    }

    fn carousel_max(&self) -> f32 {
        self.queue.len().saturating_sub(1) as f32
    }

    fn button_scale(&self) -> f32 {
        (self.settings.button_size as f32 / 46.0).clamp(0.80, 1.28)
    }

    fn carousel_side_width(&self) -> f32 {
        let window = self.settings.window_width as f32;
        CAROUSEL_SIDE_WIDTH.min((window * 0.36).max(286.0))
    }

    fn side_carousel(&self) -> bool {
        self.settings.carousel_position.is_side()
    }

    fn main_content_width(&self) -> f32 {
        let window = self.settings.window_width as f32;
        if self.side_carousel() {
            (window - self.carousel_side_width() - 54.0).clamp(350.0, 840.0)
        } else {
            (window - 48.0).clamp(350.0, 960.0)
        }
    }

    fn lyrics_content_width(&self) -> f32 {
        (self.main_content_width() - 36.0).clamp(300.0, 720.0)
    }

    fn lyrics_view_height(&self) -> f32 {
        if self.settings.window_height < 900 {
            150.0
        } else {
            (self.settings.window_height as f32 * 0.28).clamp(190.0, 340.0)
        }
    }

    fn lyrics_line_size(&self, distance: Option<usize>) -> f32 {
        let base = (self.settings.lyrics_font_size as f32).clamp(9.0, 42.0);
        let scale = match distance {
            Some(0) => (self.settings.lyrics_active_scale as f32 / 100.0).clamp(0.9, 1.8),
            Some(1) => (self.settings.lyrics_near_scale as f32 / 100.0).clamp(0.9, 1.4),
            _ => 1.0,
        };
        (base * scale).clamp(9.0, 72.0)
    }

    fn lyrics_cell_height(&self, text: &str, size: f32) -> f32 {
        let chars = text.chars().count().max(1) as f32;
        let width = self.lyrics_content_width();
        let rows = (chars * size * 0.54 / width).ceil().max(1.0);
        rows * (size * 1.30 + 4.0) + 10.0
    }

    fn lyrics_metrics(&self) -> Vec<(f32, f32)> {
        let Some(lyrics) = self.lyrics.as_ref() else {
            return Vec::new();
        };
        let active = self.lyrics_active_index();
        lyrics
            .synced
            .iter()
            .enumerate()
            .map(|(index, (_, text))| {
                let size = active
                    .map(|active| self.lyrics_line_size(Some(index.abs_diff(active))))
                    .unwrap_or_else(|| self.lyrics_line_size(None));
                (size, self.lyrics_cell_height(text, size))
            })
            .collect()
    }

    fn lyrics_offset_for(&self, index: Option<usize>) -> f32 {
        let metrics = self.lyrics_metrics();
        if metrics.is_empty() {
            return 0.0;
        }
        let view = self.lyrics_view_height();
        let total: f32 = metrics.iter().map(|(_, height)| height).sum::<f32>()
            + 2.0 * metrics.len().saturating_sub(1) as f32;
        let Some(index) = index else {
            return 0.0;
        };
        let index = index.min(metrics.len() - 1);
        let before: f32 = metrics[..index]
            .iter()
            .map(|(_, height)| height)
            .sum::<f32>()
            + 2.0 * index as f32;
        let target = before + metrics[index].1 / 2.0 - view / 2.0;
        target.clamp(0.0, (total - view).max(0.0))
    }

    fn lyrics_scroll_task(&self) -> Task<Message> {
        if !self.settings.lyrics_open {
            return Task::none();
        }
        let Some(lyrics) = self.lyrics.as_ref() else {
            return Task::none();
        };
        if lyrics.synced.is_empty() {
            return Task::none();
        }
        iced::advanced::widget::operate(
            iced::advanced::widget::operation::scrollable::scroll_to(
                iced::widget::Id::new("lyrics-scroll"),
                iced::advanced::widget::operation::scrollable::AbsoluteOffset {
                    x: Some(0.0),
                    y: Some(self.lyrics_scroll.max(0.0)),
                },
            ),
        )
    }

    fn lyrics_active_index(&self) -> Option<usize> {
        let lyrics = self.lyrics.as_ref()?;
        if lyrics.synced.is_empty() {
            return None;
        }
        let position = self.lyrics_clock + self.settings.lyrics_offset_ms as f64 / 1000.0;
        lyrics
            .synced
            .iter()
            .rposition(|(time, _)| *time <= position)
    }

    fn advance_lyrics_clock(&mut self) {
        if self.playback == PlaybackState::Playing {
            self.lyrics_clock += 0.033 * self.settings.playback_rate;
            let difference = self.position - self.lyrics_clock;
            if difference.abs() > 0.35 {
                self.lyrics_clock = self.position;
            } else {
                self.lyrics_clock += difference * 0.25;
            }
        } else {
            self.lyrics_clock = self.position;
        }
    }

    fn refresh_lyrics_scroll(&mut self) {
        if self.lyrics.is_none() {
            return;
        }
        // Quantise to the active cue: the whole text block scrolls only when
        // the next line starts, together, like turning a page.  The eased
        // scroll below makes that single transition continuous.
        let target = self.lyrics_offset_for(self.lyrics_active_index());
        if !self.settings.lyrics_smooth_scroll {
            self.lyrics_scroll = target;
            self.lyrics_scroll_target = target;
            self.lyrics_animating = false;
            return;
        }
        if (target - self.lyrics_scroll_target).abs() > 0.05 {
            if (target - self.lyrics_scroll).abs() > self.lyrics_view_height() * 0.75 {
                self.lyrics_scroll = target;
            }
            self.lyrics_scroll_target = target;
            self.lyrics_animating = true;
        }
    }

    fn sync_carousel_to_current(&mut self) {
        if let Some(position) = self.queue.current_pos() {
            self.carousel_target = position as f32;
            self.carousel_animating = (self.carousel_offset - self.carousel_target).abs() > 0.001;
            self.ensure_carousel_covers();
        }
    }

    /// A different queue starts at its own beginning.  Snapping avoids
    /// spinning through the outgoing playlist's card indices before showing
    /// the new first track.
    fn reset_carousel_position(&mut self) {
        self.carousel_offset = 0.0;
        self.carousel_target = 0.0;
        self.carousel_animating = false;
        self.carousel_snap_ticks = 0;
    }

    fn next_track(&mut self, from_eos: bool) {
        if self.queue.is_empty() {
            return;
        }
        if self.queue.repeat_mode() == RepeatMode::RepeatOne {
            self.seek_to(0.0);
            if from_eos || self.playback != PlaybackState::Playing {
                self.send_audio(AudioCommand::Play);
                self.playback = PlaybackState::Playing;
                self.update_mpris_status();
            }
            return;
        }
        let advanced = self.queue.advance();
        if let Some(position) = advanced {
            self.start_position(position);
        } else {
            self.send_audio(AudioCommand::Pause);
            self.playback = PlaybackState::Stopped;
            self.position = self.duration;
            self.update_mpris_status();
        }
    }

    fn previous_track(&mut self) {
        if self.position > 10.0 {
            self.seek_to(0.0);
            return;
        }
        if let Some(position) = self.queue.retreat() {
            self.start_position(position);
        } else {
            self.seek_to(0.0);
        }
    }

    fn on_end_of_stream(&mut self) -> Task<Message> {
        if self.queue.repeat_mode() == RepeatMode::RepeatOne {
            self.seek_to(0.0);
            self.send_audio(AudioCommand::Play);
            self.playback = PlaybackState::Playing;
            return Task::none();
        }
        let advanced = self.queue.advance();
        if let Some(position) = advanced {
            self.start_position(position);
        } else {
            self.playback = PlaybackState::Stopped;
            self.position = self.duration;
            self.update_mpris_status();
        }
        Task::none()
    }

    fn seek_to(&mut self, seconds: f64) {
        let value = seconds.clamp(0.0, self.duration.max(0.0));
        self.position = value;
        self.seek_preview = None;
        self.refresh_lyrics_scroll();
        self.send_audio(AudioCommand::Seek(value));
        mpris::send(mpris::Command::Position(value));
    }

    fn set_repeat(&mut self, mode: RepeatMode) {
        self.queue.set_repeat_mode(mode);
        self.settings.repeat = mode.to_gsettings();
        self.settings.save_session_state();
        mpris::send(mpris::Command::Loop(self.settings.repeat));
        self.save_queue();
    }

    fn start_download(&mut self, video_id: String) -> Task<Message> {
        if self.yt_downloads.get(&video_id) == Some(&DownloadState::Downloading) {
            return Task::none();
        }
        if let Some(existing) = ytmusic::existing_download(&video_id) {
            if let Some(track) = Track::from_path(&existing) {
                let title = track.title.clone();
                let was_empty = self.queue.is_empty();
                self.queue.add([track.clone()]);
                self.ensure_cover(&track);
                self.save_queue();
                self.yt_downloads.insert(video_id, DownloadState::Done);
                self.status = Some(format!("Added “{title}”"));
                self.yt_feedback = Some(format!("Уже скачано: {title}"));
                if was_empty {
                    self.play_position(0);
                }
            }
            return Task::none();
        }
        let (title, subtitle) = self
            .yt_results
            .iter()
            .find(|entry| entry.video_id == video_id)
            .map(|entry| (entry.title.clone(), entry.subtitle.clone()))
            .unwrap_or_else(|| ("YouTube Music".to_string(), video_id.clone()));
        let url = format!("https://music.youtube.com/watch?v={video_id}");
        self.spawn_download(video_id, url, title, subtitle)
    }

    /// Run yt-dlp on a worker thread and stream its progress back as
    /// messages. Progress is throttled to roughly one update per percent or
    /// 200 ms, whichever comes first.
    fn spawn_download(
        &mut self,
        video_id: String,
        url: String,
        title: String,
        subtitle: String,
    ) -> Task<Message> {
        enum Update {
            Progress(ytmusic::Progress),
            Finished(Result<PathBuf, String>),
        }

        self.yt_feedback = Some("Скачиваем аудио…".into());
        self.yt_downloads
            .insert(video_id.clone(), DownloadState::Downloading);
        self.yt_progress.insert(
            video_id.clone(),
            ytmusic::Progress::Downloading {
                fraction: None,
                speed: None,
                eta: None,
                title: None,
            },
        );
        self.yt_download_errors.remove(&video_id);
        self.yt_download_titles
            .insert(video_id.clone(), (title, subtitle));
        self.downloads_order.retain(|id| id != &video_id);
        self.downloads_order.push(video_id.clone());
        self.downloads_tray_hidden = false;
        self.downloads_generation = self.downloads_generation.wrapping_add(1);

        let (sender, receiver) = async_channel::unbounded::<Update>();
        std::thread::spawn(move || {
            let progress_sender = sender.clone();
            let mut last_fraction = -1.0_f32;
            let mut last_sent = std::time::Instant::now() - Duration::from_secs(1);
            let mut converting = false;
            let result = ytmusic::download_from_url_with_progress(
                &url,
                &ytmusic::download_dir(),
                move |progress| {
                    let send = match &progress {
                        ytmusic::Progress::Converting => !std::mem::replace(&mut converting, true),
                        ytmusic::Progress::Downloading { fraction, .. } => {
                            let fraction = fraction.unwrap_or(0.0);
                            let due = last_sent.elapsed() >= Duration::from_millis(200)
                                || (fraction - last_fraction).abs() >= 0.01
                                || fraction >= 1.0;
                            if due {
                                last_fraction = fraction;
                            }
                            due && !converting
                        }
                    };
                    if send {
                        last_sent = std::time::Instant::now();
                        let _ = progress_sender.send_blocking(Update::Progress(progress));
                    }
                },
            );
            let _ = sender.send_blocking(Update::Finished(result));
        });

        Task::run(receiver, move |update| match update {
            Update::Progress(progress) => Message::YtProgress(video_id.clone(), progress),
            Update::Finished(result) => Message::Event(Event::YtDownloadFinished {
                video_id: video_id.clone(),
                result,
            }),
        })
    }

    fn active_downloads(&self) -> usize {
        self.yt_downloads
            .values()
            .filter(|state| **state == DownloadState::Downloading)
            .count()
    }

    /// Once nothing is downloading any more, keep the finished rows visible
    /// for a moment and then fold the tray away.
    fn schedule_tray_expiry(&mut self) -> Task<Message> {
        if self.active_downloads() > 0 {
            return Task::none();
        }
        self.downloads_generation = self.downloads_generation.wrapping_add(1);
        let generation = self.downloads_generation;
        Task::perform(
            async { async_io::Timer::after(Duration::from_secs(7)).await },
            move |_| Message::DownloadsTrayExpire(generation),
        )
    }

    fn submit_youtube(&mut self) -> Task<Message> {
        self.yt_debounce_generation = self.yt_debounce_generation.wrapping_add(1);
        let query = self.yt_query.trim().to_string();
        if query.is_empty() {
            return Task::none();
        }
        if ytmusic::is_youtube_url(&query) {
            return self.download_url(query);
        }
        if query.chars().count() < 2 {
            self.yt_feedback = Some("Введите не менее двух символов.".into());
            return Task::none();
        }
        self.yt_request = self.yt_request.wrapping_add(1);
        let request = self.yt_request;
        self.yt_loading = true;
        self.yt_error = None;
        self.yt_feedback = None;
        self.yt_results.clear();
        self.yt_continuation = None;
        let query_for_task = query.clone();
        Task::perform(
            async move {
                let result = match ytmusic::search(&query_for_task, SearchFilter::All) {
                    Ok(page) if page.entries.is_empty() => {
                        let reversed = query_for_task
                            .split_whitespace()
                            .rev()
                            .collect::<Vec<_>>()
                            .join(" ");
                        if reversed != query_for_task {
                            ytmusic::search(&reversed, SearchFilter::All)
                        } else {
                            Ok(page)
                        }
                    }
                    result => result,
                };
                (query_for_task, result)
            },
            move |(query, result)| {
                Message::Event(Event::YtSearchFinished {
                    request,
                    query,
                    result,
                })
            },
        )
    }

    fn download_url(&mut self, url: String) -> Task<Message> {
        let video_id = ytmusic::video_id_from_url(&url).unwrap_or_else(|| "url".to_string());
        if self.yt_downloads.get(&video_id) == Some(&DownloadState::Downloading) {
            return Task::none();
        }
        let subtitle = url.clone();
        self.spawn_download(video_id, url, "Ссылка YouTube".to_string(), subtitle)
    }

    fn more_youtube(&mut self) -> Task<Message> {
        let Some(token) = self.yt_continuation.clone() else {
            return Task::none();
        };
        self.yt_request += 1;
        let request = self.yt_request;
        self.yt_loading = true;
        Task::perform(
            async move { ytmusic::search_continuation(&token) },
            move |result| Message::Event(Event::YtMoreFinished { request, result }),
        )
    }

    /// Fetch and decode every result's thumbnail on a small worker pool.
    /// Cached ones come back within milliseconds, network ones in parallel,
    /// and nothing is decoded on the UI thread.
    fn load_thumbnails(&mut self) -> Task<Message> {
        let pending: Vec<Entry> = self
            .yt_results
            .iter()
            .filter(|entry| {
                !self.yt_thumbs.contains_key(&entry.video_id)
                    && !self.yt_thumbs_loading.contains(&entry.video_id)
            })
            .cloned()
            .collect();
        if pending.is_empty() {
            return Task::none();
        }
        for entry in &pending {
            self.yt_thumbs_loading.insert(entry.video_id.clone());
        }

        let (jobs_tx, jobs_rx) = async_channel::unbounded::<Entry>();
        let (done_tx, done_rx) =
            async_channel::unbounded::<(String, Option<iced::widget::image::Handle>)>();
        // Cached thumbnails first, so they all pop in at once.
        let (mut cached, mut remote): (Vec<Entry>, Vec<Entry>) = pending
            .into_iter()
            .partition(|entry| ytmusic::thumbnail_path(&entry.video_id).is_file());
        cached.append(&mut remote);
        for entry in cached {
            let _ = jobs_tx.send_blocking(entry);
        }
        jobs_tx.close();
        for _ in 0..8 {
            let jobs = jobs_rx.clone();
            let done = done_tx.clone();
            std::thread::spawn(move || {
                while let Ok(entry) = jobs.recv_blocking() {
                    let handle = ytmusic::fetch_thumbnail(&entry)
                        .and_then(|path| thumbnail_handle(&path));
                    if done.send_blocking((entry.video_id, handle)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(done_tx);
        Task::run(done_rx, |(video_id, handle)| Message::ThumbDecoded(video_id, handle))
    }

    fn ensure_cover(&mut self, track: &Track) {
        // A cover can already be cached by the playlist detail list, which only
        // loads artwork.  In that case the carousel card still has to be baked,
        // otherwise the centred row stays transparent forever after switching
        // to that playlist.
        if let Some(cover) = self.covers.get(&track.id).cloned() {
            self.ensure_card_from_cover(track, cover);
            return;
        }
        if !self.cover_loading.insert(track.id.clone()) {
            return;
        }
        self.card_loading.insert(track.id.clone());
        let track = track.clone();
        std::thread::spawn(move || {
            let placeholder = Cover::placeholder(&track.id);
            let cover = cover::load_cover(&track).map(Arc::new);
            let card = match &cover {
                Ok(cover) => crate::card::bake(&track, cover),
                Err(_) => crate::card::bake(&track, &placeholder),
            };
            events::send(Event::CoverLoaded {
                track_id: track.id.clone(),
                cover,
            });
            if let Some(card) = card {
                events::send(Event::CardReady {
                    track_id: track.id,
                    card,
                });
            }
        });
    }

    /// Bake only the carousel card when its artwork is already in memory.
    /// Loading the cover again would be wasted disk I/O.
    fn ensure_card_from_cover(&mut self, track: &Track, cover: Arc<Cover>) {
        if self.cards.contains_key(&track.id) || !self.card_loading.insert(track.id.clone()) {
            return;
        }
        let track = track.clone();
        std::thread::spawn(move || {
            if let Some(card) = crate::card::bake(&track, &cover) {
                events::send(Event::CardReady {
                    track_id: track.id,
                    card,
                });
            }
        });
    }

    fn ensure_visible_cover_tasks(&mut self) {
        for position in 0..self.queue.len().min(7) {
            if let Some(track) = self.queue.track_at(position).cloned() {
                self.ensure_cover(&track);
            }
        }
        if let Some(track) = self.queue.current().cloned() {
            self.ensure_cover(&track);
        }
    }

    /// Load artwork for the playlist track list without spawning one thread per
    /// row. Four workers fill the cache progressively while the drawer is open.
    fn ensure_playlist_detail_covers(&mut self) {
        let missing: Vec<Track> = self
            .playlist_detail_tracks
            .iter()
            .filter(|track| {
                !self.covers.contains_key(&track.id) && !self.cover_loading.contains(&track.id)
            })
            .cloned()
            .collect();
        if missing.is_empty() {
            return;
        }

        for track in &missing {
            self.cover_loading.insert(track.id.clone());
        }

        let workers = missing.len().min(4);
        let chunk_size = missing.len().div_ceil(workers);
        for chunk in missing.chunks(chunk_size) {
            let chunk = chunk.to_vec();
            std::thread::spawn(move || {
                for track in chunk {
                    let cover = cover::load_cover(&track).map(Arc::new);
                    events::send(Event::CoverLoaded {
                        track_id: track.id.clone(),
                        cover,
                    });
                }
            });
        }
    }

    fn ensure_carousel_covers(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let centre = self.carousel_target.round() as isize;
        let last = self.queue.len() as isize - 1;
        for position in (centre - 5).max(0)..=(centre + 5).min(last) {
            if let Some(track) = self.queue.track_at(position as usize).cloned() {
                self.ensure_cover(&track);
            }
        }
    }

    fn send_audio(&self, command: AudioCommand) {
        let _ = self.audio.send_blocking(command);
    }

    fn request_waveform(&mut self, track: &Track) {
        self.waveform = None;
        if self.waveform_loading.contains(&track.id) {
            return;
        }
        // Load the disk cache synchronously: it is a small JSON file and
        // avoids a visible flash of the empty waveform.
        if let Some(key) = track.waveform_key.as_deref() {
            if let Some(peaks) = crate::waveform::load_cached(key) {
                self.waveform = Some(Arc::new(peaks));
                return;
            }
        }
        self.waveform_loading.insert(track.id.clone());
        let track = track.clone();
        std::thread::spawn(move || {
            let peaks = crate::waveform::peaks_for(
                &track.uri,
                track.waveform_key.as_deref(),
            );
            events::send(Event::WaveformReady {
                track_id: track.id,
                peaks: Arc::new(peaks),
            });
        });
    }

    fn request_lyrics(&mut self, track: &Track) {
        if let Some(cached) = self.lyrics_cache.get(&track.id) {
            self.lyrics = cached.clone();
            self.lyrics_loading = false;
            return;
        }
        if !self.lyrics_loading_ids.insert(track.id.clone()) {
            self.lyrics_loading = true;
            return;
        }
        self.lyrics_loading = true;
        let track = track.clone();
        let track_id = track.id.clone();
        std::thread::spawn(move || {
            let lyrics = lyrics::lyrics_for_track(&track);
            events::send(Event::LyricsLoaded { track_id, lyrics });
        });
    }

    fn prefetch_lyrics(&mut self) {
        let Some(current) = self.queue.current_pos() else {
            return;
        };
        let next_position = if current + 1 < self.queue.len() {
            Some(current + 1)
        } else if self.queue.repeat_mode() == RepeatMode::RepeatAll && !self.queue.is_empty() {
            Some(0)
        } else {
            None
        };
        let Some(track) = next_position
            .and_then(|position| self.queue.track_at(position))
            .cloned()
        else {
            return;
        };
        if self.lyrics_cache.contains_key(&track.id)
            || !self.lyrics_loading_ids.insert(track.id.clone())
        {
            return;
        }
        std::thread::spawn(move || {
            let lyrics = lyrics::lyrics_for_track(&track);
            events::send(Event::LyricsPrefetched {
                track_id: track.id,
                lyrics,
            });
        });
    }

    fn current_track(&self) -> Option<&Track> {
        self.queue.current()
    }

    fn current_cover(&self) -> Arc<Cover> {
        self.current_track()
            .and_then(|track| self.covers.get(&track.id))
            .cloned()
            .unwrap_or_else(|| self.placeholder.clone())
    }

    fn accent(&self) -> Color {
        let palette = self.current_cover().palette;
        if self.settings.enable_recoloring {
            palette.to_iced()
        } else {
            Color::from_rgb8(0xE8, 0xB2, 0x6A)
        }
    }

    fn apply_rate(&mut self, value: f64) {
        let value = value.clamp(0.5, 2.0);
        self.rate_draft = value;
        self.settings.playback_rate = value;
        self.send_audio(AudioCommand::SetRate(value));
        mpris::send(mpris::Command::Rate(value));
    }

    fn commit_playlist_transfer(&mut self) -> Task<Message> {
        let Some(source_id) = self.playlist_detail else {
            return Task::none();
        };
        let Some(target_id) = self.playlist_transfer_target else {
            self.status = Some("Выберите плейлист, куда перенести треки".into());
            return dismiss_status_task();
        };
        if source_id == target_id {
            self.status = Some("Источник и назначение совпадают".into());
            return dismiss_status_task();
        }
        if self.playlist_transfer_selected.is_empty() {
            self.status = Some("Отметьте треки галочками".into());
            return dismiss_status_task();
        }
        let Some((source_name, target_name, source_paths)) = self
            .playlists
            .find(source_id)
            .zip(self.playlists.find(target_id))
            .map(|(source, target)| {
                (
                    source.name.clone(),
                    target.name.clone(),
                    source.paths.clone(),
                )
            })
        else {
            return Task::none();
        };

        let selected: Vec<PathBuf> = source_paths
            .iter()
            .filter(|path| {
                self.playlist_transfer_selected
                    .contains(&path.to_string_lossy().to_string())
            })
            .cloned()
            .collect();
        if selected.is_empty() {
            self.status = Some("Отметьте треки галочками".into());
            return dismiss_status_task();
        }
        let selected_set: HashSet<PathBuf> = selected.iter().cloned().collect();

        // The active queue is the source of truth for the outgoing playlist.
        self.save_queue();
        if let Some(source) = self.playlists.find_mut(source_id) {
            source.paths.retain(|path| !selected_set.contains(path));
        }
        if let Some(target) = self.playlists.find_mut(target_id) {
            for path in &selected {
                if !target.paths.contains(path) {
                    target.paths.push(path.clone());
                }
            }
        }
        self.playlists.save();

        let active = self.playlists.active;
        if active == Some(source_id) {
            self.remove_tracks_by_paths(&selected_set);
        } else if active == Some(target_id) {
            let was_empty = self.queue.is_empty();
            let tracks = playlists::resolve(&selected);
            self.queue.add(tracks);
            if was_empty && !self.queue.is_empty() {
                self.queue.set_current(0);
                self.start_position(0);
            }
            self.ensure_visible_cover_tasks();
            self.sync_carousel_to_current();
        }

        if let Some(paths) = self
            .playlists
            .find(source_id)
            .map(|playlist| playlist.paths.clone())
        {
            self.playlist_detail_tracks = playlists::resolve(&paths);
            self.ensure_playlist_detail_covers();
        }
        if active == Some(source_id) || active == Some(target_id) {
            self.save_queue();
        }
        self.playlist_transfer_selected.clear();
        self.playlist_transfer_target = None;
        self.status = Some(format!(
            "Перенесено {} в «{target_name}» из «{source_name}»",
            plural_tracks(selected.len())
        ));
        dismiss_status_task()
    }

    fn remove_tracks_by_paths(&mut self, paths: &HashSet<PathBuf>) {
        let current_id = self.current_track().map(|track| track.id.clone());
        let mut removed_current = false;
        for position in (0..self.queue.len()).rev() {
            let Some(track) = self.queue.track_at(position) else {
                continue;
            };
            if paths.contains(&track.path) {
                if current_id.as_deref() == Some(track.id.as_str()) {
                    removed_current = true;
                }
                self.queue.remove_pos(position);
            }
        }
        self.selected_tracks.clear();
        if self.queue.is_empty() {
            self.send_audio(AudioCommand::Stop);
            self.playback = PlaybackState::Stopped;
            self.position = 0.0;
            self.duration = 0.0;
            self.lyrics = None;
            self.waveform = None;
            self.carousel_offset = 0.0;
            self.carousel_target = 0.0;
            self.carousel_animating = false;
            self.settings.queue_pos = None;
        } else if removed_current {
            self.start_position(self.queue.current_pos().unwrap_or(0));
            self.sync_carousel_to_current();
        }
    }

    fn activate_playlist(&mut self, id: u64) {
        if self.playlists.active == Some(id) {
            return;
        }
        let Some((name, paths)) = self
            .playlists
            .find(id)
            .map(|playlist| (playlist.name.clone(), playlist.paths.clone()))
        else {
            return;
        };
        // Preserve the queue that belonged to the outgoing playlist before
        // adopting the selected paths.
        self.save_queue();
        self.playlists.set_active(id);
        let tracks = playlists::resolve(&paths);
        self.replace_queue_with_playlist(tracks, name);
    }

    fn load_active_playlist(&mut self) {
        let Some((name, paths)) = self
            .playlists
            .active()
            .map(|playlist| (playlist.name.clone(), playlist.paths.clone()))
        else {
            self.clear_for_playlist();
            return;
        };
        let tracks = playlists::resolve(&paths);
        self.replace_queue_with_playlist(tracks, name);
    }

    fn replace_queue_with_playlist(&mut self, tracks: Vec<Track>, name: String) {
        self.reset_carousel_position();
        self.queue.replace(tracks);
        self.queue
            .set_repeat_mode(RepeatMode::from_gsettings(self.settings.repeat));
        self.queue_search_open = false;
        self.selection_mode = false;
        self.selected_tracks.clear();

        if self.queue.is_empty() {
            self.settings.queue_pos = None;
            self.clear_for_playlist();
            self.status = Some(format!("Плейлист «{name}» пуст"));
            return;
        }

        if self.settings.shuffle && self.queue.len() > 1 {
            self.queue.shuffle_now();
        } else {
            self.queue.set_current(0);
        }
        self.settings.queue_pos = Some(0);
        self.save_queue();
        self.start_position(0);
        self.ensure_visible_cover_tasks();
        self.sync_carousel_to_current();
        self.status = Some(format!(
            "Плейлист «{name}» · {}",
            plural_tracks(self.queue.len())
        ));
    }

    fn clear_for_playlist(&mut self) {
        self.send_audio(AudioCommand::Stop);
        self.queue.clear();
        self.selected_tracks.clear();
        self.selection_mode = false;
        self.playback = PlaybackState::Stopped;
        self.position = 0.0;
        self.duration = 0.0;
        self.lyrics = None;
        self.waveform = None;
        self.reset_carousel_position();
        self.settings.queue_pos = None;
        self.save_queue();
    }

    fn save_queue(&mut self) {
        storage::store_playlist(self.queue.source_songs());
        self.playlists
            .set_active_paths(playlists::paths_from_tracks(self.queue.source_songs()));
        self.playlists.save();
        self.settings.save_session_state();
    }

    fn save_all(&mut self) {
        self.settings.save_window_size();
        self.settings.queue_pos = self.queue.current_pos();
        self.settings.save_session_state();
        storage::store_playlist(self.queue.source_songs());
        self.playlists
            .set_active_paths(playlists::paths_from_tracks(self.queue.source_songs()));
        self.playlists.save();
    }

    fn update_mpris_metadata(&self) {
        let Some(track) = self.current_track() else {
            return;
        };
        let art = self
            .covers
            .get(&track.id)
            .and_then(|cover| cover.art_path.clone())
            .or_else(|| cover::art_path_if_present(&track.id));
        mpris::send(mpris::Command::Metadata {
            track_id: track.id.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            duration: if self.duration > 0.0 {
                self.duration
            } else {
                track.duration
            },
            uri: track.uri.clone(),
            art_url: art,
        });
        mpris::send(mpris::Command::Loop(self.settings.repeat));
        mpris::send(mpris::Command::Shuffle(self.queue.is_shuffled()));
        mpris::send(mpris::Command::Rate(self.settings.playback_rate));
        mpris::send(mpris::Command::Volume(self.settings.volume));
    }

    fn update_mpris_status(&self) {
        mpris::send(mpris::Command::PlaybackStatus(self.playback.to_mpris()));
        mpris::send(mpris::Command::Position(self.position));
    }
}

impl App {
    pub fn view(&self) -> Element<'_, Message> {
        if self.scanning && self.queue.is_empty() && !self.splash_dismissed {
            return self.splash_view();
        }

        let accent = self.accent();
        let cover = self.current_cover();
        let palette = cover.palette;
        let mut layers: Vec<Element<'_, Message>> = Vec::new();

        layers.push(
            container(iced::widget::space::vertical())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_| container::Style {
                    background: Some(Background::Color(BACKGROUND)),
                    ..Default::default()
                })
                .into(),
        );

        // The album-colour wash from GTK Amberol: a soft diagonal gradient
        // derived from the artwork, with the blurred artwork itself optional.
        let strength = if self.settings.enable_recoloring {
            self.settings.background_opacity.clamp(0.25, 1.0) as f32
        } else if self.settings.cover_background {
            // The GTK build keeps a soft album-colour wash even when the
            // stronger "colours from cover" option is off; it is what makes
            // the blurred artwork feel alive instead of grey.
            0.55
        } else {
            0.0
        };
        let tint = Color::from_rgb8(
            palette.accent[0],
            palette.accent[1],
            palette.accent[2],
        );
        let tint2 = Color::from_rgb8(
            palette.accent2[0],
            palette.accent2[1],
            palette.accent2[2],
        );
        let wash = iced::Gradient::Linear(
            iced::gradient::Linear::new(iced::Radians(0.62))
                .add_stop(0.0, tint.scale_alpha(0.36 * strength))
                .add_stop(0.42, tint2.scale_alpha(0.18 * strength))
                .add_stop(0.76, Color::from_rgba(0.02, 0.024, 0.032, 0.42 * strength))
                .add_stop(1.0, Color::from_rgba(0.012, 0.014, 0.02, 0.78 * strength)),
        );
        layers.push(
            container(iced::widget::space::vertical())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Gradient(wash.clone())),
                    ..Default::default()
                })
                .into(),
        );

        if self.settings.cover_background {
            layers.push(
                image(cover.blur_handle.clone())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .content_fit(ContentFit::Cover)
                    .opacity(0.62_f32)
                    .into(),
            );
            layers.push(
                container(iced::widget::space::vertical())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(|_| container::Style {
                        background: Some(Background::Color(Color::from_rgba(
                            0.015, 0.017, 0.023, 0.55,
                        ))),
                        ..Default::default()
                    })
                    .into(),
            );
        }

        if self.queue.is_empty() {
            layers.push(self.empty_view(accent));
        } else {
            layers.push(self.main_view(accent));
        }

        if let Some(tray) = self.downloads_tray(accent) {
            layers.push(tray);
        }
        if let Some(status) = &self.status {
            let (bottom, left, right) = self.toast_placement();
            layers.push(status_toast(status, accent, bottom, left, right));
        }

        if (self.show_playlists || self.playlist_anim > 0.001)
            && !self.show_settings
            && !self.show_youtube
            && !self.show_add_path
        {
            layers.push(self.playlists_overlay(self.playlist_anim));
        }
        if (self.settings.queue_open || self.queue_anim > 0.001)
            && !self.show_settings
            && !self.show_youtube
            && !self.show_playlists
            && self.playlist_anim <= 0.001
        {
            layers.push(self.queue_overlay(accent, self.queue_anim));
        }
        if self.show_add_path {
            layers.push(self.add_path_overlay(accent));
        }
        if self.show_settings || self.settings_anim > 0.001 {
            layers.push(self.settings_overlay(accent, self.settings_anim));
        } else if self.show_youtube || self.youtube_anim > 0.001 {
            layers.push(self.youtube_overlay(accent, self.youtube_anim));
        }

        Stack::with_children(layers)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn splash_view(&self) -> Element<'_, Message> {
        let bars = widget::row(vec![
            logo_bar(22.0),
            logo_bar(34.0),
            logo_bar(44.0),
            logo_bar(32.0),
            logo_bar(20.0),
        ])
        .spacing(6)
        .align_y(Alignment::Center);

        let logo = container(bars)
            .width(Length::Fixed(112.0))
            .height(Length::Fixed(112.0))
            .center_x(Length::Fixed(112.0))
            .center_y(Length::Fixed(112.0))
            .style(startup_logo());

        let progress = container(
            widget::progress_bar(0.0..=1.0, 0.42)
                .style(progress_style()),
        )
        .width(Length::Fixed(232.0))
        .height(Length::Fixed(4.0));

        let mut content = widget::column(Vec::new())
            .spacing(14)
            .width(Length::Fill)
            .align_x(Alignment::Center)
            .push(logo)
            .push(
                widget::text("MUSSIE")
                    .size(34)
                    .font(Font {
                        weight: iced::font::Weight::Bold,
                        ..Font::DEFAULT
                    })
                    .color(TEXT)
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .push(
                widget::text("музыка в движении")
                    .size(11)
                    .color(MUTED)
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .push(iced::widget::space::vertical().height(Length::Fixed(10.0)))
            .push(
                widget::text("Локальная коллекция, YouTube Music и\nживые тексты песен в одном плеере.")
                    .size(14)
                    .color(Color::from_rgba(0.82, 0.83, 0.88, 0.9))
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .push(iced::widget::space::vertical().height(Length::Fixed(20.0)))
            .push(progress)
            .push(
                widget::text("ЗАГРУЖАЕМ БИБЛИОТЕКУ")
                    .size(10)
                    .color(MUTED)
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            );

        if self.scanning {
            content = content.push(
                button(widget::text("Пропустить").size(12).color(MUTED))
                    .padding([8, 16])
                    .style(button_ghost(MUTED))
                    .on_press(Message::SkipSplash),
            );
        }

        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(Color::from_rgb(0.016, 0.017, 0.021))),
                ..Default::default()
            })
            .into()
    }

    fn main_view(&self, accent: Color) -> Element<'_, Message> {
        let Some(track) = self.current_track() else {
            return self.empty_view(accent);
        };
        let cover = self.current_cover();
        let palette = cover.palette;
        let height = self.settings.window_height as f32;
        let show_lyrics = self.settings.lyrics_open && !self.lyrics_missing();
        let compact = show_lyrics;
        let content_width = self.main_content_width();
        let speed_room = if show_lyrics { 150.0 } else { 250.0 };
        // With the queue in a side column the whole window height belongs to
        // the player: a big cover and larger type instead of empty space.
        let roomy = self.side_carousel() && !compact;
        let type_scale = if roomy { 1.25 } else { 1.0 };
        let max_cover = (content_width - speed_room)
            .clamp(160.0, if roomy { 480.0 } else { 360.0 });

        // Everything under the artwork has a fixed height; the cover gets what
        // is left so the action row never falls off a short window.
        let below_art = 183.0 + 110.0 * self.button_scale() + if roomy { 34.0 } else { 0.0 };
        let chrome = 52.0
            + if self.side_carousel() {
                0.0
            } else {
                CAROUSEL_HEIGHT + 34.0
            };
        let fits = (height - chrome - below_art).max(96.0);
        let cover_side = if compact && self.side_carousel() {
            (height * 0.2)
                .min(height - chrome - below_art - 8.0 - self.lyrics_view_height())
                .clamp(104.0, 220.0)
        } else if compact {
            (height * 0.12).clamp(88.0, 128.0)
        } else {
            let preferred = self.settings.cover_size as f32;
            let preferred = if roomy {
                preferred.max(height * 0.40)
            } else {
                preferred.min(height * 0.38)
            };
            preferred.min(fits).clamp(96.0, max_cover)
        };
        let art_radius = cover_side * 30.0 / 512.0;

        let art = container(
            image(cover.handle.clone())
                .width(Length::Fixed(cover_side))
                .height(Length::Fixed(cover_side))
                .content_fit(ContentFit::Contain),
        )
        .padding(0)
        .style(cover_shadow(art_radius));

        let waveform_width = if roomy {
            content_width.clamp(280.0, cover_side.max(420.0) + 80.0)
        } else {
            content_width.clamp(280.0, 420.0)
        };
        let volume_width = content_width.clamp(280.0, 440.0);
        let position = self
            .seek_preview
            .unwrap_or(self.position)
            .clamp(0.0, self.duration.max(0.0));
        let waveform = crate::waveform_view::view(
            self.waveform.clone(),
            position,
            self.duration,
            Color::from_rgb(0.91, 0.92, 0.96),
        )
        .map(Message::Waveform);

        let times = widget::row(Vec::new())
            .width(Length::Fixed(waveform_width))
            .push(
                widget::text(format_time(position))
                    .size(10.0 * type_scale)
                    .color(MUTED)
                    .width(Length::Fill),
            )
            .push(
                widget::text(format_remaining(self.duration - position))
                    .size(10.0 * type_scale)
                    .color(MUTED),
            );

        let title = container(
            widget::text(&track.title)
                .size(if compact {
                    if self.side_carousel() { 25.0 } else { 21.0 }
                } else {
                    27.0 * type_scale
                })
                .font(Font {
                    weight: iced::font::Weight::Bold,
                    ..Font::DEFAULT
                })
                .color(TEXT)
                .width(Length::Fill)
                .align_x(Alignment::Center)
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true)
        .padding(Padding::from([0, 36]));

        let artist = container(
            widget::text(&track.artist)
                .size(if compact {
                    if self.side_carousel() { 14.0 } else { 12.0 }
                } else {
                    14.0 * type_scale
                })
                .color(Color::from_rgba(0.88, 0.89, 0.93, 0.82))
                .width(Length::Fixed(content_width.min(720.0)))
                .align_x(Alignment::Center)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        )
        .width(Length::Fill)
        .center_x(Length::Fill);

        let album = if track.album.trim().is_empty() {
            String::new()
        } else {
            track.album.clone()
        };
        let album = widget::text(album)
            .size(11.0 * type_scale)
            .color(MUTED)
            .width(Length::Fill)
            .align_x(Alignment::Center);

        let details = widget::column(Vec::new())
            .spacing(2)
            .width(Length::Fill)
            .push(title)
            .push(artist)
            .push(album);

        let transport = self.transport_view(accent);
        let volume = self.volume_view(accent, volume_width);
        let actions = self.action_row(accent, content_width);
        let art_stage = self.speed_control_stage(art.into(), cover_side);

        let mut center = widget::column(Vec::new())
            .spacing(if compact { 3 } else { 5 })
            .width(Length::Fill)
            .align_x(Alignment::Center)
            .push(art_stage)
            .push(container(waveform).width(Length::Fixed(waveform_width)))
            .push(times)
            .push(details)
            .push(transport)
            .push(volume)
            .push(actions);

        if show_lyrics {
            center = center
                .push(space::vertical().height(Length::Fixed(8.0)))
                .push(
                    container(self.lyrics_view(accent, palette))
                        .height(Length::Fixed(self.lyrics_view_height()))
                        .width(Length::Fixed(content_width.min(720.0))),
                );
        }

        let body = container(center)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill);

        let carousel = self.carousel_section(accent);

        if self.side_carousel() {
            let stage: Element<'_, Message> =
                if self.settings.carousel_position == settings::CarouselPosition::SideLeft {
                    widget::row(vec![carousel, body.into()])
                        .spacing(14)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .into()
                } else {
                    widget::row(vec![body.into(), carousel])
                        .spacing(14)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .into()
                };
            return widget::column(Vec::new())
                .spacing(2)
                .padding(Padding::from([2.0, 20.0]))
                .width(Length::Fill)
                .height(Length::Fill)
                .push(self.header_view(accent))
                .push(
                    container(stage)
                        .width(Length::Fill)
                        .height(Length::Fill),
                )
                .into();
        }

        widget::column(Vec::new())
            .spacing(2)
            .padding(Padding::from([2.0, 24.0]))
            .width(Length::Fill)
            .height(Length::Fill)
            .push(self.header_view(accent))
            .push(container(body).height(Length::Fill))
            .push(carousel)
            .into()
    }

    fn header_view(&self, accent: Color) -> Element<'_, Message> {
        let close = circle_icon(
            "/usr/share/icons/Adwaita/symbolic/ui/window-close-symbolic.svg",
            15.0,
            30.0,
            SOFT,
            false,
            accent,
            Message::Quit,
        );
        let settings = circle_icon(
            "/usr/share/icons/Adwaita/symbolic/legacy/emblem-system-symbolic.svg",
            15.0,
            30.0,
            if self.show_settings { TEXT } else { SOFT },
            self.show_settings,
            accent,
            Message::ToggleSettings,
        );

        widget::row(Vec::new())
            .spacing(6)
            .align_y(Alignment::Center)
            .height(Length::Fixed(32.0))
            .padding(Padding::from([0, 4]))
            .push(
                widget::text("M U S S I E")
                    .size(9)
                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.28)),
            )
            .push(iced::widget::space::horizontal())
            .push(settings)
            .push(close)
            .into()
    }

    fn transport_view(&self, accent: Color) -> Element<'_, Message> {
        let scale = self.button_scale();
        let small = 46.0 * scale;
        let small_icon = 20.0 * scale;
        let large = 68.0 * scale;
        let large_icon = 28.0 * scale;
        let slot_width = large;

        let shuffle_active = self.queue.is_shuffled();
        let repeat = self.queue.repeat_mode();
        let play_icon = if self.playback == PlaybackState::Playing {
            "media-playback-pause-symbolic"
        } else {
            "media-playback-start-symbolic"
        };

        let shuffle = circle_icon(
            "/usr/share/icons/Adwaita/symbolic/status/media-playlist-shuffle-symbolic.svg",
            small_icon,
            small,
            if shuffle_active { TEXT } else { SOFT },
            shuffle_active,
            accent,
            Message::ToggleShuffle,
        );
        let previous = circle_icon(
            "/usr/share/icons/Adwaita/symbolic/actions/media-skip-backward-symbolic.svg",
            small_icon,
            small,
            SOFT,
            false,
            accent,
            Message::Previous,
        );
        let play = button(svg_icon(
            &format!(
                "/usr/share/icons/Adwaita/symbolic/actions/{play_icon}.svg"
            ),
            large_icon,
            TEXT,
        ))
        .width(Length::Fixed(large))
        .height(Length::Fixed(large))
        .padding((large - large_icon) / 2.0)
        .style(button_play())
        .on_press(Message::PlayPause);
        let next = circle_icon(
            "/usr/share/icons/Adwaita/symbolic/actions/media-skip-forward-symbolic.svg",
            small_icon,
            small,
            SOFT,
            false,
            accent,
            Message::Next,
        );
        let repeat_icon = if repeat == RepeatMode::RepeatOne {
            "/usr/share/icons/Adwaita/symbolic/status/media-playlist-repeat-song-symbolic.svg"
        } else {
            "/usr/share/icons/Adwaita/symbolic/status/media-playlist-repeat-symbolic.svg"
        };
        let repeat = circle_icon(
            repeat_icon,
            small_icon,
            small,
            if repeat == RepeatMode::Consecutive { SOFT } else { TEXT },
            repeat != RepeatMode::Consecutive,
            accent,
            Message::CycleRepeat,
        );

        widget::row(vec![
            container(shuffle)
                .width(Length::Fixed(slot_width))
                .center_x(Length::Fixed(slot_width))
                .into(),
            container(previous)
                .width(Length::Fixed(slot_width))
                .center_x(Length::Fixed(slot_width))
                .into(),
            container(play)
                .width(Length::Fixed(slot_width))
                .center_x(Length::Fixed(slot_width))
                .into(),
            container(next)
                .width(Length::Fixed(slot_width))
                .center_x(Length::Fixed(slot_width))
                .into(),
            container(repeat)
                .width(Length::Fixed(slot_width))
                .center_x(Length::Fixed(slot_width))
                .into(),
        ])
        .spacing(0)
        .align_y(Alignment::Center)
        .into()
    }

    fn volume_view(&self, _accent: Color, width: f32) -> Element<'_, Message> {
        let muted = self.settings.volume <= 0.001;
        let left_icon = if muted {
            "/usr/share/icons/Adwaita/symbolic/status/audio-volume-muted-symbolic.svg"
        } else {
            "/usr/share/icons/Adwaita/symbolic/status/audio-volume-low-symbolic.svg"
        };
        let mute = button(svg_icon(left_icon, 15.0, MUTED))
            .padding([5, 7])
            .style(button_ghost(MUTED))
            .on_press(Message::ToggleMute);

        widget::row(Vec::new())
            .spacing(8)
            .align_y(Alignment::Center)
            .width(Length::Fixed(width))
            .push(mute)
            .push(
                slider(0.0..=1.0, self.settings.volume, Message::VolumeChanged)
                    .on_release(Message::VolumeReleased)
                    .step(0.01)
                    .width(Length::Fill)
                    .style(slider_style(TEXT)),
            )
            .push(svg_icon(
                "/usr/share/icons/Adwaita/symbolic/status/audio-volume-high-symbolic.svg",
                15.0,
                MUTED,
            ))
            .into()
    }

    fn action_row(&self, accent: Color, available: f32) -> Element<'_, Message> {
        let preferred = 42.0 * self.button_scale();
        let spacing = 6.0;
        // Eight actions share one row. In the narrower layout next to the
        // vertical queue the buttons shrink together instead of overflowing.
        let size = ((available - spacing * 7.0) / 8.0)
            .min(preferred)
            .clamp(28.0, preferred);
        let scale = size / 42.0;
        let icon = 19.0 * scale;
        let icon_button = |path: &str, active: bool, message: Message| {
            circle_icon(
                path,
                icon,
                size,
                if active { TEXT } else { SOFT },
                active,
                accent,
                message,
            )
        };

        // Match GTK's playback-control order and keep playlist search separate
        // from the YouTube Music search/download action.
        let playlists_button = icon_button(
            "/usr/share/icons/Adwaita/symbolic/actions/view-list-symbolic.svg",
            self.show_playlists,
            Message::TogglePlaylists,
        );
        let playlists: Element<'_, Message> = if self.settings.playlist_hover_open {
            mouse_area(playlists_button)
                .on_enter(Message::PlaylistHover)
                .into()
        } else {
            playlists_button
        };
        let search = icon_button(
            "/usr/share/icons/Adwaita/symbolic/actions/system-search-symbolic.svg",
            self.queue_search_open,
            Message::ToggleQueueSearch,
        );
        let download = icon_button(
            "/usr/share/icons/Adwaita/symbolic/places/folder-download-symbolic.svg",
            self.show_youtube,
            Message::ToggleYoutube,
        );
        let import = icon_button(
            "/usr/share/icons/Adwaita/symbolic/actions/document-open-symbolic.svg",
            false,
            Message::ToggleCsvImport,
        );
        let selection = icon_button(
            "/usr/share/icons/Adwaita/symbolic/actions/edit-select-all-symbolic.svg",
            self.selection_mode,
            Message::ToggleSelection,
        );
        let lyrics = icon_button(
            "/usr/share/icons/Adwaita/symbolic/mimetypes/text-x-generic-symbolic.svg",
            self.settings.lyrics_open,
            Message::ToggleLyrics,
        );

        let speed_label = container(
            widget::text(format_rate(self.settings.playback_rate))
                .size(13.0 * scale.clamp(0.9, 1.15))
                .font(Font {
                    weight: iced::font::Weight::Semibold,
                    ..Font::DEFAULT
                })
                .color(if (self.settings.playback_rate - 1.0).abs() > 0.01
                    || self.show_speed
                {
                    GLASS_ACCENT
                } else {
                    TEXT
                }),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill);

        let speed = button(speed_label)
            .width(Length::Fixed(54.0 * scale))
            .height(Length::Fixed(size))
            .padding(0)
            .style(button_circle(self.show_speed, GLASS_ACCENT))
            .on_press(Message::ToggleSpeed);

        let settings = icon_button(
            "/usr/share/icons/Adwaita/symbolic/legacy/emblem-system-symbolic.svg",
            self.show_settings,
            Message::ToggleSettings,
        );

        widget::row(vec![
            playlists,
            search,
            download,
            import,
            selection,
            lyrics,
            speed.into(),
            settings,
        ])
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
    }

    fn carousel_section(&self, _accent: Color) -> Element<'_, Message> {
        let total: f64 = self.queue.songs().iter().map(|track| track.duration).sum();
        let remaining = (total - self.position).max(0.0);
        let subtitle = if remaining > 0.0 {
            format!("Осталось {}", format_span(remaining))
        } else {
            format!("{} треков", self.queue.len())
        };

        if self.side_carousel() {
            let heading = widget::row(Vec::new())
                .spacing(10)
                .align_y(Alignment::Center)
                .width(Length::Fill)
                .padding(Padding {
                    top: 4.0,
                    right: 4.0,
                    bottom: 6.0,
                    left: 6.0,
                })
                .push(
                    widget::column(Vec::new())
                        .spacing(2)
                        .width(Length::Fill)
                        .push(
                            widget::text("Очередь")
                                .size(16)
                                .font(Font {
                                    weight: iced::font::Weight::Bold,
                                    ..Font::DEFAULT
                                })
                                .color(TEXT),
                        )
                        .push(widget::text(subtitle).size(10.5).color(MUTED)),
                )
                .push(value_chip(plural_tracks(self.queue.len())));
            return container(
                widget::column(Vec::new())
                    .spacing(4)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .padding(Padding::from([10, 8]))
                    .push(heading)
                    .push(
                        container(self.carousel_view(Orientation::Vertical))
                            .width(Length::Fill)
                            .height(Length::Fill),
                    ),
            )
            .width(Length::Fixed(self.carousel_side_width()))
            .height(Length::Fill)
            .into();
        }

        let heading = widget::column(Vec::new())
            .spacing(1)
            .align_x(Alignment::Center)
            .width(Length::Fill)
            .push(
                widget::text("Очередь")
                    .size(13)
                    .font(Font {
                        weight: iced::font::Weight::Bold,
                        ..Font::DEFAULT
                    })
                    .color(TEXT)
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .push(
                widget::text(subtitle)
                    .size(9)
                    .color(MUTED)
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            );

        // The heading sits over the playing card: centred, or over the left
        // or right quarter of the strip when the card is anchored there.
        let heading: Element<'_, Message> = match self.settings.carousel_position {
            settings::CarouselPosition::Left => widget::row(vec![
                container(heading).width(Length::FillPortion(1)).into(),
                space::horizontal().width(Length::FillPortion(1)).into(),
            ])
            .into(),
            settings::CarouselPosition::Right => widget::row(vec![
                space::horizontal().width(Length::FillPortion(1)).into(),
                container(heading).width(Length::FillPortion(1)).into(),
            ])
            .into(),
            _ => heading.into(),
        };

        widget::column(Vec::new())
            .spacing(2)
            .width(Length::Fill)
            .padding(Padding::from([0, 12]))
            .push(heading)
            .push(self.carousel_view(Orientation::Horizontal))
            .into()
    }

    fn empty_view(&self, accent: Color) -> Element<'_, Message> {
        let bars = widget::row(vec![
            logo_bar(18.0),
            logo_bar(28.0),
            logo_bar(36.0),
            logo_bar(26.0),
            logo_bar(16.0),
        ])
        .spacing(5)
        .align_y(Alignment::Center);

        let logo = container(bars)
            .width(Length::Fixed(82.0))
            .height(Length::Fixed(82.0))
            .center_x(Length::Fixed(82.0))
            .center_y(Length::Fixed(82.0))
            .style(startup_logo());

        let section = |label: &'static str| {
            widget::text(label)
                .size(8)
                .font(Font {
                    weight: iced::font::Weight::Bold,
                    ..Font::DEFAULT
                })
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.38))
                .width(Length::Fill)
        };

        let primary = button(
            widget::text("Добавить папку с музыкой")
                .size(12)
                .font(Font {
                    weight: iced::font::Weight::Semibold,
                    ..Font::DEFAULT
                }),
        )
        .width(Length::Fixed(360.0))
        .height(Length::Fixed(46.0))
        .padding([10, 18])
        .style(button_primary_light())
        .on_press(Message::ToggleAddPath);

        let secondary = |label: &'static str, message: Message| {
            button(widget::text(label).size(11))
                .width(Length::Fixed(175.0))
                .height(Length::Fixed(44.0))
                .padding([10, 8])
                .style(button_secondary_pill())
                .on_press(message)
        };

        let mut actions = widget::column(Vec::new())
            .spacing(10)
            .width(Length::Fixed(360.0))
            .align_x(Alignment::Center)
            .push(section("НАЧАТЬ СЛУШАТЬ"))
            .push(primary)
            .push(
                widget::text("Mussie просканирует папку и соберёт плейлист из всех найденных треков.")
                    .size(9)
                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.46))
                    .width(Length::Fill),
            )
            .push(iced::widget::space::vertical().height(Length::Fixed(4.0)))
            .push(section("ИЛИ ДОБАВИТЬ"))
            .push(
                widget::row(vec![
                    secondary("YouTube Music", Message::ToggleYoutube).into(),
                    secondary("Скачать по ссылке", Message::ToggleYoutube).into(),
                ])
                .spacing(10),
            )
            .push(
                widget::row(vec![
                    secondary("Отдельные файлы", Message::ToggleAddPath).into(),
                    secondary("Импорт CSV", Message::ToggleCsvImport).into(),
                ])
                .spacing(10),
            )
            .push(
                widget::text("Скачивание с YouTube Music, отдельные треки или список CSV — всё попадёт в общий плейлист.")
                    .size(9)
                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.46))
                    .width(Length::Fill),
            );

        if storage::has_cached_playlist() {
            actions = actions
                .push(iced::widget::space::vertical().height(Length::Fixed(2.0)))
                .push(
                    widget::text("Можно вернуть очередь, открытую в прошлый раз.")
                        .size(9)
                        .color(Color::from_rgba(1.0, 1.0, 1.0, 0.46))
                        .width(Length::Fill)
                        .align_x(Alignment::Center),
                )
                .push(
                    button(
                        widget::text("Восстановить прошлый список")
                            .size(10)
                            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.54)),
                    )
                    .padding([7, 14])
                    .style(button_ghost(MUTED))
                    .on_press(Message::Rescan),
                );
        }

        actions = actions.push(
            widget::text("F L A C   ·   M P 3   ·   O G G   ·   O P U S   ·   M 4 A")
                .size(8)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.32))
                .width(Length::Fill),
        );

        let content = widget::column(Vec::new())
            .spacing(8)
            .width(Length::Fixed(360.0))
            .align_x(Alignment::Center)
            .push(logo)
            .push(
                widget::text("MUSSIE")
                    .size(30)
                    .font(Font {
                        weight: iced::font::Weight::Black,
                        ..Font::DEFAULT
                    })
                    .color(TEXT)
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .push(
                widget::text("музыка в движении")
                    .size(10)
                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.54))
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .push(iced::widget::space::vertical().height(Length::Fixed(8.0)))
            .push(
                widget::text("Локальная коллекция, YouTube Music\nи тексты песен — в одном плеере.")
                    .size(12)
                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.58))
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
            )
            .push(iced::widget::space::vertical().height(Length::Fixed(14.0)))
            .push(actions);

        let glow = container(space::vertical())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Gradient(iced::Gradient::Linear(
                    iced::gradient::Linear::new(iced::Radians(0.0))
                        .add_stop(0.0, Color::from_rgba(1.0, 1.0, 1.0, 0.05))
                        .add_stop(0.32, Color::from_rgba(1.0, 1.0, 1.0, 0.015))
                        .add_stop(1.0, Color::from_rgba(0.0, 0.0, 0.0, 0.18)),
                ))),
                ..Default::default()
            });

        let center = container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill);

        let gear = circle_icon(
            "/usr/share/icons/Adwaita/symbolic/legacy/emblem-system-symbolic.svg",
            15.0,
            30.0,
            SOFT,
            false,
            accent,
            Message::ToggleSettings,
        );
        let corner = container(gear)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::End)
            .align_y(Alignment::Start)
            .padding(Padding::from([8, 10]));

        Stack::with_children(vec![glow.into(), center.into(), corner.into()])
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn lyrics_missing(&self) -> bool {
        if !self.settings.lyrics_hide_when_missing {
            return false;
        }
        match &self.lyrics {
            Some(lyrics) => !lyrics.has_text(),
            None => !self.lyrics_loading,
        }
    }

    fn lyrics_view(&self, accent: Color, palette: Palette) -> Element<'_, Message> {
        if self.lyrics_loading {
            return center_text("Ищем текст…", 12.0, MUTED);
        }

        let Some(lyrics) = &self.lyrics else {
            return center_text("Нет текста", 12.0, MUTED);
        };

        if lyrics.instrumental && lyrics.synced.is_empty() && lyrics.plain.is_none() {
            return center_text("Инструментальная композиция", 13.0, palette.to_iced_bright());
        }

        if !lyrics.synced.is_empty() {
            let active_index = self.lyrics_active_index();
            let metrics = self.lyrics_metrics();
            let (from_rgb, to_rgb) = palette.lyrics_pair();
            let from = Color::from_rgb8(from_rgb[0], from_rgb[1], from_rgb[2]);
            let to = Color::from_rgb8(to_rgb[0], to_rgb[1], to_rgb[2]);
            let gradient = self.settings.lyrics_gradient;
            let position = self.lyrics_clock
                + self.settings.lyrics_offset_ms as f64 / 1000.0;

            let mut column = widget::column(Vec::new())
                .spacing(2)
                .width(Length::Fill)
                .align_x(Alignment::Center);
            let mut content_y = 0.0;
            let view_height = self.lyrics_view_height();

            for (index, (time, text)) in lyrics.synced.iter().enumerate() {
                let is_active = active_index == Some(index);
                let distance =
                    active_index.map(|active| index.abs_diff(active) as f32);
                let (size, cell_height) = metrics
                    .get(index)
                    .copied()
                    .unwrap_or((self.lyrics_line_size(None), 50.0));
                let distance_alpha = lyrics_distance_alpha(distance);
                let line_center = content_y + cell_height * 0.5 - self.lyrics_scroll;
                let edge_alpha = if is_active {
                    1.0
                } else {
                    lyrics_edge_alpha(line_center, view_height)
                };
                let alpha = distance_alpha * edge_alpha;
                let weight = if is_active {
                    iced::font::Weight::Bold
                } else {
                    iced::font::Weight::Medium
                };
                let font = Font {
                    weight,
                    ..Font::DEFAULT
                };

                let content: Element<'_, Message> = if gradient {
                    if is_active {
                        let next_time = lyrics
                            .synced
                            .get(index + 1)
                            .map(|(time, _)| *time)
                            .unwrap_or(self.duration.max(*time + 3.0));
                        let line_span = (next_time - *time).max(0.001);
                        let sung_span = (line_span * 0.85).max(0.5).min(line_span);
                        let progress =
                            ((position - *time + 0.12) / sung_span).clamp(0.0, 1.0);
                        sweep_lyrics_line(text, size, from, to, progress as f32, font)
                    } else {
                        gradient_lyrics_line(text, size, from, to, alpha, font)
                    }
                } else {
                    widget::text(text)
                        .size(size)
                        .font(font)
                        .color(Color::from_rgba(0.94, 0.94, 0.98, alpha))
                        .width(Length::Fill)
                        .align_x(Alignment::Center)
                        .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                        .into()
                };

                column = column.push(
                    container(content)
                        .width(Length::Fill)
                        .height(Length::Fixed(cell_height))
                        .center_x(Length::Fill)
                        .center_y(Length::Fixed(cell_height))
                        .style(lyrics_glow_style(
                            accent,
                            is_active && self.settings.lyrics_glow,
                        )),
                );
                content_y += cell_height + 2.0;
            }

            // Each line has a measured height (the active line can wrap onto
            // two lines after scaling), so overlap is impossible.  Scroll
            // offsets are computed from the same metrics by `lyrics_offset_for`
            // and applied through `scroll_to`.
            let content = container(column)
                .width(Length::Fill)
                .padding(Padding {
                    top: 6.0,
                    bottom: 18.0,
                    left: 18.0,
                    right: 18.0,
                });

            return scrollable(content)
                .id(iced::widget::Id::new("lyrics-scroll"))
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::default().scroller_width(0.0),
                ))
                .height(Length::Fill)
                .width(Length::Fill)
                .style(scrollable_lyrics_style())
                .into();
        }

        if let Some(plain) = &lyrics.plain {
            let content = widget::column(Vec::new())
                .spacing(3)
                .width(Length::Fill)
                .align_x(Alignment::Center)
                .push(
                    widget::text(plain)
                        .size((self.settings.lyrics_font_size as f32 * 0.78).clamp(11.0, 24.0))
                        .color(Color::from_rgba(0.92, 0.92, 0.96, 0.78))
                        .width(Length::Fill)
                        .align_x(Alignment::Center)
                        .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                );
            return scrollable(
                container(content)
                    .padding(Padding::from([14, 24]))
                    .style(lyrics_glow_style(accent, self.settings.lyrics_glow)),
            )
                .height(Length::Fill)
                .style(scrollable_style(accent))
                .into();
        }

        center_text("Нет текста", 12.0, MUTED)
    }

    fn carousel_view(&self, orientation: Orientation) -> Element<'_, Message> {
        let current = self.queue.current_pos();
        let cards: Vec<CardData> = (0..self.queue.len())
            .filter_map(|position| {
                let track = self.queue.track_at(position)?;
                let card = self
                    .cards
                    .get(&track.id)
                    .cloned()
                    .unwrap_or_else(|| self.empty_card.clone());
                Some(CardData {
                    key: card.revision,
                    card,
                    active: current == Some(position),
                })
            })
            .collect();

        Element::from(
            widget::shader(CarouselProgram::new(
                cards,
                self.carousel_offset,
                orientation,
                match self.settings.carousel_position {
                    settings::CarouselPosition::SideLeft => -1.0,
                    settings::CarouselPosition::SideRight => 1.0,
                    position => position.anchor(),
                },
            ))
            .width(Length::Fill)
            .height(match orientation {
                Orientation::Horizontal => Length::Fixed(CAROUSEL_HEIGHT),
                Orientation::Vertical => Length::Fill,
            }),
        )
        .map(Message::Carousel)
    }

    fn queue_overlay(&self, accent: Color, progress: f32) -> Element<'_, Message> {
        let panel = self.queue_view(accent);
        sliding_sidebar(panel, progress)
    }

    fn playlists_overlay(&self, progress: f32) -> Element<'_, Message> {
        let mut panel = widget::row(vec![self.playlists_view()]).height(Length::Fill);
        if let Some(id) = self.playlist_detail {
            if self.playlists.find(id).is_some() {
                panel = panel.push(self.playlist_detail_view(id));
            }
        }
        sliding_sidebar_left(panel.into(), progress)
    }

    fn playlists_view(&self) -> Element<'_, Message> {
        let cover = self.current_cover();
        let panel_accent = cover.palette.to_iced();
        let panel_accent2 = palette_secondary(cover.palette);
        let total_tracks: usize = self
            .playlists
            .playlists
            .iter()
            .map(|playlist| playlist.paths.len())
            .sum();

        let icon_button = |icon: &str, message: Message| {
            button(svg_icon(&adw_icon(icon), 15.0, SOFT))
                .padding(9)
                .style(button_row())
                .on_press(message)
        };

        let header = widget::row(Vec::new())
            .spacing(2)
            .align_y(Alignment::Center)
            .push(
                widget::column(Vec::new())
                    .spacing(2)
                    .width(Length::Fill)
                    .push(
                        widget::text("Плейлисты")
                            .size(22)
                            .font(Font {
                                weight: iced::font::Weight::Bold,
                                ..Font::DEFAULT
                            })
                            .color(TEXT),
                    )
                    .push(
                        widget::text(format!(
                            "{} · {}",
                            self.playlists.playlists.len(),
                            plural_tracks(total_tracks)
                        ))
                        .size(11.5)
                        .color(MUTED),
                    ),
            )
            .push(icon_button("list-add-symbolic", Message::PlaylistNew))
            .push(icon_button("window-close-symbolic", Message::TogglePlaylists));

        let mut rows = widget::column(Vec::new()).width(Length::Fill);
        for playlist in &self.playlists.playlists {
            rows = rows.push(self.playlist_card(playlist));
        }

        let list = scrollable(rows)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::default().scroller_width(0.0),
            ))
            .height(Length::Fill)
            .width(Length::Fill)
            .style(scrollable_lyrics_style());

        let new_button = button(
            widget::row(Vec::new())
                .spacing(10)
                .align_y(Alignment::Center)
                .push(svg_icon(&adw_icon("list-add-symbolic"), 14.0, SOFT))
                .push(widget::text("Новый плейлист").size(13).color(SOFT)),
        )
        .width(Length::Fill)
        .padding(Padding::from([11, 6]))
        .style(button_row())
        .on_press(Message::PlaylistNew);

        let content = widget::column(Vec::new())
            .spacing(14)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 24.0,
                right: 18.0,
                bottom: 14.0,
                left: 22.0,
            })
            .push(header)
            .push(hairline(0.10))
            .push(list)
            .push(hairline(0.06))
            .push(new_button);

        let _ = panel_accent2;
        let mut layers: Vec<Element<'_, Message>> = vec![content.into()];
        if let Some(editor) = &self.playlist_editor {
            layers.push(self.playlist_editor_layer(editor));
        } else if let Some(id) = self.playlist_delete {
            layers.push(self.playlist_delete_layer(id));
        }

        fade_panel(
            Stack::with_children(layers).into(),
            360.0,
            96.0,
            false,
            panel_accent,
        )
    }

    fn playlist_detail_view(&self, id: u64) -> Element<'_, Message> {
        let Some(playlist) = self.playlists.find(id) else {
            return container(space::vertical()).into();
        };
        let cover = self.current_cover();
        let panel_accent = cover.palette.to_iced();
        let panel_accent2 = palette_secondary(cover.palette);
        let tint = playlist_tint(playlist.tint);
        let initial = playlist
            .name
            .chars()
            .next()
            .unwrap_or('♪')
            .to_uppercase()
            .to_string();
        let selected_count = self.playlist_transfer_selected.len();
        let selected_all = !playlist.paths.is_empty()
            && selected_count == playlist.paths.len()
            && playlist.paths.iter().all(|path| {
                self.playlist_transfer_selected
                    .contains(&path.to_string_lossy().to_string())
            });

        let tile = container(widget::text(initial).size(20).color(Color::WHITE).font(Font {
            weight: iced::font::Weight::Semibold,
            ..Font::DEFAULT
        }))
        .width(Length::Fixed(46.0))
        .height(Length::Fixed(46.0))
        .center_x(Length::Fixed(46.0))
        .center_y(Length::Fixed(46.0))
        .style(playlist_tile_style(tint));

        let close = button(svg_icon(
            "/usr/share/icons/Adwaita/symbolic/ui/window-close-symbolic.svg",
            17.0,
            SOFT,
        ))
        .padding([8, 9])
        .style(button_ghost(SOFT))
        .on_press(Message::PlaylistTracksClose);

        let header = widget::row(Vec::new())
            .spacing(13)
            .align_y(Alignment::Center)
            .push(tile)
            .push(
                widget::column(Vec::new())
                    .spacing(3)
                    .width(Length::Fill)
                    .push(
                        widget::text(playlist.name.clone())
                            .size(18)
                            .color(TEXT)
                            .font(Font {
                                weight: iced::font::Weight::Semibold,
                                ..Font::DEFAULT
                            }),
                    )
                    .push(
                        widget::text(plural_tracks(playlist.paths.len()))
                            .size(11)
                            .color(SOFT),
                    ),
            )
            .push(close);

        let select_all = button(
            widget::text(if selected_all {
                "Снять выделение"
            } else {
                "Выбрать все"
            })
            .size(11.5),
        )
        .padding([8, 12])
        .style(button_secondary_pill())
        .on_press(Message::PlaylistTransferSelectAll);

        let toolbar = widget::row(Vec::new())
            .spacing(9)
            .align_y(Alignment::Center)
            .push(
                widget::text(if selected_count == 0 {
                    "Отметьте треки для переноса".to_string()
                } else {
                    format!("Выбрано: {}", plural_tracks(selected_count))
                })
                .size(11.5)
                .color(if selected_count == 0 { SOFT } else { TEXT })
                .width(Length::Fill),
            )
            .push(select_all);

        let mut rows = widget::column(Vec::new()).spacing(3).width(Length::Fill);
        for path in &playlist.paths {
            let key = path.to_string_lossy().to_string();
            let selected = self.playlist_transfer_selected.contains(&key);
            let track = self
                .playlist_detail_tracks
                .iter()
                .find(|track| track.path == *path);
            let title = track
                .map(|track| track.title.clone())
                .filter(|title| !title.is_empty())
                .or_else(|| {
                    path.file_stem()
                        .and_then(|name| name.to_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "Без названия".into());
            let subtitle = track
                .map(|track| {
                    let mut line = track.artist.clone();
                    if !track.album.is_empty() {
                        if !line.is_empty() {
                            line.push_str(" — ");
                        }
                        line.push_str(&track.album);
                    }
                    line
                })
                .filter(|line| !line.is_empty())
                .unwrap_or_else(|| {
                    path.parent()
                        .and_then(|parent| parent.file_name())
                        .and_then(|name| name.to_str())
                        .unwrap_or("Локальный файл")
                        .to_string()
                });

            let artwork_handle = track
                .and_then(|track| self.covers.get(&track.id))
                .map(|cover| cover.handle.clone())
                .unwrap_or_else(|| self.placeholder.handle.clone());
            let artwork = container(
                image(artwork_handle)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .content_fit(ContentFit::Cover),
            )
            .width(Length::Fixed(56.0))
            .height(Length::Fixed(56.0))
            .clip(true)
            .style(playlist_track_art_style(panel_accent, selected));

            let check_mark: Element<'_, Message> = if selected {
                widget::text("✓")
                    .size(13)
                    .color(Color::WHITE)
                    .font(Font {
                        weight: iced::font::Weight::Bold,
                        ..Font::DEFAULT
                    })
                    .into()
            } else {
                space::vertical().into()
            };
            let check = container(check_mark)
                .width(Length::Fixed(22.0))
                .height(Length::Fixed(22.0))
                .center_x(Length::Fixed(22.0))
                .center_y(Length::Fixed(22.0))
                .style(playlist_check_style(panel_accent, selected));

            let row = button(
                widget::row(Vec::new())
                    .spacing(11)
                    .align_y(Alignment::Center)
                    .width(Length::Fill)
                    .push(artwork)
                    .push(
                        widget::column(Vec::new())
                            .spacing(3)
                            .width(Length::Fill)
                            .push(
                                widget::text(title)
                                    .size(13.5)
                                    .color(TEXT)
                                    .wrapping(iced::widget::text::Wrapping::None),
                            )
                            .push(
                                widget::text(subtitle)
                                    .size(10.5)
                                    .color(SOFT)
                                    .wrapping(iced::widget::text::Wrapping::None),
                            ),
                    )
                    .push(check),
            )
            .width(Length::Fill)
            .padding([8, 8])
            .style(button_playlist_track(selected))
            .on_press(Message::PlaylistTransferToggle(key));
            rows = rows.push(row);
        }

        let list: Element<'_, Message> = if playlist.paths.is_empty() {
            container(
                widget::column(Vec::new())
                    .spacing(7)
                    .align_x(Alignment::Center)
                    .push(svg_icon(
                        "/usr/share/icons/Adwaita/symbolic/actions/view-list-bullet-symbolic.svg",
                        30.0,
                        SOFT,
                    ))
                    .push(widget::text("В плейлисте пока нет треков").size(12).color(TEXT))
                    .push(
                        widget::text("Добавьте музыку или перенесите её из другого списка")
                            .size(10)
                            .color(SOFT),
                    ),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
        } else {
            scrollable(rows)
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::default().scroller_width(0.0),
                ))
                .height(Length::Fill)
                .width(Length::Fill)
                .style(scrollable_lyrics_style())
                .into()
        };

        let targets: Vec<PlaylistChoice> = self
            .playlists
            .playlists
            .iter()
            .filter(|target| target.id != id)
            .map(|target| PlaylistChoice {
                id: target.id,
                name: target.name.clone(),
            })
            .collect();
        let selected_target = targets
            .iter()
            .find(|target| Some(target.id) == self.playlist_transfer_target)
            .cloned();
        let can_transfer = selected_count > 0 && selected_target.is_some();

        let target_picker: Element<'_, Message> = if targets.is_empty() {
            widget::text("Создайте второй плейлист, чтобы переносить треки")
                .size(10)
                .color(SOFT)
                .into()
        } else {
            pick_list(targets, selected_target, |target| {
                Message::PlaylistTransferTarget(target.id)
            })
            .placeholder("Куда перенести")
            .padding([10, 11])
            .text_size(12.5)
            .width(Length::Fill)
            .style(pick_list_style())
            .into()
        };

        let transfer = button(
            widget::text(if selected_count > 0 {
                format!("Перенести ({selected_count})")
            } else {
                "Перенести".into()
            })
            .size(12.5)
            .font(Font {
                weight: iced::font::Weight::Semibold,
                ..Font::DEFAULT
            }),
        )
        .padding([10, 15])
        .style(button_playlist_transfer(can_transfer))
        .on_press_maybe(can_transfer.then_some(Message::PlaylistTransferCommit));

        let transfer_row = widget::row(Vec::new())
            .spacing(8)
            .align_y(Alignment::Center)
            .push(target_picker)
            .push(transfer);

        let footer = widget::column(Vec::new())
            .spacing(8)
            .push(
                widget::text("ПЕРЕНЕСТИ В")
                    .size(10.5)
                    .color(SOFT)
                    .font(Font {
                        weight: iced::font::Weight::Semibold,
                        ..Font::DEFAULT
                    }),
            )
            .push(transfer_row);

        let content = widget::column(Vec::new())
            .spacing(14)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 22.0,
                right: 18.0,
                bottom: 18.0,
                left: 20.0,
            })
            .push(header)
            .push(toolbar)
            .push(list)
            .push(footer);

        let _ = (&cover, panel_accent2);
        container(content)
            .width(Length::Fixed(440.0))
            .height(Length::Fill)
            .clip(true)
            .style(move |_| container::Style {
                background: Some(Background::Color(Color::from_rgba(
                    0.035 + panel_accent.r * 0.035,
                    0.038 + panel_accent.g * 0.032,
                    0.050 + panel_accent.b * 0.030,
                    0.55,
                ))),
                text_color: Some(TEXT),
                ..Default::default()
            })
            .into()
    }

    fn playlist_card(&self, playlist: &playlists::Playlist) -> Element<'_, Message> {
        let id = playlist.id;
        let tint = playlist_tint(playlist.tint);
        let active = self.playlists.active == Some(id);
        let open_detail = self.playlist_detail == Some(id);

        // Active list: a thin white bar on the edge, nothing louder.
        let marker = container(space::vertical())
            .width(Length::Fixed(2.0))
            .height(Length::Fixed(28.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(if active {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.92)
                } else {
                    Color::TRANSPARENT
                })),
                ..Default::default()
            });
        let swatch = container(space::vertical())
            .width(Length::Fixed(10.0))
            .height(Length::Fixed(10.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(tint)),
                ..Default::default()
            });

        let subtitle = if active {
            format!("Играет · {}", plural_tracks(playlist.paths.len()))
        } else {
            plural_tracks(playlist.paths.len())
        };
        let details = widget::column(Vec::new())
            .spacing(2)
            .width(Length::Fill)
            .push(
                widget::text(playlist.name.clone())
                    .size(14)
                    .font(Font {
                        weight: if active {
                            iced::font::Weight::Semibold
                        } else {
                            iced::font::Weight::Normal
                        },
                        ..Font::DEFAULT
                    })
                    .color(if active { TEXT } else { SOFT })
                    .wrapping(iced::widget::text::Wrapping::None),
            )
            .push(
                widget::text(subtitle)
                    .size(11)
                    .color(MUTED)
                    .wrapping(iced::widget::text::Wrapping::None),
            );

        let main = button(
            widget::row(Vec::new())
                .spacing(12)
                .align_y(Alignment::Center)
                .width(Length::Fill)
                .push(swatch)
                .push(details),
        )
        .width(Length::Fill)
        .padding(Padding::from([10, 8]))
        .style(button_row())
        .on_press(Message::PlaylistOpen(id));

        let action = |icon: &str, message: Message, lit: bool| {
            button(svg_icon(&adw_icon(icon), 13.0, if lit { TEXT } else { MUTED }))
                .padding(8)
                .style(button_row())
                .on_press(message)
        };

        widget::row(Vec::new())
            .spacing(0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .push(marker)
            .push(main)
            .push(action(
                "view-list-bullet-symbolic",
                Message::PlaylistTracksOpen(id),
                open_detail,
            ))
            .push(action("document-edit-symbolic", Message::PlaylistEdit(id), false))
            .push(action("user-trash-symbolic", Message::PlaylistDelete(id), false))
            .into()
    }

    fn playlist_editor_layer(&self, editor: &PlaylistEditor) -> Element<'_, Message> {
        let renaming = editor.id.is_some();
        let title = if renaming {
            "Переименовать плейлист"
        } else {
            "Новый плейлист"
        };
        let name = text_input("Название", &editor.name)
            .id(iced::widget::Id::new("playlist-name"))
            .size(13)
            .padding([9, 11])
            .style(text_input_style(GLASS_ACCENT))
            .on_input(Message::PlaylistNameChanged)
            .on_submit(Message::PlaylistEditorSave)
            .width(Length::Fill);

        let mut body = widget::column(Vec::new())
            .spacing(12)
            .width(Length::Fill)
            .push(widget::text(title).size(16).color(TEXT).font(Font {
                weight: iced::font::Weight::Semibold,
                ..Font::DEFAULT
            }))
            .push(widget::text("Имя видно в списке слева").size(9).color(MUTED))
            .push(name);

        if !renaming {
            body = body.push(
                widget::row(Vec::new())
                    .spacing(10)
                    .align_y(Alignment::Center)
                    .push(
                        widget::column(Vec::new())
                            .spacing(2)
                            .width(Length::Fill)
                            .push(widget::text("Взять текущую очередь").size(11).color(TEXT))
                            .push(
                                widget::text("Новый список начнётся с этих треков")
                                    .size(9)
                                    .color(MUTED),
                            ),
                    )
                    .push(
                        toggler(editor.copy_current)
                            .on_toggle(Message::PlaylistCopyCurrent)
                            .style(toggler_style(GLASS_ACCENT)),
                    ),
            );
        }

        let cancel = button(widget::text("Отмена").size(11))
            .padding([7, 14])
            .style(button_secondary_pill())
            .on_press(Message::PlaylistEditorCancel);
        let commit_label = if renaming { "Сохранить" } else { "Создать" };
        let commit = button(widget::text(commit_label).size(11))
            .padding([7, 16])
            .style(button_primary_light())
            .on_press(Message::PlaylistEditorSave);
        body = body.push(
            widget::row(Vec::new())
                .spacing(7)
                .align_y(Alignment::Center)
                .push(space::horizontal())
                .push(cancel)
                .push(commit),
        );

        let dialog = container(body)
            .width(Length::Fixed(324.0))
            .padding(20)
            .style(playlist_dialog_style());
        let backdrop = mouse_area(
            container(space::vertical())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(overlay_backdrop_alpha(0.64)),
        )
        .on_press(Message::PlaylistEditorCancel);
        let dialog_layer = container(dialog)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill);
        Stack::with_children(vec![backdrop.into(), dialog_layer.into()])
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn playlist_delete_layer(&self, id: u64) -> Element<'_, Message> {
        let name = self
            .playlists
            .find(id)
            .map(|playlist| playlist.name.clone())
            .unwrap_or_else(|| "Плейлист".into());
        let body = widget::column(Vec::new())
            .spacing(12)
            .width(Length::Fill)
            .push(widget::text("Удалить плейлист?").size(16).color(TEXT).font(Font {
                weight: iced::font::Weight::Semibold,
                ..Font::DEFAULT
            }))
            .push(
                widget::text(format!(
                    "«{name}» исчезнет из списка. Музыкальные файлы останутся на диске."
                ))
                .size(10)
                .color(MUTED),
            )
            .push(
                widget::row(Vec::new())
                    .spacing(7)
                    .align_y(Alignment::Center)
                    .push(space::horizontal())
                    .push(
                        button(widget::text("Отмена").size(11))
                            .padding([7, 14])
                            .style(button_secondary_pill())
                            .on_press(Message::PlaylistDeleteCancel),
                    )
                    .push(
                        button(widget::text("Удалить").size(11))
                            .padding([7, 16])
                            .style(button_primary(Color::from_rgb8(0xd0, 0x67, 0x67)))
                            .on_press(Message::PlaylistDeleteConfirm(id)),
                    ),
            );
        let dialog = container(body)
            .width(Length::Fixed(318.0))
            .padding(20)
            .style(playlist_dialog_style());
        let backdrop = mouse_area(
            container(space::vertical())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(overlay_backdrop_alpha(0.64)),
        )
        .on_press(Message::PlaylistDeleteCancel);
        let dialog_layer = container(dialog)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill);
        Stack::with_children(vec![backdrop.into(), dialog_layer.into()])
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn queue_view(&self, accent: Color) -> Element<'_, Message> {
        let query = self.queue_query.trim().to_lowercase();
        let mut rows = widget::column(Vec::new()).spacing(2);
        let mut shown = 0usize;
        for position in 0..self.queue.len() {
            let Some(track) = self.queue.track_at(position) else {
                continue;
            };
            if !query.is_empty() {
                let haystack = format!(
                    "{} {} {}",
                    track.title.to_lowercase(),
                    track.artist.to_lowercase(),
                    track.album.to_lowercase()
                );
                if !haystack.contains(&query) {
                    continue;
                }
            }
            shown += 1;
            let playing = self.queue.current_pos() == Some(position);
            let cover: Element<'_, Message> = self
                .covers
                .get(&track.id)
                .map(|cover| {
                    image(cover.handle.clone())
                        .width(Length::Fixed(38.0))
                        .height(Length::Fixed(38.0))
                        .content_fit(ContentFit::Cover)
                        .into()
                })
                .unwrap_or_else(|| {
                    container(widget::text("♪").size(16).color(MUTED))
                        .width(Length::Fixed(38.0))
                        .height(Length::Fixed(38.0))
                        .center_x(Length::Fixed(38.0))
                        .center_y(Length::Fixed(38.0))
                        .style(container_glass(accent, 0.10, 8.0))
                        .into()
                });

            let text_color = if playing { TEXT } else { Color::from_rgb(0.82, 0.83, 0.88) };
            let details = widget::column(Vec::new())
                .spacing(1)
                .width(Length::Fill)
                .push(
                    widget::text(&track.title)
                        .size(12)
                        .color(text_color)
                        .width(Length::Fill)
                        .wrapping(iced::widget::text::Wrapping::None),
                )
                .push(
                    widget::text(&track.artist)
                        .size(10)
                        .color(MUTED)
                        .width(Length::Fill)
                        .wrapping(iced::widget::text::Wrapping::None),
                );

            let track_id = track.id.clone();
            let selected = self.selected_tracks.contains(&track_id);
            let selection: Element<'_, Message> = if self.selection_mode {
                button(widget::text(if selected { "✓" } else { " " }).size(12))
                    .width(Length::Fixed(24.0))
                    .height(Length::Fixed(24.0))
                    .padding(0)
                    .style(button_circle(selected, accent))
                    .on_press(Message::ToggleTrackSelected(track_id.clone()))
                    .into()
            } else {
                space::horizontal()
                    .width(Length::Fixed(0.0))
                    .into()
            };
            let remove: Element<'_, Message> = if self.selection_mode {
                space::horizontal()
                    .width(Length::Fixed(0.0))
                    .into()
            } else {
                button(widget::text("×").size(14))
                    .padding([2, 7])
                    .style(button_ghost(MUTED))
                    .on_press(Message::RemoveTrack(position))
                    .into()
            };
            let row = widget::row(Vec::new())
                .spacing(9)
                .align_y(Alignment::Center)
                .push(selection)
                .push(cover)
                .push(details)
                .push(
                    widget::text(format_time(track.duration))
                        .size(10)
                        .color(MUTED),
                )
                .push(remove);

            let row_element: Element<'_, Message> = if self.selection_mode {
                container(row)
                    .padding([5, 7])
                    .style(container_row_style(accent, selected))
                    .into()
            } else {
                mouse_area(
                    container(row)
                        .padding([5, 7])
                        .style(container_row_style(accent, playing)),
                )
                .on_press(Message::PlayPosition(position))
                .into()
            };
            rows = rows.push(row_element);
        }

        let queue_action: Element<'_, Message> = if self.selection_mode {
            button(widget::text("Выбрать все").size(10))
                .padding([4, 8])
                .style(button_ghost(accent))
                .on_press(Message::SelectAllTracks)
                .into()
        } else {
            button(widget::text("Перемешать").size(10))
                .padding([4, 8])
                .style(button_ghost(accent))
                .on_press(Message::ShuffleNow)
                .into()
        };
        let selection_action: Element<'_, Message> = if self.selection_mode {
            button(widget::text(format!("Удалить ({})", self.selected_tracks.len())).size(10))
                .padding([4, 8])
                .style(button_ghost(if self.selected_tracks.is_empty() {
                    MUTED
                } else {
                    Color::from_rgb(0.96, 0.38, 0.38)
                }))
                .on_press_maybe(
                    (!self.selected_tracks.is_empty()).then_some(Message::RemoveSelectedTracks),
                )
                .into()
        } else {
            button(widget::text("Очистить").size(10))
                .padding([4, 8])
                .style(button_ghost(MUTED))
                .on_press(Message::ClearQueue)
                .into()
        };
        let search_element: Element<'_, Message> = if self.queue_search_open {
            text_input("Поиск песен…", &self.queue_query)
                .id(iced::widget::Id::new("queue-search"))
                .padding([7, 10])
                .size(12)
                .style(text_input_style(accent))
                .on_input(Message::QueueQuery)
                .into()
        } else {
            space::vertical().height(Length::Fixed(0.0)).into()
        };

        let panel = container(
            widget::column(Vec::new())
                .spacing(10)
                .height(Length::Fill)
                .push(
                    widget::row(Vec::new())
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .push(
                            widget::column(Vec::new())
                                .spacing(1)
                                .width(Length::Fill)
                                .push(widget::text("Очередь").size(18).color(TEXT))
                                .push(
                                    widget::text(if query.is_empty() {
                                        format!("{} треков", self.queue.len())
                                    } else {
                                        format!("{} из {}", shown, self.queue.len())
                                    })
                                    .size(10)
                                    .color(MUTED),
                                ),
                        )
                        .push(queue_action)
                        .push(selection_action)
                        .push(
                            button(widget::text("×").size(16))
                                .padding([2, 8])
                                .style(button_ghost(MUTED))
                                .on_press(Message::ToggleQueue),
                        ),
                )
                .push(search_element)
                .push(
                    scrollable(rows)
                        .height(Length::Fill)
                        .style(scrollable_style(accent)),
                ),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding::from([16, 16]));
        fade_panel(panel.into(), 430.0, 72.0, true, accent)
    }


    fn speed_control_stage<'a>(
        &'a self,
        art: Element<'a, Message>,
        cover_side: f32,
    ) -> Element<'a, Message> {
        if !self.show_speed && self.speed_anim <= 0.001 {
            return art;
        }

        let progress = self.speed_anim.clamp(0.0, 1.0);
        // Slender, equal columns framing the artwork.  Their heights are tied
        // to the cover, so opening the controls never shifts the player.
        let panel_width = (cover_side * 0.38).clamp(84.0, 118.0);
        let panel_height = cover_side;
        let stage_height = cover_side;
        // Tuck the inner edge slightly under the artwork.  The cover itself is
        // rounded, so without this overlap its corners leave small crescent
        // gaps between the cover and the side panels.
        let overlap = (cover_side * 30.0 / 512.0 + 8.0).clamp(12.0, 30.0);
        let total_width = panel_width + overlap;
        // The slot grows outwards; its inner edge always stays under the
        // cover.  This makes the panel look like a drawer coming from behind
        // the artwork instead of a floating card sliding over it.
        let slot_width = total_width * progress;
        let center_width = (cover_side - overlap * 2.0).max(0.0);
        // Clipping is only needed while the drawers move.  Once they settle,
        // let the outline render past the layout bounds so its antialiased rim
        // is never shaved off by the slot.
        let clip_panels = progress < 0.999;

        let bass_slot = container(self.bass_boost_panel(total_width, panel_height, panel_width))
            .width(Length::Fixed(slot_width))
            .height(Length::Fixed(panel_height))
            .align_x(Alignment::End)
            .clip(clip_panels);

        let rate_slot = container(self.playback_speed_panel(total_width, panel_height, panel_width))
            .width(Length::Fixed(slot_width))
            .height(Length::Fixed(panel_height))
            .align_x(Alignment::Start)
            .clip(clip_panels);

        let side_panels = widget::row(vec![
            bass_slot.into(),
            space::horizontal()
                .width(Length::Fixed(center_width))
                .into(),
            rate_slot.into(),
        ])
        .height(Length::Fixed(stage_height))
        .align_y(Alignment::Center);

        let side_panels = container(side_panels)
            .width(Length::Fill)
            .height(Length::Fixed(stage_height))
            .center_x(Length::Fill)
            .center_y(Length::Fill);

        // Keep the album artwork above the panels while they slide out from
        // behind it. The equal side columns keep the cover centered.
        let artwork = container(art)
            .width(Length::Fill)
            .height(Length::Fixed(stage_height))
            .center_x(Length::Fill)
            .center_y(Length::Fill);

        Stack::with_children(vec![side_panels.into(), artwork.into()])
            .width(Length::Fill)
            .height(Length::Fixed(stage_height))
            .into()
    }

    fn bass_boost_panel(
        &self,
        width: f32,
        height: f32,
        content_width: f32,
    ) -> Element<'_, Message> {
        let compact = height < 150.0;
        let bass = self.settings.bass_boost.clamp(0.0, 2.0) as f32;
        let value = format!("{:.0}%", bass / 2.0 * 100.0);
        let range = widget::row(vec![
            widget::text("0%").size(7).color(MUTED).into(),
            space::horizontal().into(),
            widget::text("200%").size(7).color(MUTED).into(),
        ])
        .width(Length::Fill);

        let content = widget::column(Vec::new())
            .spacing(if compact { 4 } else { 9 })
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .push(
                widget::text("БАС-БУСТ")
                    .size(if compact { 7 } else { 8 })
                    .font(Font {
                        weight: iced::font::Weight::Bold,
                        ..Font::DEFAULT
                    })
                    .color(MUTED),
            )
            .push(
                widget::text(value)
                    .size(if compact { 15 } else { 22 })
                    .font(Font {
                        weight: iced::font::Weight::Semibold,
                        ..Font::DEFAULT
                    })
                    .color(TEXT),
            )
            .push(
                container(vertical_slider(
                    0.0..=2.0,
                    bass,
                    0.05,
                    GLASS_ACCENT,
                    |value| Message::BassChanged(value as f64),
                    Message::BassDone,
                ))
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill),
            )
            .push(range);

        let cover = self.current_cover();
        let texture = image(cover.panel_texture(self.settings.panel_blur))
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .content_fit(ContentFit::Cover)
            .opacity(0.56_f32)
            .border_radius(speed_side_panel_texture_radius(true));

        let content_layer: Element<'_, Message> = container(content)
            .width(Length::Fixed(content_width))
            .height(Length::Fixed(height))
            .padding(if compact {
                Padding::from([7, 5])
            } else {
                Padding::from([14, 8])
            })
            .into();
        let inset = (width - content_width).max(0.0);
        let aligned = widget::row(vec![
            content_layer,
            space::horizontal().width(Length::Fixed(inset)).into(),
        ])
        .width(Length::Fixed(width))
        .height(Length::Fixed(height));
        let outline: Element<'_, Message> = canvas::Canvas::new(PanelOutline {
            round_left: true,
            inner_x: content_width,
        })
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .into();

        Stack::with_children(vec![texture.into(), outline, aligned.into()])
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .into()
    }

    fn playback_speed_panel(
        &self,
        width: f32,
        height: f32,
        content_width: f32,
    ) -> Element<'_, Message> {
        let compact = height < 150.0;
        let rate = self.rate_draft.clamp(0.5, 2.0) as f32;
        let range = widget::row(vec![
            widget::text("0.5×").size(7).color(MUTED).into(),
            space::horizontal().into(),
            widget::text("2×").size(7).color(MUTED).into(),
        ])
        .width(Length::Fill);

        let content = widget::column(Vec::new())
            .spacing(if compact { 4 } else { 9 })
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .push(
                widget::text("СКОРОСТЬ")
                    .size(if compact { 7 } else { 8 })
                    .font(Font {
                        weight: iced::font::Weight::Bold,
                        ..Font::DEFAULT
                    })
                    .color(MUTED),
            )
            .push(
                widget::text(format_rate(rate as f64))
                    .size(if compact { 15 } else { 22 })
                    .font(Font {
                        weight: iced::font::Weight::Semibold,
                        ..Font::DEFAULT
                    })
                    .color(TEXT),
            )
            .push(
                container(vertical_slider(
                    0.5..=2.0,
                    rate,
                    0.05,
                    GLASS_ACCENT,
                    |value| Message::RateChanged(value as f64),
                    Message::RateDone,
                ))
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill),
            )
            .push(range);

        let cover = self.current_cover();
        let texture = image(cover.panel_texture(self.settings.panel_blur))
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .content_fit(ContentFit::Cover)
            .opacity(0.56_f32)
            .border_radius(speed_side_panel_texture_radius(false));

        let content_layer: Element<'_, Message> = container(content)
            .width(Length::Fixed(content_width))
            .height(Length::Fixed(height))
            .padding(if compact {
                Padding::from([7, 5])
            } else {
                Padding::from([14, 8])
            })
            .into();
        let inset = (width - content_width).max(0.0);
        let aligned = widget::row(vec![
            space::horizontal().width(Length::Fixed(inset)).into(),
            content_layer,
        ])
        .width(Length::Fixed(width))
        .height(Length::Fixed(height));
        let outline: Element<'_, Message> = canvas::Canvas::new(PanelOutline {
            round_left: false,
            inner_x: width - content_width,
        })
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .into();

        Stack::with_children(vec![texture.into(), outline, aligned.into()])
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .into()
    }

    fn settings_overlay(&self, accent: Color, progress: f32) -> Element<'_, Message> {
        let danger = Color::from_rgb(1.0, 0.45, 0.45);
        let rate_options = [("Альбом", 0), ("Трек", 1), ("Выкл.", 2)];

        let appearance = pref_group(
            accent,
            vec![
                pref_toggle(
                    "Цвета обложки",
                    "Подкрашивать фон и элементы под текущий трек",
                    self.settings.enable_recoloring,
                    Message::Recoloring,
                    accent,
                ),
                pref_toggle(
                    "Фон из обложки",
                    "Размытая обложка вместо цветного градиента",
                    self.settings.cover_background,
                    Message::CoverBackground,
                    accent,
                ),
                pref_slider(
                    "Насыщенность фона",
                    "Сила цветной заливки за плеером",
                    self.settings.background_opacity as f32,
                    0.0..=1.0,
                    0.01,
                    format!("{:.0}%", self.settings.background_opacity * 100.0),
                    |value| Message::BackgroundOpacity(value as f64),
                    Message::BackgroundOpacityDone,
                ),
                pref_slider(
                    "Размытие панелей",
                    "Обложка под панелями скорости и баса",
                    self.settings.panel_blur as f32,
                    0.0..=100.0,
                    5.0,
                    format!("{:.0}%", self.settings.panel_blur),
                    |value| Message::PanelBlur(value as f64),
                    Message::PanelBlurDone,
                ),
                pref_slider(
                    "Размер обложки",
                    "",
                    self.settings.cover_size as f32,
                    96.0..=360.0,
                    1.0,
                    format!("{} px", self.settings.cover_size),
                    |value| Message::CoverSize(value.round() as u32),
                    Message::CoverSizeDone,
                ),
                pref_slider(
                    "Размер кнопок",
                    "",
                    self.settings.button_size as f32,
                    32.0..=80.0,
                    4.0,
                    format!("{} px", self.settings.button_size),
                    |value| Message::ButtonSize(value.round() as u32),
                    Message::ButtonSizeDone,
                ),
            ],
        );

        let queue = pref_group(
            accent,
            vec![
                carousel_position_picker(self.settings.carousel_position, accent),
                pref_toggle(
                    "Плейлисты по наведению",
                    "Открывать список плейлистов при наведении на кнопку",
                    self.settings.playlist_hover_open,
                    Message::PlaylistHoverOpen,
                    accent,
                ),
            ],
        );

        let lyrics = pref_group(
            accent,
            vec![
                pref_toggle(
                    "Градиент",
                    "Строки переливаются цветами обложки",
                    self.settings.lyrics_gradient,
                    Message::LyricsGradient,
                    accent,
                ),
                pref_toggle(
                    "Свечение",
                    "Мягкий свет вокруг активной строки",
                    self.settings.lyrics_glow,
                    Message::LyricsGlow,
                    accent,
                ),
                pref_toggle(
                    "Плавная прокрутка",
                    "Анимация вместо прыжка к следующей строке",
                    self.settings.lyrics_smooth_scroll,
                    Message::LyricsSmoothScroll,
                    accent,
                ),
                pref_toggle(
                    "Скрывать, если текста нет",
                    "Не показывать пустую панель",
                    self.settings.lyrics_hide_when_missing,
                    Message::LyricsHideMissing,
                    accent,
                ),
                pref_slider(
                    "Размер текста",
                    "",
                    self.settings.lyrics_font_size as f32,
                    9.0..=42.0,
                    1.0,
                    format!("{} пт", self.settings.lyrics_font_size),
                    |value| Message::LyricsFontSize(value.round() as u32),
                    Message::LyricsFontSizeDone,
                ),
                pref_slider(
                    "Активная строка",
                    "Масштаб от базового размера",
                    self.settings.lyrics_active_scale as f32,
                    90.0..=180.0,
                    1.0,
                    format!("{}%", self.settings.lyrics_active_scale),
                    |value| Message::LyricsActiveScale(value.round() as u32),
                    Message::LyricsActiveScaleDone,
                ),
                pref_slider(
                    "Соседние строки",
                    "Масштаб строк до и после активной",
                    self.settings.lyrics_near_scale as f32,
                    90.0..=140.0,
                    1.0,
                    format!("{}%", self.settings.lyrics_near_scale),
                    |value| Message::LyricsNearScale(value.round() as u32),
                    Message::LyricsNearScaleDone,
                ),
                pref_slider(
                    "Сдвиг по времени",
                    "Плюс — строки раньше, минус — позже",
                    self.settings.lyrics_offset_ms as f32,
                    -2000.0..=2000.0,
                    5.0,
                    if self.settings.lyrics_offset_ms > 0 {
                        format!("+{} мс", self.settings.lyrics_offset_ms)
                    } else {
                        format!("{} мс", self.settings.lyrics_offset_ms)
                    },
                    |value| Message::LyricsOffset(value as f64),
                    Message::LyricsOffsetDone,
                ),
            ],
        );

        let sound = pref_group(
            accent,
            vec![
                pref_slider(
                    "Усиление баса",
                    "",
                    self.settings.bass_boost.clamp(0.0, 2.0) as f32,
                    0.0..=2.0,
                    0.05,
                    format!("{:.0}%", self.settings.bass_boost.clamp(0.0, 2.0) * 100.0),
                    |value| Message::BassChanged(value as f64),
                    Message::BassDone,
                ),
                pref_slider(
                    "Скорость",
                    "",
                    self.rate_draft as f32,
                    0.5..=2.0,
                    0.05,
                    format_rate(self.rate_draft),
                    |value| Message::RateChanged(value as f64),
                    Message::RateDone,
                ),
                pref_row(
                    "ReplayGain",
                    "Выравнивание громкости",
                    segmented(
                        rate_options
                            .iter()
                            .map(|(label, mode)| {
                                (
                                    *label,
                                    Message::ReplayGain(*mode),
                                    self.settings.replay_gain == *mode,
                                )
                            })
                            .collect(),
                    ),
                ),
            ],
        );

        let mut track_rows = vec![
            pref_action(
                "edit-copy-symbolic",
                "Скопировать название",
                "Исполнитель и название — в буфер обмена",
                Message::CopyCurrentTrack,
                SOFT,
            ),
            pref_action(
                "folder-open-symbolic",
                "Открыть папку",
                "Показать файл в файловом менеджере",
                Message::OpenCurrentFolder,
                SOFT,
            ),
            pref_action(
                "user-trash-symbolic",
                "Удалить с диска",
                "Безвозвратно удалить текущий файл",
                Message::RequestDeleteCurrentTrack,
                danger,
            ),
        ];
        if self.confirm_delete_current {
            let name = self
                .current_track()
                .map(|track| format!("«{}» будет удалён без возможности восстановления.", track.title))
                .unwrap_or_else(|| "Файл будет удалён без возможности восстановления.".into());
            track_rows.push(
                container(
                    widget::column(Vec::new())
                        .spacing(10)
                        .push(widget::text(name).size(12).color(TEXT))
                        .push(
                            widget::row(Vec::new())
                                .spacing(8)
                                .push(space::horizontal())
                                .push(
                                    button(widget::text("Отмена").size(12))
                                        .padding([7, 14])
                                        .style(button_pill_ghost())
                                        .on_press(Message::CancelDeleteCurrentTrack),
                                )
                                .push(
                                    button(widget::text("Удалить").size(12))
                                        .padding([7, 14])
                                        .style(button_danger())
                                        .on_press(Message::ConfirmDeleteCurrentTrack),
                                ),
                        ),
                )
                .padding(Padding::from([12, 14]))
                .style(move |_| container::Style {
                    background: Some(Background::Color(danger.scale_alpha(0.08))),
                    ..Default::default()
                })
                .into(),
            );
        }
        let track = pref_group(accent, track_rows);

        let rows = widget::column(Vec::new())
            .spacing(8)
            .push(pref_section("preferences-desktop-appearance-symbolic", "Внешний вид"))
            .push(appearance)
            .push(pref_section("view-list-symbolic", "Очередь"))
            .push(queue)
            .push(pref_section("text-x-generic-symbolic", "Текст песен"))
            .push(lyrics)
            .push(pref_section("audio-volume-high-symbolic", "Звук"))
            .push(sound)
            .push(pref_section("audio-x-generic-symbolic", "Текущий трек"))
            .push(track)
            .push(
                container(
                    widget::text("Изменения сохраняются сразу")
                        .size(10.5)
                        .color(MUTED.scale_alpha(0.8)),
                )
                .width(Length::Fill)
                .center_x(Length::Fill)
                .padding(Padding::from([10, 0])),
            )
            .padding(Padding {
                top: 0.0,
                right: 10.0,
                bottom: 0.0,
                left: 0.0,
            });

        let header = widget::row(Vec::new())
            .spacing(12)
            .align_y(Alignment::Center)
            .push(
                widget::column(Vec::new())
                    .spacing(2)
                    .width(Length::Fill)
                    .push(
                        widget::text("Настройки")
                            .size(24)
                            .font(Font {
                                weight: iced::font::Weight::Bold,
                                ..Font::DEFAULT
                            })
                            .color(TEXT),
                    )
                    .push(
                        widget::text("Внешний вид, очередь, текст песен и звук")
                            .size(11.5)
                            .color(MUTED),
                    ),
            )
            .push(
                button(svg_icon(&adw_icon("window-close-symbolic"), 14.0, SOFT))
                    .padding(10)
                    .style(button_row())
                    .on_press(Message::CloseOverlay),
            );

        let panel = container(
            widget::column(Vec::new())
                .spacing(16)
                .height(Length::Fill)
                .push(header)
                .push(
                    scrollable(rows)
                        .id(iced::widget::Id::new("settings-scroll"))
                        .height(Length::Fill)
                        .direction(scrollable::Direction::Vertical(
                            scrollable::Scrollbar::default()
                                .width(3.0)
                                .scroller_width(3.0)
                                .margin(0.0),
                        ))
                        .style(scrollable_style(accent)),
                ),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 24.0,
            right: 14.0,
            bottom: 12.0,
            left: 24.0,
        });

        sliding_sidebar(fade_panel(panel.into(), 440.0, 96.0, true, accent), progress)
    }

    fn add_path_overlay(&self, accent: Color) -> Element<'_, Message> {
        let title = if self.add_path_is_csv {
            "Импорт плейлиста"
        } else {
            "Добавить музыку"
        };
        let hint = if self.add_path_is_csv {
            "CSV с Title/Artist, локальными путями, YouTube URL или ID."
        } else {
            "Папка сканируется рекурсивно. Можно указать один аудиофайл."
        };
        let placeholder = if self.add_path_is_csv {
            "Путь к CSV-файлу…"
        } else {
            "Путь к папке или аудиофайлу…"
        };
        let action = if self.add_path_is_csv {
            "Импортировать"
        } else {
            "Добавить"
        };
        let input = text_input(placeholder, &self.add_path)
            .id(iced::widget::Id::new("add-path"))
            .padding([10, 14])
            .size(13)
            .style(text_input_style(accent))
            .on_input(Message::AddPathChanged)
            .on_submit(Message::AddPathSubmit);

        let panel = container(
            widget::column(Vec::new())
                .spacing(12)
                .push(
                    widget::row(Vec::new())
                        .align_y(Alignment::Center)
                        .push(widget::text(title).size(19).color(TEXT))
                        .push(iced::widget::space::horizontal())
                        .push(
                            button(widget::text("×").size(17))
                                .padding([2, 9])
                                .style(button_ghost(MUTED))
                                .on_press(Message::CloseOverlay),
                        ),
                )
                .push(
                    widget::text(hint).size(11).color(MUTED),
                )
                .push(input)
                .push(
                    widget::row(Vec::new())
                        .spacing(8)
                        .push(iced::widget::space::horizontal())
                        .push(
                            button(widget::text("Отмена").size(12))
                                .padding([8, 14])
                                .style(button_ghost(MUTED))
                                .on_press(Message::CloseOverlay),
                        )
                        .push(
                            button(widget::text(action).size(12))
                                .padding([8, 16])
                                .style(button_primary(accent))
                                .on_press(Message::AddPathSubmit),
                        ),
                ),
        )
        .width(Length::Fixed(540.0))
        .padding(Padding::from([20, 22]))
        .style(modal_panel(accent));

        let backdrop = mouse_area(
            container(space::vertical())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(overlay_backdrop()),
        )
        .on_press(Message::CloseOverlay);
        let dialog_layer = container(panel)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill);
        Stack::with_children(vec![backdrop.into(), dialog_layer.into()])
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn youtube_overlay(&self, _accent: Color, progress: f32) -> Element<'_, Message> {
        let accent = GLASS_ACCENT;
        let query = self.yt_query.trim();
        let query_is_url = ytmusic::is_youtube_url(query);

        let header = widget::row(Vec::new())
            .spacing(14)
            .align_y(Alignment::Center)
            .push(
                svg_icon(&adw_icon("folder-download-symbolic"), 22.0, TEXT),
            )
            .push(
                widget::column(Vec::new())
                    .spacing(2)
                    .width(Length::Fill)
                    .push(
                        widget::text("Скачать музыку")
                            .size(24)
                            .font(Font {
                                weight: iced::font::Weight::Bold,
                                ..Font::DEFAULT
                            })
                            .color(TEXT),
                    )
                    .push(
                        widget::text("YouTube Music → M4A с обложкой и тегами, сразу в очередь")
                            .size(11.5)
                            .color(MUTED),
                    ),
            )
            .push(
                button(svg_icon(&adw_icon("window-close-symbolic"), 14.0, SOFT))
                    .padding(10)
                    .style(button_row())
                    .on_press(Message::CloseOverlay),
            );

        let input = text_input("Песня, исполнитель или ссылка YouTube", &self.yt_query)
            .id(iced::widget::Id::new("yt-search"))
            .padding(Padding {
                top: 12.0,
                right: 14.0,
                bottom: 12.0,
                left: 6.0,
            })
            .size(14)
            .style(youtube_input_style())
            .on_input(Message::YtQuery)
            .on_submit(Message::YtSubmit);

        let submit_icon = if query_is_url {
            "folder-download-symbolic"
        } else {
            "system-search-symbolic"
        };
        let submit_label = if query_is_url { "Скачать" } else { "Найти" };
        let search = container(
            widget::row(Vec::new())
                .spacing(4)
                .align_y(Alignment::Center)
                .push(
                    container(svg_icon(&adw_icon("system-search-symbolic"), 15.0, MUTED))
                        .padding(Padding {
                            top: 0.0,
                            right: 0.0,
                            bottom: 0.0,
                            left: 12.0,
                        }),
                )
                .push(input.width(Length::Fill))
                .push(
                    button(
                        widget::row(Vec::new())
                            .spacing(7)
                            .align_y(Alignment::Center)
                            .push(svg_icon(
                                &adw_icon(submit_icon),
                                14.0,
                                Color::from_rgb(0.06, 0.06, 0.07),
                            ))
                            .push(
                                widget::text(submit_label).size(13).font(Font {
                                    weight: iced::font::Weight::Semibold,
                                    ..Font::DEFAULT
                                }),
                            ),
                    )
                    .padding(Padding::from([10, 18]))
                    .style(button_primary_light_flat())
                    .on_press(Message::YtSubmit),
                ),
        )
        .padding(4)
        .style(youtube_search_style(accent));

        let mut body = widget::column(Vec::new()).spacing(0);
        if self.yt_loading && self.yt_results.is_empty() {
            body = body.push(youtube_empty_state(
                "content-loading-symbolic",
                "Ищем музыку…",
                "Подбираем лучшие совпадения",
                accent,
            ));
        } else if let Some(error) = &self.yt_error {
            body = body.push(youtube_empty_state(
                "network-error-symbolic",
                "Не удалось выполнить поиск",
                error,
                Color::from_rgb(1.0, 0.50, 0.50),
            ));
        } else if !self.yt_results.is_empty() {
            body = body.push(hairline(0.08));
            for entry in &self.yt_results {
                body = body.push(self.youtube_row(entry, accent));
                body = body.push(hairline(0.05));
            }
        } else if query.is_empty() {
            body = body.push(youtube_empty_state(
                "audio-x-generic-symbolic",
                "Найдите свою музыку",
                "Введите название песни или исполнителя — или вставьте ссылку YouTube. Порядок слов и опечатки не важны.",
                accent,
            ));
        } else if query_is_url {
            body = body.push(youtube_empty_state(
                "folder-download-symbolic",
                "Ссылка распознана",
                "Нажмите «Скачать» — трек появится в очереди, как только загрузится.",
                accent,
            ));
        } else if query.chars().count() < 2 {
            body = body.push(youtube_empty_state(
                "system-search-symbolic",
                "Продолжайте вводить",
                "Для поиска нужно хотя бы два символа",
                accent,
            ));
        } else {
            body = body.push(youtube_empty_state(
                "system-search-symbolic",
                "Ничего не найдено",
                "Попробуйте изменить запрос или поменять слова местами",
                accent,
            ));
        }
        if self.yt_continuation.is_some() && !self.yt_results.is_empty() {
            body = body.push(
                container(
                    button(
                        widget::text(if self.yt_loading { "Загружаем…" } else { "Показать ещё" })
                            .size(12),
                    )
                    .padding(Padding::from([8, 18]))
                    .style(button_pill_ghost())
                    .on_press_maybe((!self.yt_loading).then_some(Message::YtMore)),
                )
                .width(Length::Fill)
                .center_x(Length::Fill)
                .padding(Padding::from([8, 0])),
            );
        }

        let results = scrollable(body.padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 0.0,
            left: 0.0,
        }))
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::default()
                .width(3.0)
                .scroller_width(3.0)
                .margin(0.0),
        ))
        .style(scrollable_style(accent));

        let active = self.active_downloads();
        let count_label = if self.yt_results.is_empty() {
            String::new()
        } else {
            format!("Найдено {}", plural_tracks(self.yt_results.len()))
        };
        let mut footer = widget::row(Vec::new())
            .spacing(10)
            .align_y(Alignment::Center)
            .push(widget::text(count_label).size(11).color(MUTED).width(Length::Fill));
        if active > 0 {
            footer = footer.push(
                container(
                    widget::row(Vec::new())
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .push(svg_icon(&adw_icon("folder-download-symbolic"), 11.0, TEXT))
                        .push(
                            widget::text(format!("Загружается: {active}"))
                                .size(11)
                                .color(TEXT),
                        ),
                )
                .padding(Padding::from([4, 10]))
                .style(chip_style(accent, 0.10)),
            );
        }
        footer = footer.push(
            widget::text(format!("Папка: {}", tilde_path(&ytmusic::download_dir())))
                .size(10.5)
                .color(MUTED.scale_alpha(0.8)),
        );

        let panel_width = (self.settings.window_width as f32 * 0.56).clamp(600.0, 720.0);
        let panel = container(
            widget::column(Vec::new())
                .spacing(16)
                .height(Length::Fill)
                .push(header)
                .push(search)
                .push(results)
                .push(hairline(0.06))
                .push(footer),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 24.0,
            right: 14.0,
            bottom: 12.0,
            left: 28.0,
        });

        sliding_sidebar(
            fade_panel(panel.into(), panel_width - 96.0, 96.0, true, self.accent()),
            progress,
        )
    }

    /// One line describing a download: what it is doing, the fraction for
    /// its bar (if any) and the colour to draw it in.
    fn download_status(&self, video_id: &str) -> (String, Option<f32>, Color) {
        let ok = Color::from_rgb(0.55, 0.90, 0.68);
        let bad = Color::from_rgb(1.0, 0.50, 0.50);
        match self.yt_downloads.get(video_id) {
            Some(DownloadState::Done) => ("Готово — добавлено в очередь".into(), Some(1.0), ok),
            Some(DownloadState::Failed) => (
                self.yt_download_errors
                    .get(video_id)
                    .map(|error| format!("Ошибка: {error}"))
                    .unwrap_or_else(|| "Не удалось скачать".into()),
                None,
                bad,
            ),
            Some(DownloadState::Downloading) => match self.yt_progress.get(video_id) {
                Some(ytmusic::Progress::Converting) => {
                    ("Добавляем обложку и теги…".into(), Some(1.0), TEXT)
                }
                Some(ytmusic::Progress::Downloading {
                    fraction: Some(fraction),
                    speed,
                    eta,
                    ..
                }) => {
                    let mut parts = vec![format!("{:.0}%", fraction * 100.0)];
                    if let Some(speed) = speed {
                        parts.push(format_speed(*speed));
                    }
                    if let Some(eta) = eta.filter(|eta| *eta > 0) {
                        parts.push(format!("ещё {}", format_time(eta as f64)));
                    }
                    (parts.join("  ·  "), Some(*fraction), TEXT)
                }
                _ => ("Подключаемся…".into(), None, TEXT),
            },
            None => (String::new(), None, MUTED),
        }
    }

    fn youtube_row<'a>(&'a self, entry: &'a Entry, accent: Color) -> Element<'a, Message> {
        let thumb = download_thumb(self.yt_thumbs.get(&entry.video_id), 52.0, 0.0, accent);
        let state = self.yt_downloads.get(&entry.video_id).copied();
        let (status, fraction, status_color) = self.download_status(&entry.video_id);

        let action: Element<'_, Message> = match state {
            Some(DownloadState::Downloading) => container(
                widget::text(match fraction {
                    Some(fraction) if self.yt_progress.get(&entry.video_id)
                        != Some(&ytmusic::Progress::Converting) =>
                    {
                        format!("{:.0}%", fraction * 100.0)
                    }
                    Some(_) => "Теги…".to_string(),
                    None => "…".to_string(),
                })
                .size(12)
                .font(Font {
                    weight: iced::font::Weight::Semibold,
                    ..Font::DEFAULT
                })
                .color(TEXT),
            )
            .width(Length::Fixed(92.0))
            .center_x(Length::Fixed(92.0))
            .padding(Padding::from([8, 0]))
            .style(chip_style(accent, 0.08))
            .into(),
            Some(DownloadState::Done) => container(
                widget::row(Vec::new())
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .push(svg_icon(&adw_icon("object-select-symbolic"), 13.0, status_color))
                    .push(widget::text("В очереди").size(12).color(status_color)),
            )
            .width(Length::Fixed(110.0))
            .center_x(Length::Fixed(110.0))
            .padding(Padding::from([8, 0]))
            .style(chip_style(status_color, 0.10))
            .into(),
            Some(DownloadState::Failed) => button(
                widget::row(Vec::new())
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .push(svg_icon(&adw_icon("view-refresh-symbolic"), 13.0, TEXT))
                    .push(widget::text("Повторить").size(12)),
            )
            .padding(Padding::from([8, 14]))
            .style(button_pill_ghost())
            .on_press(Message::YtDownload(entry.video_id.clone()))
            .into(),
            None => button(
                widget::row(Vec::new())
                    .spacing(7)
                    .align_y(Alignment::Center)
                    .push(svg_icon(
                        &adw_icon("folder-download-symbolic"),
                        13.0,
                        Color::from_rgb(0.06, 0.06, 0.07),
                    ))
                    .push(widget::text("Скачать").size(12).font(Font {
                        weight: iced::font::Weight::Semibold,
                        ..Font::DEFAULT
                    })),
            )
            .padding(Padding::from([8, 14]))
            .style(button_primary_light_flat())
            .on_press(Message::YtDownload(entry.video_id.clone()))
            .into(),
        };

        // Text has no ellipsis in iced: cut long titles by an estimated
        // glyph budget so they end in "…" instead of under the button.
        let body = (self.settings.window_width as f32 * 0.56).clamp(600.0, 720.0) - 96.0;
        let title_chars = ((body - 240.0) / 7.6).max(16.0) as usize;
        let mut text_column = widget::column(Vec::new())
            .spacing(3)
            .width(Length::Fill)
            .push(
                widget::text(ellipsize(&entry.title, title_chars))
                    .size(13.5)
                    .font(Font {
                        weight: iced::font::Weight::Semibold,
                        ..Font::DEFAULT
                    })
                    .color(TEXT)
                    .width(Length::Fill)
                    .wrapping(iced::widget::text::Wrapping::None),
            );
        if state.is_some() {
            text_column = text_column.push(
                widget::text(status)
                    .size(11)
                    .color(if state == Some(DownloadState::Downloading) {
                        SOFT
                    } else {
                        status_color
                    })
                    .wrapping(iced::widget::text::Wrapping::None),
            );
        } else {
            text_column = text_column.push(
                widget::text(ellipsize(&entry.subtitle, title_chars + title_chars / 4))
                    .size(11)
                    .color(MUTED)
                    .width(Length::Fill)
                    .wrapping(iced::widget::text::Wrapping::None),
            );
        }
        if state == Some(DownloadState::Downloading) {
            text_column = text_column.push(download_bar(fraction, TEXT));
        }

        container(
            widget::row(Vec::new())
                .spacing(14)
                .align_y(Alignment::Center)
                .push(thumb)
                .push(container(text_column).clip(true).width(Length::Fill))
                .push(action),
        )
        .padding(Padding::from([9, 2]))
        .style(youtube_result_style(accent, state == Some(DownloadState::Downloading)))
        .into()
    }

    /// Floating card with running and just-finished downloads. It shows
    /// while the download sheet is closed, so the progress stays visible
    /// over the player.
    fn downloads_tray(&self, accent: Color) -> Option<Element<'_, Message>> {
        if self.show_youtube || self.youtube_anim > 0.001 || self.downloads_order.is_empty() {
            return None;
        }
        if self.downloads_tray_hidden && self.active_downloads() == 0 {
            return None;
        }
        let active = self.active_downloads();
        let failed = self
            .downloads_order
            .iter()
            .filter(|id| self.yt_downloads.get(*id) == Some(&DownloadState::Failed))
            .count();
        let summary = if active > 0 {
            format!("Загружается {active} из {}", self.downloads_order.len())
        } else if failed > 0 {
            format!("Готово, с ошибками: {failed}")
        } else {
            "Все загрузки завершены".to_string()
        };

        let header = widget::row(Vec::new())
            .spacing(10)
            .align_y(Alignment::Center)
            .push(
                container(svg_icon(&adw_icon("folder-download-symbolic"), 14.0, TEXT))
                    .width(Length::Fixed(30.0))
                    .height(Length::Fixed(30.0))
                    .center_x(Length::Fixed(30.0))
                    .center_y(Length::Fixed(30.0))
                    .style(chip_style(accent, 0.10)),
            )
            .push(
                widget::column(Vec::new())
                    .spacing(1)
                    .width(Length::Fill)
                    .push(
                        widget::text("Загрузки")
                            .size(13.5)
                            .font(Font {
                                weight: iced::font::Weight::Bold,
                                ..Font::DEFAULT
                            })
                            .color(TEXT),
                    )
                    .push(widget::text(summary).size(10.5).color(MUTED)),
            )
            .push(
                button(svg_icon(&adw_icon("go-up-symbolic"), 12.0, MUTED))
                    .padding(7)
                    .style(button_round_ghost())
                    .on_press(Message::ToggleYoutube),
            )
            .push(
                button(svg_icon(&adw_icon("window-close-symbolic"), 11.0, MUTED))
                    .padding(7)
                    .style(button_round_ghost())
                    .on_press(Message::DownloadsTrayHide),
            );

        let mut items = widget::column(Vec::new()).spacing(10);
        // Newest on top, at most four rows; the sheet has the full list.
        for video_id in self.downloads_order.iter().rev().take(4) {
            let (title, _subtitle) = self
                .yt_download_titles
                .get(video_id)
                .cloned()
                .unwrap_or_else(|| ("YouTube".to_string(), String::new()));
            let (status, fraction, color) = self.download_status(video_id);
            let state = self.yt_downloads.get(video_id).copied();
            let mut text = widget::column(Vec::new())
                .spacing(3)
                .width(Length::Fill)
                .push(
                    widget::text(title)
                        .size(12.5)
                        .color(TEXT)
                        .wrapping(iced::widget::text::Wrapping::None),
                )
                .push(
                    widget::text(status)
                        .size(10.5)
                        .color(if state == Some(DownloadState::Downloading) {
                            MUTED
                        } else {
                            color
                        })
                        .wrapping(iced::widget::text::Wrapping::None),
                );
            if state == Some(DownloadState::Downloading) {
                text = text.push(download_bar(fraction, TEXT));
            }
            items = items.push(
                widget::row(Vec::new())
                    .spacing(10)
                    .align_y(Alignment::Center)
                    .push(download_thumb(self.yt_thumbs.get(video_id), 38.0, 0.0, accent))
                    .push(container(text).clip(true).width(Length::Fill)),
            );
        }

        let card = container(
            widget::column(Vec::new())
                .spacing(12)
                .push(header)
                .push(items),
        )
        .width(Length::Fixed(330.0))
        .padding(Padding {
            top: 10.0,
            right: 10.0,
            bottom: 14.0,
            left: 12.0,
        })
        .style(downloads_tray_style(accent));

        let left_side = self.settings.carousel_position == settings::CarouselPosition::SideRight;
        Some(
            container(card)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(if left_side { Alignment::Start } else { Alignment::End })
                .align_y(Alignment::Start)
                .padding(Padding {
                    top: 46.0,
                    right: 22.0,
                    bottom: 0.0,
                    left: 22.0,
                })
                .into(),
        )
    }
}

fn format_speed(bytes_per_second: f64) -> String {
    if bytes_per_second >= 1024.0 * 1024.0 {
        format!("{:.1} МБ/с", bytes_per_second / 1024.0 / 1024.0)
    } else {
        format!("{:.0} КБ/с", (bytes_per_second / 1024.0).max(1.0))
    }
}

/// Thin progress line; with no known fraction it shows a short stub so the
/// row still reads as busy.
fn download_bar(fraction: Option<f32>, color: Color) -> Element<'static, Message> {
    widget::progress_bar(0.0..=1.0, fraction.unwrap_or(0.04))
        .girth(Length::Fixed(3.0))
        .style(move |_| widget::progress_bar::Style {
            background: Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.10)),
            bar: Background::Color(color.scale_alpha(0.92)),
            border: Border::default().rounded(2.0),
        })
        .into()
}

fn download_thumb(
    handle: Option<&iced::widget::image::Handle>,
    size: f32,
    radius: f32,
    accent: Color,
) -> Element<'static, Message> {
    match handle {
        Some(handle) => image(handle.clone())
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .content_fit(ContentFit::Cover)
            .border_radius(radius)
            .into(),
        None => container(svg_icon(&adw_icon("audio-x-generic-symbolic"), size * 0.36, MUTED))
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .center_x(Length::Fixed(size))
            .center_y(Length::Fixed(size))
            .style(move |_| container::Style {
                background: Some(Background::Color(Color::from_rgba(
                    0.12 + accent.r * 0.05,
                    0.125 + accent.g * 0.05,
                    0.15 + accent.b * 0.05,
                    1.0,
                ))),
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.06),
                    width: 1.0,
                    radius: radius.into(),
                },
                ..Default::default()
            })
            .into(),
    }
}

fn chip_style(tint: Color, alpha: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(tint.scale_alpha(alpha))),
        border: Border {
            color: tint.scale_alpha(alpha * 2.0),
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

fn downloads_tray_style(accent: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.07 + accent.r * 0.05,
            0.075 + accent.g * 0.045,
            0.095 + accent.b * 0.04,
            0.96,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
            width: 1.0,
            radius: 0.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.6),
            offset: Vector::new(0.0, 14.0),
            blur_radius: 36.0,
        },
        text_color: Some(TEXT),
        ..Default::default()
    }
}

fn button_primary_light_flat() -> impl Fn(&Theme, button::Status) -> button::Style {
    |_theme, status| button::Style {
        background: Some(Background::Color(match status {
            button::Status::Hovered => Color::WHITE,
            button::Status::Pressed => Color::from_rgb(0.82, 0.82, 0.85),
            _ => Color::from_rgb(0.93, 0.93, 0.95),
        })),
        text_color: Color::from_rgb(0.05, 0.05, 0.06),
        border: Border {
            radius: 0.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn youtube_input_style() -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    |_theme, _status| text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        icon: MUTED,
        placeholder: MUTED,
        value: TEXT,
        selection: GLASS_ACCENT.scale_alpha(0.35),
    }
}

fn youtube_empty_state<'a>(
    icon: &str,
    title: &'a str,
    description: &'a str,
    accent: Color,
) -> Element<'a, Message> {
    let badge = container(svg_icon(&adw_icon(icon), 24.0, accent))
        .width(Length::Fixed(60.0))
        .height(Length::Fixed(60.0))
        .center_x(Length::Fixed(60.0))
        .center_y(Length::Fixed(60.0))
        .style(youtube_empty_icon_style(accent));
    container(
        widget::column(Vec::new())
            .spacing(10)
            .align_x(Alignment::Center)
            .push(badge)
            .push(
                widget::text(title)
                    .size(16)
                    .font(Font {
                        weight: iced::font::Weight::Semibold,
                        ..Font::DEFAULT
                    })
                    .color(TEXT),
            )
            .push(
                container(
                    widget::text(description)
                        .size(12)
                        .color(MUTED)
                        .align_x(Alignment::Center)
                        .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                )
                .max_width(420.0),
            ),
    )
    .width(Length::Fill)
    .center_x(Length::Fill)
    .padding(Padding::from([48, 34]))
    .into()
}

fn thumbnail_handle(path: &std::path::Path) -> Option<iced::widget::image::Handle> {
    let bytes = std::fs::read(path).ok()?;
    // Decode with the `image` crate: YouTube thumbnails are cached with an
    // `.img` suffix, and passing that path to `Handle::from_path` makes the
    // renderer guess by extension and fail.
    let image = ::image::load_from_memory(&bytes).ok()?;
    // Centre-crop to a square and shrink to what the rows draw (2x for
    // HiDPI): smaller textures upload instantly and video frames lose their
    // sides instead of being squashed.
    let side = image.width().min(image.height());
    let image = image
        .crop_imm(
            (image.width() - side) / 2,
            (image.height() - side) / 2,
            side,
            side,
        )
        .resize_exact(112, 112, ::image::imageops::FilterType::Triangle);
    let rgba = image.to_rgba8();
    Some(iced::widget::image::Handle::from_rgba(
        rgba.width(),
        rgba.height(),
        rgba.into_raw(),
    ))
}

fn svg_icon(path: &str, size: f32, color: Color) -> Element<'static, Message> {
    widget::svg::Svg::from_path(path.to_string())
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_theme, _status| widget::svg::Style {
            color: Some(color),
        })
        .into()
}

fn circle_icon(
    path: &str,
    icon_size: f32,
    button_size: f32,
    color: Color,
    active: bool,
    accent: Color,
    message: Message,
) -> Element<'static, Message> {
    let padding = (button_size - icon_size) / 2.0;
    button(svg_icon(path, icon_size, color))
        .width(Length::Fixed(button_size))
        .height(Length::Fixed(button_size))
        .padding(padding)
        .style(button_circle(active, accent))
        .on_press(message)
        .into()
}

fn logo_bar(height: f32) -> Element<'static, Message> {
    container(iced::widget::space::vertical())
        .width(Length::Fixed(7.0))
        .height(Length::Fixed(height))
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgb(0.96, 0.96, 0.97))),
            border: Border::default().rounded(3.0),
            ..Default::default()
        })
        .into()
}

fn startup_logo() -> impl Fn(&Theme) -> container::Style {
    |_| {
        let gradient = iced::Gradient::Linear(
            iced::gradient::Linear::new(iced::Radians(0.9))
                .add_stop(0.0, Color::from_rgb(0.14, 0.145, 0.16))
                .add_stop(1.0, Color::from_rgb(0.035, 0.037, 0.043)),
        );
        container::Style {
            background: Some(Background::Gradient(gradient)),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
                width: 1.0,
                radius: 28.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba8(0, 0, 0, 0.55),
                offset: iced::Vector::new(0.0, 12.0),
                blur_radius: 40.0,
            },
            ..Default::default()
        }
    }
}

fn progress_style() -> impl Fn(&Theme) -> widget::progress_bar::Style {
    |_| widget::progress_bar::Style {
        background: Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.11)),
        bar: Background::Color(Color::from_rgba(0.96, 0.96, 0.97, 0.92)),
        border: Border::default().rounded(2.0),
    }
}

fn cover_shadow(radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(Color::TRANSPARENT)),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
            width: 1.0,
            radius: radius.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.48),
            offset: iced::Vector::new(0.0, 12.0),
            blur_radius: 34.0,
        },
        ..Default::default()
    }
}

fn button_circle(active: bool, accent: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        // Keep the cover identity, but pull the active chip toward the silver
        // interface colour so a warm sleeve cannot turn the whole player orange.
        let tint = Color::from_rgb(
            accent.r * 0.46 + GLASS_ACCENT.r * 0.54,
            accent.g * 0.46 + GLASS_ACCENT.g * 0.54,
            accent.b * 0.46 + GLASS_ACCENT.b * 0.54,
        );
        let background = if active {
            match status {
                button::Status::Hovered => tint.scale_alpha(0.26),
                button::Status::Pressed => tint.scale_alpha(0.34),
                _ => tint.scale_alpha(0.16),
            }
        } else {
            match status {
                button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.13),
                button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.19),
                _ => Color::from_rgba(1.0, 1.0, 1.0, 0.075),
            }
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: TEXT,
            border: Border {
                color: if active {
                    tint.scale_alpha(0.62)
                } else {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.14)
                },
                width: 1.0,
                radius: 999.0.into(),
            },
            ..Default::default()
        }
    }
}

fn button_play() -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let background = match status {
            button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.17),
            button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.24),
            _ => Color::from_rgba(1.0, 1.0, 1.0, 0.10),
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: TEXT,
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.38),
                width: 1.0,
                radius: 999.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba8(0, 0, 0, 0.34),
                offset: iced::Vector::new(0.0, 6.0),
                blur_radius: 18.0,
            },
            ..Default::default()
        }
    }
}

/// Flat "light" drawer: no corners, no border, just a wash that is solid at
/// the window edge and fades to nothing towards the player. `from_right`
/// puts the solid side on the right (settings) instead of the left
/// (playlists).
fn panel_tint(accent: Color, alpha: f32) -> Color {
    Color::from_rgba(
        0.035 + accent.r * 0.035,
        0.038 + accent.g * 0.032,
        0.050 + accent.b * 0.030,
        alpha,
    )
}

const PANEL_ALPHA: f32 = 0.96;

/// A side panel: a solid body under the content and a gradient strip on
/// the inner edge that fades it into the player. The fade lives in its own
/// strip so the content is never drawn over a half-transparent background.
fn fade_panel<'a>(
    body: Element<'a, Message>,
    body_width: f32,
    fade: f32,
    from_right: bool,
    accent: Color,
) -> Element<'a, Message> {
    let body = container(body)
        .width(Length::Fixed(body_width))
        .height(Length::Fill)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(Background::Color(panel_tint(accent, PANEL_ALPHA))),
            text_color: Some(TEXT),
            ..Default::default()
        });
    let strip = container(space::horizontal())
        .width(Length::Fixed(fade))
        .height(Length::Fill)
        .style(move |_| {
            // Opaque at the body, transparent at the outer edge; eased so
            // the edge melts instead of ending in a visible line.
            let mut linear = iced::gradient::Linear::new(iced::Degrees(if from_right {
                270.0
            } else {
                90.0
            }));
            for step in 0..=6 {
                let t = step as f32 / 6.0;
                let alpha = PANEL_ALPHA * (1.0 - t).powf(1.6);
                linear = linear.add_stop(t, panel_tint(accent, alpha));
            }
            container::Style {
                background: Some(Background::Gradient(iced::Gradient::Linear(linear))),
                ..Default::default()
            }
        });
    let children: Vec<Element<'a, Message>> = if from_right {
        vec![strip.into(), body.into()]
    } else {
        vec![body.into(), strip.into()]
    };
    widget::row(children).height(Length::Fill).into()
}

fn sliding_sidebar<'a>(panel: Element<'a, Message>, progress: f32) -> Element<'a, Message> {
    let progress = progress.clamp(0.0, 1.0);
    // `Float` translates during rendering only, so the sidebar keeps its real
    // 420 px layout and simply slides in from the right edge.  The window
    // border clips the off-screen part; no per-frame relayout or CSS.
    let panel = widget::Float::new(panel).translate(move |bounds, _viewport| {
        Vector::new((1.0 - progress) * bounds.width, 0.0)
    });
    let outside = mouse_area(
        container(space::vertical())
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(Message::CloseOverlay);

    container(
        widget::row(vec![outside.into(), panel.into()])
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(overlay_backdrop_alpha(0.28 * progress))
    .into()
}

fn sliding_sidebar_left<'a>(panel: Element<'a, Message>, progress: f32) -> Element<'a, Message> {
    let progress = progress.clamp(0.0, 1.0);
    let panel = widget::Float::new(panel).translate(move |bounds, _viewport| {
        Vector::new(-(1.0 - progress) * bounds.width, 0.0)
    });
    let outside = mouse_area(
        container(space::vertical())
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .on_press(Message::CloseOverlay);

    container(
        widget::row(vec![panel.into(), outside.into()])
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(overlay_backdrop_alpha(0.30 * progress))
    .into()
}

fn overlay_backdrop_alpha(alpha: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, alpha))),
        ..Default::default()
    }
}

fn focus_playlist_name() -> Task<Message> {
    iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::focus(
        iced::widget::Id::new("playlist-name"),
    ))
}

fn palette_secondary(palette: crate::cover::Palette) -> Color {
    Color::from_rgb8(
        palette.accent2[0],
        palette.accent2[1],
        palette.accent2[2],
    )
}

fn playlist_tint(tint: u8) -> Color {
    const COLORS: [(u8, u8, u8); playlists::TINT_COUNT] = [
        (0xa7, 0xbc, 0xaf),
        (0x91, 0xac, 0xcb),
        (0xb2, 0xa5, 0xcb),
        (0xca, 0xa1, 0xa9),
        (0xc3, 0xb5, 0x91),
        (0x8b, 0xb8, 0xbb),
    ];
    let (red, green, blue) = COLORS[(tint as usize) % COLORS.len()];
    Color::from_rgb8(red, green, blue)
}

fn playlist_tile_style(tint: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let gradient = iced::Gradient::Linear(
            iced::gradient::Linear::new(iced::Radians(0.85))
                .add_stop(0.0, tint.scale_alpha(0.92))
                .add_stop(1.0, tint.scale_alpha(0.52)),
        );
        container::Style {
            background: Some(Background::Gradient(gradient)),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.20),
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        }
    }
}

fn button_playlist_track(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let background = match (selected, status) {
            (true, button::Status::Hovered) => Color::from_rgba(1.0, 1.0, 1.0, 0.12),
            (true, _) => Color::from_rgba(1.0, 1.0, 1.0, 0.08),
            (false, button::Status::Hovered) => Color::from_rgba(1.0, 1.0, 1.0, 0.065),
            (false, _) => Color::TRANSPARENT,
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: TEXT,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        }
    }
}

fn button_playlist_transfer(enabled: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        if !enabled {
            return button::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.055))),
                text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.34),
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.09),
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            };
        }
        let background = match status {
            button::Status::Hovered => Color::WHITE,
            button::Status::Pressed => Color::from_rgb(0.84, 0.84, 0.86),
            _ => Color::from_rgb(0.96, 0.96, 0.97),
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: Color::from_rgb(0.04, 0.04, 0.05),
            border: Border {
                color: Color::WHITE,
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        }
    }
}

fn playlist_track_art_style(accent: Color, selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.05))),
        border: Border {
            color: if selected {
                accent.scale_alpha(0.92)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.16)
            },
            width: if selected { 2.0 } else { 1.0 },
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

fn playlist_check_style(accent: Color, selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(if selected {
            accent.scale_alpha(0.92)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.035)
        })),
        border: Border {
            color: if selected {
                Color::WHITE
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.34)
            },
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

fn pick_list_style() -> impl Fn(&Theme, iced::widget::pick_list::Status) -> iced::widget::pick_list::Style {
    |_theme, status| {
        let border = match status {
            iced::widget::pick_list::Status::Hovered => {
                Color::from_rgba(1.0, 1.0, 1.0, 0.30)
            }
            iced::widget::pick_list::Status::Opened { .. } => Color::from_rgba(1.0, 1.0, 1.0, 0.44),
            _ => Color::from_rgba(1.0, 1.0, 1.0, 0.18),
        };
        iced::widget::pick_list::Style {
            text_color: TEXT,
            placeholder_color: SOFT,
            handle_color: SOFT,
            background: Background::Color(Color::from_rgba(0.02, 0.022, 0.03, 0.56)),
            border: Border {
                color: border,
                width: 1.0,
                radius: 0.0.into(),
            },
        }
    }
}

fn playlist_dialog_style() -> impl Fn(&Theme) -> container::Style {
    |_| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.028, 0.031, 0.042, 0.98))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.14),
            width: 1.0,
            radius: 20.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.62),
            offset: iced::Vector::new(0.0, 12.0),
            blur_radius: 34.0,
        },
        text_color: Some(TEXT),
        ..Default::default()
    }
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToastKind {
    Success,
    Error,
    Info,
}

/// Toast messages are plain strings set all over the update loop; their
/// wording is consistent enough to pick an icon from it.
fn toast_kind(status: &str) -> ToastKind {
    let lower = status.to_lowercase();
    let errors = [
        "не удалось", "ошибка", "error", "failed", "unable", "не найден", "невозможно",
    ];
    let success = [
        "скачано", "добавлен", "скопирован", "удалён", "удален", "сохранён", "сохранен",
        "перемещ", "создан", "уже скачано", "added", "готово",
    ];
    if errors.iter().any(|word| lower.contains(word)) {
        ToastKind::Error
    } else if success.iter().any(|word| lower.contains(word)) {
        ToastKind::Success
    } else {
        ToastKind::Info
    }
}

/// Resolve an Adwaita symbolic icon by name, whatever category folder the
/// installed theme files it under.
fn adw_icon(name: &str) -> String {
    use std::sync::Mutex;
    static CACHE: once_cell::sync::Lazy<Mutex<HashMap<String, String>>> =
        once_cell::sync::Lazy::new(|| Mutex::new(HashMap::new()));
    if let Some(path) = CACHE.lock().ok().and_then(|cache| cache.get(name).cloned()) {
        return path;
    }
    let base = "/usr/share/icons/Adwaita/symbolic";
    let path = [
        "actions", "status", "ui", "places", "legacy", "mimetypes", "categories", "apps",
        "devices", "emblems", "emotes",
    ]
    .iter()
    .map(|category| format!("{base}/{category}/{name}.svg"))
    .find(|path| Path::new(path).is_file())
    .unwrap_or_else(|| format!("{base}/actions/{name}.svg"));
    if let Ok(mut cache) = CACHE.lock() {
        cache.insert(name.to_string(), path.clone());
    }
    path
}

/// A compact glass pill with a status glyph. `bottom`, `left` and `right`
/// place it over the free part of the player so it never covers the queue.
fn status_toast<'a>(
    status: &'a str,
    accent: Color,
    bottom: f32,
    left: f32,
    right: f32,
) -> Element<'a, Message> {
    let kind = toast_kind(status);
    let (icon, tint) = match kind {
        ToastKind::Success => ("object-select-symbolic", Color::from_rgb(0.55, 0.90, 0.68)),
        ToastKind::Error => ("dialog-warning-symbolic", Color::from_rgb(1.0, 0.50, 0.50)),
        ToastKind::Info => ("dialog-information-symbolic", GLASS_ACCENT),
    };
    let badge = container(svg_icon(&adw_icon(icon), 13.0, tint))
        .width(Length::Fixed(26.0))
        .height(Length::Fixed(26.0))
        .center_x(Length::Fixed(26.0))
        .center_y(Length::Fixed(26.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(tint.scale_alpha(0.16))),
            border: Border {
                color: tint.scale_alpha(0.30),
                width: 1.0,
                radius: 999.0.into(),
            },
            ..Default::default()
        });
    let close = button(svg_icon(&adw_icon("window-close-symbolic"), 11.0, MUTED))
        .padding(6)
        .style(button_round_ghost())
        .on_press(Message::DismissStatus);

    let toast = container(
        widget::row(Vec::new())
            .spacing(11)
            .align_y(Alignment::Center)
            .push(badge)
            .push(
                widget::text(status)
                    .size(12.5)
                    .color(TEXT)
                    .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
            )
            .push(close),
    )
    .max_width(520.0)
    .padding(Padding {
        top: 7.0,
        right: 7.0,
        bottom: 7.0,
        left: 8.0,
    })
    .style(toast_style(accent, tint));

    container(toast)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::End)
        .padding(Padding {
            top: 0.0,
            right,
            bottom,
            left,
        })
        .into()
}

fn toast_style(accent: Color, tint: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.06 + accent.r * 0.05,
            0.065 + accent.g * 0.045,
            0.085 + accent.b * 0.04,
            0.94,
        ))),
        border: Border {
            color: tint.scale_alpha(0.22),
            width: 1.0,
            radius: 999.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.55),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 30.0,
        },
        text_color: Some(TEXT),
        ..Default::default()
    }
}

fn button_round_ghost() -> impl Fn(&Theme, button::Status) -> button::Style {
    |_theme, status| button::Style {
        background: Some(Background::Color(match status {
            button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.10),
            button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.16),
            _ => Color::TRANSPARENT,
        })),
        text_color: TEXT,
        border: Border {
            radius: 999.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn format_remaining(seconds: f64) -> String {
    if seconds <= 0.5 {
        "0:00".to_string()
    } else {
        format!("-{}", format_time(seconds))
    }
}

/// Toasts now expire on their own (see `App::update`); this stays as a no-op
/// so call sites that used to schedule the dismissal keep compiling.
fn dismiss_status_task() -> Task<Message> {
    Task::none()
}

fn plural_tracks(count: usize) -> String {
    let tail = count % 100;
    let last = count % 10;
    let word = if (11..=14).contains(&tail) {
        "треков"
    } else if last == 1 {
        "трек"
    } else if (2..=4).contains(&last) {
        "трека"
    } else {
        "треков"
    };
    format!("{count} {word}")
}

fn format_span(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round().max(0.0) as u64;
    let hours = minutes / 60;
    let minutes = minutes % 60;
    if hours > 0 {
        format!("{hours} ч {minutes:02} мин")
    } else {
        format!("{minutes} мин")
    }
}

fn keyboard_subscription() -> Subscription<Message> {
    iced::event::listen_with(|event, status, _window| {
        let iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            ..
        }) = event
        else {
            return None;
        };
        let key = key.as_ref();
        if matches!(key, keyboard::Key::Named(Named::Escape)) {
            return Some(Message::CloseOverlay);
        }
        if status == iced::event::Status::Captured {
            return None;
        }
        let control = modifiers.control();
        let message = match key {
            keyboard::Key::Character("q") if control => Message::Quit,
            keyboard::Key::Character("p") if control => Message::PlayPause,
            keyboard::Key::Character("n") if control => Message::Next,
            keyboard::Key::Character("b") if control => Message::Previous,
            keyboard::Key::Character("r") if control => Message::ShuffleNow,
            keyboard::Key::Character("l") if control => Message::ClearQueue,
            keyboard::Key::Character("s") if control => Message::ToggleAddPath,
            keyboard::Key::Character("a") if control => Message::ToggleAddPath,
            keyboard::Key::Character("t") if control => Message::ToggleLyrics,
            keyboard::Key::Character("y") if control => Message::ToggleYoutube,
            keyboard::Key::Character("f") if control => Message::ToggleQueueSearch,
            keyboard::Key::Character("i") if control => Message::ToggleCsvImport,
            keyboard::Key::Character(",") if control => Message::ToggleSettings,
            keyboard::Key::Character("u") if control => Message::ToggleQueue,
            keyboard::Key::Named(Named::F9) => Message::ToggleQueue,
            keyboard::Key::Named(Named::ArrowLeft) if control => {
                Message::SeekRelative(-5.0)
            }
            keyboard::Key::Named(Named::ArrowRight) if control => {
                Message::SeekRelative(5.0)
            }
            keyboard::Key::Named(Named::ArrowLeft) if modifiers.alt() => {
                Message::Carousel(carousel::Message::Scrolled(-1.0))
            }
            keyboard::Key::Named(Named::ArrowRight) if modifiers.alt() => {
                Message::Carousel(carousel::Message::Scrolled(1.0))
            }
            keyboard::Key::Named(Named::Enter) if modifiers.alt() => Message::PlayFocused,
            keyboard::Key::Named(Named::Space) if !control => Message::PlayPause,
            _ => return None,
        };
        Some(message)
    })
}

fn import_csv_file(path: PathBuf) -> Result<(Vec<Track>, usize), String> {
    let contents = std::fs::read_to_string(&path)
        .map_err(|error| format!("Не удалось прочитать CSV: {error}"))?;
    let rows = crate::csv_import::parse(&contents)?;
    let base_dir = path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    let mut imported = Vec::new();
    let mut failed = 0;

    for row in rows {
        match resolve_csv_track(&row, base_dir) {
            Ok(track) => imported.push(track),
            Err(error) => {
                log::debug!("CSV import skipped {:?}: {error}", row.title);
                failed += 1;
            }
        }
    }

    Ok((imported, failed))
}

fn resolve_csv_track(
    row: &crate::csv_import::Track,
    base_dir: &std::path::Path,
) -> Result<Track, String> {
    use gio::prelude::FileExt;

    let raw_path = row.path.trim();
    if !raw_path.is_empty() && !ytmusic::is_youtube_url(raw_path) {
        let local_path = if raw_path.starts_with("file://") {
            gio::File::for_uri(raw_path)
                .path()
                .ok_or_else(|| format!("Недопустимый file URL: {raw_path}"))?
        } else if let Some(rest) = raw_path.strip_prefix("~/") {
            glib::home_dir().join(rest)
        } else {
            let local_path = PathBuf::from(raw_path);
            if local_path.is_absolute() {
                local_path
            } else {
                base_dir.join(local_path)
            }
        };
        if local_path.is_file() {
            return Track::from_path(local_path)
                .ok_or_else(|| format!("Неизвестный аудиоформат: {}", raw_path));
        }
    }

    let video_value = row.video_id.trim();
    let video_id = if video_value.is_empty()
        || matches!(
            video_value.to_ascii_lowercase().as_str(),
            "none" | "null" | "n/a" | "na" | "-"
        )
    {
        None
    } else if ytmusic::is_youtube_url(video_value) {
        ytmusic::video_id_from_url(video_value)
    } else {
        Some(video_value.to_string())
    };
    if let Some(video_id) = video_id {
        if let Some(existing) = ytmusic::existing_download(&video_id) {
            if let Some(track) = Track::from_path(existing) {
                return Ok(track);
            }
        }
        if let Ok(downloaded) = ytmusic::download(&video_id, &ytmusic::download_dir()) {
            if let Some(track) = Track::from_path(downloaded) {
                return Ok(track);
            }
        }
    }

    let url = if !row.url.trim().is_empty() {
        row.url.trim()
    } else if ytmusic::is_youtube_url(raw_path) {
        raw_path
    } else {
        ""
    };
    if !url.is_empty() {
        if ytmusic::is_youtube_url(url) {
            if let Some(video_id) = ytmusic::video_id_from_url(url) {
                if let Some(existing) = ytmusic::existing_download(&video_id) {
                    if let Some(track) = Track::from_path(existing) {
                        return Ok(track);
                    }
                }
            }
        }
        if let Ok(downloaded) = ytmusic::download_from_url(url, &ytmusic::download_dir()) {
            if let Some(track) = Track::from_path(downloaded) {
                return Ok(track);
            }
        }
    }

    let title = row.title.trim();
    if title.is_empty() {
        return Err("В строке нет локального файла, ссылки или названия".to_string());
    }
    let artist = row.artist.trim();
    let mut queries = Vec::new();
    for query in [
        format!("{artist} {title} {}", row.album.trim()),
        format!("{artist} {title}"),
        title.to_string(),
    ] {
        let query = query.trim().to_string();
        if !query.is_empty() && !queries.contains(&query) {
            queries.push(query);
        }
    }
    for filter in [SearchFilter::Songs, SearchFilter::Videos, SearchFilter::All] {
        for query in &queries {
            let Ok(page) = ytmusic::search(query, filter) else {
                continue;
            };
            let results = ytmusic::prepare_results(&page.entries, query);
            if let Some(entry) = results.first() {
                let downloaded = ytmusic::existing_download(&entry.video_id)
                    .map(Ok)
                    .unwrap_or_else(|| ytmusic::download(&entry.video_id, &ytmusic::download_dir()));
                if let Ok(downloaded) = downloaded {
                    if let Some(track) = Track::from_path(downloaded) {
                        return Ok(track);
                    }
                }
            }
        }
    }

    Err(format!("Не удалось найти «{}»", title))
}

fn scan_task(initial_paths: Option<Vec<PathBuf>>) -> Task<Message> {
    Task::perform(
        async move {
            if let Some(paths) = initial_paths {
                return Ok(crate::model::scan_paths(&paths));
            }
            let cached = storage::load_playlist();
            if !cached.is_empty() {
                let tracks = crate::model::scan_paths(&cached);
                if !tracks.is_empty() {
                    return Ok(tracks);
                }
            }
            let folder = storage::default_music_folder();
            let mut tracks = crate::model::scan_folder(&folder);
            if tracks.is_empty() {
                tracks = crate::model::scan_folder(&storage::music_dir());
            }
            if tracks.is_empty() {
                Err(format!("No music found in {}", folder.display()))
            } else {
                Ok(tracks)
            }
        },
        |result| match result {
            Ok(tracks) => Message::Event(Event::ScanFinished(tracks)),
            Err(error) => Message::Event(Event::ScanFailed(error)),
        },
    )
}


fn format_time(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn center_text(text: &'static str, size: f32, color: Color) -> Element<'static, Message> {
    container(widget::text(text).size(size).color(color))
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
}

/// The GTK lyrics view paints a per-character gradient across the active
/// line.  Iced text cannot do that directly, so split the line into a handful
/// of spans and interpolate the colour between them.  Eight spans are enough
/// to read as a smooth gradient and keep layout cheap.
fn lyric_color(from: Color, to: Color, t: f32, alpha: f32) -> Color {
    Color::from_rgba(
        from.r + (to.r - from.r) * t,
        from.g + (to.g - from.g) * t,
        from.b + (to.b - from.b) * t,
        alpha,
    )
}

fn brighten_color(color: Color, amount: f32) -> Color {
    let amount = amount.clamp(0.0, 1.0);
    Color::from_rgba(
        color.r * (1.0 - amount) + amount,
        color.g * (1.0 - amount) + amount,
        color.b * (1.0 - amount) + amount,
        color.a,
    )
}

fn lyric_spans(
    spans: Vec<widget::text::Span<'static, (), Font>>,
    size: f32,
    font: Font,
) -> Element<'static, Message> {
    widget::rich_text(spans)
        .size(size)
        .font(font)
        .width(Length::Fill)
        .align_x(Alignment::Center)
        .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
        .into()
}

/// Per-character album gradient.  Inactive lines keep it at the GTK opacity
/// (0.34 far, 0.66 near) instead of collapsing into flat grey.
fn gradient_lyrics_line(
    text: &str,
    size: f32,
    from: Color,
    to: Color,
    alpha: f32,
    font: Font,
) -> Element<'static, Message> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return widget::text("").into();
    }
    let denominator = chars.len().saturating_sub(1).max(1) as f32;
    let spans = chars
        .into_iter()
        .enumerate()
        .map(|(index, ch)| {
            let color = lyric_color(from, to, index as f32 / denominator, alpha);
            widget::span::<(), Font>(ch.to_string()).color(color).font(font)
        })
        .collect();
    lyric_spans(spans, size, font)
}

/// The GTK karaoke sweep: the albom gradient is gradually replaced by white
/// from left to right as the line's timestamp interval elapses.  Word-sized
/// chunks are used because a span per character would rebuild far more glyph
/// runs than necessary.
fn sweep_lyrics_line(
    text: &str,
    size: f32,
    from: Color,
    to: Color,
    progress: f32,
    font: Font,
) -> Element<'static, Message> {
    let chunks: Vec<&str> = text.split_inclusive(char::is_whitespace).collect();
    if chunks.is_empty() {
        return widget::text("").into();
    }
    let total_chars = text.chars().count().max(1) as f32;
    let progress = progress.clamp(0.0, 1.0);
    let mut position = 0usize;
    let mut spans = Vec::with_capacity(chunks.len());

    for chunk in chunks {
        let chunk_len = chunk.chars().count();
        let t = (position as f32 + chunk_len as f32 / 2.0) / total_chars;
        let base = lyric_color(from, to, t, 1.0);
        let sweep = ((progress - t + 0.08) / 0.08).clamp(0.0, 1.0);
        let color = brighten_color(base, sweep * 0.7);
        spans.push(
            widget::span::<(), Font>(chunk.to_string())
                .color(color)
                .font(font),
        );
        position += chunk_len;
    }

    lyric_spans(spans, size, font)
}

fn lyrics_glow_style(accent: Color, enabled: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        if !enabled {
            return container::Style::default();
        }
        container::Style {
            background: Some(Background::Color(accent.scale_alpha(0.045))),
            border: Border {
                color: accent.scale_alpha(0.13),
                width: 0.5,
                radius: 14.0.into(),
            },
            shadow: Shadow {
                color: accent.scale_alpha(0.16),
                offset: Vector::new(0.0, 0.0),
                blur_radius: 18.0,
            },
            ..Default::default()
        }
    }
}

fn lyrics_distance_alpha(distance: Option<f32>) -> f32 {
    let Some(distance) = distance else {
        return 0.24;
    };
    let levels = [
        (0.0, 1.0),
        (1.0, 0.66),
        (2.0, 0.44),
        (3.0, 0.28),
        (4.0, 0.17),
        (5.0, 0.09),
    ];
    for pair in levels.windows(2) {
        let (near_distance, near_alpha) = pair[0];
        let (far_distance, far_alpha) = pair[1];
        if distance <= far_distance {
            let progress = ((distance - near_distance) / (far_distance - near_distance))
                .clamp(0.0, 1.0);
            return near_alpha + (far_alpha - near_alpha) * progress;
        }
    }
    levels[levels.len() - 1].1
}

fn lyrics_edge_alpha(line_center: f32, view_height: f32) -> f32 {
    let distance_to_edge = line_center.min(view_height - line_center);
    let fade_distance = (view_height * 0.26).clamp(42.0, 92.0);
    let progress = (distance_to_edge / fade_distance).clamp(0.0, 1.0);
    progress * progress * (3.0 - 2.0 * progress)
}

/// Small uppercase caption with an icon above a preferences group.
fn pref_section(icon: &str, title: &'static str) -> Element<'static, Message> {
    widget::row(Vec::new())
        .spacing(7)
        .align_y(Alignment::Center)
        .padding(Padding {
            top: 12.0,
            right: 0.0,
            bottom: 0.0,
            left: 6.0,
        })
        .push(svg_icon(&adw_icon(icon), 12.0, MUTED))
        .push(
            widget::text(title.to_uppercase())
                .size(10.5)
                .font(Font {
                    weight: iced::font::Weight::Semibold,
                    ..Font::DEFAULT
                })
                .color(MUTED),
        )
        .into()
}

/// One rounded glass card holding several rows separated by hairlines, the
/// way GNOME/Adwaita preference groups read.
fn pref_group(accent: Color, rows: Vec<Element<'static, Message>>) -> Element<'static, Message> {
    let count = rows.len();
    let mut column = widget::column(Vec::new()).width(Length::Fill);
    for (index, row) in rows.into_iter().enumerate() {
        column = column.push(row);
        if index + 1 < count {
            column = column.push(
                container(
                    container(space::vertical())
                        .width(Length::Fill)
                        .height(Length::Fixed(1.0))
                        .style(|_| container::Style {
                            background: Some(Background::Color(Color::from_rgba(
                                1.0, 1.0, 1.0, 0.06,
                            ))),
                            ..Default::default()
                        }),
                )
                .padding(Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                }),
            );
        }
    }
    widget::column(Vec::new())
        .push(hairline(0.10))
        .push(
            container(column)
                .width(Length::Fill)
                .style(pref_group_style(accent)),
        )
        .into()
}

fn pref_group_style(_accent: Color) -> impl Fn(&Theme) -> container::Style {
    |_| container::Style {
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.07),
            width: 0.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

fn hairline(alpha: f32) -> Element<'static, Message> {
    container(space::vertical())
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, alpha))),
            ..Default::default()
        })
        .into()
}

fn pref_titles(title: &'static str, description: &'static str) -> Element<'static, Message> {
    let mut column = widget::column(Vec::new())
        .spacing(2)
        .width(Length::Fill)
        .push(widget::text(title).size(13.5).color(TEXT));
    if !description.is_empty() {
        column = column.push(
            widget::text(description)
                .size(11)
                .color(MUTED)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
        );
    }
    column.into()
}

fn pref_row(
    title: &'static str,
    description: &'static str,
    control: Element<'static, Message>,
) -> Element<'static, Message> {
    container(
        widget::row(Vec::new())
            .spacing(14)
            .align_y(Alignment::Center)
            .push(pref_titles(title, description))
            .push(control),
    )
    .width(Length::Fill)
    .padding(Padding::from([11, 2]))
    .into()
}

fn pref_toggle(
    title: &'static str,
    description: &'static str,
    value: bool,
    message: fn(bool) -> Message,
    accent: Color,
) -> Element<'static, Message> {
    pref_row(
        title,
        description,
        toggler(value)
            .on_toggle(message)
            .size(20)
            .style(toggler_style(accent))
            .into(),
    )
}

fn value_chip(value: String) -> Element<'static, Message> {
    container(
        widget::text(value)
            .size(11)
            .font(Font {
                weight: iced::font::Weight::Semibold,
                ..Font::DEFAULT
            })
            .color(SOFT),
    )
    .padding(Padding::from([3, 9]))
    .style(|_| container::Style {
        background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.07))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    })
    .into()
}

#[allow(clippy::too_many_arguments)]
fn pref_slider(
    title: &'static str,
    description: &'static str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    step: f32,
    value_text: String,
    on_input: impl Fn(f32) -> Message + 'static,
    on_release: Message,
) -> Element<'static, Message> {
    container(
        widget::column(Vec::new())
            .spacing(8)
            .push(
                widget::row(Vec::new())
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .push(pref_titles(title, description))
                    .push(value_chip(value_text)),
            )
            .push(
                slider(range, value, on_input)
                    .on_release(on_release)
                    .step(step)
                    .shift_step(if step < 1.0 { step / 5.0 } else { step })
                    .width(Length::Fill)
                    .style(slider_style(TEXT)),
            ),
    )
    .width(Length::Fill)
    .padding(Padding::from([11, 2]))
    .into()
}

fn pref_action(
    icon: &str,
    title: &'static str,
    description: &'static str,
    message: Message,
    color: Color,
) -> Element<'static, Message> {
    let badge = container(svg_icon(&adw_icon(icon), 15.0, color))
        .width(Length::Fixed(32.0))
        .height(Length::Fixed(32.0))
        .center_x(Length::Fixed(32.0))
        .center_y(Length::Fixed(32.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(color.scale_alpha(0.10))),
            border: Border {
                radius: 0.0.into(),
                ..Default::default()
            },
            ..Default::default()
        });
    let title_color = if color == SOFT { TEXT } else { color };
    button(
        widget::row(Vec::new())
            .spacing(12)
            .align_y(Alignment::Center)
            .push(badge)
            .push(
                widget::column(Vec::new())
                    .spacing(2)
                    .width(Length::Fill)
                    .push(widget::text(title).size(13.5).color(title_color))
                    .push(widget::text(description).size(11).color(MUTED)),
            )
            .push(svg_icon(&adw_icon("go-next-symbolic"), 12.0, MUTED)),
    )
    .width(Length::Fill)
    .padding(Padding::from([10, 2]))
    .style(button_row())
    .on_press(message)
    .into()
}

fn button_row() -> impl Fn(&Theme, button::Status) -> button::Style {
    |_theme, status| button::Style {
        background: Some(Background::Color(match status {
            button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.045),
            button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.08),
            _ => Color::TRANSPARENT,
        })),
        text_color: TEXT,
        ..Default::default()
    }
}

fn button_pill_ghost() -> impl Fn(&Theme, button::Status) -> button::Style {
    |_theme, status| button::Style {
        background: Some(Background::Color(match status {
            button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.12),
            button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.18),
            _ => Color::from_rgba(1.0, 1.0, 1.0, 0.07),
        })),
        text_color: TEXT,
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

fn button_danger() -> impl Fn(&Theme, button::Status) -> button::Style {
    |_theme, status| {
        let base = Color::from_rgb(0.90, 0.30, 0.32);
        button::Style {
            background: Some(Background::Color(match status {
                button::Status::Hovered => Color::from_rgb(0.97, 0.36, 0.38),
                button::Status::Pressed => Color::from_rgb(0.78, 0.24, 0.26),
                _ => base,
            })),
            text_color: Color::WHITE,
            border: Border {
                radius: 0.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// A pill of mutually exclusive options; the chosen one is the white Amberol
/// primary pill.
fn segmented(options: Vec<(&'static str, Message, bool)>) -> Element<'static, Message> {
    let mut row = widget::row(Vec::new()).spacing(2);
    for (label, message, selected) in options {
        row = row.push(
            button(
                widget::text(label)
                    .size(11.5)
                    .font(Font {
                        weight: if selected {
                            iced::font::Weight::Semibold
                        } else {
                            iced::font::Weight::Normal
                        },
                        ..Font::DEFAULT
                    }),
            )
            .padding(Padding::from([5, 11]))
            .style(button_segment(selected))
            .on_press(message),
        );
    }
    container(row)
        .padding(3)
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.28))),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.07),
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn button_segment(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let (background, text_color) = if selected {
            (Color::from_rgb(0.95, 0.95, 0.96), Color::from_rgb(0.05, 0.05, 0.06))
        } else {
            (
                match status {
                    button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.08),
                    button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.13),
                    _ => Color::TRANSPARENT,
                },
                SOFT,
            )
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color,
            border: Border {
                radius: 0.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

/// Five layout tiles: the bottom strip with the playing card on the left,
/// in the middle or on the right, and a column on either side. Each tile is a
/// miniature of the window so the choice reads without words.
fn carousel_position_picker(
    value: settings::CarouselPosition,
    accent: Color,
) -> Element<'static, Message> {
    use settings::CarouselPosition as P;

    let tile = |position: P| -> Element<'static, Message> {
        let selected = value == position;
        let label_color = if selected { TEXT } else { MUTED };
        button(
            widget::column(Vec::new())
                .spacing(6)
                .align_x(Alignment::Center)
                .push(layout_miniature(position, selected))
                .push(widget::text(position.label()).size(10.5).color(label_color)),
        )
        .width(Length::Fill)
        .padding(Padding::from([7, 4]))
        .style(button_tile(selected, accent))
        .on_press(Message::CarouselPositionChanged(position))
        .into()
    };

    let caption = |text: &'static str| {
        widget::text(text)
            .size(10)
            .font(Font {
                weight: iced::font::Weight::Semibold,
                ..Font::DEFAULT
            })
            .color(MUTED)
    };

    let bottom = widget::column(Vec::new())
        .spacing(6)
        .width(Length::FillPortion(3))
        .push(caption("Лента снизу"))
        .push(
            widget::row(vec![tile(P::Left), tile(P::Center), tile(P::Right)]).spacing(6),
        );
    let side = widget::column(Vec::new())
        .spacing(6)
        .width(Length::FillPortion(2))
        .push(caption("Колонка сбоку"))
        .push(widget::row(vec![tile(P::SideLeft), tile(P::SideRight)]).spacing(6));

    container(
        widget::column(Vec::new())
            .spacing(12)
            .push(pref_titles("Положение очереди", value.description()))
            .push(widget::row(vec![bottom.into(), side.into()]).spacing(12)),
    )
    .width(Length::Fill)
    .padding(Padding::from([12, 2]))
    .into()
}

fn button_tile(selected: bool, accent: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let tint = Color::from_rgb(
            accent.r * 0.35 + GLASS_ACCENT.r * 0.65,
            accent.g * 0.35 + GLASS_ACCENT.g * 0.65,
            accent.b * 0.35 + GLASS_ACCENT.b * 0.65,
        );
        let background = if selected {
            tint.scale_alpha(0.12)
        } else {
            match status {
                button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.06),
                button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.10),
                _ => Color::from_rgba(1.0, 1.0, 1.0, 0.02),
            }
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: TEXT,
            border: Border {
                color: if selected {
                    tint.scale_alpha(0.75)
                } else {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.07)
                },
                width: if selected { 1.5 } else { 1.0 },
                radius: 0.0.into(),
            },
            ..Default::default()
        }
    }
}

fn mini_block(width: f32, height: f32, color: Color, radius: f32) -> Element<'static, Message> {
    container(space::vertical())
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            border: Border {
                radius: radius.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

fn layout_miniature(position: settings::CarouselPosition, selected: bool) -> Element<'static, Message> {
    use settings::CarouselPosition as P;
    let strong = if selected {
        Color::from_rgb(0.97, 0.97, 0.98)
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, 0.62)
    };
    let faint = Color::from_rgba(1.0, 1.0, 1.0, if selected { 0.30 } else { 0.18 });
    let cover = mini_block(11.0, 11.0, faint.scale_alpha(1.6), 2.5);
    let player = |width: Length| {
        container(
            widget::column(Vec::new())
                .spacing(3)
                .align_x(Alignment::Center)
                .push(cover)
                .push(mini_block(14.0, 2.0, faint, 1.0)),
        )
        .width(width)
        .height(Length::Fill)
        .center_x(width)
        .center_y(Length::Fill)
    };

    let inner: Element<'static, Message> = if position.is_side() {
        let mut column = widget::column(Vec::new()).spacing(2.5).align_x(Alignment::Start);
        for index in 0..5 {
            let active = index == 2;
            column = column.push(mini_block(
                if active { 12.0 } else { 9.0 },
                if active { 5.0 } else { 3.5 },
                if active { strong } else { faint },
                1.5,
            ));
        }
        let rail = container(column)
            .height(Length::Fill)
            .center_y(Length::Fill)
            .padding(Padding::from([0, 4]))
            .style(|_| container::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.05))),
                border: Border {
                    radius: 4.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
        if position == P::SideLeft {
            widget::row(vec![rail.into(), player(Length::Fill).into()])
                .spacing(2)
                .into()
        } else {
            widget::row(vec![player(Length::Fill).into(), rail.into()])
                .spacing(2)
                .into()
        }
    } else {
        let active_slot = match position {
            P::Left => 1,
            P::Right => 3,
            _ => 2,
        };
        let mut strip = widget::row(Vec::new()).spacing(3).align_y(Alignment::Center);
        for index in 0..5 {
            let active = index == active_slot;
            strip = strip.push(mini_block(
                if active { 8.0 } else { 5.0 },
                if active { 6.0 } else { 4.0 },
                if active { strong } else { faint },
                1.5,
            ));
        }
        widget::column(Vec::new())
            .push(player(Length::Fill))
            .push(
                container(strip)
                    .width(Length::Fill)
                    .center_x(Length::Fill)
                    .padding(Padding::from([3, 0])),
            )
            .into()
    };

    container(inner)
        .width(Length::Fixed(58.0))
        .height(Length::Fixed(40.0))
        .padding(3)
        .style(move |_| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.30))),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, if selected { 0.22 } else { 0.10 }),
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn copy_to_clipboard(text: &str) -> Result<(), String> {
    let candidates: &[(&str, &[&str])] = &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];

    let mut errors = Vec::new();
    for (name, args) in candidates {
        let Some(program) = glib::find_program_in_path(name) else {
            continue;
        };
        let mut child = Command::new(program)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("Не удалось запустить {name}: {error}"))?;

        let write_result = child
            .stdin
            .take()
            .ok_or_else(|| format!("Не удалось открыть stdin для {name}"))?
            .write_all(text.as_bytes());
        if let Err(error) = write_result {
            let _ = child.kill();
            let _ = child.wait();
            errors.push(format!("{name}: {error}"));
            continue;
        }

        let output = child
            .wait_with_output()
            .map_err(|error| format!("Ошибка буфера обмена ({name}): {error}"))?;
        if output.status.success() {
            return Ok(());
        }
        errors.push(format!(
            "{name}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    if errors.is_empty() {
        Err("не найден wl-copy, xclip или xsel".to_string())
    } else {
        Err(errors.join("; "))
    }
}

fn open_parent_folder(path: &Path) -> Result<(), String> {
    let folder = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let output = Command::new("xdg-open")
        .arg(folder)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| format!("Не удалось запустить файловый менеджер: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn button_ghost(color: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let background = match status {
            button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.09),
            button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.14),
            _ => Color::TRANSPARENT,
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: color,
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.08),
                width: 1.0,
                radius: 12.0.into(),
            },
            ..Default::default()
        }
    }
}

fn format_rate(value: f64) -> String {
    let mut text = format!("{value:.2}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    format!("{text}×")
}

#[derive(Default)]
struct VerticalSliderState {
    dragging: bool,
}

/// An open rounded outline for a side panel. It deliberately stops at the
/// album cover instead of drawing an inner border over the artwork.
struct PanelOutline {
    round_left: bool,
    inner_x: f32,
}

impl canvas::Program<Message> for PanelOutline {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: iced::Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let width = bounds.width;
        let height = bounds.height;
        let inset = SIDE_PANEL_BORDER / 2.0;
        let radius = (SIDE_PANEL_RADIUS - inset).max(0.0);
        let inner = self
            .inner_x
            .clamp(inset, (width - inset).max(inset));

        let path = canvas::Path::new(|builder| {
            builder.move_to(iced::Point::new(inner, inset));
            if self.round_left {
                builder.line_to(iced::Point::new(radius, inset));
                builder.quadratic_curve_to(
                    iced::Point::new(inset, inset),
                    iced::Point::new(inset, radius),
                );
                builder.line_to(iced::Point::new(inset, height - radius));
                builder.quadratic_curve_to(
                    iced::Point::new(inset, height - inset),
                    iced::Point::new(radius, height - inset),
                );
            } else {
                builder.line_to(iced::Point::new(width - radius, inset));
                builder.quadratic_curve_to(
                    iced::Point::new(width - inset, inset),
                    iced::Point::new(width - inset, radius),
                );
                builder.line_to(iced::Point::new(width - inset, height - radius));
                builder.quadratic_curve_to(
                    iced::Point::new(width - inset, height - inset),
                    iced::Point::new(width - radius, height - inset),
                );
            }
            builder.line_to(iced::Point::new(inner, height - inset));
        });

        frame.stroke(
            &path,
            canvas::Stroke::default()
                .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.30))
                .with_width(SIDE_PANEL_BORDER)
                .with_line_cap(canvas::LineCap::Butt),
        );

        vec![frame.into_geometry()]
    }
}

struct VerticalSlider<'a> {
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    step: f32,
    accent: Color,
    on_change: Box<dyn Fn(f32) -> Message + 'a>,
    on_release: Message,
}

impl VerticalSlider<'_> {
    fn value_at(&self, y: f32, top: f32, bottom: f32) -> f32 {
        let usable = (bottom - top).max(1.0);
        let progress = ((bottom - y) / usable).clamp(0.0, 1.0);
        let raw = *self.range.start()
            + (*self.range.end() - *self.range.start()) * progress;
        let step = self.step.max(0.0001);
        ((raw / step).round() * step)
            .clamp(*self.range.start(), *self.range.end())
    }
}

impl canvas::Program<Message> for VerticalSlider<'_> {
    type State = VerticalSliderState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &iced::Event,
        bounds: iced::Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let top = bounds.y + 12.0;
        let bottom = bounds.y + bounds.height - 12.0;

        match event {
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if cursor.is_over(bounds) =>
            {
                let point = cursor.position_over(bounds)?;
                state.dragging = true;
                let value = self.value_at(point.y, top, bottom);
                Some(canvas::Action::publish((self.on_change)(value)).and_capture())
            }
            iced::Event::Mouse(mouse::Event::CursorMoved { .. }) if state.dragging => {
                let point = cursor.position()?;
                let value = self.value_at(point.y, top, bottom);
                Some(canvas::Action::publish((self.on_change)(value)).and_capture())
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if state.dragging =>
            {
                state.dragging = false;
                Some(
                    canvas::Action::publish(self.on_release.clone())
                        .and_capture(),
                )
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: iced::Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let width = bounds.width;
        let height = bounds.height;
        let top = 12.0;
        let bottom = (height - 12.0).max(top + 1.0);
        let x = width / 2.0;
        let span = *self.range.end() - *self.range.start();
        let progress = if span.abs() < f32::EPSILON {
            0.0
        } else {
            ((self.value - *self.range.start()) / span).clamp(0.0, 1.0)
        };
        let handle_y = bottom - progress * (bottom - top);

        let rail = canvas::Path::rounded_rectangle(
            iced::Point::new(x - 2.5, top),
            iced::Size::new(5.0, bottom - top),
            2.5.into(),
        );
        frame.fill(&rail, Color::from_rgba(1.0, 1.0, 1.0, 0.13));

        let filled = canvas::Path::rounded_rectangle(
            iced::Point::new(x - 2.5, handle_y),
            iced::Size::new(5.0, (bottom - handle_y).max(5.0)),
            2.5.into(),
        );
        frame.fill(&filled, self.accent.scale_alpha(0.88));

        for tick in 0..=4 {
            let t = tick as f32 / 4.0;
            let y = bottom - t * (bottom - top);
            frame.fill_rectangle(
                iced::Point::new(x + 9.0, y - 0.5),
                iced::Size::new(5.0, 1.0),
                Color::from_rgba(1.0, 1.0, 1.0, 0.20),
            );
        }

        let center = iced::Point::new(x, handle_y);
        frame.fill(
            &canvas::Path::circle(center, 10.0),
            Color::from_rgba(0.0, 0.0, 0.0, 0.42),
        );
        frame.fill(
            &canvas::Path::circle(center, 8.0),
            Color::from_rgb(0.96, 0.97, 1.0),
        );
        frame.fill(
            &canvas::Path::circle(center, 3.0),
            self.accent.scale_alpha(0.92),
        );

        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: iced::Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.dragging {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(bounds) {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::Idle
        }
    }
}

fn vertical_slider<'a>(
    range: std::ops::RangeInclusive<f32>,
    value: f32,
    step: f32,
    accent: Color,
    on_change: impl Fn(f32) -> Message + 'a,
    on_release: Message,
) -> Element<'a, Message> {
    canvas::Canvas::new(VerticalSlider {
        value,
        range,
        step,
        accent,
        on_change: Box::new(on_change),
        on_release,
    })
    .width(Length::Fixed(46.0))
    .height(Length::Fill)
    .into()
}

const SIDE_PANEL_BORDER: f32 = 2.0;
const SIDE_PANEL_RADIUS: f32 = 22.0;

fn speed_side_panel_radius(round_left: bool, radius: f32) -> iced::border::Radius {
    if round_left {
        iced::border::Radius {
            top_left: radius,
            top_right: 0.0,
            bottom_right: 0.0,
            bottom_left: radius,
        }
    } else {
        iced::border::Radius {
            top_left: 0.0,
            top_right: radius,
            bottom_right: radius,
            bottom_left: 0.0,
        }
    }
}

/// The texture uses the inner edge of the border (`radius - width`), so it
/// reaches underneath the stroke instead of ending on the same antialiased
/// curve and leaving a dark hairline at the corners.
fn speed_side_panel_texture_radius(round_left: bool) -> iced::border::Radius {
    speed_side_panel_radius(round_left, SIDE_PANEL_RADIUS - SIDE_PANEL_BORDER)
}

fn toggler_style(accent: Color) -> impl Fn(&Theme, toggler::Status) -> toggler::Style {
    move |_theme, status| {
        let (on, hovered) = match status {
            toggler::Status::Active { is_toggled } => (is_toggled, false),
            toggler::Status::Hovered { is_toggled } => (is_toggled, true),
            toggler::Status::Disabled { is_toggled } => (is_toggled, false),
        };
        // Silver with a hint of the cover, like the active transport chips;
        // a raw cover accent turns muddy on dark artwork.
        let tint = Color::from_rgb(
            accent.r * 0.22 + GLASS_ACCENT.r * 0.78,
            accent.g * 0.22 + GLASS_ACCENT.g * 0.78,
            accent.b * 0.22 + GLASS_ACCENT.b * 0.78,
        );
        toggler::Style {
            background: Background::Color(if on {
                tint
            } else if hovered {
                Color::from_rgba(1.0, 1.0, 1.0, 0.16)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.11)
            }),
            background_border_width: 1.0,
            background_border_color: if on {
                Color::WHITE.scale_alpha(0.5)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.10)
            },
            foreground: Background::Color(if on {
                Color::from_rgb(0.07, 0.075, 0.09)
            } else {
                Color::from_rgba(0.92, 0.93, 0.96, 0.9)
            }),
            foreground_border_width: 0.0,
            foreground_border_color: Color::TRANSPARENT,
            text_color: Some(TEXT),
            border_radius: None,
            padding_ratio: 0.16,
        }
    }
}

fn button_primary_light() -> impl Fn(&Theme, button::Status) -> button::Style {
    |_theme, status| {
        let background = match status {
            button::Status::Hovered => Color::WHITE,
            button::Status::Pressed => Color::from_rgb(0.84, 0.84, 0.86),
            _ => Color::from_rgb(0.96, 0.96, 0.97),
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: Color::from_rgb(0.04, 0.04, 0.05),
            border: Border {
                color: Color::WHITE,
                width: 1.0,
                radius: 0.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba8(0, 0, 0, 0.42),
                offset: Vector::new(0.0, 10.0),
                blur_radius: 28.0,
            },
            ..Default::default()
        }
    }
}

fn button_secondary_pill() -> impl Fn(&Theme, button::Status) -> button::Style {
    |_theme, status| {
        let (background, border) = match status {
            button::Status::Hovered => (
                Color::from_rgba(1.0, 1.0, 1.0, 0.13),
                Color::from_rgba(1.0, 1.0, 1.0, 0.24),
            ),
            button::Status::Pressed => (
                Color::from_rgba(1.0, 1.0, 1.0, 0.18),
                Color::from_rgba(1.0, 1.0, 1.0, 0.28),
            ),
            _ => (
                Color::from_rgba(1.0, 1.0, 1.0, 0.06),
                Color::from_rgba(1.0, 1.0, 1.0, 0.14),
            ),
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.90),
            border: Border {
                color: border,
                width: 1.0,
                radius: 999.0.into(),
            },
            ..Default::default()
        }
    }
}

fn button_primary(accent: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let background = match status {
            button::Status::Hovered => accent.scale_alpha(0.92),
            button::Status::Pressed => accent.scale_alpha(0.75),
            _ => accent,
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: Color::from_rgb(0.06, 0.06, 0.08),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 14.0.into(),
            },
            shadow: Shadow {
                color: accent.scale_alpha(0.25),
                offset: iced::Vector::new(0.0, 3.0),
                blur_radius: 12.0,
            },
            ..Default::default()
        }
    }
}

fn container_glass(_accent: Color, tint: f32, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(
            0.05,
            0.055,
            0.075,
            0.55 + tint * 0.25,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.07),
            width: 1.0,
            radius: radius.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.47),
            offset: iced::Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        },
        text_color: Some(TEXT),
        ..Default::default()
    }
}

fn youtube_search_style(_accent: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.05))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

fn youtube_empty_icon_style(accent: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(accent.scale_alpha(0.06))),
        ..Default::default()
    }
}

fn youtube_result_style(_accent: Color, active: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(Color::from_rgba(
            1.0,
            1.0,
            1.0,
            if active { 0.035 } else { 0.0 },
        ))),
        ..Default::default()
    }
}

fn container_row_style(accent: Color, selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| {
        if selected {
            container::Style {
                background: Some(Background::Color(accent.scale_alpha(0.14))),
                border: Border {
                    color: accent.scale_alpha(0.35),
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..Default::default()
            }
        } else {
            container::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.025))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 10.0.into(),
                },
                ..Default::default()
            }
        }
    }
}


fn modal_panel(accent: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.055, 0.06, 0.08, 0.985))),
        border: Border {
            color: accent.scale_alpha(0.25),
            width: 1.0,
            radius: 22.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.78),
            offset: iced::Vector::new(0.0, 18.0),
            blur_radius: 50.0,
        },
        text_color: Some(TEXT),
        ..Default::default()
    }
}

fn overlay_backdrop() -> impl Fn(&Theme) -> container::Style {
    |_theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.62))),
        ..Default::default()
    }
}

fn slider_style(accent: Color) -> impl Fn(&Theme, slider::Status) -> slider::Style {
    move |_theme, _status| slider::Style {
        rail: slider::Rail {
            backgrounds: (
                Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.12)),
                Background::Color(accent),
            ),
            width: 4.0,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 2.0.into(),
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius: 6.5 },
            background: Background::Color(TEXT),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        },
    }
}

fn text_input_style(accent: Color) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_theme, status| text_input::Style {
        background: Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.06)),
        border: Border {
            color: if matches!(status, text_input::Status::Focused { .. }) {
                accent.scale_alpha(0.55)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.09)
            },
            width: 1.0,
            radius: 12.0.into(),
        },
        icon: MUTED,
        placeholder: MUTED,
        value: TEXT,
        selection: accent.scale_alpha(0.35),
    }
}

fn scrollable_lyrics_style() -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    |_theme, _status| {
        let rail = scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                background: Background::Color(Color::TRANSPARENT),
                border: Border::default(),
            },
        };
        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: rail,
            horizontal_rail: rail,
            gap: None,
            auto_scroll: scrollable::AutoScroll {
                background: Background::Color(Color::TRANSPARENT),
                border: Border::default(),
                shadow: Shadow::default(),
                icon: Color::TRANSPARENT,
            },
        }
    }
}

fn scrollable_style(accent: Color) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    move |_theme, _status| {
        let rail = scrollable::Rail {
            background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.035))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 4.0.into(),
            },
            scroller: scrollable::Scroller {
                background: Background::Color(accent.scale_alpha(0.5)),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 4.0.into(),
                },
            },
        };
        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: rail,
            horizontal_rail: rail,
            gap: None,
            auto_scroll: scrollable::AutoScroll {
                background: Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.5)),
                border: Border::default().rounded(4.0),
                shadow: Shadow::default(),
                icon: MUTED,
            },
        }
    }
}

#[allow(dead_code)]
fn muted(text: &'static str) -> Element<'static, Message> {
    widget::text(text).size(11).color(MUTED).into()
}

#[allow(dead_code)]
fn icon_button(label: &'static str, message: Message) -> Element<'static, Message> {
    button(widget::text(label).size(16))
        .padding([6, 10])
        .style(button_ghost(TEXT))
        .on_press(message)
        .into()
}

#[allow(dead_code)]
fn panel_title(title: &'static str, message: Message) -> Element<'static, Message> {
    widget::row(Vec::new())
        .spacing(10)
        .align_y(Alignment::Center)
        .push(widget::text(title).size(22).color(TEXT))
        .push(space::horizontal())
        .push(icon_button("×", message))
        .into()
}

#[allow(dead_code)]
fn placeholder_row() -> Element<'static, Message> {
    container(widget::text("…").size(12).color(MUTED))
        .padding(6)
        .into()
}

#[allow(dead_code)]
fn horizontal_padding() -> Padding {
    Padding::from([0, 12])
}

#[allow(dead_code)]
fn alignment() -> Alignment {
    Alignment::Center
}

#[allow(dead_code)]
fn horizontal_alignment() -> Horizontal {
    Horizontal::Center
}

#[allow(dead_code)]
fn vertical_alignment() -> Vertical {
    Vertical::Center
}

#[allow(dead_code)]
fn mouse() -> mouse::Interaction {
    mouse::Interaction::default()
}

#[cfg(test)]
mod tests {
    use super::{format_rate, lyrics_distance_alpha};

    #[test]
    fn rate_labels_are_compact() {
        assert_eq!(format_rate(1.0), "1×");
        assert_eq!(format_rate(1.1), "1.1×");
        assert_eq!(format_rate(0.5), "0.5×");
        assert_eq!(format_rate(1.05), "1.05×");
        assert_eq!(format_rate(2.0), "2×");
    }

    #[test]
    fn lyric_opacity_fades_continuously_with_distance() {
        assert_eq!(lyrics_distance_alpha(Some(0.0)), 1.0);
        assert!((lyrics_distance_alpha(Some(1.0)) - 0.66).abs() < 0.001);
        assert!((lyrics_distance_alpha(Some(0.5)) - 0.83).abs() < 0.001);
        assert!(lyrics_distance_alpha(Some(2.5)) < lyrics_distance_alpha(Some(1.5)));
        assert_eq!(lyrics_distance_alpha(None), 0.24);
    }
}

/// `/home/user/Music` → `~/Music`, for paths shown in the interface.
fn tilde_path(path: &std::path::Path) -> String {
    let home = glib::home_dir();
    match path.strip_prefix(&home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

fn ellipsize(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let cut: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}
