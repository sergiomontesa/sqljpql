#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::assets::IconNamed;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::global_state::GlobalState;
use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::input::{
    Copy, Cut, Editor, EditorState, GutterDecoration, GutterDecorationCollection, Input, InputEvent,
    InputState, Paste, Position, RangeDecoration, RangeDecorationCollection, RangeDecorationStyle,
    Redo, Search, SelectAll, Undo,
};
use gpui_kit::component::label::Label;
use gpui_kit::component::menu::{AppMenuBar, ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::{ActiveTheme as _, Theme, ThemeMode, ThemeRegistry};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    Icon, IconName, IndexPath, Selectable as _, Sizable as _, StyledExt as _, TitleBar,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use sqljpql_core::{Mapping, implicit_to_joins, jpql_to_sql, load_dir, sql_to_jpql};

/// Iconos adicionales del catálogo `AllAssets` usados en la app.
#[derive(Clone, Copy)]
enum AppIcon {
    ArrowLeftRight,
    Columns2,
    ListCollapse,
    ListExpand,
}

impl IconNamed for AppIcon {
    fn path(self) -> SharedString {
        match self {
            Self::ArrowLeftRight => "icons/arrow-left-right.svg".into(),
            Self::Columns2 => "icons/columns-2.svg".into(),
            Self::ListCollapse => "icons/list-chevrons-down-up.svg".into(),
            Self::ListExpand => "icons/list-chevrons-up-down.svg".into(),
        }
    }
}

/// Icono de la aplicación convertido desde `icono.jpeg` a PNG para GPUI.
const APP_ICON_BYTES: &[u8] = include_bytes!("../assets/icono.png");
const DEFAULT_WORKSPACE_FILE: &str = "sqljpql-workspace.json";

/// Formato persistente del workspace guardado en disco.
#[derive(Serialize, Deserialize)]
struct WorkspaceFile {
    name: String,
    folders: Vec<PathBuf>,
    mapping: Mapping,
    #[serde(default)]
    preferred_projects: BTreeMap<String, String>,
}

/// Preferencias visuales y de editor persistentes entre sesiones.
#[derive(Serialize, Deserialize, Clone)]
struct AppSettings {
    theme: String,
    layout: EditorLayout,
    line_numbers: bool,
    soft_wrap: bool,
    font_family: String,
    font_size_px: f32,
    sidebar_right: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: "VS Code Dark+".to_string(),
            layout: EditorLayout::Horizontal,
            line_numbers: true,
            soft_wrap: false,
            font_family: "Consolas".to_string(),
            font_size_px: 13.0,
            sidebar_right: false,
        }
    }
}

fn app_state_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

fn settings_file_path() -> Option<PathBuf> {
    app_state_dir().map(|d| d.join(".sqljpql-settings.json"))
}

fn load_settings() -> AppSettings {
    settings_file_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str::<AppSettings>(&raw).ok())
        .unwrap_or_default()
}

fn save_settings(settings: &AppSettings) {
    if let (Some(path), Ok(json)) = (settings_file_path(), serde_json::to_string_pretty(settings)) {
        let _ = std::fs::write(path, json);
    }
}

fn last_workspace_tracker() -> Option<PathBuf> {
    app_state_dir().map(|base| base.join(".sqljpql-last-workspace"))
}

fn recent_workspaces_file_path() -> Option<PathBuf> {
    app_state_dir().map(|base| base.join(".sqljpql-recent-workspaces.json"))
}

fn load_recent_workspaces() -> Vec<PathBuf> {
    recent_workspaces_file_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str::<Vec<PathBuf>>(&raw).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.is_file())
        .collect()
}

fn push_recent_workspace(path: &Path) {
    let Some(tracker) = recent_workspaces_file_path() else {
        return;
    };
    let mut recents = load_recent_workspaces();
    recents.retain(|p| p != path);
    recents.insert(0, path.to_path_buf());
    recents.truncate(8);
    if let Ok(json) = serde_json::to_string_pretty(&recents) {
        let _ = std::fs::write(tracker, json);
    }
}

/// Detecta el tipo Java de la clave primaria compuesta (`@EmbeddedId`) si existe en la clase.
fn detect_embedded_id_type(code: &str, entity_name: &str) -> Option<String> {
    let lines: Vec<&str> = code.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        if line.contains("@EmbeddedId") {
            for next in lines.iter().skip(i + 1).take(6) {
                let t = next.trim();
                if t.is_empty() || t.starts_with('@') || t.starts_with("//") {
                    continue;
                }
                let cleaned = t
                    .trim_start_matches("private ")
                    .trim_start_matches("protected ")
                    .trim_start_matches("public ");
                if let Some(ty) = cleaned.split_whitespace().next() {
                    let ty = ty.trim_end_matches(';');
                    if !ty.is_empty() && ty != entity_name {
                        return Some(ty.to_string());
                    }
                }
            }
        }
    }
    let fallback = format!("{entity_name}Id");
    if code.contains(&fallback) {
        return Some(fallback);
    }
    None
}

fn collect_java_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if !matches!(name, "target" | ".git" | "node_modules" | "build") {
                collect_java_files(&p, out);
            }
        } else if p.extension().and_then(|e| e.to_str()) == Some("java") {
            out.push(p);
        }
    }
}

fn remember_workspace_file(path: &Path) {
    if let Some(tracker) = last_workspace_tracker() {
        let _ = std::fs::write(tracker, path.to_string_lossy().as_bytes());
    }
}

fn load_remembered_workspace_path() -> Option<PathBuf> {
    if let Some(tracker) = last_workspace_tracker() {
        if let Ok(raw) = std::fs::read_to_string(tracker) {
            let p = PathBuf::from(raw.trim());
            if p.is_file() {
                return Some(p);
            }
        }
    }
    let local = PathBuf::from(DEFAULT_WORKSPACE_FILE);
    if local.is_file() {
        return Some(local);
    }
    None
}

/// Temas adicionales estilo VS Code registrados en `ThemeRegistry`.
const CUSTOM_THEMES_JSON: &str = r##"{
  "themes": [
    {
      "name": "VS Code Dark+",
      "mode": "dark",
      "colors": {
        "background": "#1e1e1e",
        "foreground": "#d4d4d4",
        "card.background": "#252526",
        "card.foreground": "#d4d4d4",
        "popover.background": "#252526",
        "popover.foreground": "#cccccc",
        "secondary.background": "#2d2d30",
        "secondary.foreground": "#cccccc",
        "muted.background": "#252526",
        "muted.foreground": "#858585",
        "accent.background": "#094771",
        "accent.foreground": "#ffffff",
        "sidebar.background": "#252526",
        "sidebar.foreground": "#cccccc",
        "sidebar.border": "#3c3c3c",
        "title_bar.background": "#323233",
        "title_bar.border": "#3c3c3c",
        "tab_bar.background": "#252526",
        "tab.background": "#2d2d2d",
        "tab.active_background": "#1e1e1e",
        "tab.foreground": "#969696",
        "tab.active_foreground": "#ffffff",
        "border": "#3c3c3c",
        "input.border": "#3c3c3c",
        "primary.background": "#0e639c",
        "primary.foreground": "#ffffff",
        "list.hover": "#2a2d2e",
        "list.active": "#094771",
        "selection.background": "#264f78"
      }
    },
    {
      "name": "One Dark",
      "mode": "dark",
      "colors": {
        "background": "#282c34",
        "foreground": "#abb2bf",
        "card.background": "#21252b",
        "card.foreground": "#abb2bf",
        "popover.background": "#21252b",
        "popover.foreground": "#abb2bf",
        "secondary.background": "#2c313c",
        "secondary.foreground": "#abb2bf",
        "muted.background": "#21252b",
        "muted.foreground": "#5c6370",
        "accent.background": "#3a3f4b",
        "accent.foreground": "#ffffff",
        "sidebar.background": "#21252b",
        "sidebar.foreground": "#9da5b4",
        "sidebar.border": "#181a1f",
        "title_bar.background": "#21252b",
        "title_bar.border": "#181a1f",
        "tab_bar.background": "#21252b",
        "tab.background": "#21252b",
        "tab.active_background": "#282c34",
        "tab.foreground": "#7f848e",
        "tab.active_foreground": "#d7dae0",
        "border": "#3b4048",
        "input.border": "#3b4048",
        "primary.background": "#528bff",
        "primary.foreground": "#ffffff",
        "list.hover": "#2c313a",
        "list.active": "#3a3f4b",
        "selection.background": "#3e4451"
      }
    },
    {
      "name": "Dracula",
      "mode": "dark",
      "colors": {
        "background": "#282a36",
        "foreground": "#f8f8f2",
        "card.background": "#21222c",
        "card.foreground": "#f8f8f2",
        "popover.background": "#21222c",
        "popover.foreground": "#f8f8f2",
        "secondary.background": "#343746",
        "secondary.foreground": "#f8f8f2",
        "muted.background": "#21222c",
        "muted.foreground": "#6272a4",
        "accent.background": "#44475a",
        "accent.foreground": "#f8f8f2",
        "sidebar.background": "#21222c",
        "sidebar.foreground": "#f8f8f2",
        "sidebar.border": "#191a21",
        "title_bar.background": "#191a21",
        "title_bar.border": "#44475a",
        "tab_bar.background": "#21222c",
        "tab.background": "#21222c",
        "tab.active_background": "#282a36",
        "tab.foreground": "#6272a4",
        "tab.active_foreground": "#f8f8f2",
        "border": "#44475a",
        "input.border": "#44475a",
        "primary.background": "#bd93f9",
        "primary.foreground": "#282a36",
        "list.hover": "#343746",
        "list.active": "#44475a",
        "selection.background": "#44475a"
      }
    },
    {
      "name": "Nord",
      "mode": "dark",
      "colors": {
        "background": "#2e3440",
        "foreground": "#eceff4",
        "card.background": "#272c36",
        "card.foreground": "#eceff4",
        "popover.background": "#272c36",
        "popover.foreground": "#eceff4",
        "secondary.background": "#3b4252",
        "secondary.foreground": "#eceff4",
        "muted.background": "#272c36",
        "muted.foreground": "#7b88a1",
        "accent.background": "#434c5e",
        "accent.foreground": "#eceff4",
        "sidebar.background": "#272c36",
        "sidebar.foreground": "#d8dee9",
        "sidebar.border": "#3b4252",
        "title_bar.background": "#242933",
        "title_bar.border": "#3b4252",
        "tab_bar.background": "#272c36",
        "tab.background": "#272c36",
        "tab.active_background": "#2e3440",
        "tab.foreground": "#81a1c1",
        "tab.active_foreground": "#eceff4",
        "border": "#3b4252",
        "input.border": "#3b4252",
        "primary.background": "#88c0d0",
        "primary.foreground": "#2e3440",
        "list.hover": "#3b4252",
        "list.active": "#434c5e",
        "selection.background": "#434c5e"
      }
    },
    {
      "name": "VS Code Light+",
      "mode": "light",
      "colors": {
        "background": "#ffffff",
        "foreground": "#1e1e1e",
        "card.background": "#f3f3f3",
        "card.foreground": "#1e1e1e",
        "popover.background": "#f3f3f3",
        "popover.foreground": "#1e1e1e",
        "secondary.background": "#e8e8e8",
        "secondary.foreground": "#1e1e1e",
        "muted.background": "#f3f3f3",
        "muted.foreground": "#6e6e6e",
        "accent.background": "#cce8ff",
        "accent.foreground": "#1e1e1e",
        "sidebar.background": "#f3f3f3",
        "sidebar.foreground": "#333333",
        "sidebar.border": "#d4d4d4",
        "title_bar.background": "#dddddd",
        "title_bar.border": "#d4d4d4",
        "tab_bar.background": "#ececec",
        "tab.background": "#ececec",
        "tab.active_background": "#ffffff",
        "tab.foreground": "#6e6e6e",
        "tab.active_foreground": "#1e1e1e",
        "border": "#d4d4d4",
        "input.border": "#cecece",
        "primary.background": "#007acc",
        "primary.foreground": "#ffffff",
        "list.hover": "#e8e8e8",
        "list.active": "#cce8ff",
        "selection.background": "#add6ff"
      }
    },
    {
      "name": "Solarized Light",
      "mode": "light",
      "colors": {
        "background": "#fdf6e3",
        "foreground": "#586e75",
        "card.background": "#eee8d5",
        "card.foreground": "#586e75",
        "popover.background": "#eee8d5",
        "popover.foreground": "#586e75",
        "secondary.background": "#e6dfcc",
        "secondary.foreground": "#586e75",
        "muted.background": "#eee8d5",
        "muted.foreground": "#93a1a1",
        "accent.background": "#d6ceb8",
        "accent.foreground": "#073642",
        "sidebar.background": "#eee8d5",
        "sidebar.foreground": "#586e75",
        "sidebar.border": "#d3cbb8",
        "title_bar.background": "#e4decb",
        "title_bar.border": "#d3cbb8",
        "tab_bar.background": "#eee8d5",
        "tab.background": "#e4decb",
        "tab.active_background": "#fdf6e3",
        "tab.foreground": "#657b83",
        "tab.active_foreground": "#073642",
        "border": "#d3cbb8",
        "input.border": "#d3cbb8",
        "primary.background": "#268bd2",
        "primary.foreground": "#ffffff",
        "list.hover": "#e6dfcc",
        "list.active": "#d6ceb8",
        "selection.background": "#eee8d5"
      }
    }
  ]
}"##;

const AVAILABLE_THEMES: &[&str] = &[
    "VS Code Dark+",
    "One Dark",
    "Dracula",
    "Nord",
    "VS Code Light+",
    "Solarized Light",
];

const AVAILABLE_FONTS: &[&str] = &[
    "Consolas",
    "Cascadia Code",
    "Cascadia Mono",
    "JetBrains Mono",
    "Fira Code",
    "Source Code Pro",
    "Courier New",
    "Monospace del sistema",
    "OpenMono",
];

actions!(
    sqljpql_app,
    [
        NewWorkspace,
        OpenWorkspace,
        AddFolderToWorkspace,
        ReloadWorkspace,
        CollapseAllEntities,
        OpenWorkspaceFile,
        OpenQueryFile,
        SaveWorkspace,
        SaveWorkspaceAs,
        OpenRecent0,
        OpenRecent1,
        OpenRecent2,
        OpenRecent3,
        OpenRecent4,
        OpenRecent5,
        OpenRecent6,
        OpenRecent7,
        NoRecentWorkspaces,
        ImportJsonMapping,
        ExportJsonMapping,
        ClearEditors,
        QuitApp,
        ConvertSqlToJpql,
        ConvertJpqlToSql,
        ConvertImplicitJoins,
        FormatInput,
        FormatOutput,
        SwapOutputToInput,
        CopyOutput,
        LayoutHorizontal,
        LayoutVertical,
        LayoutFocusInput,
        ToggleSidebar,
        ToggleBottomPanel,
        ToggleJavaPanel,
        ToggleSidebarSide,
        ToggleThemeMode,
        ThemeVsCodeDark,
        ThemeOneDark,
        ThemeDracula,
        ThemeNord,
        ThemeVsCodeLight,
        ThemeSolarizedLight,
        ToggleLineNumbers,
        ToggleSoftWrap,
        IncreaseFontSize,
        DecreaseFontSize,
        OpenSettingsTab,
        ShowWelcome,
        ShowAbout,
    ]
);

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum EditorLayout {
    Horizontal,
    Vertical,
    FocusInput,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BottomTab {
    Logs,
    JavaCode,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogLevel {
    Info,
    Warning,
    Error,
}

#[derive(Clone)]
struct LogEntry {
    level: LogLevel,
    message: String,
    line: Option<usize>,
}

impl LogEntry {
    fn info(message: impl Into<String>) -> Self {
        Self {
            level: LogLevel::Info,
            message: message.into(),
            line: None,
        }
    }

    fn warn(message: impl Into<String>, line: Option<usize>) -> Self {
        Self {
            level: LogLevel::Warning,
            message: message.into(),
            line,
        }
    }

    fn error(message: impl Into<String>, line: Option<usize>) -> Self {
        Self {
            level: LogLevel::Error,
            message: message.into(),
            line,
        }
    }
}

#[derive(Clone)]
struct QuerySpan {
    index: usize,
    start_byte: usize,
    end_byte: usize,
    start_line: usize,
    text: String,
    is_sql: bool,
}

/// Divide un texto SQL/JPQL en consultas separadas por `;`, respetando comillas y comentarios.
fn split_queries(src: &str) -> Vec<QuerySpan> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut seg_start = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    let mut raw_segments: Vec<(usize, usize)> = Vec::new();

    while i < len {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();

        if in_line_comment {
            if b == b'\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }
        if in_block_comment {
            if b == b'*' && next == Some(b'/') {
                in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if in_single {
            if b == b'\'' {
                if next == Some(b'\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'"' {
                if next == Some(b'"') {
                    i += 2;
                    continue;
                }
                in_double = false;
            }
            i += 1;
            continue;
        }

        if b == b'-' && next == Some(b'-') {
            in_line_comment = true;
            i += 2;
        } else if b == b'/' && next == Some(b'*') {
            in_block_comment = true;
            i += 2;
        } else if b == b'\'' {
            in_single = true;
            i += 1;
        } else if b == b'"' {
            in_double = true;
            i += 1;
        } else if b == b';' {
            raw_segments.push((seg_start, i));
            i += 1;
            seg_start = i;
        } else {
            i += 1;
        }
    }
    if seg_start < len {
        raw_segments.push((seg_start, len));
    }

    let mut result = Vec::new();
    for (raw_s, raw_e) in raw_segments {
        let slice = &src[raw_s..raw_e];
        let trimmed = slice.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lead_ws = slice.len() - slice.trim_start().len();
        let start_byte = raw_s + lead_ws;
        let end_byte = start_byte + trimmed.len();
        let start_line = src[..start_byte].bytes().filter(|&b| b == b'\n').count() + 1;
        let index = result.len() + 1;
        let is_sql = trimmed.to_lowercase().contains("select ")
        && (trimmed.to_lowercase().contains(" from ") || trimmed.to_lowercase().contains("from "))
        && !trimmed.to_lowercase().contains(" from entity ");

    result.push(QuerySpan {
        index,
        start_byte,
        end_byte,
        start_line,
        text: trimmed.to_string(),
        is_sql,
    });
    }
    result
}

struct SqlJpqlApp {
    app_icon: Arc<Image>,
    menu_bar: Entity<AppMenuBar>,
    search_input: Entity<InputState>,
    input_editor: Entity<EditorState>,
    output_editor: Entity<EditorState>,
    java_editor: Entity<EditorState>,
    _subscriptions: Vec<Subscription>,

    workspace_name: SharedString,
    workspace_folders: Vec<PathBuf>,
    workspace_file_path: Option<PathBuf>,
    mapping: Mapping,
    preferred_projects: BTreeMap<String, String>,
    collapsed_projects: BTreeMap<String, bool>,
    expanded_entities: BTreeSet<usize>,
    selected_entity_idx: Option<usize>,
    only_duplicates: bool,

    sidebar_visible: bool,
    sidebar_right: bool,
    bottom_panel_visible: bool,
    bottom_tab: BottomTab,
    java_center_mode: bool,
    logs_tab_open: bool,
    java_panel_title: SharedString,
    java_entity_source: Option<(String, String)>,
    java_id_source: Option<(String, String)>,
    showing_java_id: bool,
    editor_layout: EditorLayout,

    active_theme: String,
    font_family: String,
    line_numbers: bool,
    soft_wrap: bool,
    font_size_px: f32,

    logs: Vec<LogEntry>,
    detected_queries: Vec<QuerySpan>,
    failed_queries: BTreeMap<usize, String>,
    error_ranges: RangeDecorationCollection,
    error_gutter: GutterDecorationCollection,
    last_mode: String,
    loading_message: Option<String>,
    status_text: SharedString,
    settings_window: Option<AnyWindowHandle>,
}

struct SettingsWindow {
    main_app: WeakEntity<SqlJpqlApp>,
    main_window: AnyWindowHandle,
    theme_select: Entity<SelectState<Vec<SharedString>>>,
    font_select: Entity<SelectState<Vec<SharedString>>>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsWindow {
    fn new(
        main_app: WeakEntity<SqlJpqlApp>,
        main_window: AnyWindowHandle,
        active_theme: &str,
        font_family: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme_items: Vec<SharedString> =
            AVAILABLE_THEMES.iter().map(|s| (*s).into()).collect();
        let theme_idx = AVAILABLE_THEMES
            .iter()
            .position(|&t| t == active_theme)
            .unwrap_or(0);
        let theme_select = cx.new(|cx| {
            SelectState::new(theme_items, Some(IndexPath::default().row(theme_idx)), window, cx)
        });

        let font_items: Vec<SharedString> =
            AVAILABLE_FONTS.iter().map(|s| (*s).into()).collect();
        let font_idx = AVAILABLE_FONTS
            .iter()
            .position(|&f| f == font_family)
            .unwrap_or(0);
        let font_select = cx.new(|cx| {
            SelectState::new(font_items, Some(IndexPath::default().row(font_idx)), window, cx)
        });

        let sub_theme = cx.subscribe_in(
            &theme_select,
            window,
            |this, _, event: &SelectEvent<Vec<SharedString>>, _, cx| {
                if let SelectEvent::Confirm(Some(name)) = event {
                    let name = name.to_string();
                    let app = this.main_app.clone();
                    let _ = this.main_window.update(cx, |_, main_win, cx| {
                        let _ = app.update(cx, |app, cx| {
                            app.apply_named_theme(&name, main_win, cx);
                        });
                    });
                    cx.notify();
                }
            },
        );

        let sub_font = cx.subscribe_in(
            &font_select,
            window,
            |this, _, event: &SelectEvent<Vec<SharedString>>, _, cx| {
                if let SelectEvent::Confirm(Some(font)) = event {
                    let font = font.to_string();
                    let _ = this.main_app.update(cx, |app, cx| {
                        app.set_font_family(&font, cx);
                    });
                    cx.notify();
                }
            },
        );

        Self {
            main_app,
            main_window,
            theme_select,
            font_select,
            _subscriptions: vec![sub_theme, sub_font],
        }
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (sidebar_right, line_numbers, soft_wrap, font_size_px) = self
            .main_app
            .upgrade()
            .map(|e| {
                let a = e.read(cx);
                (a.sidebar_right, a.line_numbers, a.soft_wrap, a.font_size_px)
            })
            .unwrap_or((false, true, false, 13.0));

        let card = |title: &'static str, icon: IconName| {
            v_flex()
                .gap_2p5()
                .p_3()
                .rounded(px(6.))
                .bg(theme.sidebar)
                .border_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .pb_1()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(Icon::new(icon).xsmall().text_color(theme.primary))
                        .child(
                            Label::new(title)
                                .text_xs()
                                .font_semibold()
                                .text_color(theme.foreground),
                        ),
                )
        };

        let appearance_card = card("Apariencia", IconName::Palette)
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Label::new("Tema de color")
                            .text_xs()
                            .text_color(theme.muted_foreground),
                    )
                    .child(Select::new(&self.theme_select).small()),
            )
            .child(
                h_flex()
                    .pt_1()
                    .items_center()
                    .justify_between()
                    .child(
                        v_flex()
                            .child(Label::new("Explorador a la derecha").text_xs())
                            .child(
                                Label::new("Mueve el panel lateral")
                                    .text_xs()
                                    .text_color(theme.muted_foreground),
                            ),
                    )
                    .child(
                        Switch::new("sw-sidebar-right")
                            .checked(sidebar_right)
                            .on_click(cx.listener(|this, checked, _, cx| {
                                let right = *checked;
                                let _ = this.main_app.update(cx, |app, cx| {
                                    app.sidebar_right = right;
                                    app.persist_settings();
                                    cx.notify();
                                });
                                cx.notify();
                            })),
                    ),
            );

        let editor_card = card("Tipografía y Editor", IconName::ALargeSmall)
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Label::new("Fuente del editor")
                            .text_xs()
                            .text_color(theme.muted_foreground),
                    )
                    .child(Select::new(&self.font_select).small()),
            )
            .child(
                h_flex()
                    .pt_1()
                    .items_center()
                    .justify_between()
                    .child(Label::new("Tamaño de fuente").text_xs())
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(
                                Button::new("cfg-font-minus")
                                    .outline()
                                    .xsmall()
                                    .label("A-")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let _ = this.main_app.update(cx, |app, cx| {
                                            app.set_font_size(app.font_size_px - 1.0, cx);
                                        });
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Label::new(format!("{} px", font_size_px as i32))
                                    .text_xs()
                                    .font_medium(),
                            )
                            .child(
                                Button::new("cfg-font-plus")
                                    .outline()
                                    .xsmall()
                                    .label("A+")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let _ = this.main_app.update(cx, |app, cx| {
                                            app.set_font_size(app.font_size_px + 1.0, cx);
                                        });
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .pt_1()
                    .items_center()
                    .justify_between()
                    .child(Label::new("Números de línea").text_xs())
                    .child(
                        Switch::new("sw-line-numbers")
                            .checked(line_numbers)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let app = this.main_app.clone();
                                let _ = this.main_window.update(cx, |_, main_win, cx| {
                                    let _ = app.update(cx, |app, cx| {
                                        app.toggle_line_numbers(main_win, cx);
                                    });
                                });
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .pt_1()
                    .items_center()
                    .justify_between()
                    .child(Label::new("Ajuste de línea").text_xs())
                    .child(
                        Switch::new("sw-soft-wrap")
                            .checked(soft_wrap)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let app = this.main_app.clone();
                                let _ = this.main_window.update(cx, |_, main_win, cx| {
                                    let _ = app.update(cx, |app, cx| {
                                        app.toggle_soft_wrap(main_win, cx);
                                    });
                                });
                                cx.notify();
                            })),
                    ),
            );

        let win_handle = window.window_handle();
        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .w_full()
                    .h(px(34.))
                    .pl_3()
                    .bg(theme.title_bar)
                    .border_b_1()
                    .border_color(theme.title_bar_border)
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .flex_1()
                            .h_full()
                            .items_center()
                            .gap_2()
                            .window_control_area(WindowControlArea::Drag)
                            .child(Icon::new(IconName::Settings).xsmall())
                            .child(Label::new("Configuración").text_sm().font_semibold()),
                    )
                    .child(
                        div()
                            .id("cfg-win-close")
                            .w(px(40.))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .window_control_area(WindowControlArea::Close)
                            .hover(|s| s.bg(theme.danger).text_color(gpui::white()))
                            .on_click(|_, window, _| {
                                window.remove_window();
                            })
                            .child(Icon::new(IconName::WindowClose).xsmall()),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_y_scrollbar()
                    .p_4()
                    .child(v_flex().gap_3().child(appearance_card).child(editor_card)),
            )
            .child(
                h_flex()
                    .px_4()
                    .py_2()
                    .justify_end()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        Button::new("cfg-close")
                            .primary()
                            .small()
                            .label("Cerrar")
                            .on_click(move |_, window, _| {
                                let _ = win_handle;
                                window.remove_window();
                            }),
                    ),
            )
    }
}

/// Abrevia rutas estándar largas de paquetes Java al mostrar el nombre del proyecto en el explorador.
fn format_project_label(project: &str) -> String {
    let norm = project.replace('\\', "/");
    if norm.contains("src/main/java/unizar/gestion") {
        norm.replace("src/main/java/unizar/gestion", "...")
    } else {
        norm
    }
}

impl SqlJpqlApp {
    fn new(settings: AppSettings, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let app_icon = Arc::new(Image::from_bytes(ImageFormat::Png, APP_ICON_BYTES.to_vec()));
        let menu_bar = AppMenuBar::new(cx);

        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filtrar entidad, tabla o columna…"));

        let sub = cx.subscribe(&search_input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });

        let initial_sql = "SELECT p.id, c.nombre, p.total\nFROM pedidos p, clientes c\nWHERE p.cliente_id = c.id\n  AND p.total > :min\nORDER BY p.fecha DESC";

        let input_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .line_number(settings.line_numbers)
                .soft_wrap(settings.soft_wrap)
                .default_value(initial_sql)
        });

        let error_ranges = input_editor
            .update(cx, |ed, cx| ed.create_range_decorations_collection(Vec::new(), cx));
        let error_gutter = input_editor
            .update(cx, |ed, cx| ed.create_gutter_decorations_collection(Vec::new(), cx));

        let sub_input = cx.subscribe(&input_editor, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = this.input_editor.read(cx).value().to_string();
                this.detected_queries = split_queries(&text);
                this.failed_queries.clear();
                this.error_ranges.clear(cx);
                this.error_gutter.clear(cx);
                cx.notify();
            }
        });

        let output_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("sql")
                .line_number(settings.line_numbers)
                .soft_wrap(settings.soft_wrap)
                .default_value(
                    "-- Pulsa «SQL → JPQL» (Ctrl+Enter), «JPQL → SQL» o «Formatear»",
                )
        });

        let java_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("java")
                .line_number(settings.line_numbers)
                .soft_wrap(settings.soft_wrap)
                .default_value("// Selecciona una entidad en el explorador para ver su código Java.")
        });

        let mut app = Self {
            app_icon,
            menu_bar,
            search_input,
            input_editor,
            output_editor,
            java_editor,
            _subscriptions: vec![sub, sub_input],
            workspace_name: "Sin workspace".into(),
            workspace_folders: Vec::new(),
            workspace_file_path: None,
            mapping: Mapping::default(),
            preferred_projects: BTreeMap::new(),
            collapsed_projects: BTreeMap::new(),
            expanded_entities: BTreeSet::new(),
            selected_entity_idx: None,
            only_duplicates: false,
            sidebar_visible: true,
            sidebar_right: settings.sidebar_right,
            bottom_panel_visible: true,
            bottom_tab: BottomTab::Logs,
            java_center_mode: false,
            logs_tab_open: true,
            java_panel_title: "Java".into(),
            java_entity_source: None,
            java_id_source: None,
            showing_java_id: false,
            editor_layout: settings.layout,
            active_theme: settings.theme,
            font_family: settings.font_family,
            line_numbers: settings.line_numbers,
            soft_wrap: settings.soft_wrap,
            font_size_px: settings.font_size_px,
            logs: Vec::new(),
            detected_queries: split_queries(initial_sql),
            failed_queries: BTreeMap::new(),
            error_ranges,
            error_gutter,
            last_mode: "sql_to_jpql".to_string(),
            loading_message: None,
            status_text: "Listo".into(),
            settings_window: None,
        };

        if let Some(saved_ws) = load_remembered_workspace_path() {
            app.load_workspace_file(&saved_ws);
        } else {
            let demo_dir = PathBuf::from("core/tests/entities");
            if demo_dir.is_dir() {
                app.load_workspace_dir(&demo_dir);
            }
        }

        app
    }

    fn current_settings(&self) -> AppSettings {
        AppSettings {
            theme: self.active_theme.clone(),
            layout: self.editor_layout,
            line_numbers: self.line_numbers,
            soft_wrap: self.soft_wrap,
            font_family: self.font_family.clone(),
            font_size_px: self.font_size_px,
            sidebar_right: self.sidebar_right,
        }
    }

    fn persist_settings(&self) {
        save_settings(&self.current_settings());
    }

    fn apply_font_to_theme(font_family: &str, cx: &mut App) {
        let resolved: SharedString = if font_family == "Monospace del sistema" {
            ".SystemMonospaceFont".into()
        } else {
            font_family.to_string().into()
        };
        Theme::global_mut(cx).mono_font_family = resolved;
    }

    fn set_font_family(&mut self, font: &str, cx: &mut Context<Self>) {
        self.font_family = font.to_string();
        Self::apply_font_to_theme(font, cx);
        self.persist_settings();
        self.status_text = format!("Fuente: {font}").into();
        cx.notify();
    }

    fn apply_named_theme(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cfg) = ThemeRegistry::global(cx).themes().get(name).cloned() {
            let mode = cfg.mode;
            Theme::change(mode, Some(window), cx);
            Theme::global_mut(cx).apply_config(&cfg);
            Theme::global_mut(cx).highlight_theme = if mode.is_dark() {
                HighlightTheme::default_dark()
            } else {
                HighlightTheme::default_light()
            };
            Theme::global_mut(cx).mono_font_size = px(self.font_size_px);
            Self::apply_font_to_theme(&self.font_family, cx);
            self.active_theme = name.to_string();
            self.persist_settings();
            self.status_text = format!("Tema: {name}").into();
            cx.notify();
        }
    }

    fn open_settings_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(existing) = self.settings_window {
            let focused = existing
                .update(cx, |_, win, _| win.activate_window())
                .is_ok();
            if focused {
                return;
            }
            self.settings_window = None;
        }

        let main_app = cx.entity().downgrade();
        let main_window = window.window_handle();
        let active_theme = self.active_theme.clone();
        let font_family = self.font_family.clone();
        let this_weak = cx.entity().downgrade();

        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(440.), px(460.)),
                cx,
            ))),
            titlebar: Some(TitleBar::title_bar_options()),
            ..Default::default()
        };

        let task = gpui_kit::open_window(opts, cx, move |win, cx| {
            cx.new(|cx| SettingsWindow::new(main_app, main_window, &active_theme, &font_family, win, cx))
        });

        cx.spawn(async move |_, cx| {
            if let Ok((handle, _)) = task.await {
                let _ = this_weak.update(cx, |app, _| {
                    app.settings_window = Some(handle);
                });
            }
        })
        .detach();
    }

    fn set_layout(&mut self, layout: EditorLayout, cx: &mut Context<Self>) {
        self.editor_layout = layout;
        self.persist_settings();
        cx.notify();
    }

    fn set_font_size(&mut self, new_size: f32, cx: &mut Context<Self>) {
        let clamped = new_size.clamp(11.0, 22.0);
        self.font_size_px = clamped;
        Theme::global_mut(cx).mono_font_size = px(clamped);
        self.persist_settings();
        self.status_text = format!("Tamaño de fuente: {}px", clamped as i32).into();
        cx.notify();
    }

    fn toggle_line_numbers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.line_numbers = !self.line_numbers;
        let ln = self.line_numbers;
        self.input_editor.update(cx, |ed, cx| ed.set_line_number(ln, window, cx));
        self.output_editor.update(cx, |ed, cx| ed.set_line_number(ln, window, cx));
        self.java_editor.update(cx, |ed, cx| ed.set_line_number(ln, window, cx));
        self.persist_settings();
        self.status_text = if ln {
            "Números de línea activados"
        } else {
            "Números de línea ocultos"
        }
        .into();
        cx.notify();
    }

    fn toggle_soft_wrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.soft_wrap = !self.soft_wrap;
        let wrap = self.soft_wrap;
        self.input_editor.update(cx, |ed, cx| ed.set_soft_wrap(wrap, window, cx));
        self.output_editor.update(cx, |ed, cx| ed.set_soft_wrap(wrap, window, cx));
        self.java_editor.update(cx, |ed, cx| ed.set_soft_wrap(wrap, window, cx));
        self.persist_settings();
        self.status_text = if wrap {
            "Ajuste de línea activado"
        } else {
            "Ajuste de línea desactivado"
        }
        .into();
        cx.notify();
    }

    /// Crea un workspace limpio vacío.
    fn new_workspace(&mut self, cx: &mut Context<Self>) {
        self.logs.clear();
        self.collapsed_projects.clear();
        self.expanded_entities.clear();
        self.selected_entity_idx = None;
        self.workspace_folders.clear();
        self.workspace_file_path = None;
        self.preferred_projects.clear();
        self.mapping = Mapping::default();
        self.workspace_name = "Nuevo workspace".into();
        self.status_text = "Nuevo workspace creado".into();
        cx.notify();
    }

    /// Abre uno de los workspaces recientes por índice.
    fn open_recent_workspace(&mut self, index: usize, cx: &mut Context<Self>) {
        let recents = load_recent_workspaces();
        if let Some(path) = recents.get(index).cloned() {
            self.load_workspace_file(&path);
            self.reload_app_menus(cx);
            cx.notify();
        }
    }

    fn reload_app_menus(&self, cx: &mut Context<Self>) {
        setup_app_menus(cx);
        self.menu_bar.update(cx, |bar, cx| bar.reload(cx));
    }

    /// Reemplaza el workspace actual cargando una carpeta `.java`.
    fn load_workspace_dir(&mut self, dir: &Path) {
        self.logs.clear();
        self.collapsed_projects.clear();
        self.expanded_entities.clear();
        self.selected_entity_idx = None;
        self.workspace_folders.clear();
        self.mapping = Mapping::default();
        self.apply_loaded_folder(dir, load_dir(dir));
    }

    /// Relee todas las carpetas asociadas al workspace desde los `.java` originales en segundo plano.
    fn reload_workspace_folders(&mut self, cx: &mut Context<Self>) {
        if self.workspace_folders.is_empty() {
            self.logs.push(LogEntry::warn(
                "No hay carpetas asociadas al workspace para actualizar.",
                None,
            ));
            self.status_text = "Sin carpetas para actualizar".into();
            return;
        }

        let folders = self.workspace_folders.clone();
        self.loading_message = Some(format!(
            "Leyendo entidades .java de {} carpeta(s)… Puede tardar un tiempo.",
            folders.len()
        ));
        self.status_text = "Leyendo entidades .java…".into();
        cx.notify();

        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let results = bg
                .spawn(async move {
                    folders
                        .into_iter()
                        .map(|dir| {
                            let res = load_dir(&dir);
                            (dir, res)
                        })
                        .collect::<Vec<_>>()
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.logs.clear();
                app.mapping = Mapping::default();
                app.expanded_entities.clear();
                app.selected_entity_idx = None;
                app.workspace_folders.clear();

                for (dir, res) in results {
                    app.apply_loaded_folder(&dir, res);
                }

                app.loading_message = None;
                let total = app.mapping.entities.len();
                app.status_text = format!("Entidades actualizadas: {total}").into();
                cx.notify();
            });
        })
        .detach();
    }

    /// Quita un proyecto (carpeta) y sus entidades del workspace actual.
    fn remove_project(&mut self, project: &str, cx: &mut Context<Self>) {
        let before = self.mapping.entities.len();
        self.mapping.entities.retain(|e| {
            let folder = e
                .folder
                .as_deref()
                .filter(|f| !f.is_empty())
                .unwrap_or("proyecto-raiz");
            folder != project
        });
        self.workspace_folders.retain(|dir| {
            let label = dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("proyecto-raiz");
            label != project
        });
        self.collapsed_projects.remove(project);
        self.expanded_entities.clear();
        self.selected_entity_idx = None;
        let removed = before.saturating_sub(self.mapping.entities.len());
        self.logs.push(LogEntry::info(format!(
            "Proyecto «{project}» quitado del workspace ({removed} entidades)."
        )));
        self.status_text = format!("Proyecto quitado ({} entidades)", self.mapping.entities.len()).into();
        cx.notify();
    }

    /// Intercambia el contenido de los editores de entrada y resultado.
    fn swap_editors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input_text = self.input_editor.read(cx).value().to_string();
        let output_text = self.output_editor.read(cx).value().to_string();
        self.input_editor.update(cx, |ed, cx| {
            ed.set_value(output_text, window, cx);
        });
        self.output_editor.update(cx, |ed, cx| {
            ed.set_value(input_text, window, cx);
        });
        self.status_text = "Origen y resultado intercambiados".into();
        cx.notify();
    }

    /// Formatea in-place el editor de entrada (`is_output = false`) o el de resultado (`is_output = true`).
    fn format_editor(&mut self, is_output: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = if is_output {
            self.output_editor.read(cx).value().to_string()
        } else {
            self.input_editor.read(cx).value().to_string()
        };

        let queries = split_queries(&text);
        if !is_output {
            self.detected_queries = queries.clone();
            self.failed_queries.clear();
        }
        let mut failed_idx_line: Option<(usize, usize)> = None;
        let formatted_res: Result<String, sqljpql_core::ConvError> = if queries.len() <= 1 {
            let res = sqljpql_core::format(&text);
            if res.is_err() && !is_output {
                failed_idx_line = Some((
                    queries.first().map(|q| q.index).unwrap_or(1),
                    queries.first().map(|q| q.start_line).unwrap_or(1),
                ));
            }
            res
        } else {
            let mut parts = Vec::with_capacity(queries.len());
            let mut err_opt = None;
            for q in &queries {
                match sqljpql_core::format(&q.text) {
                    Ok(f) => parts.push(f),
                    Err(e) => {
                        if !is_output {
                            failed_idx_line = Some((q.index, q.start_line));
                        }
                        err_opt = Some(e);
                        break;
                    }
                }
            }
            match err_opt {
                Some(e) => Err(e),
                None => Ok(format!("{};", parts.join(";\n\n"))),
            }
        };

        match formatted_res {
            Ok(formatted) => {
                if is_output {
                    self.output_editor.update(cx, |ed, cx| {
                        ed.set_value(formatted, window, cx);
                    });
                    self.status_text = "Resultado formateado".into();
                } else {
                    self.input_editor.update(cx, |ed, cx| {
                        ed.set_value(formatted, window, cx);
                    });
                    self.sync_error_decorations(cx);
                    self.status_text = "Entrada formateada".into();
                }
            }
            Err(err) => {
                self.logs.clear();
                let msg = err.to_string();
                let err_line = if let Some((idx, line)) = failed_idx_line {
                    self.failed_queries.insert(idx, msg.clone());
                    self.sync_error_decorations(cx);
                    Some(line)
                } else {
                    None
                };
                self.logs.push(LogEntry::error(msg, err_line));
                self.open_logs_panel();
                self.status_text = "Error al formatear".into();
            }
        }
        cx.notify();
    }

    /// Nombres de entidades que aparecen en más de un proyecto del workspace.
    fn duplicate_entity_names(&self) -> BTreeSet<String> {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for e in &self.mapping.entities {
            *counts.entry(e.name.as_str()).or_insert(0) += 1;
        }
        counts
            .into_iter()
            .filter(|(_, c)| *c > 1)
            .map(|(n, _)| n.to_string())
            .collect()
    }

    /// Añade avisos si hay entidades con el mismo nombre en distintos proyectos.
    fn warn_duplicate_entities(&mut self) {
        let dups = self.duplicate_entity_names();
        for name in dups {
            let preferred = self.preferred_projects.get(&name).cloned();
            let msg = match preferred {
                Some(proj) => format!(
                    "Entidad duplicada «{name}»: se usará el proyecto por defecto «{proj}»."
                ),
                None => format!(
                    "Entidad duplicada «{name}» en varios proyectos: pulsa ★ en el explorador para elegir el proyecto por defecto."
                ),
            };
            self.logs.push(LogEntry::warn(msg, None));
        }
    }

    /// Construye el `Mapping` efectivo resolviendo duplicados según `preferred_projects`.
    fn effective_mapping(&self) -> Mapping {
        let mut chosen = Vec::new();
        let mut seen_names = BTreeSet::new();

        for entity in &self.mapping.entities {
            if let Some(pref) = self.preferred_projects.get(&entity.name) {
                let folder = entity
                    .folder
                    .as_deref()
                    .filter(|f| !f.is_empty())
                    .unwrap_or("proyecto-raiz");
                if folder == pref && seen_names.insert(entity.name.clone()) {
                    chosen.push(entity.clone());
                }
            }
        }
        for entity in &self.mapping.entities {
            if seen_names.insert(entity.name.clone()) {
                chosen.push(entity.clone());
            }
        }
        Mapping { entities: chosen }
    }

    /// Busca el fichero `.java` de la entidad (y su clase `@EmbeddedId` si existe) para mostrarlo abajo.
    fn open_entity_java(&mut self, entity_idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entity) = self.mapping.entities.get(entity_idx).cloned() else {
            return;
        };

        let mut candidates: Vec<PathBuf> = Vec::new();
        for root in &self.workspace_folders {
            collect_java_files(root, &mut candidates);
        }

        let target_file = candidates
            .iter()
            .find(|p| {
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|stem| stem.eq_ignore_ascii_case(&entity.name))
            })
            .or_else(|| {
                candidates.iter().find(|p| {
                    std::fs::read_to_string(p).is_ok_and(|src| {
                        src.contains(&format!("class {}", entity.name))
                            || (!entity.table.is_empty() && src.contains(&entity.table))
                    })
                })
            })
            .cloned();

        self.java_entity_source = None;
        self.java_id_source = None;
        self.showing_java_id = false;
        self.bottom_panel_visible = true;
        self.bottom_tab = BottomTab::JavaCode;

        match target_file {
            Some(path) => match std::fs::read_to_string(&path) {
                Ok(code) => {
                    let filename = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Entity.java")
                        .to_string();

                    if let Some(id_class) = detect_embedded_id_type(&code, &entity.name) {
                        if let Some(id_path) = candidates.iter().find(|p| {
                            p.file_stem()
                                .and_then(|s| s.to_str())
                                .is_some_and(|stem| stem.eq_ignore_ascii_case(&id_class))
                        }) {
                            if let Ok(id_code) = std::fs::read_to_string(id_path) {
                                let id_fname = id_path
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("Id.java")
                                    .to_string();
                                self.java_id_source = Some((id_fname, id_code));
                            }
                        }
                    }

                    self.java_entity_source = Some((filename.clone(), code.clone()));
                    self.java_panel_title = format!("{filename} ({})", entity.name).into();
                    self.java_editor.update(cx, |ed, cx| {
                        ed.set_value(code, window, cx);
                    });
                    self.status_text = format!("Mostrando {filename}").into();
                }
                Err(err) => {
                    self.logs.push(LogEntry::error(
                        format!("No se pudo leer {}: {err}", path.display()),
                        None,
                    ));
                }
            },
            None => {
                self.java_panel_title = format!("{}.java", entity.name).into();
                self.java_editor.update(cx, |ed, cx| {
                    ed.set_value(
                        format!(
                            "// No se encontró el fichero .java para la entidad «{}» en las carpetas del workspace.",
                            entity.name
                        ),
                        window,
                        cx,
                    );
                });
            }
        }
        cx.notify();
    }

    fn switch_java_source(&mut self, show_id: bool, window: &mut Window, cx: &mut Context<Self>) {
        let target = if show_id {
            self.java_id_source.clone()
        } else {
            self.java_entity_source.clone()
        };
        if let Some((fname, code)) = target {
            if self.java_center_mode {
                // If Java center mode is active, show in center instead of bottom
                self.java_panel_title = fname.clone().into();
                self.java_editor.update(cx, |ed, cx| {
                    ed.set_value(code, window, cx);
                });
                self.status_text = format!("Mostrando {fname}").into();
            } else {
                self.bottom_panel_visible = true;
                self.bottom_tab = BottomTab::JavaCode;
                self.showing_java_id = show_id;
                self.java_panel_title = fname.clone().into();
                self.java_editor.update(cx, |ed, cx| {
                    ed.set_value(code, window, cx);
                });
                self.status_text = format!("Mostrando {fname}").into();
            }
            cx.notify();
        }
    }

    fn open_logs_panel(&mut self) {
        self.logs_tab_open = true;
        self.bottom_tab = BottomTab::Logs;
        self.bottom_panel_visible = true;
    }

    fn close_logs_tab(&mut self, cx: &mut Context<Self>) {
        self.logs_tab_open = false;
        if self.java_center_mode {
            // If Java center mode is active, just hide the logs tab
            // Java code is shown in the center
        } else if self.bottom_tab == BottomTab::Logs {
            if self.java_entity_source.is_some() || self.java_id_source.is_some() {
                self.bottom_tab = BottomTab::JavaCode;
            } else {
                self.bottom_panel_visible = false;
            }
        }
        cx.notify();
    }

    fn close_java_entity_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.java_entity_source = None;
        if self.java_center_mode {
            // If Java center mode is active, just clear the source
            // Java code stays in the center
        } else if let Some((id_fname, id_code)) = self.java_id_source.clone() {
            self.showing_java_id = true;
            self.java_panel_title = id_fname.into();
            self.java_editor.update(cx, |ed, cx| {
                ed.set_value(id_code, window, cx);
            });
        } else if self.logs_tab_open {
            self.bottom_tab = BottomTab::Logs;
        } else {
            self.bottom_panel_visible = false;
        }
        cx.notify();
    }

    fn close_java_id_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.java_id_source = None;
        if let Some((ent_fname, ent_code)) = self.java_entity_source.clone() {
            self.showing_java_id = false;
            self.java_panel_title = ent_fname.into();
            self.java_editor.update(cx, |ed, cx| {
                ed.set_value(ent_code, window, cx);
            });
        } else if self.logs_tab_open {
            self.bottom_tab = BottomTab::Logs;
        } else {
            self.bottom_panel_visible = false;
        }
        cx.notify();
    }

    fn show_welcome_dialog(&self, window: &mut Window, cx: &mut App) {
        let icon = self.app_icon.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            let theme = cx.theme();
            dialog
                .title("Bienvenido a sqljpql Studio")
                .width(px(540.))
                .child(
                    v_flex()
                        .gap_3()
                        .child(
                            h_flex()
                                .gap_3()
                                .items_center()
                                .child(
                                    img(icon.clone())
                                        .w(px(40.))
                                        .h(px(40.))
                                        .object_fit(ObjectFit::Contain)
                                        .rounded(px(6.)),
                                )
                                .child(
                                    v_flex()
                                        .gap_0p5()
                                        .child(
                                            Label::new("Conversor SQL ↔ JPQL para Jakarta EE 10")
                                                .text_sm()
                                                .font_semibold(),
                                        )
                                        .child(
                                            Label::new("Traduce consultas SQL (incluido (+) de Oracle) a JPQL y viceversa usando tus entidades JPA.")
                                                .text_xs()
                                                .text_color(theme.muted_foreground),
                                        ),
                                ),
                        )
                        .child(
                            v_flex()
                                .gap_1()
                                .p_3()
                                .rounded(px(6.))
                                .bg(theme.sidebar)
                                .border_1()
                                .border_color(theme.border)
                                .child(Label::new("Flujo recomendado:").text_xs().font_semibold())
                                .child(Label::new("1. Añade carpetas de proyectos Java desde «File → Añadir carpeta al Workspace...».").text_xs())
                                .child(Label::new("2. Guarda el workspace con nombre en el explorador para reutilizarlo.").text_xs())
                                .child(Label::new("3. Usa Ctrl+Enter (SQL → JPQL) o Ctrl+Shift+Enter (JPQL → SQL).").text_xs())
                                .child(Label::new("4. Haz clic en una entidad para ver su .java (y @EmbeddedId) en el panel inferior.").text_xs()),
                        ),
                )
        });
    }

    fn show_about_dialog(&self, window: &mut Window, cx: &mut App) {
        let icon = self.app_icon.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            let theme = cx.theme();
            dialog
                .title("Acerca de sqljpql Studio")
                .width(px(440.))
                .child(
                    v_flex()
                        .gap_3()
                        .child(
                            h_flex()
                                .gap_3()
                                .items_center()
                                .child(
                                    img(icon.clone())
                                        .w(px(48.))
                                        .h(px(48.))
                                        .object_fit(ObjectFit::Contain)
                                        .rounded(px(8.)),
                                )
                                .child(
                                    v_flex()
                                        .gap_0p5()
                                        .child(Label::new("sqljpql Studio").text_base().font_bold())
                                        .child(
                                            Label::new("Versión 0.1.0 · Rust + GPUI Kit")
                                                .text_xs()
                                                .text_color(theme.muted_foreground),
                                        ),
                                ),
                        )
                        .child(
                            Label::new("Herramienta de escritorio para conversión SQL ↔ JPQL, transformación de joins implícitos / Oracle (+) y formateo de consultas con soporte para entidades JPA/Hibernate.")
                                .text_xs()
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            Label::new("Motor: sqljpql-core (sqlparser + tree-sitter-java + tree-sitter-sql)")
                                .text_xs()
                                .text_color(theme.muted_foreground),
                        ),
                )
        });
    }

    /// Abre un fichero `.sql` / `.jpql` / `.txt` y lo carga en el editor de origen.
    fn open_query_file_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let window_handle = window.window_handle();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Abrir fichero de consulta SQL / JPQL".into()),
        });

        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(file) = paths.into_iter().next() {
                    let content = std::fs::read_to_string(&file);
                    let _ = window_handle.update(cx, |_, window, cx| {
                        let _ = this.update(cx, |app, cx| {
                            match content {
                                Ok(sql) => {
                                    app.input_editor.update(cx, |ed, cx| {
                                        ed.set_value(sql, window, cx);
                                    });
                                    let name = file
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("consulta");
                                    app.status_text = format!("Cargado: {name}").into();
                                }
                                Err(err) => {
                                    app.logs.push(LogEntry::error(
                                        format!("Error leyendo {}: {err}", file.display()),
                                        None,
                                    ));
                                    app.open_logs_panel();
                                }
                            }
                            cx.notify();
                        });
                    });
                }
            }
        })
        .detach();
    }

    fn apply_loaded_folder(
        &mut self,
        dir: &Path,
        res: Result<(Mapping, Vec<String>), sqljpql_core::ConvError>,
    ) {
        let folder_label = dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("proyecto")
            .to_string();

        match res {
            Ok((mut incoming, warnings)) => {
                if !self.workspace_folders.iter().any(|p| p == dir) {
                    self.workspace_folders.push(dir.to_path_buf());
                }

                let added_count = incoming.entities.len();
                for mut entity in incoming.entities.drain(..) {
                    if entity.folder.as_deref().unwrap_or("").is_empty() {
                        entity.folder = Some(folder_label.clone());
                    }
                    if let Some(pos) = self
                        .mapping
                        .entities
                        .iter()
                        .position(|e| e.name == entity.name && e.folder == entity.folder)
                    {
                        self.mapping.entities[pos] = entity;
                    } else {
                        self.mapping.entities.push(entity);
                    }
                }

                self.workspace_name = if self.workspace_folders.len() > 1 {
                    format!("Workspace ({} carpetas)", self.workspace_folders.len()).into()
                } else {
                    folder_label.into()
                };

                if warnings.is_empty() {
                    self.logs.push(LogEntry::info(format!(
                        "Carpeta cargada ({}): {added_count} entidades.",
                        dir.display()
                    )));
                } else {
                    for w in warnings {
                        self.logs.push(LogEntry::warn(w, None));
                    }
                }
                let total = self.mapping.entities.len();
                self.status_text = format!("Workspace: {total} entidades").into();
                self.warn_duplicate_entities();
            }
            Err(err) => {
                self.logs.push(LogEntry::error(err.to_string(), None));
                self.status_text = "Error al cargar carpeta".into();
            }
        }
    }

    /// Carga un fichero `.json` de workspace guardado previamente.
    fn load_workspace_file(&mut self, path: &Path) {
        self.logs.clear();
        self.collapsed_projects.clear();
        self.expanded_entities.clear();
        self.selected_entity_idx = None;

        match std::fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str::<WorkspaceFile>(&raw) {
                Ok(ws) => {
                    let count = ws.mapping.entities.len();
                    self.workspace_name = ws.name.into();
                    self.workspace_folders = ws.folders;
                    self.mapping = ws.mapping;
                    self.preferred_projects = ws.preferred_projects;
                    self.workspace_file_path = Some(path.to_path_buf());
                    remember_workspace_file(path);
                    push_recent_workspace(path);
                    self.logs.push(LogEntry::info(format!(
                        "Workspace cargado desde {} ({count} entidades).",
                        path.display()
                    )));
                    self.warn_duplicate_entities();
                    self.status_text = format!("Workspace: {count} entidades").into();
                }
                Err(err) => {
                    self.logs.push(LogEntry::error(
                        format!("Fichero de workspace inválido: {err}"),
                        None,
                    ));
                }
            },
            Err(err) => {
                self.logs.push(LogEntry::error(
                    format!("No se pudo leer {}: {err}", path.display()),
                    None,
                ));
            }
        }
    }

    fn save_workspace_to_path(&mut self, path: &Path) {
        let ws = WorkspaceFile {
            name: self.workspace_name.to_string(),
            folders: self.workspace_folders.clone(),
            mapping: self.mapping.clone(),
            preferred_projects: self.preferred_projects.clone(),
        };

        match serde_json::to_string_pretty(&ws) {
            Ok(json) => match std::fs::write(path, json) {
                Ok(()) => {
                    self.workspace_file_path = Some(path.to_path_buf());
                    remember_workspace_file(path);
                    push_recent_workspace(path);
                    self.logs.push(LogEntry::info(format!(
                        "Workspace guardado en {}.",
                        path.display()
                    )));
                    self.status_text = format!(
                        "Guardado: {}",
                        path.file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("workspace.json")
                    )
                    .into();
                }
                Err(err) => {
                    self.logs.push(LogEntry::error(
                        format!("Error al guardar {}: {err}", path.display()),
                        None,
                    ));
                }
            },
            Err(err) => {
                self.logs.push(LogEntry::error(
                    format!("Error serializando workspace: {err}"),
                    None,
                ));
            }
        }
    }

    fn save_workspace_default(&mut self, cx: &mut Context<Self>) {
        let target = self
            .workspace_file_path
            .clone()
            .unwrap_or_else(|| PathBuf::from(DEFAULT_WORKSPACE_FILE));
        self.save_workspace_to_path(&target);
        cx.notify();
    }

    fn save_workspace_as_dialog(&mut self, cx: &mut Context<Self>) {
        let base_dir = self
            .workspace_file_path
            .as_deref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let receiver = cx.prompt_for_new_path(&base_dir, Some(DEFAULT_WORKSPACE_FILE));

        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = receiver.await {
                let _ = this.update(cx, |app, cx| {
                    app.save_workspace_to_path(&path);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn open_workspace_file_dialog(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Abrir fichero de workspace (.json)".into()),
        });

        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(file) = paths.into_iter().next() {
                    let _ = this.update(cx, |app, cx| {
                        app.load_workspace_file(&file);
                        app.reload_app_menus(cx);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn import_json_dialog(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Importar mapeo JSON".into()),
        });

        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(file) = paths.into_iter().next() {
                    let _ = this.update(cx, |app, cx| {
                        match std::fs::read_to_string(&file)
                            .map_err(|e| e.to_string())
                            .and_then(|s| Mapping::from_json(&s).map_err(|e| e.to_string()))
                        {
                            Ok(mapping) => {
                                let count = mapping.entities.len();
                                app.mapping = mapping;
                                app.workspace_folders.clear();
                                app.workspace_name = file
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("mapping.json")
                                    .to_string()
                                    .into();
                                app.logs.clear();
                                app.logs.push(LogEntry::info(format!(
                                    "Mapeo JSON importado ({count} entidades)."
                                )));
                                app.status_text = format!("JSON: {count} entidades").into();
                            }
                            Err(err) => {
                                app.logs.push(LogEntry::error(
                                    format!("Error importando JSON: {err}"),
                                    None,
                                ));
                            }
                        }
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn export_json_dialog(&mut self, cx: &mut Context<Self>) {
        let base_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let receiver = cx.prompt_for_new_path(&base_dir, Some("mapping.json"));

        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = receiver.await {
                let _ = this.update(cx, |app, cx| {
                    match app.mapping.to_json() {
                        Ok(json_str) => match std::fs::write(&path, json_str) {
                            Ok(()) => {
                                app.logs.push(LogEntry::info(format!(
                                    "Mapeo exportado a {}.",
                                    path.display()
                                )));
                                app.status_text = "Mapeo JSON exportado".into();
                            }
                            Err(err) => {
                                app.logs.push(LogEntry::error(
                                    format!("Error escribiendo JSON: {err}"),
                                    None,
                                ));
                            }
                        },
                        Err(err) => {
                            app.logs.push(LogEntry::error(
                                format!("Error serializando JSON: {err}"),
                                None,
                            ));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn open_folder_dialog(&mut self, append: bool, cx: &mut Context<Self>) {
        let prompt = if append {
            "Añadir carpeta con entidades Java al workspace"
        } else {
            "Seleccionar carpeta de workspace con entidades Java"
        };
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(prompt.into()),
        });

        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(dir) = paths.into_iter().next() {
                    let bg = cx.background_executor().clone();
                    let _ = this.update(cx, |app, cx| {
                        app.loading_message = Some(format!(
                            "Leyendo entidades .java de «{}»… Puede tardar un tiempo.",
                            dir.file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("carpeta")
                        ));
                        app.status_text = "Leyendo entidades .java…".into();
                        cx.notify();
                    });

                    let dir_bg = dir.clone();
                    let res = bg.spawn(async move { load_dir(&dir_bg) }).await;

                    let _ = this.update(cx, |app, cx| {
                        if !append {
                            app.logs.clear();
                            app.collapsed_projects.clear();
                            app.expanded_entities.clear();
                            app.selected_entity_idx = None;
                            app.workspace_folders.clear();
                            app.mapping = Mapping::default();
                        }
                        app.apply_loaded_folder(&dir, res);
                        app.loading_message = None;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    /// Agrupa las entidades del mapeo por proyecto (`entity.folder`), aplicando el filtro de búsqueda
    /// y, opcionalmente, mostrando solo entidades con nombre duplicado en el workspace.
    fn grouped_entities(&self, filter: &str, only_duplicates: bool) -> BTreeMap<String, Vec<usize>> {
        let q = filter.trim().to_ascii_lowercase();
        let duplicates = if only_duplicates {
            self.duplicate_entity_names()
        } else {
            BTreeSet::new()
        };
        let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (idx, entity) in self.mapping.entities.iter().enumerate() {
            if only_duplicates && !duplicates.contains(&entity.name) {
                continue;
            }
            if !q.is_empty() {
                let matches_entity = entity.name.to_ascii_lowercase().contains(&q)
                    || entity.table.to_ascii_lowercase().contains(&q)
                    || entity.columns.iter().any(|(col, attr)| {
                        col.to_ascii_lowercase().contains(&q)
                            || attr.to_ascii_lowercase().contains(&q)
                    });
                if !matches_entity {
                    continue;
                }
            }
            let project = entity
                .folder
                .clone()
                .filter(|f| !f.is_empty())
                .unwrap_or_else(|| "proyecto-raiz".to_string());
            groups.entry(project).or_default().push(idx);
        }
        groups
    }

    fn convert_one(
        mode: &str,
        query: &str,
        mapping: &Mapping,
    ) -> Result<sqljpql_core::Output, sqljpql_core::ConvError> {
        match mode {
            "sql_to_jpql" => sql_to_jpql(query, mapping),
            "jpql_to_sql" => jpql_to_sql(query, mapping),
            "implicit_to_joins" => implicit_to_joins(query, Some(mapping)),
            "format" => sqljpql_core::format(query).map(|text| sqljpql_core::Output {
                text,
                warnings: Vec::new(),
            }),
            _ => Err(sqljpql_core::ConvError::Unsupported("modo desconocido".into())),
        }
    }

    /// Sincroniza el resaltado inline y en el margen izquierdo de las consultas con error.
    fn sync_error_decorations(&self, cx: &mut App) {
        if self.failed_queries.is_empty() {
            self.error_ranges.clear(cx);
            self.error_gutter.clear(cx);
            return;
        }

        let fill_color = gpui::hsla(0.0, 0.78, 0.55, 0.18);
        let gutter_color = gpui::hsla(0.0, 0.80, 0.55, 0.90);
        let mut range_decos = Vec::new();
        let mut gutter_decos = Vec::new();

        for q in &self.detected_queries {
            if self.failed_queries.contains_key(&q.index) && q.end_byte > q.start_byte {
                let range = q.start_byte..q.end_byte;
                range_decos.push(
                    RangeDecoration::new(range.clone())
                        .with_style(RangeDecorationStyle::Fill)
                        .with_color(fill_color),
                );
                gutter_decos.push(GutterDecoration::new(range).with_color(gutter_color));
            }
        }

        self.error_ranges.set(range_decos, cx);
        self.error_gutter.set(gutter_decos, cx);
    }

    /// Mueve el cursor del editor de entrada a la línea indicada (1-based) y le da el foco.
    fn jump_to_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let row = line.saturating_sub(1) as u32;
        self.input_editor.update(cx, |ed, cx| {
            ed.set_cursor_position(Position::new(row, 0), window, cx);
            ed.focus(window, cx);
        });
        self.status_text = format!("Saltado a la línea {line}").into();
        cx.notify();
    }

    fn run_conversion(&mut self, mode: &str, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.input_editor.read(cx).value().to_string();
        self.logs.clear();
        self.failed_queries.clear();
        self.last_mode = mode.to_string();
        let active_mapping = self.effective_mapping();
        let queries = split_queries(&source);
        self.detected_queries = queries.clone();

        let mode_label = match mode {
            "sql_to_jpql" => "SQL → JPQL",
            "jpql_to_sql" => "JPQL → SQL",
            "implicit_to_joins" => "Comas → JOIN",
            "format" => "Formatear",
            _ => return,
        };

        if queries.len() <= 1 {
            let q_text = queries.first().map(|q| q.text.as_str()).unwrap_or(&source);
            let q_idx = queries.first().map(|q| q.index).unwrap_or(1);
            let q_line = queries.first().map(|q| q.start_line).unwrap_or(1);
            match Self::convert_one(mode, q_text, &active_mapping) {
                Ok(out) => {
                    self.output_editor.update(cx, |ed, cx| {
                        ed.set_value(out.text, window, cx);
                    });
                    if self.editor_layout == EditorLayout::FocusInput {
                        self.set_layout(EditorLayout::Horizontal, cx);
                    }
                    if out.warnings.is_empty() {
                        self.logs.push(LogEntry::info(format!(
                            "{mode_label}: completado sin avisos."
                        )));
                    } else {
                        for w in out.warnings {
                            self.logs.push(LogEntry::warn(w, Some(q_line)));
                        }
                        self.open_logs_panel();
                    }
                }
                Err(err) => {
                    let msg = err.to_string();
                    self.failed_queries.insert(q_idx, msg.clone());
                    self.logs.push(LogEntry::error(
                        format!("Línea {q_line}: {msg}"),
                        Some(q_line),
                    ));
                    self.open_logs_panel();
                }
            }
            self.sync_error_decorations(cx);
            cx.notify();
            return;
        }

        let mut outputs = Vec::with_capacity(queries.len());
        let mut error_count = 0usize;
        let mut warn_count = 0usize;

        for q in &queries {
            match Self::convert_one(mode, &q.text, &active_mapping) {
                Ok(out) => {
                    outputs.push(out.text);
                    for w in out.warnings {
                        warn_count += 1;
                        self.logs.push(LogEntry::warn(
                            format!("#{} (L{}): {w}", q.index, q.start_line),
                            Some(q.start_line),
                        ));
                    }
                }
                Err(err) => {
                    error_count += 1;
                    let msg = err.to_string();
                    self.failed_queries.insert(q.index, msg.clone());
                    self.logs.push(LogEntry::error(
                        format!("Consulta #{} (Línea {}): {msg}", q.index, q.start_line),
                        Some(q.start_line),
                    ));
                    outputs.push(format!(
                        "-- [ERROR Consulta #{} (Línea {})]: {msg}",
                        q.index, q.start_line
                    ));
                }
            }
        }

        let combined = format!("{};", outputs.join(";\n\n"));
        self.output_editor.update(cx, |ed, cx| {
            ed.set_value(combined, window, cx);
        });
        if self.editor_layout == EditorLayout::FocusInput {
            self.set_layout(EditorLayout::Horizontal, cx);
        }

        if error_count == 0 && warn_count == 0 {
            self.logs.push(LogEntry::info(format!(
                "{mode_label}: {} consultas convertidas sin avisos.",
                queries.len()
            )));
        } else {
            self.open_logs_panel();
        }
        self.sync_error_decorations(cx);
        cx.notify();
    }

    fn convert_single_query(&mut self, query_idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(q) = self.detected_queries.get(query_idx).cloned() else {
            return;
        };
        let mode = self.last_mode.clone();
        let active_mapping = self.effective_mapping();
        self.logs.clear();
        self.failed_queries.remove(&q.index);

        match Self::convert_one(&mode, &q.text, &active_mapping) {
            Ok(out) => {
                self.output_editor.update(cx, |ed, cx| {
                    ed.set_value(out.text, window, cx);
                });
                if self.editor_layout == EditorLayout::FocusInput {
                    self.set_layout(EditorLayout::Horizontal, cx);
                }
                if out.warnings.is_empty() {
                    self.logs.push(LogEntry::info(format!(
                        "Consulta #{} (L{}) convertida sin avisos.",
                        q.index, q.start_line
                    )));
                } else {
                    for w in out.warnings {
                        self.logs.push(LogEntry::warn(
                            format!("#{} (L{}): {w}", q.index, q.start_line),
                            Some(q.start_line),
                        ));
                    }
                    self.open_logs_panel();
                }
            }
            Err(err) => {
                let msg = err.to_string();
                self.failed_queries.insert(q.index, msg.clone());
                self.logs.push(LogEntry::error(
                    format!("Consulta #{} (Línea {}): {msg}", q.index, q.start_line),
                    Some(q.start_line),
                ));
                self.open_logs_panel();
            }
        }
        self.sync_error_decorations(cx);
        cx.notify();
    }

    fn convert_query_at_cursor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cursor = self.input_editor.read(cx).cursor();
        let source = self.input_editor.read(cx).value().to_string();
        self.detected_queries = split_queries(&source);
        let idx = self
            .detected_queries
            .iter()
            .position(|q| cursor >= q.start_byte && cursor <= q.end_byte + 1)
            .unwrap_or(0);
        self.convert_single_query(idx, window, cx);
    }

    fn load_sample_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input_editor.update(cx, |ed, cx| {
            ed.set_value(query.to_string(), window, cx);
        });
        cx.notify();
    }

    fn generate_entity_select(
        &mut self,
        entity_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_entity_idx = Some(entity_idx);
        if let Some(entity) = self.mapping.entities.get(entity_idx) {
            let alias = entity
                .name
                .chars()
                .next()
                .map(|c| c.to_ascii_lowercase().to_string())
                .unwrap_or_else(|| "e".to_string());
            let cols: Vec<String> = entity
                .columns
                .keys()
                .take(6)
                .map(|c| format!("{alias}.{c}"))
                .collect();
            let projection = if cols.is_empty() {
                format!("{alias}.*")
            } else {
                cols.join(", ")
            };
            let entity_name = entity.name.clone();
            let sql = format!("SELECT {projection}\nFROM {} {alias}", entity.table);
            self.load_sample_query(&sql, window, cx);
            self.status_text = format!("SELECT generado para {entity_name}").into();
        }
    }

    fn generate_entity_jpql(
        &mut self,
        entity_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_entity_idx = Some(entity_idx);
        if let Some(entity) = self.mapping.entities.get(entity_idx) {
            let alias = entity
                .name
                .chars()
                .next()
                .map(|c| c.to_ascii_lowercase().to_string())
                .unwrap_or_else(|| "e".to_string());
            let attrs: Vec<String> = entity
                .columns
                .values()
                .take(6)
                .map(|a| format!("{alias}.{a}"))
                .collect();
            let projection = if attrs.is_empty() {
                alias.clone()
            } else {
                attrs.join(", ")
            };
            let entity_name = entity.name.clone();
            let jpql = format!("SELECT {projection}\nFROM {entity_name} {alias}");
            self.load_sample_query(&jpql, window, cx);
            self.status_text = format!("JPQL generado para {entity_name}").into();
        }
    }

    fn render_title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let is_maximized = window.is_maximized();

        h_flex()
            .id("custom-title-bar")
            .w_full()
            .h(px(34.))
            .pl_3()
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.title_bar_border)
            .items_center()
            .justify_between()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .child(
                        img(self.app_icon.clone())
                            .w(px(18.))
                            .h(px(18.))
                            .flex_shrink_0()
                            .object_fit(ObjectFit::Contain)
                            .rounded(px(3.)),
                    )
                    .child(div().h(px(28.)).flex().items_center().child(self.menu_bar.clone())),
            )
            .child(
                h_flex()
                    .id("title-drag-area")
                    .flex_1()
                    .h_full()
                    .min_w(px(40.))
                    .px_3()
                    .items_center()
                    .justify_center()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |ev, window, _| {
                        if ev.click_count == 2 {
                            window.zoom_window();
                        }
                    })
                    .child(
                        Label::new(format!("sqljpql Studio — {}", self.workspace_name))
                            .text_xs()
                            .font_medium()
                            .text_color(theme.muted_foreground),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .pr_1()
                    .flex_shrink_0()
                    .child(
                        Button::new("tb-lay-h")
                            .ghost()
                            .xsmall()
                            .icon(IconName::LayoutDashboard)
                            .selected(self.editor_layout == EditorLayout::Horizontal)
                            .tooltip("Layout: Lado a lado (Horizontal)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_layout(EditorLayout::Horizontal, cx);
                            })),
                    )
                    .child(
                        Button::new("tb-lay-v")
                            .ghost()
                            .xsmall()
                            .icon(IconName::GalleryVerticalEnd)
                            .selected(self.editor_layout == EditorLayout::Vertical)
                            .tooltip("Layout: Apilado (Vertical)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_layout(EditorLayout::Vertical, cx);
                            })),
                    )
                    .child(
                        Button::new("tb-lay-f")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Maximize)
                            .selected(self.editor_layout == EditorLayout::FocusInput)
                            .tooltip("Layout: Enfoque (Solo entrada)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_layout(EditorLayout::FocusInput, cx);
                            })),
                    )
                    .child(div().w(px(1.)).h(px(16.)).mx_0p5().bg(theme.border))
                    .child(
                        Button::new("tb-sidebar")
                            .ghost()
                            .xsmall()
                            .icon(IconName::PanelLeft)
                            .selected(self.sidebar_visible)
                            .tooltip("Mostrar/ocultar explorador (Ctrl+B)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sidebar_visible = !this.sidebar_visible;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("tb-bottom")
                            .ghost()
                            .xsmall()
                            .icon(IconName::PanelBottom)
                            .selected(self.bottom_panel_visible)
                            .tooltip("Mostrar/ocultar panel inferior (Ctrl+J)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.bottom_panel_visible = !this.bottom_panel_visible;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("tb-settings")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Settings)
                            .tooltip("Configuración")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings_window(window, cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .h_full()
                    .items_center()
                    .flex_shrink_0()
                    .child(
                        div()
                            .id("win-min")
                            .w(px(38.))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .window_control_area(WindowControlArea::Min)
                            .hover(|s| s.bg(theme.list_hover))
                            .on_click(|_, window, _| {
                                window.minimize_window();
                            })
                            .child(Icon::new(IconName::WindowMinimize).xsmall()),
                    )
                    .child(
                        div()
                            .id("win-max")
                            .w(px(38.))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .window_control_area(WindowControlArea::Max)
                            .hover(|s| s.bg(theme.list_hover))
                            .on_click(|_, window, _| {
                                window.zoom_window();
                            })
                            .child(
                                Icon::new(if is_maximized {
                                    IconName::WindowRestore
                                } else {
                                    IconName::WindowMaximize
                                })
                                .xsmall(),
                            ),
                    )
                    .child(
                        div()
                            .id("win-close")
                            .w(px(40.))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .window_control_area(WindowControlArea::Close)
                            .hover(|s| s.bg(theme.danger).text_color(gpui::white()))
                            .on_click(|_, window, _| {
                                window.remove_window();
                            })
                            .child(Icon::new(IconName::WindowClose).xsmall()),
                    ),
            )
    }

    /// Barra superior de acciones de conversión.
    fn render_top_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .h(px(34.))
            .w_full()
            .px_3()
            .items_center()
            .justify_center()
            .bg(theme.tab_bar)
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        Button::new("btn-sql-jpql")
                            .primary()
                            .xsmall()
                            .label("SQL → JPQL")
                            .tooltip("Convertir SQL a JPQL (Ctrl+Enter)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.run_conversion("sql_to_jpql", window, cx);
                            })),
                    )
                    .child(
                        Button::new("btn-jpql-sql")
                            .outline()
                            .xsmall()
                            .label("JPQL → SQL")
                            .tooltip("Convertir JPQL a SQL (Ctrl+Shift+Enter)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.run_conversion("jpql_to_sql", window, cx);
                            })),
                    )
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1()
                    .when(self.detected_queries.len() == 1, |bar| {
                        let is_sql = self.detected_queries[0].is_sql;
                        let badge_text = if is_sql {
                            "SQL"
                        } else {
                            "JPQL"
                        };
                        bar.child(
                            Button::new("detected-query-badge")
                                .ghost()
                                .xsmall()
                                .label(badge_text)
                                .tooltip(format!("Query {} detectada", badge_text))
                        )
                    })
            )
    }

    fn render_activity_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let is_dark = theme.mode.is_dark();

        let mut bar = v_flex()
            .w(px(46.))
            .h_full()
            .flex_shrink_0()
            .bg(theme.sidebar)
            .justify_between()
            .py_2()
            .items_center();

        bar = if self.sidebar_right {
            bar.border_l_1().border_color(theme.border)
        } else {
            bar.border_r_1().border_color(theme.border)
        };

        bar.child(
            v_flex()
                .gap_2()
                .items_center()
                .child(
                    Button::new("act-explorer")
                        .ghost()
                        .icon(IconName::FolderOpen)
                        .tooltip("Explorador de Workspace (Ctrl+B)")
                        .selected(self.sidebar_visible)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sidebar_visible = !this.sidebar_visible;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("act-settings")
                        .ghost()
                        .icon(IconName::Settings)
                        .tooltip("Abrir ventana de Configuración")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_settings_window(window, cx);
                        })),
                ),
        )
        .child(
            v_flex()
                .gap_2()
                .items_center()
                .child(
                    Button::new("act-terminal")
                        .ghost()
                        .icon(IconName::SquareTerminal)
                        .tooltip("Panel inferior (Ctrl+J)")
                        .selected(self.bottom_panel_visible)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bottom_panel_visible = !this.bottom_panel_visible;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("act-theme")
                        .ghost()
                        .icon(if is_dark { IconName::Sun } else { IconName::Moon })
                        .tooltip("Alternar tema Oscuro / Claro")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let target = if cx.theme().mode.is_dark() {
                                "VS Code Light+"
                            } else {
                                "VS Code Dark+"
                            };
                            this.apply_named_theme(target, window, cx);
                        })),
                ),
        )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let filter = self.search_input.read(cx).value().to_string();
        let groups = self.grouped_entities(&filter, self.only_duplicates);

        let mut container = v_flex().size_full().bg(theme.sidebar);
        container = if self.sidebar_right {
            container.border_l_1().border_color(theme.border)
        } else {
            container.border_r_1().border_color(theme.border)
        };

        container
            .child(
                h_flex()
                    .h(px(34.))
                    .px_3()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        Label::new("EXPLORADOR")
                            .text_xs()
                            .font_semibold()
                            .text_color(theme.muted_foreground),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                Button::new("sb-add-folder")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Plus)
                                    .tooltip("Añadir carpeta al Workspace…")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_folder_dialog(true, cx);
                                    })),
                            )
                            .child(
                                Button::new("sb-reload-ws")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::RefreshCw)
                                    .tooltip("Refrescar entidades")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.reload_workspace_folders(cx);
                                    })),
                            )
                            .child(
                                Button::new("sb-expand-all")
                                    .ghost()
                                    .xsmall()
                                    .icon(AppIcon::ListExpand)
                                    .tooltip("Expandir todo")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.collapsed_projects.clear();
                                        for idx in 0..this.mapping.entities.len() {
                                            this.expanded_entities.insert(idx);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("sb-collapse-all")
                                    .ghost()
                                    .xsmall()
                                    .icon(AppIcon::ListCollapse)
                                    .tooltip("Colapsar todo")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.expanded_entities.clear();
                                        for proj in this.grouped_entities("", false).into_keys() {
                                            this.collapsed_projects.insert(proj, true);
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .when_some(self.loading_message.as_ref(), |el, msg| {
                el.child(
                    h_flex()
                        .px_3()
                        .py_2()
                        .gap_2()
                        .items_center()
                        .bg(theme.list_active)
                        .border_b_1()
                        .border_color(theme.border)
                        .child(Spinner::new().small())
                        .child(Label::new(msg.clone()).text_xs().font_medium()),
                )
            })
            .child(
                h_flex()
                    .px_2()
                    .py_1p5()
                    .gap_1()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.search_input)
                                .small()
                                .cleanable(true)
                                .prefix(Icon::new(IconName::Search).xsmall()),
                        ),
                    )
                    .child({
                        let active = self.only_duplicates;
                        let btn = Button::new("sb-filter-dups")
                            .xsmall()
                            .icon(IconName::Star)
                            .tooltip(if active {
                                "Mostrando solo entidades duplicadas (clic para ver todas)"
                            } else {
                                "Filtrar solo entidades duplicadas para elegir proyecto por defecto"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.only_duplicates = !this.only_duplicates;
                                cx.notify();
                            }));
                        if active {
                            btn.warning()
                        } else {
                            btn.ghost()
                        }
                    })
                    .child({
                        let active = self.java_center_mode;
                        let java_btn = Button::new("sb-java-center")
                            .xsmall()
                            .icon(IconName::FileText)
                            .tooltip(if active {
                                "Modo Java activo (mostrando en centro)"
                            } else {
                                "Mostrar código Java en el panel central"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.java_center_mode = !this.java_center_mode;
                                cx.notify();
                            }));
                        if active {
                            java_btn.primary()
                        } else {
                            java_btn.ghost()
                        }
                    }),
            )
            .child(div().flex_1().overflow_y_scrollbar().p_2().map(|el| {
                        let mut tree = v_flex().gap_1().child(
                            h_flex()
                                .px_1()
                                .py_1()
                                .gap_1p5()
                                .items_center()
                                .justify_between()
                                .child(
                                    h_flex()
                                        .gap_1p5()
                                        .items_center()
                                        .child(Icon::new(IconName::HardDrive).xsmall())
                                        .child(
                                            Label::new(self.workspace_name.clone())
                                                .text_xs()
                                                .font_semibold(),
                                        ),
                                )
                                .when(self.workspace_file_path.is_some(), |row| {
                                    row.child(
                                        Label::new("")
                                            .text_xs()
                                            .text_color(theme.muted_foreground),
                                    )
                                }),
                        );

                        if groups.is_empty() {
                            tree = tree.child(
                                div().px_2().py_2().child(
                                    Label::new(if self.only_duplicates && filter.trim().is_empty() {
                                        "No hay entidades duplicadas en el workspace."
                                    } else if filter.trim().is_empty() {
                                        "No hay entidades cargadas.\nUsa «+» para añadir carpetas con proyectos Java."
                                    } else {
                                        "Sin coincidencias para el filtro actual."
                                    })
                                    .text_xs()
                                    .text_color(theme.muted_foreground),
                                ),
                            );
                        } else {
                            let text_filtering = !filter.trim().is_empty();
                            let filtering = text_filtering || self.only_duplicates;
                            let duplicates = self.duplicate_entity_names();
                            let folder_palette = [
                                rgb(0x4fc3f7), // azul
                                rgb(0x4db6ac), // verde agua
                                rgb(0xffb74d), // ámbar
                                rgb(0xe57373), // coral
                                rgb(0xba68c8), // violeta
                                rgb(0x81c784), // verde
                            ];
                            for (proj_i, (project, entity_indices)) in groups.into_iter().enumerate() {
                                let folder_color = folder_palette[proj_i % folder_palette.len()];
                                let collapsed = !filtering
                                    && *self.collapsed_projects.get(&project).unwrap_or(&false);
                                let proj_key = project.clone();
                                let count = entity_indices.len();

                                tree = tree.child({
                                    let proj_ctx = project.clone();
                                    let proj_tooltip = format!("{project} ({count})");
                                    let app_entity = cx.entity().clone();
                                    h_flex()
                                        .id(SharedString::from(format!("proj-{project}")))
                                        .w_full()
                                        .px_1p5()
                                        .py_1()
                                        .gap_1()
                                        .items_center()
                                        .rounded(px(4.))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme.list_hover))
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(proj_tooltip.clone()).build(window, cx)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let cur = *this
                                                .collapsed_projects
                                                .get(&proj_key)
                                                .unwrap_or(&false);
                                            this.collapsed_projects.insert(proj_key.clone(), !cur);
                                            cx.notify();
                                        }))
                                        .child(
                                            Icon::new(if collapsed {
                                                IconName::ChevronRight
                                            } else {
                                                IconName::ChevronDown
                                            })
                                            .xsmall()
                                            .flex_shrink_0()
                                            .text_color(theme.muted_foreground),
                                        )
                                        .child(
                                            Icon::new(if collapsed {
                                                IconName::Folder
                                            } else {
                                                IconName::FolderOpen
                                            })
                                            .xsmall()
                                            .flex_shrink_0()
                                            .text_color(folder_color),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .child(
                                                    Label::new(format!(
                                                        "{} ({count})",
                                                        format_project_label(&project)
                                                    ))
                                                    .text_xs()
                                                    .font_medium()
                                                    .whitespace_nowrap(),
                                                ),
                                        )
                                        .context_menu(move |menu, _, _| {
                                            let proj_rm = proj_ctx.clone();
                                            let ent = app_entity.clone();
                                            menu.item(
                                                PopupMenuItem::new("Quitar proyecto del workspace")
                                                    .icon(IconName::Close)
                                                    .on_click(move |_, _, cx| {
                                                        let p = proj_rm.clone();
                                                        ent.update(cx, |this, cx| {
                                                            this.remove_project(&p, cx);
                                                        });
                                                    }),
                                            )
                                        })
                                });

                                if !collapsed {
                                    for idx in entity_indices {
                                        let entity = &self.mapping.entities[idx];
                                        let is_selected = self.selected_entity_idx == Some(idx);
                                        let is_expanded =
                                            text_filtering || self.expanded_entities.contains(&idx);
                                        let entity_name = entity.name.clone();
                                        let table_name = entity.table.clone();
                                        let is_dup = duplicates.contains(&entity_name);
                                        let is_preferred = self
                                            .preferred_projects
                                            .get(&entity_name)
                                            .is_some_and(|p| p == &project);

                                        let app_entity_ctx = cx.entity().clone();
                                        tree = tree.child(
                                            h_flex()
                                                .id(SharedString::from(format!(
                                                    "ent-{idx}-{entity_name}"
                                                )))
                                                .ml_4()
                                                .px_2()
                                                .py_1()
                                                .items_center()
                                                .justify_between()
                                                .rounded(px(4.))
                                                .cursor_pointer()
                                                .when(is_selected, |s| s.bg(theme.list_active))
                                                .hover(|s| s.bg(theme.list_hover))
                                                .on_click(cx.listener(
                                                    move |this, _, _, cx| {
                                                        this.selected_entity_idx = Some(idx);
                                                        if this.expanded_entities.contains(&idx) {
                                                            this.expanded_entities.remove(&idx);
                                                        } else {
                                                            this.expanded_entities.insert(idx);
                                                        }
                                                        cx.notify();
                                                    },
                                                ))
                                                .context_menu(move |menu, _, _| {
                                                    let ent_java = app_entity_ctx.clone();
                                                    let ent_sql = app_entity_ctx.clone();
                                                    let ent_jpql = app_entity_ctx.clone();
                                                    menu.item(
                                                        PopupMenuItem::new("Ver código Java")
                                                            .icon(IconName::FileText)
                                                            .on_click(move |_, window, cx| {
                                                                ent_java.update(cx, |this, cx| {
                                                                    this.open_entity_java(
                                                                        idx, window, cx,
                                                                    );
                                                                });
                                                            }),
                                                    )
                                                    .separator()
                                                    .item(
                                                        PopupMenuItem::new(
                                                            "Generar SQL en editor",
                                                        )
                                                        .icon(IconName::Play)
                                                        .on_click(move |_, window, cx| {
                                                            ent_sql.update(cx, |this, cx| {
                                                                this.generate_entity_select(
                                                                    idx, window, cx,
                                                                );
                                                            });
                                                        }),
                                                    )
                                                    .item(
                                                        PopupMenuItem::new(
                                                            "Generar JPQL en editor",
                                                        )
                                                        .icon(IconName::Play)
                                                        .on_click(move |_, window, cx| {
                                                            ent_jpql.update(cx, |this, cx| {
                                                                this.generate_entity_jpql(
                                                                    idx, window, cx,
                                                                );
                                                            });
                                                        }),
                                                    )
                                                })
                                                .child(
                                                    h_flex()
                                                        .gap_1p5()
                                                        .items_center()
                                                        .child(
                                                            Icon::new(if is_expanded {
                                                                IconName::ChevronDown
                                                            } else {
                                                                IconName::ChevronRight
                                                            })
                                                            .xsmall()
                                                            .flex_shrink_0()
                                                            .text_color(theme.muted_foreground),
                                                        )
                                                        .child(
                                                            Icon::new(IconName::Frame)
                                                                .xsmall()
                                                                .flex_shrink_0()
                                                                .text_color(folder_color),
                                                        )
                                                        .child(
                                                            Label::new(entity_name.clone())
                                                                .text_xs()
                                                                .font_medium(),
                                                        )
                                                        .child(
                                                            Label::new(table_name)
                                                                .text_xs()
                                                                .text_color(theme.muted_foreground),
                                                        ),
                                                )
                                                .when(is_dup, |row| {
                                                    let ent_n = entity_name.clone();
                                                    let proj_n = project.clone();
                                                    row.child(
                                                        Button::new(SharedString::from(format!(
                                                            "ent-pref-{idx}"
                                                        )))
                                                        .ghost()
                                                        .xsmall()
                                                        .icon(if is_preferred {
                                                            IconName::StarFill
                                                        } else {
                                                            IconName::Star
                                                        })
                                                        .selected(is_preferred)
                                                        .tooltip(if is_preferred {
                                                            "Proyecto por defecto para esta entidad"
                                                        } else {
                                                            "Establecer este proyecto como defecto para esta entidad duplicada"
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                this.preferred_projects.insert(
                                                                    ent_n.clone(),
                                                                    proj_n.clone(),
                                                                );
                                                                this.status_text = format!(
                                                                    "Por defecto «{ent_n}» → {proj_n}"
                                                                )
                                                                .into();
                                                                cx.notify();
                                                            },
                                                        )),
                                                    )
                                                }),
                                        );

                                        if is_expanded {
                                            for (col_idx, (col_name, jpql_attr)) in
                                                entity.columns.iter().enumerate()
                                            {
                                                let is_pk = entity
                                                    .id_columns
                                                    .iter()
                                                    .any(|id| id.eq_ignore_ascii_case(col_name));
                                                let attr_to_copy = jpql_attr.clone();
                                                let col_label = col_name.clone();

                                                tree = tree.child(
                                                    h_flex()
                                                        .id(SharedString::from(format!(
                                                            "col-{idx}-{col_idx}"
                                                        )))
                                                        .ml_8()
                                                        .px_2()
                                                        .py_0p5()
                                                        .gap_1p5()
                                                        .rounded(px(3.))
                                                        .cursor_pointer()
                                                        .hover(|s| s.bg(theme.list_hover))
                                                        .items_center()
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                cx.write_to_clipboard(
                                                                    ClipboardItem::new_string(
                                                                        attr_to_copy.clone(),
                                                                    ),
                                                                );
                                                                this.status_text = format!(
                                                                    "Copiado atributo JPQL: {attr_to_copy}"
                                                                )
                                                                .into();
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(if is_pk {
                                                            svg()
                                                                .path("icons/key.svg")
                                                                .size(px(12.))
                                                                .flex_shrink_0()
                                                                .text_color(theme.warning)
                                                                .into_any_element()
                                                        } else {
                                                            Icon::new(AppIcon::Columns2)
                                                                .xsmall()
                                                                .text_color(theme.muted_foreground)
                                                                .into_any_element()
                                                        })
                                                        .child(
                                                            Label::new(col_label)
                                                                .text_xs()
                                                                .font_medium(),
                                                        )
                                                        .child(
                                                            Label::new(format!("→ {jpql_attr}"))
                                                                .text_xs()
                                                                .text_color(theme.muted_foreground),
                                                        ),
                                                );
                                            }

                                            for rel in &entity.many_to_one {
                                                let join_cols = rel
                                                    .join_columns
                                                    .iter()
                                                    .map(|(own, _)| own.as_str())
                                                    .collect::<Vec<_>>()
                                                    .join(", ");
                                                tree = tree.child(
                                                    h_flex()
                                                        .ml_8()
                                                        .px_2()
                                                        .py_0p5()
                                                        .gap_1p5()
                                                        .items_center()
                                                        .child(
                                                            Icon::new(IconName::ArrowRight)
                                                                .xsmall()
                                                                .text_color(theme.primary),
                                                        )
                                                        .child(
                                                            Label::new(format!(
                                                                "{join_cols} → {} ({})",
                                                                rel.field, rel.target
                                                            ))
                                                            .text_xs()
                                                            .text_color(theme.muted_foreground),
                                                        ),
                                                );
                                            }

                                            for col_rel in &entity.one_to_many {
                                                tree = tree.child(
                                                    h_flex()
                                                        .ml_8()
                                                        .px_2()
                                                        .py_0p5()
                                                        .gap_1p5()
                                                        .items_center()
                                                        .child(
                                                            Icon::new(IconName::ArrowRight)
                                                                .xsmall()
                                                                .text_color(theme.muted_foreground),
                                                        )
                                                        .child(
                                                            Label::new(format!(
                                                                "@OneToMany {} ({})",
                                                                col_rel.field, col_rel.target
                                                            ))
                                                            .text_xs()
                                                            .text_color(theme.muted_foreground),
                                                        ),
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        el.child(tree)
            }))
    }

    fn render_editors(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        let q_count = self.detected_queries.len();
        let q_badge = if q_count == 1 {
            "1 consulta".to_string()
        } else {
            format!("{q_count} consultas")
        };

        let input_pane = v_flex()
            .size_full()
            .child(
                h_flex()
                    .h(px(32.))
                    .px_3()
                    .items_center()
                    .justify_between()
                    .bg(theme.tab_bar)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(Icon::new(IconName::FileText).xsmall())
                            .child(Label::new("Origen").text_xs().font_medium())
                            .child(
                                Label::new(format!("· {q_badge}"))
                                    .text_xs()
                                    .text_color(theme.muted_foreground),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .when(q_count > 1, |row| {
                                row.child(
                                    Button::new("btn-run-cursor")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Play)
                                        .label("Actual")
                                        .tooltip("Convertir solo la consulta donde está el cursor")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.convert_query_at_cursor(window, cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("btn-open-sql")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::FolderOpen)
                                    .label("Abrir…")
                                    .tooltip("Cargar consulta SQL/JPQL desde fichero")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_query_file_dialog(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("btn-format-in")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Settings2)
                                    .label("Formatear")
                                    .tooltip("Formatear origen (Ctrl+Shift+F)")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.format_editor(false, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("btn-clear-in")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .label("Limpiar")
                                    .tooltip("Limpiar editor de origen")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.input_editor.update(cx, |ed, cx| {
                                            ed.set_value("", window, cx);
                                        });
                                        this.detected_queries.clear();
                                        this.failed_queries.clear();
                                        this.sync_error_decorations(cx);
                                        this.status_text = "Origen limpiado".into();
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .p_1()
                    .child(
                        div()
                            .size_full()
                            .rounded(px(6.))
                            .overflow_hidden()
                            .child(Editor::new(&self.input_editor).h_full().bordered(false)),
                    ),
            );

        if self.editor_layout == EditorLayout::FocusInput {
            return input_pane.into_any_element();
        }

        let output_pane = v_flex()
            .size_full()
            .child(
                h_flex()
                    .h(px(32.))
                    .px_3()
                    .items_center()
                    .justify_between()
                    .bg(theme.tab_bar)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(Icon::new(IconName::SquareTerminal).xsmall())
                            .child(Label::new("Resultado").text_xs().font_medium()),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .child(
                                Button::new("btn-format-out")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Settings2)
                                    .label("Formatear")
                                    .tooltip("Formatear resultado")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.format_editor(true, window, cx);
                                    })),
                            )
                            .child(
                                Button::new("btn-clear-out")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Close)
                                    .label("Limpiar")
                                    .tooltip("Limpiar editor de resultado")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.output_editor.update(cx, |ed, cx| {
                                            ed.set_value("", window, cx);
                                        });
                                        this.status_text = "Resultado limpiado".into();
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .p_1()
                    .child(
                        div()
                            .size_full()
                            .rounded(px(6.))
                            .overflow_hidden()
                            .child(Editor::new(&self.output_editor).h_full().bordered(false)),
                    ),
            );

        let swap_btn = |vertical: bool| {
            let btn = Button::new("btn-swap-middle")
                .ghost()
                .xsmall()
                .icon(AppIcon::ArrowLeftRight)
                .tooltip("Intercambiar origen ↔ resultado")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.swap_editors(window, cx);
                }));
            if vertical {
                h_flex()
                    .h(px(24.))
                    .w_full()
                    .items_center()
                    .justify_center()
                    .bg(theme.tab_bar)
                    .border_y_1()
                    .border_color(theme.border)
                    .child(btn)
                    .into_any_element()
            } else {
                v_flex()
                    .w(px(26.))
                    .h_full()
                    .items_center()
                    .justify_center()
                    .bg(theme.tab_bar)
                    .border_x_1()
                    .border_color(theme.border)
                    .child(btn)
                    .into_any_element()
            }
        };

        let editors_split = match self.editor_layout {
            EditorLayout::Horizontal => h_resizable("editors-split-h")
                .child(resizable_panel().child(input_pane))
                .child(resizable_panel().child(
                    h_flex()
                        .size_full()
                        .child(swap_btn(false))
                        .child(div().flex_1().h_full().child(output_pane)),
                ))
                .into_any_element(),
            EditorLayout::Vertical => v_resizable("editors-split-v")
                .child(resizable_panel().child(input_pane))
                .child(resizable_panel().child(
                    v_flex()
                        .size_full()
                        .child(swap_btn(true))
                        .child(div().flex_1().w_full().child(output_pane)),
                ))
                .into_any_element(),
            EditorLayout::FocusInput => input_pane.into_any_element(),
        };

        v_flex()
            .size_full()
            .child(self.render_top_toolbar(cx))
            .child(div().flex_1().min_h_0().w_full().child(editors_split))
            .into_any_element()
    }

    fn render_bottom_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let ent_name = self.java_entity_source.as_ref().map(|(n, _)| n.clone());
        let id_name = self.java_id_source.as_ref().map(|(n, _)| n.clone());

        let tab_pill = |id: &str,
                        active: bool,
                        bg_active: gpui::Hsla,
                        border_color: gpui::Hsla| {
            h_flex()
                .id(SharedString::from(id.to_string()))
                .h(px(26.))
                .px_2()
                .gap_1()
                .items_center()
                .rounded_t(px(5.))
                .when(active, |el| {
                    el.bg(bg_active)
                        .border_t_1()
                        .border_x_1()
                        .border_color(border_color)
                })
        };

        v_flex()
            .size_full()
            .bg(theme.background)
            .border_t_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .h(px(32.))
                    .px_3()
                    .items_end()
                    .justify_between()
                    .bg(theme.tab_bar)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .when(self.logs_tab_open, |bar| {
                                let active = self.bottom_tab == BottomTab::Logs;
                                bar.child(
                                    tab_pill("tab-logs-wrap", active, theme.background, theme.border)
                                        .child(
                                            Button::new("bt-logs")
                                                .ghost()
                                                .xsmall()
                                                .selected(active)
                                                .label("Avisos y salida")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.bottom_tab = BottomTab::Logs;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("bt-logs-close")
                                                .ghost()
                                                .xsmall()
                                                .icon(IconName::Close)
                                                .tooltip("Cerrar Avisos y salida")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.close_logs_tab(cx);
                                                })),
                                        ),
                                )
                            })
                            .when_some(ent_name, |bar, fname| {
                                let active = self.bottom_tab == BottomTab::JavaCode
                                    && !self.showing_java_id;
                                bar.child(
                                    tab_pill("tab-ent-wrap", active, theme.background, theme.border)
                                        .child(
                                            Button::new("bt-java-ent")
                                                .ghost()
                                                .xsmall()
                                                .icon(IconName::FileText)
                                                .selected(active)
                                                .label(fname)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.switch_java_source(false, window, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("bt-java-ent-close")
                                                .ghost()
                                                .xsmall()
                                                .icon(IconName::Close)
                                                .tooltip("Cerrar entidad")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.close_java_entity_tab(window, cx);
                                                })),
                                        ),
                                )
                            })
                            .when_some(id_name, |bar, id_fname| {
                                let active = self.bottom_tab == BottomTab::JavaCode
                                    && self.showing_java_id;
                                bar.child(
                                    tab_pill("tab-id-wrap", active, theme.background, theme.border)
                                        .child(
                                            Button::new("bt-java-id")
                                                .ghost()
                                                .xsmall()
                                                .icon(IconName::FileText)
                                                .selected(active)
                                                .label(format!("Id: {id_fname}"))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.switch_java_source(true, window, cx);
                                                })),
                                        )
                                        .child(
                                            Button::new("bt-java-id-close")
                                                .ghost()
                                                .xsmall()
                                                .icon(IconName::Close)
                                                .tooltip("Cerrar Id")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.close_java_id_tab(window, cx);
                                                })),
                                        ),
                                )
                            })

                    ),
            )
            .child(div().flex_1().min_h_0().child(match self.bottom_tab {
                BottomTab::Logs => div()
                    .size_full()
                    .overflow_y_scrollbar()
                    .p_2()
                    .child(
                        v_flex()
                            .gap_1()
                            .children(self.logs.iter().enumerate().map(|(idx, entry)| {
                                let (icon, color) = match entry.level {
                                    LogLevel::Info => (IconName::Info, theme.muted_foreground),
                                    LogLevel::Warning => (IconName::TriangleAlert, theme.warning),
                                    LogLevel::Error => (IconName::CircleX, theme.danger),
                                };
                                let line_opt = entry.line;
                                let mut row = h_flex()
                                    .id(SharedString::from(format!("log-row-{idx}")))
                                    .gap_2()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(4.))
                                    .items_center()
                                    .child(Icon::new(icon).xsmall().text_color(color))
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Label::new(entry.message.clone())
                                                .text_xs()
                                                .text_color(color),
                                        ),
                                    );
                                if let Some(line) = line_opt {
                                    row = row
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme.list_hover))
                                        .child(
                                            Label::new(format!("Ir a L{line} →"))
                                                .text_xs()
                                                .text_color(theme.muted_foreground),
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.jump_to_line(line, window, cx);
                                        }));
                                }
                                row.into_any_element()
                            })),
                    )
                    .into_any_element(),
                BottomTab::JavaCode => div()
                    .size_full()
                    .p_1()
                    .child(
                        div()
                            .size_full()
                            .rounded(px(6.))
                            .overflow_hidden()
                            .child(Editor::new(&self.java_editor).h_full().bordered(false)),
                    )
                    .into_any_element(),
            }))
    }

    fn render_status_bar(&self, _cx: &mut Context<Self>) -> impl IntoElement {
        let project_count = self.grouped_entities("", false).len();
        let entity_count = self.mapping.entities.len();
        let warn_count = self
            .logs
            .iter()
            .filter(|l| matches!(l.level, LogLevel::Warning | LogLevel::Error))
            .count();

        StatusBar::new().left(
            h_flex()
                .gap_3()
                .items_center()
                .when(self.loading_message.is_some(), |el| {
                    el.child(Spinner::new().xsmall())
                })
                .child(
                    Label::new(format!(
                        "{project_count} proyectos · {entity_count} entidades · {warn_count} avisos"
                    ))
                    .text_xs(),
                ),
        )
    }
}

impl Render for SqlJpqlApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace_content = if self.java_center_mode {
            // Show Java editor in place of SQL editors
            v_resizable("workspace-vertical")
                .child(resizable_panel()
                    .child(
                        div()
                            .size_full()
                            .p_1()
                            .child(
                                Editor::new(&self.java_editor)
                                    .h_full()
                                    .bordered(false)
                            )
                    )
                )
                .child(
                    resizable_panel()
                        .size(px(155.))
                        .child(self.render_bottom_panel(cx)),
                )
                .into_any_element()
        } else if self.bottom_panel_visible {
            v_resizable("workspace-vertical")
                .child(resizable_panel().child(self.render_editors(cx)))
                .child(
                    resizable_panel()
                        .size(px(155.))
                        .child(self.render_bottom_panel(cx)),
                )
                .into_any_element()
        } else {
            self.render_editors(cx).into_any_element()
        };

        let main_area = if self.sidebar_visible {
            if self.sidebar_right {
                h_resizable("main-horizontal-r")
                    .child(resizable_panel().child(workspace_content))
                    .child(
                        resizable_panel()
                            .size(px(320.))
                            .child(self.render_sidebar(cx)),
                    )
                    .into_any_element()
            } else {
                h_resizable("main-horizontal-l")
                    .child(
                        resizable_panel()
                            .size(px(320.))
                            .child(self.render_sidebar(cx)),
                    )
                    .child(resizable_panel().child(workspace_content))
                    .into_any_element()
            }
        } else {
            workspace_content
        };

        let body = if self.sidebar_right {
            h_flex()
                .flex_1()
                .min_h_0()
                .child(div().flex_1().min_w_0().h_full().child(main_area))
                .child(self.render_activity_bar(cx))
        } else {
            h_flex()
                .flex_1()
                .min_h_0()
                .child(self.render_activity_bar(cx))
                .child(div().flex_1().min_w_0().h_full().child(main_area))
        };

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(|this, _: &NewWorkspace, _, cx| {
                this.new_workspace(cx);
            }))
            .on_action(cx.listener(|this, _: &OpenWorkspace, _, cx| {
                this.open_folder_dialog(false, cx);
            }))
            .on_action(cx.listener(|this, _: &AddFolderToWorkspace, _, cx| {
                this.open_folder_dialog(true, cx);
            }))
            .on_action(cx.listener(|this, _: &ReloadWorkspace, _, cx| {
                this.reload_workspace_folders(cx);
            }))
            .on_action(cx.listener(|this, _: &CollapseAllEntities, _, cx| {
                this.expanded_entities.clear();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenWorkspaceFile, _, cx| {
                this.open_workspace_file_dialog(cx);
            }))
            .on_action(cx.listener(|this, _: &OpenRecent0, _, cx| {
                this.open_recent_workspace(0, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenRecent1, _, cx| {
                this.open_recent_workspace(1, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenRecent2, _, cx| {
                this.open_recent_workspace(2, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenRecent3, _, cx| {
                this.open_recent_workspace(3, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenRecent4, _, cx| {
                this.open_recent_workspace(4, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenRecent5, _, cx| {
                this.open_recent_workspace(5, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenRecent6, _, cx| {
                this.open_recent_workspace(6, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenRecent7, _, cx| {
                this.open_recent_workspace(7, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenQueryFile, window, cx| {
                this.open_query_file_dialog(window, cx);
            }))
            .on_action(cx.listener(|this, _: &SaveWorkspace, _, cx| {
                this.save_workspace_default(cx);
            }))
            .on_action(cx.listener(|this, _: &SaveWorkspaceAs, _, cx| {
                this.save_workspace_as_dialog(cx);
            }))
            .on_action(cx.listener(|this, _: &ImportJsonMapping, _, cx| {
                this.import_json_dialog(cx);
            }))
            .on_action(cx.listener(|this, _: &ExportJsonMapping, _, cx| {
                this.export_json_dialog(cx);
            }))
            .on_action(cx.listener(|this, _: &ClearEditors, window, cx| {
                this.input_editor.update(cx, |ed, cx| ed.set_value("", window, cx));
                this.output_editor.update(cx, |ed, cx| ed.set_value("", window, cx));
                this.status_text = "Editores limpiados".into();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ConvertSqlToJpql, window, cx| {
                this.run_conversion("sql_to_jpql", window, cx);
            }))
            .on_action(cx.listener(|this, _: &ConvertJpqlToSql, window, cx| {
                this.run_conversion("jpql_to_sql", window, cx);
            }))
            .on_action(cx.listener(|this, _: &ConvertImplicitJoins, window, cx| {
                this.run_conversion("implicit_to_joins", window, cx);
            }))
            .on_action(cx.listener(|this, _: &FormatInput, window, cx| {
                this.format_editor(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FormatOutput, window, cx| {
                this.format_editor(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwapOutputToInput, window, cx| {
                this.swap_editors(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyOutput, _, cx| {
                let out = this.output_editor.read(cx).value().to_string();
                cx.write_to_clipboard(ClipboardItem::new_string(out));
                this.status_text = "Resultado copiado al portapapeles".into();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &LayoutHorizontal, _, cx| {
                this.set_layout(EditorLayout::Horizontal, cx);
            }))
            .on_action(cx.listener(|this, _: &LayoutVertical, _, cx| {
                this.set_layout(EditorLayout::Vertical, cx);
            }))
            .on_action(cx.listener(|this, _: &LayoutFocusInput, _, cx| {
                this.set_layout(EditorLayout::FocusInput, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.sidebar_visible = !this.sidebar_visible;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleBottomPanel, _, cx| {
                this.bottom_panel_visible = !this.bottom_panel_visible;
                if this.bottom_panel_visible
                    && !this.logs_tab_open
                    && this.java_entity_source.is_none()
                    && this.java_id_source.is_none()
                {
                    this.logs_tab_open = true;
                    this.bottom_tab = BottomTab::Logs;
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleJavaPanel, _, cx| {
                if this.bottom_panel_visible && this.bottom_tab == BottomTab::JavaCode {
                    this.bottom_panel_visible = false;
                } else {
                    this.bottom_panel_visible = true;
                    this.bottom_tab = BottomTab::JavaCode;
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebarSide, _, cx| {
                this.sidebar_right = !this.sidebar_right;
                this.persist_settings();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleThemeMode, window, cx| {
                let target = if cx.theme().mode.is_dark() {
                    "VS Code Light+"
                } else {
                    "VS Code Dark+"
                };
                this.apply_named_theme(target, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ThemeVsCodeDark, window, cx| {
                this.apply_named_theme("VS Code Dark+", window, cx);
            }))
            .on_action(cx.listener(|this, _: &ThemeOneDark, window, cx| {
                this.apply_named_theme("One Dark", window, cx);
            }))
            .on_action(cx.listener(|this, _: &ThemeDracula, window, cx| {
                this.apply_named_theme("Dracula", window, cx);
            }))
            .on_action(cx.listener(|this, _: &ThemeNord, window, cx| {
                this.apply_named_theme("Nord", window, cx);
            }))
            .on_action(cx.listener(|this, _: &ThemeVsCodeLight, window, cx| {
                this.apply_named_theme("VS Code Light+", window, cx);
            }))
            .on_action(cx.listener(|this, _: &ThemeSolarizedLight, window, cx| {
                this.apply_named_theme("Solarized Light", window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleLineNumbers, window, cx| {
                this.toggle_line_numbers(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSoftWrap, window, cx| {
                this.toggle_soft_wrap(window, cx);
            }))
            .on_action(cx.listener(|this, _: &IncreaseFontSize, _, cx| {
                this.set_font_size(this.font_size_px + 1.0, cx);
            }))
            .on_action(cx.listener(|this, _: &DecreaseFontSize, _, cx| {
                this.set_font_size(this.font_size_px - 1.0, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSettingsTab, window, cx| {
                this.open_settings_window(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowWelcome, window, cx| {
                this.show_welcome_dialog(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowAbout, window, cx| {
                this.show_about_dialog(window, cx);
            }))
            .on_action(|_: &QuitApp, _, cx| {
                cx.quit();
            })
            .child(self.render_title_bar(window, cx))
            .child(body)
            .child(self.render_status_bar(cx))
    }
}

fn setup_menus_and_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-enter", ConvertSqlToJpql, None),
        KeyBinding::new("ctrl-shift-enter", ConvertJpqlToSql, None),
        KeyBinding::new("ctrl-shift-j", ConvertImplicitJoins, None),
        KeyBinding::new("ctrl-shift-f", FormatInput, None),
        KeyBinding::new("ctrl-s", SaveWorkspace, None),
        KeyBinding::new("ctrl-o", OpenWorkspace, None),
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-j", ToggleBottomPanel, None),
    ]);
    setup_app_menus(cx);
}

fn menu_to_owned(m: &Menu) -> OwnedMenu {
    OwnedMenu {
        name: m.name.to_string().into(),
        items: m
            .items
            .iter()
            .map(|i| match i {
                MenuItem::Separator => OwnedMenuItem::Separator,
                MenuItem::Submenu(sub) => OwnedMenuItem::Submenu(menu_to_owned(sub)),
                MenuItem::SystemMenu(_) => OwnedMenuItem::Separator,
                MenuItem::Action {
                    name,
                    action,
                    os_action,
                    checked,
                    disabled,
                } => OwnedMenuItem::Action {
                    name: name.to_string().into(),
                    action: action.boxed_clone(),
                    os_action: *os_action,
                    checked: *checked,
                    disabled: *disabled,
                },
            })
            .collect(),
        disabled: m.disabled,
    }
}

fn setup_app_menus(cx: &mut App) {
    let recents = load_recent_workspaces();
    let recent_items: Vec<MenuItem> = if recents.is_empty() {
        vec![MenuItem::action("Sin recientes", NoRecentWorkspaces)]
    } else {
        recents
            .iter()
            .take(8)
            .enumerate()
            .map(|(idx, path)| {
                let label: SharedString = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| path.display().to_string())
                    .into();
                match idx {
                    0 => MenuItem::action(label, OpenRecent0),
                    1 => MenuItem::action(label, OpenRecent1),
                    2 => MenuItem::action(label, OpenRecent2),
                    3 => MenuItem::action(label, OpenRecent3),
                    4 => MenuItem::action(label, OpenRecent4),
                    5 => MenuItem::action(label, OpenRecent5),
                    6 => MenuItem::action(label, OpenRecent6),
                    _ => MenuItem::action(label, OpenRecent7),
                }
            })
            .collect()
    };

    let menus = vec![
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("Nuevo Workspace", NewWorkspace),
                MenuItem::action("Abrir Workspace desde fichero...", OpenWorkspaceFile),
                MenuItem::action("Añadir carpeta al Workspace...", AddFolderToWorkspace),
                MenuItem::action("Salvar Workspace como...", SaveWorkspaceAs),
                MenuItem::submenu(Menu {
                    name: "Abrir recientes".into(),
                    items: recent_items,
                    disabled: false,
                }),
                MenuItem::separator(),
                MenuItem::action("Abrir consulta SQL/JPQL...", OpenQueryFile),
                MenuItem::action("Importar mapeo (.json)...", ImportJsonMapping),
                MenuItem::action("Exportar mapeo (.json)...", ExportJsonMapping),
                MenuItem::separator(),
                MenuItem::action("Salir", QuitApp),
            ],
            disabled: false,
        },
        Menu {
            name: "Editar".into(),
            items: vec![
                MenuItem::action("Deshacer", Undo),
                MenuItem::action("Rehacer", Redo),
                MenuItem::separator(),
                MenuItem::action("Cortar", Cut),
                MenuItem::action("Copiar", Copy),
                MenuItem::action("Pegar", Paste),
                MenuItem::separator(),
                MenuItem::action("Seleccionar todo", SelectAll),
                MenuItem::action("Buscar", Search),
                MenuItem::separator(),
                MenuItem::action("Limpiar editores", ClearEditors),
            ],
            disabled: false,
        },
        Menu {
            name: "Consulta".into(),
            items: vec![
                MenuItem::action("Convertir SQL → JPQL", ConvertSqlToJpql),
                MenuItem::action("Convertir JPQL → SQL", ConvertJpqlToSql),
                MenuItem::action("Comas / (+) → JOIN", ConvertImplicitJoins),
                MenuItem::separator(),
                MenuItem::action("Formatear origen", FormatInput),
                MenuItem::action("Formatear resultado", FormatOutput),
                MenuItem::action("Intercambiar origen ↔ resultado", SwapOutputToInput),
            ],
            disabled: false,
        },
        Menu {
            name: "Ayuda".into(),
            items: vec![
                MenuItem::action("Bienvenido", ShowWelcome),
                MenuItem::separator(),
                MenuItem::action("About", ShowAbout),
            ],
            disabled: false,
        },
    ];

    let owned: Vec<OwnedMenu> = menus.iter().map(menu_to_owned).collect();
    cx.set_menus(menus);
    GlobalState::global_mut(cx).set_app_menus(owned);
}

fn main() {
    let settings = load_settings();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let _ = ThemeRegistry::global_mut(cx).load_themes_from_str(CUSTOM_THEMES_JSON);
            if let Some(cfg) = ThemeRegistry::global(cx)
                .themes()
                .get(settings.theme.as_str())
                .cloned()
            {
                let mode = cfg.mode;
                Theme::change(mode, None, cx);
                Theme::global_mut(cx).apply_config(&cfg);
                Theme::global_mut(cx).highlight_theme = if mode.is_dark() {
                    HighlightTheme::default_dark()
                } else {
                    HighlightTheme::default_light()
                };
            } else {
                Theme::change(ThemeMode::Dark, None, cx);
            }
            Theme::global_mut(cx).mono_font_size = px(settings.font_size_px);
            SqlJpqlApp::apply_font_to_theme(&settings.font_family, cx);

            setup_menus_and_keys(cx);

            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1340.), px(860.)),
                    cx,
                ))),
                titlebar: Some(TitleBar::title_bar_options()),
                ..Default::default()
            };

            let init_settings = settings.clone();
            gpui_kit::open_window(window_options, cx, move |window, cx| {
                let s = init_settings.clone();
                cx.new(|cx| SqlJpqlApp::new(s, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
