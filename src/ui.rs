//! The shared view: one custom-drawn surface plus three native edit boxes.
//!
//! Drawing is immediate-mode. Every paint walks the layout, draws, and records
//! click targets (`Hit`s); mouse handling looks clicks up in that list. Modal
//! dialogs (confirmations, the save dialog) run *outside* any borrow of the
//! app state because the event loop keeps dispatching paints while they are open.

use crate::canvas::{alpha, Canvas, Fonts, CENTER, LEFT, PATH, R, RIGHT};
use crate::derive::{self, Agents, Derived, Filter, RangeKind, SortKey};
use crate::model::{folder_name, Provider, Session};
use crate::scan::{self, ScanResult};
use crate::theme::{self, th};
use crate::{export, fmt, store, time};
use serde::{Deserialize, Serialize};
#[cfg(target_os = "windows")]
use std::cell::Cell;
use std::cell::RefCell;
use std::collections::HashSet;
#[cfg(target_os = "windows")]
use std::path::PathBuf;

#[cfg(target_os = "linux")]
#[path = "ui_linux.rs"]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::run;
#[cfg(target_os = "windows")]
use windows_sys::Win32::Foundation::*;
#[cfg(target_os = "windows")]
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
#[cfg(target_os = "windows")]
use windows_sys::Win32::Graphics::Gdi::*;
#[cfg(target_os = "windows")]
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(target_os = "windows")]
use windows_sys::Win32::UI::HiDpi::*;
#[cfg(target_os = "windows")]
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
#[cfg(target_os = "windows")]
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[cfg(target_os = "windows")]
const WM_SCAN_DONE: u32 = WM_APP + 1;
#[cfg(target_os = "windows")]
const TIMER_TOAST: usize = 1;
#[cfg(target_os = "windows")]
const TIMER_SCROLL: usize = 2;
#[cfg(target_os = "windows")]
const TIMER_UPDATE: usize = 3;
#[cfg(windows)]
const TIMER_REFRESH: usize = 4;
/// Time constant of the scroll easing: about 95% of the way in 3x this.
const SCROLL_TAU_MS: f32 = 55.0;
const ID_SEARCH: usize = 101;
const ID_FROM: usize = 102;
const ID_TO: usize = 103;
#[cfg(target_os = "windows")]
const EM_SETCUEBANNER: u32 = 0x1501;
#[cfg(target_os = "windows")]
const EN_CHANGE: u32 = 0x0300;
#[cfg(target_os = "windows")]
const WM_MOUSELEAVE: u32 = 0x02A3;

// Segoe MDL2 Assets glyphs.
#[cfg(target_os = "windows")]
const IC_LEFT: &str = "\u{E76B}";
#[cfg(target_os = "linux")]
const IC_LEFT: &str = "‹";
#[cfg(target_os = "windows")]
const IC_RIGHT: &str = "\u{E76C}";
#[cfg(target_os = "linux")]
const IC_RIGHT: &str = "›";
#[cfg(target_os = "windows")]
const IC_DOWN: &str = "\u{E70D}";
#[cfg(target_os = "linux")]
const IC_DOWN: &str = "⌄";
#[cfg(target_os = "windows")]
const IC_UP: &str = "\u{E70E}";
#[cfg(target_os = "linux")]
const IC_UP: &str = "⌃";
#[cfg(target_os = "windows")]
const IC_MORE: &str = "\u{E712}";
#[cfg(target_os = "linux")]
const IC_MORE: &str = "⋯";
#[cfg(target_os = "windows")]
const IC_TRASH: &str = "\u{E74D}";
#[cfg(target_os = "linux")]
const IC_TRASH: &str = "🗑︎";
#[cfg(target_os = "windows")]
const IC_LOCK: &str = "\u{E72E}";
#[cfg(target_os = "linux")]
const IC_LOCK: &str = "🔒︎";
#[cfg(target_os = "windows")]
const IC_BOX: &str = "\u{E739}";
#[cfg(target_os = "linux")]
const IC_BOX: &str = "☐";
#[cfg(target_os = "windows")]
const IC_CHECKED: &str = "\u{E73A}";
#[cfg(target_os = "linux")]
const IC_CHECKED: &str = "☑";
#[cfg(target_os = "windows")]
const IC_SEARCH: &str = "\u{E721}";
#[cfg(target_os = "linux")]
const IC_SEARCH: &str = "⌕";
#[cfg(target_os = "windows")]
const IC_SHARE: &str = "\u{E72D}";
#[cfg(target_os = "linux")]
const IC_SHARE: &str = "↗";
#[cfg(target_os = "windows")]
const IC_REFRESH: &str = "\u{E72C}";
#[cfg(target_os = "linux")]
const IC_REFRESH: &str = "⟳";
#[cfg(target_os = "windows")]
const IC_SUN: &str = "\u{E706}";
#[cfg(target_os = "linux")]
const IC_SUN: &str = "☀︎";
#[cfg(target_os = "windows")]
const IC_MOON: &str = "\u{E708}";
#[cfg(target_os = "linux")]
const IC_MOON: &str = "☾";
#[cfg(target_os = "windows")]
const IC_GEAR: &str = "\u{E713}";
#[cfg(target_os = "linux")]
const IC_GEAR: &str = "⚙︎";

#[cfg(target_os = "windows")]
const TRASH_NAME: &str = "Recycle Bin";
#[cfg(target_os = "linux")]
const TRASH_NAME: &str = "Trash";
#[cfg(target_os = "windows")]
const SETTINGS_TIP: &str = "Themes, accent colour and administrator mode";
#[cfg(target_os = "linux")]
const SETTINGS_TIP: &str = "Themes and accent colour";

#[cfg(target_os = "windows")]
const IC_TICK: &str = "\u{E73E}";
#[cfg(target_os = "linux")]
const IC_TICK: &str = "✓";
#[cfg(target_os = "windows")]
const OPEN_FOLDER: &str = "Open folder in Explorer";
#[cfg(target_os = "linux")]
const OPEN_FOLDER: &str = "Open folder";

/// Colours for the token kinds, used by the breakdown and the chart.
const KIND_COLORS: [u32; 4] = [0xFF5E92F0, 0xFF3FBF94, 0xFFE0A63A, 0xFFE46FA8];
const KIND_NAMES: [&str; 4] = ["Input", "Cache read", "Cache write", "Output"];

fn kinds(u: &crate::model::Usage) -> [u64; 4] {
    [
        u.input,
        u.cache_read,
        u.cache_write + u.cache_write_1h,
        u.output,
    ]
}

/// A multi-line breakdown for tooltips.
fn usage_tip(title: &str, u: &crate::model::Usage) -> String {
    format!(
        "{title}\nInput {} · Cache read {}\nCache write {} · Output {}\nReasoning {} (part of output)",
        fmt::tokens(u.input),
        fmt::tokens(u.cache_read),
        fmt::tokens(u.cache_write + u.cache_write_1h),
        fmt::tokens(u.output),
        fmt::tokens(u.reasoning)
    )
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum ChartMode {
    #[default]
    Agents,
    Kinds,
    Cumulative,
    Heatmap,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Tab {
    Folders,
    Sessions,
    Models,
}

/// Date range of the exported card.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
enum ExportRange {
    #[default]
    View,
    Week,
    Month,
    Quarter,
    Year,
    All,
}

impl ExportRange {
    const ALL: [ExportRange; 6] = [
        ExportRange::View,
        ExportRange::Week,
        ExportRange::Month,
        ExportRange::Quarter,
        ExportRange::Year,
        ExportRange::All,
    ];
    fn label(self) -> &'static str {
        match self {
            ExportRange::View => "Current view",
            ExportRange::Week => "7 days",
            ExportRange::Month => "30 days",
            ExportRange::Quarter => "90 days",
            ExportRange::Year => "1 year",
            ExportRange::All => "All time",
        }
    }
    fn days(self) -> i32 {
        match self {
            ExportRange::Week => 7,
            ExportRange::Month => 30,
            ExportRange::Quarter => 90,
            ExportRange::Year => 365,
            _ => 0,
        }
    }
}

/// What the share card shows; remembered between exports.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct ExportOpts {
    range: ExportRange,
    cost: bool,
    models: bool,
    /// Agents left off the card (so agents added later default to shown).
    hidden: Vec<Provider>,
}

impl Default for ExportOpts {
    fn default() -> Self {
        ExportOpts {
            range: ExportRange::View,
            cost: true,
            models: true,
            hidden: Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
enum Hit {
    Agent(Agents),
    Google,
    ToggleClients,
    ClientsPage,
    Details(usize),
    DetailPage(i32),
    CloseDetails,
    HeatStep(i32),
    Csv,
    Client(Option<String>),
    Range(RangeKind),
    RangeStep(i32),
    Tab(Tab),
    Sort(SortKey),
    Folder(String),
    FolderMenu(usize),
    Check(usize),
    Delete(usize),
    MenuItem(usize),
    Refresh,
    Export,
    ThemeToggle,
    SettingsMenu,
    Chart(ChartMode),
    DeleteSelected,
    ClearSelection,
    ExportRange(ExportRange),
    ExportCost,
    ExportModels,
    ExportAgent(Provider),
    ExportSave,
    ExportCancel,
    UpdateInstall,
    UpdateCancel,
    /// Swallows clicks (menu body, selection bar background, read-only rows).
    Block,
}

impl Hit {
    fn clickable(&self) -> bool {
        !matches!(self, Hit::Block)
    }
}

enum MenuAction {
    Delete(Vec<usize>),
    Select(Vec<usize>),
    Open(String),
    Copy(String),
    Theme(theme::Base),
    Accent(Option<u32>),
    CustomAccent,
    CheckUpdate,
    AutoRefresh,
    Sources,
    #[cfg(target_os = "windows")]
    Elevate,
}

struct MenuItem {
    label: String,
    action: MenuAction,
    enabled: bool,
    danger: bool,
}

struct Menu {
    anchor: R,
    items: Vec<MenuItem>,
}

enum Deferred {
    Nothing,
    Confirm(Vec<usize>),
    Csv,
    Export,
    CustomAccent,
    #[cfg(target_os = "windows")]
    Elevate,
}

#[derive(Serialize, Deserialize)]
struct Settings {
    #[serde(default = "enabled")]
    auto_refresh: bool,
    #[serde(default)]
    clients_open: bool,
    range: RangeKind,
    tab: Tab,
    sort: SortKey,
    desc: bool,
    custom_from: i32,
    custom_to: i32,
    #[serde(default)]
    theme: theme::Base,
    #[serde(default)]
    accent: Option<u32>,
    #[serde(default)]
    chart: ChartMode,
    /// The dark theme the sun/moon toggle returns to.
    #[serde(default)]
    last_dark: theme::Base,
    #[serde(default)]
    export: ExportOpts,
}

#[derive(Default)]
struct Frame {
    hits: Vec<(R, Hit)>,
    tips: Vec<(R, String)>,
    bottom: i32,
}

impl Frame {
    fn hit(&mut self, r: R, clip: &R, h: Hit) {
        let r = r.intersect(clip);
        if !r.is_empty() {
            self.hits.push((r, h));
        }
    }
    fn tip(&mut self, r: R, clip: &R, text: String) {
        let r = r.intersect(clip);
        if !r.is_empty() {
            self.tips.push((r, text));
        }
    }
}

fn enabled() -> bool {
    true
}
struct App {
    #[cfg(target_os = "linux")]
    platform: linux::Platform,
    #[cfg(target_os = "windows")]
    hwnd: HWND,
    scale: f32,
    fonts: Fonts,
    canvas: Option<Canvas>,
    client: (i32, i32),

    sessions: Vec<Session>,

    price_sources: Vec<&'static str>,
    scanning: bool,
    scan_info: Option<(u64, usize, usize)>,
    notes: Vec<String>,

    range: RangeKind,
    range_offset: i32,
    custom: (i32, i32),
    agents: Agents,
    google_open: bool,
    clients_page: usize,
    clients_open: bool,
    auto_refresh: bool,
    confirming: bool,
    detail: Option<usize>,
    detail_page: usize,
    heat_offset: i32,
    previous: Option<[f64; 3]>,
    client_filter: Option<String>,
    query: String,
    tab: Tab,
    sort: SortKey,
    desc: bool,
    expanded: HashSet<String>,
    selected: HashSet<usize>,

    scroll: i32,
    /// Where the scroll is easing to.
    scroll_to: i32,
    scroll_tick: Option<std::time::Instant>,
    max_scroll: i32,
    /// Areas whose look depends on the mouse, from the last paint: moving the
    /// mouse repaints only when it enters or leaves one of them.
    hot_rects: std::cell::RefCell<Vec<R>>,
    tip_rects: Vec<R>,
    export: ExportOpts,
    export_open: bool,
    update: crate::update::UpdateHandle,
    /// The whole frame is assembled here and shown in one copy, so a scroll
    /// never shows half of one frame and half of the next. A device bitmap:
    /// it lives with the display driver, not in this process's memory.
    #[cfg(target_os = "windows")]
    back: Option<(HDC, HBITMAP, i32, i32)>,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
    mouse: (i32, i32),
    #[cfg(target_os = "windows")]
    tracking: bool,
    menu: Option<Menu>,
    toast: Option<String>,

    derived: Derived,
    dirty: bool,

    theme: theme::Base,
    last_dark: theme::Base,
    accent: Option<u32>,
    chart_mode: ChartMode,
    #[cfg(target_os = "windows")]
    admin: bool,
    /// The search box is a native child window, so it is hidden while a
    /// sidebar menu would sit underneath it.
    #[cfg(target_os = "windows")]
    search_hidden: bool,

    #[cfg(target_os = "windows")]
    search: HWND,
    #[cfg(target_os = "windows")]
    from_edit: HWND,
    #[cfg(target_os = "windows")]
    to_edit: HWND,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    #[cfg(target_os = "windows")]
    static FIELD_BRUSH: Cell<HBRUSH> = const { Cell::new(std::ptr::null_mut()) };
}

fn with_app<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

#[cfg(target_os = "windows")]
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[cfg(target_os = "windows")]
fn lo(l: isize) -> i32 {
    (l & 0xFFFF) as u16 as i16 as i32
}

#[cfg(target_os = "windows")]
fn hi(l: isize) -> i32 {
    ((l >> 16) & 0xFFFF) as u16 as i16 as i32
}

#[cfg(target_os = "windows")]
fn private_bytes() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut pmc: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
    pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut pmc as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
            pmc.cb,
        )
    };
    if ok != 0 {
        pmc.PrivateUsage as u64
    } else {
        0
    }
}

#[cfg(target_os = "linux")]
fn private_bytes() -> u64 {
    // Private pages only, like Windows PrivateUsage: VmRSS also counts every
    // shared GTK/Pango library page this process touches, inflating the number.
    let private = std::fs::read_to_string("/proc/self/smaps_rollup")
        .ok()
        .and_then(|rollup| {
            let mut total = 0u64;
            let mut seen = false;
            for line in rollup.lines() {
                let value = match line
                    .strip_prefix("Private_Clean:")
                    .or_else(|| line.strip_prefix("Private_Dirty:"))
                {
                    Some(v) => v,
                    None => continue,
                };
                if let Ok(kb) = value
                    .split_whitespace()
                    .next()
                    .unwrap_or("0")
                    .parse::<u64>()
                {
                    total = total.saturating_add(kb);
                    seen = true;
                }
            }
            seen.then_some(total)
        });
    if let Some(kb) = private {
        return kb.saturating_mul(1024);
    }
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status.lines().find_map(|line| {
                line.strip_prefix("VmRSS:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
        })
        .unwrap_or_default()
        .saturating_mul(1024)
}

impl App {
    #[cfg_attr(
        target_os = "windows",
        expect(
            clippy::too_many_arguments,
            reason = "Windows passes its existing window and edit handles separately"
        )
    )]
    fn new(
        settings: Option<&Settings>,
        base: theme::Base,
        accent: Option<u32>,
        scale: f32,
        #[cfg(target_os = "windows")] hwnd: HWND,
        #[cfg(target_os = "windows")] admin: bool,
        #[cfg(target_os = "windows")] search: HWND,
        #[cfg(target_os = "windows")] from_edit: HWND,
        #[cfg(target_os = "windows")] to_edit: HWND,
        #[cfg(target_os = "linux")] platform: linux::Platform,
    ) -> Self {
        let today = time::today();
        Self {
            #[cfg(target_os = "linux")]
            platform,
            #[cfg(target_os = "windows")]
            hwnd,
            scale,
            fonts: Fonts::new(scale),
            canvas: None,
            client: (0, 0),
            sessions: Vec::new(),

            price_sources: Vec::new(),
            scanning: false,
            scan_info: None,
            notes: Vec::new(),
            range: settings.map_or(RangeKind::M3, |s| s.range),
            range_offset: 0,
            custom: settings.map_or((today - 29, today), |s| (s.custom_from, s.custom_to)),
            agents: Agents::default(),
            google_open: false,
            clients_page: 0,
            clients_open: settings.is_some_and(|s| s.clients_open),
            auto_refresh: settings.is_none_or(|s| s.auto_refresh),
            confirming: false,
            detail: None,
            detail_page: 0,
            heat_offset: 0,
            previous: None,
            client_filter: None,
            query: String::new(),
            tab: settings.map_or(Tab::Folders, |s| s.tab),
            sort: settings.map_or(SortKey::Updated, |s| s.sort),
            desc: settings.is_none_or(|s| s.desc),
            expanded: HashSet::new(),
            selected: HashSet::new(),
            scroll: 0,
            max_scroll: 0,
            hits: Vec::new(),
            hover: None,
            mouse: (-1, -1),
            #[cfg(target_os = "windows")]
            tracking: false,
            menu: None,
            toast: None,
            derived: Derived::default(),
            dirty: true,
            theme: base,
            last_dark: settings.map_or(theme::Base::Midnight, |s| {
                if s.last_dark.is_dark() {
                    s.last_dark
                } else {
                    theme::Base::Midnight
                }
            }),
            accent,
            chart_mode: settings.map_or(ChartMode::Agents, |s| s.chart),
            #[cfg(target_os = "windows")]
            admin,
            #[cfg(target_os = "windows")]
            search_hidden: false,
            scroll_to: 0,
            scroll_tick: None,
            hot_rects: std::cell::RefCell::new(Vec::new()),
            tip_rects: Vec::new(),
            export: settings.map(|s| s.export.clone()).unwrap_or_default(),
            export_open: false,
            update: crate::update::UpdateHandle::new(),
            #[cfg(target_os = "windows")]
            back: None,
            #[cfg(target_os = "windows")]
            search,
            #[cfg(target_os = "windows")]
            from_edit,
            #[cfg(target_os = "windows")]
            to_edit,
        }
    }

    fn p<T: Into<f64>>(&self, v: T) -> i32 {
        (v.into() * self.scale as f64).round() as i32
    }

    fn side_w(&self) -> i32 {
        self.p(252)
    }

    fn header_h(&self) -> i32 {
        self.p(134)
    }

    fn main_x(&self) -> i32 {
        self.side_w() + self.p(28)
    }

    fn main_w(&self) -> i32 {
        self.client.0 - self.main_x() - self.p(28)
    }

    fn search_rect(&self) -> R {
        R::new(self.main_x(), self.p(84), self.p(300), self.p(34))
    }

    fn date_rects(&self) -> (R, R) {
        let s = self.search_rect();
        let a = R::new(s.right() + self.p(12), s.y, self.p(128), s.h);
        let b = R::new(a.right() + self.p(28), s.y, self.p(128), s.h);
        (a, b)
    }

    fn hot(&self, r: &R, clip: &R) -> bool {
        let v = r.intersect(clip);
        if !v.is_empty() {
            let mut h = self.hot_rects.borrow_mut();
            if h.len() < 4096 {
                h.push(v);
            }
        }
        self.menu.is_none()
            && !self.export_open
            && !self.update_modal_open()
            && v.contains(self.mouse.0, self.mouse.1)
    }

    fn update_modal_open(&self) -> bool {
        matches!(
            self.update.status(),
            crate::update::UpdateStatus::Available(_)
                | crate::update::UpdateStatus::Downloading { .. }
                | crate::update::UpdateStatus::Error(_)
                | crate::update::UpdateStatus::Restarting
        )
    }

    fn save_settings(&self) {
        store::write_json(
            "settings.json",
            &Settings {
                auto_refresh: self.auto_refresh,
                clients_open: self.clients_open,
                range: self.range,
                tab: self.tab,
                sort: self.sort,
                desc: self.desc,
                custom_from: self.custom.0,
                custom_to: self.custom.1,
                theme: self.theme,
                accent: self.accent,
                chart: self.chart_mode,
                last_dark: self.last_dark,
                export: self.export.clone(),
            },
        );
    }

    fn apply_theme(&mut self) {
        theme::set(theme::build(self.theme, self.accent));
        if self.theme.is_dark() {
            self.last_dark = self.theme;
        }
        #[cfg(target_os = "windows")]
        unsafe {
            style_window(self.hwnd);
            let old = FIELD_BRUSH
                .with(|b| b.replace(CreateSolidBrush(crate::canvas::colorref(th().field))));
            if !old.is_null() {
                DeleteObject(old);
            }
            RedrawWindow(
                self.hwnd,
                std::ptr::null(),
                std::ptr::null_mut(),
                RDW_INVALIDATE | RDW_ALLCHILDREN,
            );
        }
        #[cfg(target_os = "linux")]
        self.style_controls();
        self.save_settings();
    }

    fn open_settings_menu(&mut self) {
        let mark = |on: bool| if on { "✓  " } else { "     " };
        let mut items: Vec<MenuItem> = theme::Base::ALL
            .iter()
            .map(|b| MenuItem {
                label: format!("{}{}", mark(*b == self.theme), b.label()),
                action: MenuAction::Theme(*b),
                enabled: true,
                danger: false,
            })
            .collect();
        items.push(MenuItem {
            label: format!("{}Theme accent", mark(self.accent.is_none())),
            action: MenuAction::Accent(None),
            enabled: true,
            danger: false,
        });
        for (name, col) in theme::ACCENTS {
            items.push(MenuItem {
                label: format!("{}{name}", mark(self.accent == Some(col))),
                action: MenuAction::Accent(Some(col)),
                enabled: true,
                danger: false,
            });
        }
        let custom = self
            .accent
            .filter(|a| !theme::ACCENTS.iter().any(|(_, c)| c == a));
        items.push(MenuItem {
            label: match custom {
                Some(c) => format!("✓  Custom accent #{:06X}…", c & 0xFFFFFF),
                None => "     Custom accent…".to_string(),
            },
            action: MenuAction::CustomAccent,
            enabled: true,
            danger: false,
        });
        items.push(MenuItem {
            label: format!("{}Auto-refresh every minute", mark(self.auto_refresh)),
            action: MenuAction::AutoRefresh,
            enabled: true,
            danger: false,
        });
        items.push(MenuItem {
            label: "     Edit provider paths…".into(),
            action: MenuAction::Sources,
            enabled: true,
            danger: false,
        });
        items.push(MenuItem {
            label: format!("     Check for updates (v{})", env!("CARGO_PKG_VERSION")),
            action: MenuAction::CheckUpdate,
            enabled: !matches!(
                self.update.status(),
                crate::update::UpdateStatus::Checking
                    | crate::update::UpdateStatus::Downloading { .. }
            ),
            danger: false,
        });
        #[cfg(target_os = "windows")]
        items.push(MenuItem {
            label: if self.admin {
                "     Running as administrator".to_string()
            } else {
                "     Restart as administrator".to_string()
            },
            action: MenuAction::Elevate,
            enabled: !self.admin,
            danger: false,
        });
        let anchor = self
            .hits
            .iter()
            .find(|(_, h)| *h == Hit::SettingsMenu)
            .map(|(r, _)| *r)
            .unwrap_or_default();
        self.menu = Some(Menu { anchor, items });
        self.invalidate();
    }

    #[cfg(target_os = "windows")]
    fn invalidate(&self) {
        if self.hwnd.is_null() {
            return;
        }
        unsafe {
            InvalidateRect(self.hwnd, std::ptr::null(), 0);
        }
    }

    fn recompute(&mut self) {
        let (from, to) = derive::bounds_with_offset(
            self.range,
            self.range_offset,
            self.custom,
            time::today(),
            &self.sessions,
        );
        let filter = Filter {
            from,
            to,
            agents: self.agents,
            client: self.client_filter.as_deref(),
            query: &self.query,
            sort: self.sort,
            desc: self.desc,
        };
        if (self.derived.from, self.derived.to) != (from, to) {
            self.heat_offset = 0;
        }
        self.derived = derive::derive(&self.sessions, &filter);
        self.selected
            .retain(|id| self.derived.rows.iter().any(|row| row.idx == *id));
        self.previous = if self.range == RangeKind::All {
            None
        } else {
            let span = to - from + 1;
            let prev = derive::derive(
                &self.sessions,
                &Filter {
                    from: from - span,
                    to: from - 1,
                    ..filter
                },
            );
            Some([prev.total.total() as f64, prev.cost, prev.rows.len() as f64])
        };
        self.dirty = false;
    }

    /// Eases the view to `target` instead of jumping there.
    fn scroll_toward(&mut self, target: i32) {
        self.scroll_to = target.clamp(0, self.max_scroll);
        if self.scroll_tick.is_none() && self.scroll_to != self.scroll {
            self.scroll_tick = Some(std::time::Instant::now());
            #[cfg(target_os = "windows")]
            unsafe {
                SetTimer(self.hwnd, TIMER_SCROLL, 7, None);
            }
            #[cfg(target_os = "linux")]
            self.start_scroll_timer();
        }
    }

    fn scroll_step(&mut self) {
        let now = std::time::Instant::now();
        let dt = self
            .scroll_tick
            .map_or(16.0, |t| now.duration_since(t).as_secs_f32() * 1000.0)
            .min(50.0);
        self.scroll_tick = Some(now);
        let d = (self.scroll_to - self.scroll) as f32;
        let k = 1.0 - (-dt / SCROLL_TAU_MS).exp();
        let mut step = (d * k).round() as i32;
        if step == 0 {
            step = d.signum() as i32;
        }
        self.scroll += step;
        if (self.scroll_to - self.scroll).abs() <= 1 {
            self.scroll = self.scroll_to;
        }
        if self.scroll == self.scroll_to {
            self.scroll_tick = None;
            #[cfg(target_os = "windows")]
            unsafe {
                KillTimer(self.hwnd, TIMER_SCROLL);
            }
        }
        let (x, y) = self.mouse;
        self.hover = self.hit_at(x, y);
        self.invalidate();
    }

    fn toggle_clients(&mut self) {
        self.clients_open = !self.clients_open;
        self.clients_page = 0;
        if !self.clients_open {
            self.client_filter = None;
        }
    }

    fn auto_scan(&mut self) {
        if self.auto_refresh
            && !self.confirming
            && self.selected.is_empty()
            && self.menu.is_none()
            && !self.export_open
            && !self.update_modal_open()
            && self.detail.is_none()
        {
            self.start_scan();
        }
    }

    fn changed(&mut self) {
        self.dirty = true;
        self.invalidate();
    }

    #[cfg(target_os = "windows")]
    fn start_scan(&mut self) {
        if self.scanning || self.confirming {
            return;
        }
        self.scanning = true;
        let hwnd = self.hwnd as isize;
        std::thread::spawn(move || {
            let result = Box::into_raw(Box::new(scan::scan_all()));
            unsafe {
                if PostMessageW(hwnd as HWND, WM_SCAN_DONE, 0, result as isize) == 0 {
                    // Posting failed, so the window never took ownership.
                    drop(Box::from_raw(result));
                }
            }
        });
        self.invalidate();
    }

    fn apply_scan(&mut self, r: ScanResult) {
        self.scanning = false;
        self.hits.clear();
        self.hover = None;
        // An automatic scan may finish after a row was opened or checked.
        let resolve = |idx: usize| {
            self.sessions.get(idx).and_then(|old| {
                r.sessions
                    .iter()
                    .position(|new| crate::cleanup::unchanged(old, new))
            })
        };
        self.detail = self.detail.and_then(resolve);
        self.selected = self.selected.iter().filter_map(|id| resolve(*id)).collect();
        self.sessions = r.sessions;
        self.price_sources = r.pricing.sources;
        self.scan_info = Some((r.millis, r.parsed, r.cached));
        self.notes = r.notes;
        if let Some(note) = self
            .notes
            .iter()
            .find(|s| s.contains("sources.json"))
            .cloned()
        {
            self.show_toast(&note);
        }
        self.menu = None;
        self.changed();
    }

    #[cfg(target_os = "windows")]
    fn layout_edits(&self) {
        let fh = self.p(20);
        let s = self.search_rect();
        let (a, b) = self.date_rects();
        let place = |h: HWND, r: R, left: i32| unsafe {
            MoveWindow(
                h,
                r.x + left,
                r.y + (r.h - fh) / 2,
                r.w - left - self.p(10),
                fh,
                1,
            );
        };
        place(self.search, s, self.p(36));
        place(self.from_edit, a, self.p(12));
        place(self.to_edit, b, self.p(12));
        let show = if self.range == RangeKind::Custom {
            SW_SHOW
        } else {
            SW_HIDE
        };
        unsafe {
            ShowWindow(self.from_edit, show);
            ShowWindow(self.to_edit, show);
        }
    }

    #[cfg(target_os = "windows")]
    fn set_fonts(&mut self) {
        self.fonts = Fonts::new(self.scale);
        for h in [self.search, self.from_edit, self.to_edit] {
            unsafe {
                SendMessageW(h, WM_SETFONT, self.fonts.edit as usize, 1);
            }
        }
        self.layout_edits();
    }

    // ----- painting ------------------------------------------------------

    #[cfg(target_os = "windows")]
    fn paint(&mut self, hdc: HDC) {
        if self.dirty {
            self.recompute();
        }
        let hide = self.detail.is_some()
            || self.export_open
            || self.update_modal_open()
            || self
                .menu
                .as_ref()
                .is_some_and(|m| m.anchor.x < self.side_w());
        if hide != self.search_hidden {
            self.search_hidden = hide;
            let custom = self.range == RangeKind::Custom;
            unsafe {
                ShowWindow(self.search, if hide { SW_HIDE } else { SW_SHOW });
                ShowWindow(
                    self.from_edit,
                    if hide || !custom { SW_HIDE } else { SW_SHOW },
                );
                ShowWindow(
                    self.to_edit,
                    if hide || !custom { SW_HIDE } else { SW_SHOW },
                );
            }
        }
        let (w, h) = self.client;
        if w <= 0 || h <= 0 {
            return;
        }
        let strip = self.p(96).max(48);
        let mut c = self.canvas.take().unwrap_or_else(Canvas::new);
        c.ensure(w, strip);
        self.hot_rects.borrow_mut().clear();
        let target = self.back_buffer(hdc, w, h);
        let mut first: Option<Frame> = None;
        let mut y = 0;
        while y < h {
            let sh = strip.min(h - y);
            c.begin(y, sh);
            let mut f = Frame::default();
            self.draw(&mut c, &mut f);
            c.blit(target.unwrap_or(hdc));
            if first.is_none() {
                first = Some(f);
            }
            y += sh;
        }
        self.canvas = Some(c);
        if let Some(mem) = target {
            unsafe {
                BitBlt(hdc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
            }
        }
        if let Some(f) = first {
            self.hits = f.hits;
            self.tip_rects = f.tips.iter().map(|(r, _)| *r).collect();
            let content = f.bottom + self.scroll + self.p(28);
            self.max_scroll = (content - h).max(0);
            self.scroll_to = self.scroll_to.min(self.max_scroll);
            if self.scroll > self.max_scroll {
                self.scroll = self.max_scroll;
                self.invalidate();
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn back_buffer(&mut self, hdc: HDC, w: i32, h: i32) -> Option<HDC> {
        unsafe {
            if let Some((dc, bmp, bw, bh)) = self.back {
                if bw == w && bh == h {
                    return Some(dc);
                }
                DeleteDC(dc);
                DeleteObject(bmp);
                self.back = None;
            }
            let dc = CreateCompatibleDC(hdc);
            let bmp = CreateCompatibleBitmap(hdc, w, h);
            if dc.is_null() || bmp.is_null() {
                if !dc.is_null() {
                    DeleteDC(dc);
                }
                if !bmp.is_null() {
                    DeleteObject(bmp);
                }
                return None;
            }
            SelectObject(dc, bmp);
            self.back = Some((dc, bmp, w, h));
            Some(dc)
        }
    }

    fn draw(&self, c: &mut Canvas, f: &mut Frame) {
        let (w, h) = self.client;
        c.fill(R::new(0, 0, w, h), th().bg);
        self.sidebar(c, f);
        self.header(c, f);

        let clip = R::new(
            self.side_w(),
            self.header_h(),
            w - self.side_w(),
            h - self.header_h(),
        );
        c.set_clip(clip);
        let mut y = self.header_h() + self.p(6) - self.scroll;
        if self.sessions.is_empty() {
            let msg = if self.scanning {
                "Reading session logs…"
            } else {
                "No agent history found on this PC yet."
            };
            c.text(
                msg,
                R::new(self.main_x(), y + self.p(80), self.main_w(), self.p(24)),
                self.fonts.body,
                th().dim,
                CENTER,
            );
            if !self.scanning {
                let sub = "Agent Ledger reads Claude Code, Codex, OpenCode, Antigravity (app and CLI) and Gemini CLI logs from your user profile.";
                c.text(
                    sub,
                    R::new(self.main_x(), y + self.p(108), self.main_w(), self.p(20)),
                    self.fonts.small,
                    th().faint,
                    CENTER,
                );
            }
            f.bottom = y + self.p(140);
        } else {
            y = self.cards(c, f, y, &clip);
            y = self.breakdown(c, f, y + self.p(14), &clip);
            y = self.chart(c, f, y + self.p(14), &clip);
            y = self.table(c, f, y + self.p(14), &clip);
            if !self.selected.is_empty() {
                y += self.p(64);
            }
            f.bottom = y;
        }
        c.reset_clip();
        self.overlays(c, f);
    }

    fn sidebar(&self, c: &mut Canvas, f: &mut Frame) {
        let (_, h) = self.client;
        let sw = self.side_w();
        let full = R::new(0, 0, sw, h);
        c.fill(full, th().side);
        c.fill(R::new(sw - 1, 0, 1, h), th().line);
        let fo = &self.fonts;

        // Mark: three rising bars.
        let m = R::new(self.p(20), self.p(22), self.p(30), self.p(30));
        c.rrect(m, self.p(8) as f32, th().mark);
        let bw = self.p(5);
        for (i, (hh, col)) in [(9.0, 0xFF5E92F0), (15.0, 0xFF3FBF94), (20.0, 0xFFE08A5E)]
            .iter()
            .enumerate()
        {
            let bh = self.p(*hh);
            let x = m.x + self.p(6) + i as i32 * (bw + self.p(2));
            c.rrect(
                R::new(x, m.bottom() - self.p(5) - bh, bw, bh),
                1.5 * self.scale,
                *col,
            );
        }
        c.text(
            "Agent Ledger",
            R::new(self.p(60), self.p(20), sw - self.p(136), self.p(20)),
            fo.body_sb,
            th().text,
            LEFT,
        );
        let gear = R::new(sw - self.p(44), self.p(21), self.p(30), self.p(30));
        let sun = R::new(gear.x - self.p(32), gear.y, gear.w, gear.h);
        for (r, icon, hit, tip) in [
            (
                sun,
                if th().dark { IC_SUN } else { IC_MOON },
                Hit::ThemeToggle,
                if th().dark {
                    "Switch to light mode"
                } else {
                    "Switch to dark mode"
                },
            ),
            (gear, IC_GEAR, Hit::SettingsMenu, SETTINGS_TIP),
        ] {
            let open =
                hit == Hit::SettingsMenu && self.menu.as_ref().is_some_and(|m| m.anchor == r);
            if self.hot(&r, &full) || open {
                c.rrect(r, self.p(8) as f32, th().hover);
            }
            c.text(
                icon,
                r,
                fo.icon_sm,
                if open { th().text } else { th().dim },
                CENTER,
            );
            f.hit(r, &full, hit);
            f.tip(r, &full, tip.to_string());
        }
        let sub = if self.scanning {
            "Reading logs…".to_string()
        } else if let Some((ms, parsed, _)) = self.scan_info {
            format!(
                "{} · {:.1} s{}",
                fmt::plural(self.sessions.len(), "session", "sessions"),
                ms as f64 / 1000.0,
                if parsed == 0 { " · cached" } else { "" }
            )
        } else {
            String::new()
        };
        c.text(
            &sub,
            R::new(self.p(60), self.p(39), sw - self.p(136), self.p(16)),
            fo.tiny,
            th().faint,
            LEFT,
        );

        let d = &self.derived;
        let mut y = self.p(80);
        c.text(
            "AGENTS",
            R::new(self.p(22), y, sw, self.p(16)),
            fo.cap,
            th().faint,
            LEFT,
        );
        y += self.p(22);
        let google = Agents::google();
        let mut rows = vec![(Agents::default(), "All agents", th().text, d.all, false)];
        let mut group = derive::Agg::default();
        for p in Provider::ALL {
            let a = d.providers[p.index()];
            if google.includes(p) {
                group.usage.add(&a.usage);
                group.cost += a.cost;
                group.sessions += a.sessions;
            } else if a.sessions > 0 || self.agents.selected(Agents::only(p)) {
                rows.push((Agents::only(p), p.label(), p.color(), a, false));
            }
        }
        if group.sessions > 0
            || Provider::ALL
                .into_iter()
                .any(|p| google.includes(p) && self.agents.selected(Agents::only(p)))
        {
            rows.push((google, "Google", theme::google_color(), group, false));
            if self.google_open {
                for p in Provider::ALL.into_iter().filter(|p| google.includes(*p)) {
                    let a = d.providers[p.index()];
                    if a.sessions > 0 || self.agents.selected(Agents::only(p)) {
                        rows.push((Agents::only(p), p.label(), p.color(), a, true));
                    }
                }
            }
        }
        let row_h = ((h - self.p(265) - y) / rows.len() as i32).clamp(self.p(25), self.p(48));
        for (key, label, color, agg, child) in rows {
            let inset = if child { self.p(22) } else { self.p(10) };
            let r = R::new(inset, y, sw - inset - self.p(10), row_h - self.p(2));
            let selected = self.agents.selected(key);
            if self.hot(&r, &full) || selected {
                c.rrect(
                    r,
                    self.p(7) as f32,
                    if selected { th().sel } else { th().hover },
                );
            }
            let two = row_h >= self.p(42);
            let line = R::new(
                r.x + self.p(27),
                r.y + if two { self.p(2) } else { 0 },
                r.w - self.p(104),
                if two { self.p(20) } else { r.h },
            );
            let cy = line.y + line.h / 2;
            c.circle(r.x + self.p(14), cy, self.p(5), color);
            if selected {
                c.circle(r.x + self.p(14), cy, self.p(2), th().sel);
            }
            let arrow = if key == google { self.p(20) } else { 0 };
            c.text(
                label,
                line,
                fo.small_md,
                if selected { th().accent } else { th().text },
                LEFT,
            );
            c.text(
                &fmt::tokens(agg.usage.total()),
                R::new(
                    line.right(),
                    line.y,
                    r.right() - line.right() - arrow - self.p(9),
                    line.h,
                ),
                fo.small,
                th().dim,
                RIGHT,
            );
            let sub = format!(
                "{} · {}",
                fmt::cost(agg.cost),
                fmt::plural(agg.sessions as usize, "session", "sessions")
            );
            if two {
                c.text(
                    &sub,
                    R::new(line.x, r.y + self.p(21), r.w - self.p(38), self.p(16)),
                    fo.tiny,
                    th().faint,
                    LEFT,
                );
            }
            f.hit(r, &full, Hit::Agent(key));
            f.tip(
                r,
                &full,
                format!(
                    "{}\n{}\nClick to add or remove this agent",
                    if key == google {
                        "Antigravity + Gemini"
                    } else {
                        label
                    },
                    sub
                ),
            );
            if key == google {
                let a = R::new(r.right() - arrow, y, arrow, r.h);
                c.text(
                    if self.google_open { "−" } else { "+" },
                    a,
                    fo.body_sb,
                    th().dim,
                    CENTER,
                );
                f.hit(a, &full, Hit::Google);
            }
            y += row_h;
        }

        y += self.p(10);
        let toggle = R::new(self.p(10), y, sw - self.p(20), self.p(34));
        if self.hot(&toggle, &full) {
            c.rrect(toggle, self.p(7) as f32, th().hover);
        }
        let track = R::new(
            toggle.right() - self.p(49),
            toggle.y + self.p(8),
            self.p(36),
            self.p(18),
        );
        let on = self.clients_open;
        c.rrect(
            track,
            track.h as f32 / 2.0,
            if on {
                th().accent
            } else {
                theme::blend(th().line, th().dim, 0.32)
            },
        );
        let radius = track.h / 2;
        c.circle(
            if on {
                track.right() - radius
            } else {
                track.x + radius
            },
            track.y + radius,
            radius - self.p(3),
            if on && th().dark { th().bg } else { 0xFFFFFFFF },
        );
        c.text(
            "Clients",
            R::new(self.p(23), y, self.p(70), toggle.h),
            fo.body_md,
            th().text,
            LEFT,
        );
        f.hit(toggle, &full, Hit::ToggleClients);
        f.tip(
            toggle,
            &full,
            if on {
                "Hide clients and clear the client filter"
            } else {
                "Show client filters, including T3 Code"
            }
            .into(),
        );
        y += self.p(37);
        if on && (!d.clients.is_empty() || self.client_filter.is_some()) {
            let mut clients = d.clients.clone();
            if let Some(name) = &self.client_filter {
                if !clients.iter().any(|(n, _)| n == name) {
                    clients.insert(0, (name.clone(), 0));
                }
            }
            let capacity = ((h - self.p(94) - y) / self.p(27)).max(1) as usize;
            let pages = clients.len().div_ceil(capacity).max(1);
            let page = self.clients_page % pages;
            if pages > 1 {
                let next = R::new(self.p(94), toggle.y, track.x - self.p(102), toggle.h);
                if self.hot(&next, &full) {
                    c.rrect(next, self.p(6) as f32, th().sel);
                }
                c.text(
                    &format!("More {}/{} ›", page + 1, pages),
                    next,
                    fo.tiny,
                    th().accent,
                    CENTER,
                );
                f.hit(next, &full, Hit::ClientsPage);
            }
            for (name, n) in clients.iter().skip(page * capacity).take(capacity) {
                let r = R::new(self.p(10), y, sw - self.p(20), self.p(26));
                let selected = self.client_filter.as_ref() == Some(name);
                if self.hot(&r, &full) || selected {
                    c.rrect(
                        r,
                        self.p(7) as f32,
                        if selected { th().sel } else { th().hover },
                    );
                }
                c.text(
                    name,
                    R::new(r.x + self.p(14), r.y, r.w - self.p(60), r.h),
                    fo.small,
                    if selected { th().text } else { th().dim },
                    LEFT,
                );
                c.text(
                    &n.to_string(),
                    R::new(r.right() - self.p(52), r.y, self.p(40), r.h),
                    fo.tiny,
                    th().faint,
                    RIGHT,
                );
                f.hit(
                    r,
                    &full,
                    Hit::Client(if selected { None } else { Some(name.clone()) }),
                );
                y += self.p(27);
            }
        }

        // Bottom actions.
        let bx = self.p(16);
        let bw = sw - self.p(32);
        let export = R::new(bx, h - self.p(86), bw - self.p(72), self.p(36));
        let csv = R::new(export.right() + self.p(6), export.y, self.p(66), export.h);
        c.panel(
            csv,
            self.p(9) as f32,
            if self.hot(&csv, &full) {
                th().hover
            } else {
                th().side
            },
            th().line,
        );
        c.text("CSV", csv, fo.small_md, th().accent, CENTER);
        f.hit(csv, &full, Hit::Csv);
        f.tip(
            csv,
            &full,
            "Export filtered sessions with titles and folder paths".into(),
        );
        let hot = self.hot(&export, &full);
        c.panel(
            export,
            self.p(9) as f32,
            if hot { th().primary_hot } else { th().primary },
            th().primary_line,
        );
        let label = "Export image";
        let tw = c.measure(label, fo.small_md) + self.p(24);
        let x0 = export.x + (export.w - tw) / 2;
        c.text(
            IC_SHARE,
            R::new(x0, export.y, self.p(18), export.h),
            fo.icon_sm,
            th().accent,
            LEFT,
        );
        c.text(
            label,
            R::new(x0 + self.p(24), export.y, tw, export.h),
            fo.small_md,
            th().text,
            LEFT,
        );
        f.hit(export, &full, Hit::Export);
        let mem = format!(
            "Memory {} · {}",
            fmt::bytes(private_bytes()),
            if self.auto_refresh {
                "Auto-refresh 1m"
            } else {
                "Manual refresh"
            }
        );
        c.text(
            &mem,
            R::new(bx, h - self.p(40), bw, self.p(16)),
            fo.tiny,
            th().faint,
            LEFT,
        );
        let src = format!("Prices: {}", self.price_sources.join(" + "));
        c.text(
            &src,
            R::new(bx, h - self.p(24), bw, self.p(16)),
            fo.tiny,
            th().faint,
            LEFT,
        );
    }

    fn segmented(
        &self,
        c: &mut Canvas,
        f: &mut Frame,
        right: i32,
        y: i32,
        items: &[(String, Hit, bool)],
        clip: &R,
    ) -> R {
        let fo = &self.fonts;
        let widths: Vec<i32> = items
            .iter()
            .map(|(l, _, _)| c.measure(l, fo.small_md) + self.p(24))
            .collect();
        let total: i32 = widths.iter().sum::<i32>() + self.p(6);
        let box_ = R::new(right - total, y, total, self.p(34));
        c.panel(box_, self.p(10) as f32, th().field, th().line);
        let full = *clip;
        let mut x = box_.x + self.p(3);
        for ((label, hit, selected), w) in items.iter().zip(widths) {
            let r = R::new(x, box_.y + self.p(3), w, box_.h - self.p(6));
            if *selected {
                c.rrect(r, self.p(7) as f32, th().sel);
            } else if self.hot(&r, &full) {
                c.rrect(r, self.p(7) as f32, th().hover);
            }
            c.text(
                label,
                r,
                fo.small_md,
                if *selected { th().text } else { th().dim },
                CENTER,
            );
            f.hit(r, &full, hit.clone());
            x += w;
        }
        box_
    }

    fn range_bar(&self, c: &mut Canvas, f: &mut Frame, right: i32, y: i32, clip: &R) -> R {
        let fo = &self.fonts;
        let full = *clip;
        let arrow_w = self.p(22);
        let widths: Vec<i32> = RangeKind::ALL
            .iter()
            .map(|r| {
                let lw = c.measure(r.label(), fo.small_md);
                if *r == self.range && r.steppable() {
                    arrow_w * 2 + lw + self.p(12)
                } else {
                    lw + self.p(22)
                }
            })
            .collect();
        let total: i32 = widths.iter().sum::<i32>() + self.p(6);
        let box_ = R::new(right - total, y, total, self.p(34));
        c.panel(box_, self.p(10) as f32, th().field, th().line);
        let mut x = box_.x + self.p(3);
        for (rk, w) in RangeKind::ALL.iter().zip(widths) {
            let r = R::new(x, box_.y + self.p(3), w, box_.h - self.p(6));
            let selected = *rk == self.range;
            if selected && rk.steppable() {
                c.rrect(r, self.p(7) as f32, th().sel);
                let prev = R::new(r.x, r.y, arrow_w, r.h);
                let next = R::new(r.right() - arrow_w, r.y, arrow_w, r.h);
                let mid = R::new(prev.right(), r.y, r.w - arrow_w * 2, r.h);
                let unit = if *rk == RangeKind::W1 { "week" } else { "day" };
                let current_tip = if *rk == RangeKind::W1 {
                    "Back to this week"
                } else {
                    "Back to today"
                };

                if self.hot(&prev, &full) {
                    c.rrect(prev, self.p(6) as f32, th().hover);
                }
                c.text(IC_LEFT, prev, fo.icon_sm, th().text, CENTER);
                f.hit(prev, &full, Hit::RangeStep(-1));
                f.tip(prev, &full, format!("Previous {unit}"));

                if self.range_offset < 0 && self.hot(&mid, &full) {
                    c.rrect(mid, self.p(5) as f32, th().hover);
                }
                c.text(rk.label(), mid, fo.small_md, th().text, CENTER);
                f.hit(mid, &full, Hit::Range(*rk));
                if self.range_offset < 0 {
                    f.tip(mid, &full, current_tip.to_string());
                }

                let can_next = self.range_offset < 0;
                if can_next && self.hot(&next, &full) {
                    c.rrect(next, self.p(6) as f32, th().hover);
                }
                c.text(
                    IC_RIGHT,
                    next,
                    fo.icon_sm,
                    if can_next { th().text } else { th().faint },
                    CENTER,
                );
                if can_next {
                    f.hit(next, &full, Hit::RangeStep(1));
                    f.tip(next, &full, format!("Next {unit}"));
                }
            } else {
                if selected {
                    c.rrect(r, self.p(7) as f32, th().sel);
                } else if self.hot(&r, &full) {
                    c.rrect(r, self.p(7) as f32, th().hover);
                }
                c.text(
                    rk.label(),
                    r,
                    fo.small_md,
                    if selected { th().text } else { th().dim },
                    CENTER,
                );
                f.hit(r, &full, Hit::Range(*rk));
            }
            x += w;
        }
        box_
    }

    fn header(&self, c: &mut Canvas, f: &mut Frame) {
        let fo = &self.fonts;
        let d = &self.derived;
        let x = self.main_x();
        let right = x + self.main_w();
        let full = R::new(0, 0, self.client.0, self.client.1);
        let refresh = R::new(right - self.p(124), self.p(24), self.p(124), self.p(34));
        let ranges = self.range_bar(c, f, refresh.x - self.p(12), refresh.y, &full);
        let title_w = (ranges.x - x - self.p(12)).max(0);
        let hot = self.hot(&refresh, &full);
        let bg = if self.scanning {
            th().primary
        } else if hot {
            theme::blend(th().accent, th().text, 0.15)
        } else {
            th().accent
        };
        let ink = if self.scanning {
            th().text
        } else if (bg >> 16 & 255) * 299 + (bg >> 8 & 255) * 587 + (bg & 255) * 114 > 145000 {
            0xFF0D1117
        } else {
            0xFFFFFFFF
        };
        c.rrect(refresh, self.p(9) as f32, bg);
        c.text(
            IC_REFRESH,
            R::new(refresh.x + self.p(12), refresh.y, self.p(18), refresh.h),
            fo.icon_sm,
            ink,
            LEFT,
        );
        c.text(
            if self.scanning {
                "Refreshing…"
            } else {
                "Refresh"
            },
            R::new(
                refresh.x + self.p(36),
                refresh.y,
                refresh.w - self.p(40),
                refresh.h,
            ),
            fo.small_md,
            ink,
            LEFT,
        );
        if !self.scanning {
            c.text(
                "F5",
                R::new(
                    refresh.right() - self.p(31),
                    refresh.y,
                    self.p(20),
                    refresh.h,
                ),
                fo.tiny,
                ink,
                RIGHT,
            );
        }
        f.hit(
            refresh,
            &full,
            if self.scanning {
                Hit::Block
            } else {
                Hit::Refresh
            },
        );
        f.tip(
            refresh,
            &full,
            if self.scanning {
                "Checking local session logs…"
            } else {
                "Rescan all local session logs (F5)"
            }
            .into(),
        );
        let mut title = self.agents.title();
        if let Some(cl) = &self.client_filter {
            title = format!("{title} · {cl}");
        }
        c.text(
            &title,
            R::new(x, self.p(20), title_w, self.p(30)),
            fo.h1,
            th().text,
            LEFT,
        );
        let sub = self.range.subtitle(self.range_offset, d.from, d.to);
        c.text(
            &sub,
            R::new(x, self.p(51), title_w, self.p(18)),
            fo.small,
            th().faint,
            LEFT,
        );

        f.tip(
            R::new(x, self.p(20), title_w, self.p(49)),
            &full,
            format!("{title}\n{sub}"),
        );

        let s = self.search_rect();
        c.panel(s, self.p(9) as f32, th().field, th().line);
        c.text(
            IC_SEARCH,
            R::new(s.x + self.p(12), s.y, self.p(18), s.h),
            fo.icon_sm,
            th().faint,
            LEFT,
        );
        if self.range == RangeKind::Custom {
            let (a, b) = self.date_rects();
            c.panel(a, self.p(9) as f32, th().field, th().line);
            c.panel(b, self.p(9) as f32, th().field, th().line);
            c.text(
                "to",
                R::new(a.right(), a.y, b.x - a.right(), a.h),
                fo.small,
                th().faint,
                CENTER,
            );
        }

        let n = |v: usize| {
            if v > 0 {
                format!(" {v}")
            } else {
                String::new()
            }
        };
        let tabs = [
            (
                format!("Folders{}", n(d.folders.len())),
                Hit::Tab(Tab::Folders),
                self.tab == Tab::Folders,
            ),
            (
                format!("Sessions{}", n(d.rows.len())),
                Hit::Tab(Tab::Sessions),
                self.tab == Tab::Sessions,
            ),
            (
                format!("Models{}", n(d.models.len())),
                Hit::Tab(Tab::Models),
                self.tab == Tab::Models,
            ),
        ];
        self.segmented(c, f, right, s.y, &tabs, &full);
        c.fill(
            R::new(
                self.side_w(),
                self.header_h() - 1,
                self.client.0 - self.side_w(),
                1,
            ),
            th().line,
        );
    }

    fn cards(&self, c: &mut Canvas, f: &mut Frame, y: i32, clip: &R) -> i32 {
        let fo = &self.fonts;
        let d = &self.derived;
        let gap = self.p(12);
        let w = (self.main_w() - 3 * gap) / 4;
        let h = self.p(if self.previous.is_some() { 125 } else { 104 });
        let t = d.total;
        let cost_sub = d
            .coverage()
            .map(|pct| {
                format!(
                    "{pct:.1}% priced · {} unpriced",
                    fmt::tokens(d.unpriced_tokens)
                )
            })
            .unwrap_or_else(|| "No token usage".into());
        let cards = [
            (
                "Tokens",
                fmt::tokens(t.total()),
                format!(
                    "in {} · out {} · cache {}",
                    fmt::tokens(t.input),
                    fmt::tokens(t.output),
                    fmt::tokens(t.cache())
                ),
                th().accent,
            ),
            ("API cost estimate", fmt::cost(d.cost), cost_sub, th().good),
            (
                "Sessions",
                fmt::group(d.rows.len() as u64),
                format!(
                    "{} · {} active days",
                    fmt::plural(d.folders.len(), "folder", "folders"),
                    d.active_days
                ),
                Provider::ClaudeCode.color(),
            ),
            (
                "On disk",
                fmt::bytes(d.bytes),
                "logs, checkpoints and tool output".to_string(),
                Provider::Antigravity.color(),
            ),
        ];
        for (i, (label, value, sub, tint)) in cards.iter().enumerate() {
            let r = R::new(self.main_x() + i as i32 * (w + gap), y, w, h);
            if !c.visible(&r) {
                continue;
            }
            c.panel(r, self.p(12) as f32, th().card, th().line);
            c.rrect(
                R::new(r.x + self.p(16), r.y + self.p(19), self.p(6), self.p(6)),
                3.0 * self.scale,
                *tint,
            );
            c.text(
                label,
                R::new(
                    r.x + self.p(28),
                    r.y + self.p(13),
                    r.w - self.p(40),
                    self.p(18),
                ),
                fo.small_md,
                th().dim,
                LEFT,
            );
            c.text(
                value,
                R::new(
                    r.x + self.p(16),
                    r.y + self.p(36),
                    r.w - self.p(32),
                    self.p(36),
                ),
                fo.num,
                th().text,
                LEFT,
            );
            c.text(
                sub,
                R::new(
                    r.x + self.p(16),
                    r.y + self.p(75),
                    r.w - self.p(32),
                    self.p(16),
                ),
                fo.tiny,
                th().faint,
                LEFT,
            );
            if let Some(prev) = self.previous {
                let text = if i == 3 {
                    "Current file sizes".to_string()
                } else {
                    let current = [t.total() as f64, d.cost, d.rows.len() as f64][i];
                    let change = if prev[i] > 0.0 {
                        format!("{:+.1}%", 100.0 * (current / prev[i] - 1.0))
                    } else if current > 0.0 {
                        "New".into()
                    } else {
                        "0%".into()
                    };
                    format!("{change} vs prior {}d", d.to - d.from + 1)
                };
                c.text(
                    &text,
                    R::new(
                        r.x + self.p(16),
                        r.y + self.p(96),
                        r.w - self.p(32),
                        self.p(17),
                    ),
                    fo.tiny,
                    th().dim,
                    LEFT,
                );
            }
            if i == 1 {
                f.tip(
                    r,
                    clip,
                    format!(
                        "Tool-reported: {}\nList-price estimate: {}\nUnpriced tokens: {}",
                        fmt::cost(d.reported_cost),
                        fmt::cost((d.cost - d.reported_cost).max(0.0)),
                        fmt::tokens(d.unpriced_tokens),
                    ),
                );
            }
        }
        y + h
    }

    fn breakdown(&self, c: &mut Canvas, f: &mut Frame, y: i32, clip: &R) -> i32 {
        let fo = &self.fonts;
        let t = self.derived.total;
        // Drawn even when off this strip: click targets come from the first strip.
        let card = R::new(self.main_x(), y, self.main_w(), self.p(100));
        c.panel(card, self.p(12) as f32, th().card, th().line);
        c.text(
            "Token breakdown",
            R::new(
                card.x + self.p(18),
                card.y + self.p(12),
                self.p(240),
                self.p(20),
            ),
            fo.body_sb,
            th().text,
            LEFT,
        );
        let total = t.total();
        let note = "Cached input counts as cache read · reasoning is part of output";
        c.text(
            note,
            R::new(
                card.x + self.p(240),
                card.y + self.p(12),
                card.w - self.p(258),
                self.p(20),
            ),
            fo.tiny,
            th().faint,
            RIGHT,
        );

        let bar = R::new(
            card.x + self.p(18),
            card.y + self.p(42),
            card.w - self.p(36),
            self.p(8),
        );
        c.rrect(bar, self.p(4) as f32, th().line);
        let k = kinds(&t);
        if total > 0 {
            // Cumulative runs drawn longest first, so only the ends are rounded.
            let mut acc = 0u64;
            let ends: Vec<i32> = k
                .iter()
                .map(|v| {
                    acc += v;
                    ((acc as f64 / total as f64) * bar.w as f64).round() as i32
                })
                .collect();
            for i in (0..4).rev() {
                if k[i] > 0 {
                    c.rrect(
                        R::new(bar.x, bar.y, ends[i].max(self.p(4)), bar.h),
                        self.p(4) as f32,
                        KIND_COLORS[i],
                    );
                }
            }
        }
        let mut items: Vec<(String, u32, u64, String)> = (0..4)
            .map(|i| {
                let pct = if total > 0 {
                    k[i] as f64 * 100.0 / total as f64
                } else {
                    0.0
                };
                (
                    KIND_NAMES[i].to_string(),
                    KIND_COLORS[i],
                    k[i],
                    format!("{pct:.1}%"),
                )
            })
            .collect();
        items.push((
            "Reasoning".to_string(),
            KIND_COLORS[3],
            t.reasoning,
            if t.output > 0 {
                format!(
                    "{:.0}% of output",
                    t.reasoning as f64 * 100.0 / t.output as f64
                )
            } else {
                "—".to_string()
            },
        ));
        let cw = (card.w - self.p(36)) / items.len() as i32;
        for (i, (name, col, v, pct)) in items.iter().enumerate() {
            let x = card.x + self.p(18) + i as i32 * cw;
            let r = R::new(x, card.y + self.p(58), cw - self.p(8), self.p(36));
            c.circle(x + self.p(4), r.y + self.p(9), self.p(4), *col);
            if i == 4 {
                c.circle(x + self.p(4), r.y + self.p(9), self.p(2), th().card);
            }
            c.text(
                name,
                R::new(x + self.p(14), r.y, r.w - self.p(14), self.p(18)),
                fo.tiny,
                th().dim,
                LEFT,
            );
            let vs = fmt::tokens(*v);
            let vw = c.measure(&vs, fo.body_sb);
            c.text(
                &vs,
                R::new(x + self.p(14), r.y + self.p(17), vw + 2, self.p(20)),
                fo.body_sb,
                th().text,
                LEFT,
            );
            c.text(
                pct,
                R::new(
                    x + self.p(20) + vw,
                    r.y + self.p(18),
                    (r.w - vw - self.p(20)).max(0),
                    self.p(20),
                ),
                fo.tiny,
                th().faint,
                LEFT,
            );
            f.tip(r, clip, format!("{name}\n{} tokens", fmt::group(*v)));
        }
        card.bottom()
    }

    fn chart(&self, c: &mut Canvas, f: &mut Frame, y: i32, clip: &R) -> i32 {
        let fo = &self.fonts;
        let d = &self.derived;
        // Drawn even when off this strip: click targets come from the first strip.
        let card = R::new(self.main_x(), y, self.main_w(), self.p(220));
        c.panel(card, self.p(12) as f32, th().card, th().line);
        let mode = self.chart_mode;
        let per_label = match d.bar_days {
            1 => "per day".to_string(),
            7 => "per week".to_string(),
            n => format!("per {n} days"),
        };
        let title = match mode {
            ChartMode::Heatmap => "Daily activity".into(),
            ChartMode::Cumulative => "Running total".to_string(),
            _ => format!("Tokens {per_label}"),
        };
        c.text(
            &title,
            R::new(
                card.x + self.p(18),
                card.y + self.p(16),
                self.p(200),
                self.p(20),
            ),
            fo.body_sb,
            th().text,
            LEFT,
        );
        let modes = [
            (
                "By agent".to_string(),
                Hit::Chart(ChartMode::Agents),
                mode == ChartMode::Agents,
            ),
            (
                "By type".to_string(),
                Hit::Chart(ChartMode::Kinds),
                mode == ChartMode::Kinds,
            ),
            (
                "Heatmap".to_string(),
                Hit::Chart(ChartMode::Heatmap),
                mode == ChartMode::Heatmap,
            ),
            (
                "Progress".to_string(),
                Hit::Chart(ChartMode::Cumulative),
                mode == ChartMode::Cumulative,
            ),
        ];
        let seg = self.segmented(
            c,
            f,
            card.right() - self.p(12),
            card.y + self.p(10),
            &modes,
            clip,
        );

        if mode == ChartMode::Heatmap {
            self.heatmap(c, f, card, clip);
            return card.bottom();
        }
        // Keep every active provider visible, even when the Google group is collapsed.
        let mut legend: Vec<(String, u32)> = Vec::new();
        match mode {
            ChartMode::Heatmap => unreachable!(),
            ChartMode::Agents => {
                let mut per = [0u64; crate::model::PROVIDERS];
                for b in &d.bars {
                    for (i, t) in b.tokens.iter().enumerate() {
                        per[i] += t;
                    }
                }
                legend.extend(
                    Provider::ALL
                        .iter()
                        .filter(|p| per[p.index()] > 0)
                        .map(|p| (p.label().to_string(), p.color())),
                );
            }
            ChartMode::Kinds => {
                legend.extend((0..4).map(|i| (KIND_NAMES[i].to_string(), KIND_COLORS[i])))
            }
            ChartMode::Cumulative => {
                let total: u64 = d.bars.iter().map(|b| b.total()).sum();
                legend.push((
                    format!("{} tokens in range", fmt::tokens(total)),
                    th().accent,
                ));
            }
        }
        let width: i32 = legend
            .iter()
            .map(|(label, _)| c.measure(label, fo.tiny) + self.p(28))
            .sum();
        let separate = width > seg.x - card.x - self.p(216);
        let mut lx = if separate {
            card.x + self.p(18)
        } else {
            seg.x - width
        };
        let mut ly = card.y + self.p(if separate { 47 } else { 17 });
        let mut extra = if separate { self.p(22) } else { 0 };
        for (label, col) in &legend {
            let tw = c.measure(label, fo.tiny);
            if lx + tw + self.p(26) > card.right() {
                lx = card.x + self.p(18);
                ly += self.p(20);
                extra += self.p(20);
            }
            c.circle(lx + self.p(5), ly + self.p(10), self.p(4), *col);
            c.text(
                label,
                R::new(lx + self.p(14), ly, tw + 2, self.p(20)),
                fo.tiny,
                th().dim,
                LEFT,
            );
            lx += tw + self.p(28);
        }
        let plot = R::new(
            card.x + self.p(18),
            card.y + self.p(56) + extra,
            card.w - self.p(36) - self.p(44),
            card.h - self.p(56) - self.p(36) - extra,
        );
        let mut running = Vec::with_capacity(d.bars.len());
        let mut acc = 0u64;
        for b in &d.bars {
            acc += b.total();
            running.push(acc);
        }
        let max = if mode == ChartMode::Cumulative {
            acc
        } else {
            d.bars.iter().map(|b| b.total()).max().unwrap_or(0)
        };
        for i in 0..=3 {
            let gy = plot.bottom() - plot.h * i / 3;
            c.fill(
                R::new(plot.x, gy, plot.w, 1),
                if i == 0 {
                    th().line
                } else {
                    alpha(th().line, 140)
                },
            );
            if i > 0 && max > 0 {
                let v = max * i as u64 / 3;
                c.text(
                    &fmt::tokens(v),
                    R::new(
                        plot.right() + self.p(6),
                        gy - self.p(8),
                        self.p(44),
                        self.p(16),
                    ),
                    fo.tiny,
                    th().faint,
                    LEFT,
                );
            }
        }
        if max == 0 {
            c.text(
                "No token activity in this range",
                plot,
                fo.small,
                th().faint,
                CENTER,
            );
        }
        let n = d.bars.len().max(1);
        let slot = plot.w as f32 / n as f32;
        let bw = ((slot * 0.68).round() as i32).clamp(1, self.p(22));
        if mode == ChartMode::Cumulative && max > 0 {
            // Area under a line through each bar's centre.
            let yv =
                |v: u64| plot.bottom() - ((v as f64 / max as f64) * plot.h as f64).round() as i32;
            let pts: Vec<(f32, i32)> = running
                .iter()
                .enumerate()
                .map(|(i, v)| (plot.x as f32 + (i as f32 + 0.5) * slot, yv(*v)))
                .collect();
            let thick = self.p(2).max(2);
            let mut prev_y = pts.first().map_or(plot.bottom(), |p| p.1);
            let mut j = 0;
            for x in plot.x..plot.right() {
                let fx = x as f32 + 0.5;
                while j < pts.len() && pts[j].0 < fx {
                    j += 1;
                }
                let y = if j == 0 {
                    pts[0].1
                } else if j >= pts.len() {
                    pts[pts.len() - 1].1
                } else {
                    let (a, b) = (pts[j - 1], pts[j]);
                    let t = (fx - a.0) / (b.0 - a.0).max(1.0);
                    (a.1 as f32 + (b.1 - a.1) as f32 * t).round() as i32
                };
                c.fill(
                    R::new(x, y, 1, plot.bottom() - y),
                    alpha(th().accent, if th().dark { 46 } else { 38 }),
                );
                let (top, bot) = (y.min(prev_y), y.max(prev_y));
                c.fill(
                    R::new(x, top - thick / 2, 1, bot - top + thick),
                    th().accent,
                );
                prev_y = y;
            }
        }
        for (i, b) in d.bars.iter().enumerate() {
            let sx = plot.x + (i as f32 * slot) as i32;
            let ex = plot.x + ((i + 1) as f32 * slot) as i32;
            let col = R::new(sx, plot.y - self.p(6), (ex - sx).max(1), plot.h + self.p(6));
            let hot = self.hot(&col, clip);
            if hot {
                c.rrect(col, self.p(4) as f32, th().wash);
            }
            let total = b.total();
            if total > 0 && max > 0 && mode != ChartMode::Cumulative {
                let bx = sx + ((slot - bw as f32) / 2.0) as i32;
                let full = ((total as f64 / max as f64) * plot.h as f64)
                    .round()
                    .max(2.0) as i32;
                let rad = (bw as f32 / 2.0).min(3.0 * self.scale);
                // Top segment first, extended downwards, so only the top is rounded.
                let mut segs: Vec<(u32, i32)> = Vec::new();
                let parts: Vec<(u32, u64)> = match mode {
                    ChartMode::Kinds => (0..4)
                        .map(|k| (KIND_COLORS[k], kinds(&b.usage)[k]))
                        .collect(),
                    _ => Provider::ALL
                        .iter()
                        .map(|p| (p.color(), b.tokens[p.index()]))
                        .collect(),
                };
                for (col, t) in parts {
                    if t > 0 {
                        segs.push((
                            col,
                            ((t as f64 / total as f64) * full as f64).round() as i32,
                        ));
                    }
                }
                let mut top = plot.bottom() - full;
                if let Some((col, _)) = segs.last() {
                    c.rrect(R::new(bx, top, bw, full), rad, *col);
                }
                let mut yb = plot.bottom();
                for (col, hseg) in segs.iter().take(segs.len().saturating_sub(1)) {
                    let hseg = (*hseg).max(1);
                    c.fill(R::new(bx, yb - hseg, bw, hseg), *col);
                    yb -= hseg;
                }
                top = top.min(yb);
                let _ = top;
            }
            let label = if b.from == b.to {
                time::fmt_day(b.from)
            } else {
                format!("{} – {}", time::fmt_day_short(b.from), time::fmt_day(b.to))
            };
            let tip = match mode {
                ChartMode::Heatmap => unreachable!(),
                ChartMode::Agents => {
                    let mut t = format!(
                        "{label}\n{} tokens · {}",
                        fmt::tokens(total),
                        fmt::cost(b.cost)
                    );
                    for p in Provider::ALL {
                        if b.tokens[p.index()] > 0 {
                            t.push_str(&format!(
                                "\n{} {}",
                                p.label(),
                                fmt::tokens(b.tokens[p.index()])
                            ));
                        }
                    }
                    t
                }
                ChartMode::Kinds => {
                    usage_tip(&format!("{label} · {}", fmt::cost(b.cost)), &b.usage)
                }
                ChartMode::Cumulative => format!(
                    "Through {}\n{} tokens so far · +{}",
                    time::fmt_day(b.to),
                    fmt::tokens(running[i]),
                    fmt::tokens(total)
                ),
            };
            f.tip(col, clip, tip);
        }
        // X labels: first, middle, last (or a single centred label for 1D).
        if let (Some(first), Some(last)) = (d.bars.first(), d.bars.last()) {
            let ly = plot.bottom() + self.p(8);
            if d.bars.len() == 1 {
                c.text(
                    &time::fmt_day(first.from),
                    R::new(plot.x, ly, plot.w, self.p(16)),
                    fo.tiny,
                    th().faint,
                    CENTER,
                );
            } else {
                c.text(
                    &time::fmt_day_short(first.from),
                    R::new(plot.x, ly, self.p(120), self.p(16)),
                    fo.tiny,
                    th().faint,
                    LEFT,
                );
                c.text(
                    &time::fmt_day_short(last.to),
                    R::new(plot.right() - self.p(120), ly, self.p(120), self.p(16)),
                    fo.tiny,
                    th().faint,
                    RIGHT,
                );
                if d.bars.len() > 4 {
                    let mid = &d.bars[d.bars.len() / 2];
                    let mx = plot.x + (d.bars.len() / 2) as i32 * plot.w / d.bars.len() as i32;
                    c.text(
                        &time::fmt_day_short(mid.from),
                        R::new(mx - self.p(60), ly, self.p(120), self.p(16)),
                        fo.tiny,
                        th().faint,
                        CENTER,
                    );
                }
            }
        }
        card.bottom()
    }

    fn activity_color(intensity: f32) -> u32 {
        let (low, high) = if th().dark {
            (0xFF164C3B, 0xFF66EC95)
        } else {
            (0xFFC9EED7, 0xFF08683B)
        };
        if intensity == 0.0 {
            th().line
        } else {
            theme::blend(low, high, ((intensity - 0.22) / 0.78).clamp(0.0, 1.0))
        }
    }

    fn heatmap(&self, c: &mut Canvas, f: &mut Frame, card: R, clip: &R) {
        let d = &self.derived;
        let fo = &self.fonts;
        let x = card.x + self.p(56);
        let y = card.y + self.p(53);
        let room = card.w - self.p(76);
        let monday = d.from - (d.from + 3).rem_euclid(7);
        let weeks = (d.to - monday) / 7 + 1;
        let capacity = (room / self.p(10).max(1)).max(1);
        let offset = self.heat_offset.min((weeks - 1) / capacity);
        let end = weeks - offset * capacity;
        let start = (end - capacity).max(0);
        let pitch = room / (end - start);
        let peak = d.daily.iter().copied().max().unwrap_or(0).max(1);
        for (row, name) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
            .iter()
            .enumerate()
        {
            c.text(
                name,
                R::new(
                    card.x + self.p(18),
                    y + self.p(18) * row as i32,
                    self.p(36),
                    self.p(16),
                ),
                fo.tiny,
                th().faint,
                LEFT,
            );
        }
        for week in start..end {
            for row in 0..7 {
                let day = monday + week * 7 + row;
                if day < d.from || day > d.to {
                    continue;
                }
                let tokens = d.daily[(day - d.from) as usize];
                let r = R::new(
                    x + pitch * (week - start),
                    y + self.p(18) * row,
                    pitch - self.p(2),
                    self.p(15),
                );
                let intensity = if tokens == 0 {
                    0.0
                } else {
                    0.22 + 0.78 * (tokens as f32 / peak as f32).sqrt()
                };
                let col = Self::activity_color(intensity);
                c.rrect(
                    r,
                    self.p(3) as f32,
                    if self.hot(&r, clip) { th().text } else { col },
                );
                if pitch >= self.p(94) {
                    let label = format!("{}  ·  {}", time::fmt_day_short(day), fmt::tokens(tokens));
                    c.text(
                        &label,
                        r,
                        fo.tiny,
                        if self.mouse.0 >= 0 && r.contains(self.mouse.0, self.mouse.1)
                            || intensity > 0.58
                        {
                            th().bg
                        } else {
                            th().text
                        },
                        CENTER,
                    );
                }
                f.tip(
                    r,
                    clip,
                    format!("{} · {} tokens", time::fmt_ymd(day), fmt::group(tokens)),
                );
            }
        }
        let bottom = card.bottom() - self.p(32);
        if weeks <= capacity {
            for level in 0..5 {
                c.rrect(
                    R::new(
                        card.right() - self.p(153) + self.p(16) * level,
                        bottom + self.p(3),
                        self.p(13),
                        self.p(13),
                    ),
                    self.p(3) as f32,
                    Self::activity_color(level as f32 / 4.0),
                );
            }
            c.text(
                "Less",
                R::new(card.right() - self.p(205), bottom, self.p(44), self.p(18)),
                fo.tiny,
                th().dim,
                RIGHT,
            );
            c.text(
                "More",
                R::new(card.right() - self.p(68), bottom, self.p(44), self.p(18)),
                fo.tiny,
                th().dim,
                LEFT,
            );
        }
        let label = format!(
            "{} – {}   ·   peak {} tokens",
            time::fmt_ymd((monday + 7 * start).max(d.from)),
            time::fmt_ymd((monday + 7 * end - 1).min(d.to)),
            fmt::tokens(peak)
        );
        c.text(
            &label,
            R::new(x, bottom, room - self.p(154), self.p(19)),
            fo.small,
            th().dim,
            LEFT,
        );
        for (step, name, dx, show) in [
            (1, "‹ Earlier", 145, start > 0),
            (-1, "Later ›", 77, offset > 0),
        ] {
            if show {
                let r = R::new(card.right() - self.p(dx), bottom, self.p(60), self.p(21));
                c.text(name, r, fo.small_md, th().accent, CENTER);
                f.hit(r, clip, Hit::HeatStep(step));
            }
        }
    }

    fn columns(&self) -> Vec<(&'static str, i32, Option<SortKey>)> {
        match self.tab {
            Tab::Folders => vec![
                ("Sessions", 84, Some(SortKey::Count)),
                ("Tokens", 92, Some(SortKey::Tokens)),
                ("Cost", 88, Some(SortKey::Cost)),
                ("Size", 84, Some(SortKey::Size)),
                ("Last active", 108, Some(SortKey::Updated)),
            ],
            Tab::Sessions => vec![
                ("Opened", 150, Some(SortKey::Opened)),
                ("Tokens", 88, Some(SortKey::Tokens)),
                ("Cost", 84, Some(SortKey::Cost)),
                ("Size", 80, Some(SortKey::Size)),
                ("Last active", 104, Some(SortKey::Updated)),
            ],
            Tab::Models => vec![
                ("Input", 80, None),
                ("Cache read", 92, None),
                ("Cache write", 96, None),
                ("Output", 80, None),
                ("Reasoning", 92, None),
                ("Cost", 88, None),
            ],
        }
    }

    /// Column rects for a row, right to left from the action column.
    fn column_rects(&self, row: &R) -> (Vec<R>, R) {
        let action = R::new(row.right() - self.p(52), row.y, self.p(52), row.h);
        let mut x = action.x;
        let mut v: Vec<R> = self
            .columns()
            .iter()
            .rev()
            .map(|(_, w, _)| {
                let w = self.p(*w as f32);
                x -= w;
                R::new(x, row.y, w - self.p(8), row.h)
            })
            .collect();
        v.reverse();
        (v, action)
    }

    fn table(&self, c: &mut Canvas, f: &mut Frame, y: i32, clip: &R) -> i32 {
        let fo = &self.fonts;
        let d = &self.derived;
        let x = self.main_x();
        let w = self.main_w();
        let head_h = self.p(40);

        // Height first, so the card can be drawn before its rows.
        let auto_expand = !self.query.trim().is_empty();
        let mut lines: Vec<(u8, usize)> = Vec::new(); // (0 folder | 1 session | 2 model, index)
        match self.tab {
            Tab::Folders => {
                for (fi, fo_) in d.folders.iter().enumerate() {
                    lines.push((0, fi));
                    if auto_expand || self.expanded.contains(&fo_.key) {
                        lines.extend(fo_.rows.iter().map(|r| (1, *r)));
                    }
                }
            }
            Tab::Sessions => lines.extend((0..d.rows.len()).map(|r| (1, r))),
            Tab::Models => lines.extend((0..d.models.len()).map(|m| (2, m))),
        }
        let row_h = |k: u8| if k == 0 { self.p(56) } else { self.p(52) };
        let body_h: i32 = if lines.is_empty() {
            self.p(110)
        } else {
            lines.iter().map(|(k, _)| row_h(*k)).sum()
        };
        let card = R::new(x, y, w, head_h + body_h + self.p(6));
        c.panel(card, self.p(12) as f32, th().card, th().line);

        // Header.
        let head = R::new(x, y, w, head_h);
        let (cols, _) = self.column_rects(&head);
        let name_label = match self.tab {
            Tab::Folders => "Folder",
            Tab::Sessions => "Session",
            Tab::Models => "Model",
        };
        let name_r = R::new(x + self.p(18), y, cols[0].x - x - self.p(26), head_h);
        let mut heads: Vec<(R, &str, Option<SortKey>, u32)> =
            vec![(name_r, name_label, Some(SortKey::Name), LEFT)];
        if self.tab == Tab::Models {
            heads[0].2 = None;
        }
        for (r, (label, _, key)) in cols.iter().zip(self.columns()) {
            heads.push((*r, label, key, RIGHT));
        }
        for (r, label, key, align) in heads {
            let active = key.is_some() && key == Some(self.sort);
            let color = if active {
                th().text
            } else if key.is_some() && self.hot(&r, clip) {
                th().dim
            } else {
                th().faint
            };
            let up = label.to_uppercase();
            if active {
                let tw = c.measure(&up, fo.cap);
                let arrow = if self.desc { IC_DOWN } else { IC_UP };
                let ax = if align == RIGHT {
                    r.right() - tw - self.p(16)
                } else {
                    r.x + tw + self.p(5)
                };
                c.text(
                    arrow,
                    R::new(ax, r.y, self.p(12), r.h),
                    fo.icon_sm,
                    th().accent,
                    LEFT,
                );
                let tr = if align == RIGHT {
                    r
                } else {
                    R::new(r.x, r.y, tw + 2, r.h)
                };
                c.text(&up, tr, fo.cap, color, align);
            } else {
                c.text(&up, r, fo.cap, color, align);
            }
            if let Some(k) = key {
                f.hit(r, clip, Hit::Sort(k));
            }
        }
        c.fill(R::new(x + 1, y + head_h - 1, w - 2, 1), th().line);

        let mut ry = y + head_h;
        if lines.is_empty() {
            let msg = match self.tab {
                Tab::Models => "No token usage in this range",
                _ if !self.query.trim().is_empty() => "No sessions match your search",
                _ => "No sessions in this range",
            };
            c.text(
                msg,
                R::new(x, ry, w, self.p(110)),
                fo.body,
                th().faint,
                CENTER,
            );
            return card.bottom();
        }
        let now = time::now();
        for (i, (kind, idx)) in lines.iter().enumerate() {
            let h = row_h(*kind);
            let r = R::new(x + 1, ry, w - 2, h);
            if r.bottom() >= clip.y && r.y <= clip.bottom() {
                if i > 0 {
                    c.fill(
                        R::new(x + self.p(16), ry, w - self.p(32), 1),
                        alpha(th().line, 170),
                    );
                }
                match kind {
                    0 => self.folder_row(c, f, r, *idx, clip),
                    1 => self.session_row(c, f, r, *idx, clip, now),
                    _ => self.model_row(c, f, r, *idx, clip),
                }
            }
            ry += h;
        }
        card.bottom()
    }

    fn folder_row(&self, c: &mut Canvas, f: &mut Frame, r: R, fi: usize, clip: &R) {
        let fo = &self.fonts;
        let d = &self.derived;
        let folder = &d.folders[fi];
        let open = !self.query.trim().is_empty() || self.expanded.contains(&folder.key);
        if self.hot(&r, clip) {
            c.fill(r.inset(0, 1), th().hover);
        }
        f.hit(r, clip, Hit::Folder(folder.key.clone()));
        c.text(
            if open { IC_DOWN } else { IC_RIGHT },
            R::new(r.x + self.p(16), r.y, self.p(14), r.h),
            fo.icon_sm,
            th().dim,
            LEFT,
        );
        let (cols, action) = self.column_rects(&r);
        let nx = r.x + self.p(38);
        let name = folder_name(&folder.path);
        let maxw = cols[0].x - nx - self.p(40);
        let tw = c.measure(name, fo.body_sb).min(maxw);
        c.text(
            name,
            R::new(nx, r.y + self.p(9), maxw, self.p(20)),
            fo.body_sb,
            th().text,
            LEFT,
        );
        let mut dx = nx + tw + self.p(10);
        for p in Provider::ALL {
            if folder.providers & (1 << p.index()) != 0 {
                c.circle(dx + self.p(3), r.y + self.p(19), self.p(3), p.color());
                dx += self.p(10);
            }
        }
        c.text(
            &folder.path,
            R::new(
                nx,
                r.y + self.p(30),
                cols[0].x - nx - self.p(16),
                self.p(16),
            ),
            fo.tiny,
            th().faint,
            PATH,
        );
        let has_tokens = folder
            .rows
            .iter()
            .any(|ri| self.sessions[d.rows[*ri].idx].tracks_tokens);
        let vals = [
            (folder.rows.len().to_string(), th().dim),
            (
                if has_tokens {
                    fmt::tokens(folder.usage.total())
                } else {
                    "—".into()
                },
                th().text,
            ),
            (
                if has_tokens {
                    fmt::cost(folder.cost)
                } else {
                    "—".into()
                },
                th().text,
            ),
            (fmt::bytes(folder.bytes), th().dim),
            (time::fmt_relative(folder.updated, time::now()), th().dim),
        ];
        for (cr, (v, col)) in cols.iter().zip(vals) {
            c.text(&v, *cr, fo.body, col, RIGHT);
        }
        if has_tokens {
            f.tip(
                cols[1],
                clip,
                usage_tip("Tokens in this folder", &folder.usage),
            );
        }
        let btn = R::new(
            action.x + self.p(10),
            r.y + (r.h - self.p(32)) / 2,
            self.p(32),
            self.p(32),
        );
        let menu_open = self.menu.as_ref().is_some_and(|m| m.anchor == btn);
        if self.hot(&btn, clip) || menu_open {
            c.rrect(btn, self.p(8) as f32, th().sel);
        }
        c.text(
            IC_MORE,
            btn,
            fo.icon,
            if menu_open { th().text } else { th().dim },
            CENTER,
        );
        f.hit(btn, clip, Hit::FolderMenu(fi));
    }

    fn session_row(&self, c: &mut Canvas, f: &mut Frame, r: R, ri: usize, clip: &R, now: i64) {
        let fo = &self.fonts;
        let d = &self.derived;
        let row = d.rows[ri];
        let s = &self.sessions[row.idx];
        let selectable = s.deletable() && !s.is_live(now);
        let checked = self.selected.contains(&row.idx);
        let hot = self.hot(&r, clip);
        if checked {
            c.fill(r.inset(0, 1), alpha(th().accent, 22));
        } else if hot {
            c.fill(r.inset(0, 1), th().hover);
        }
        f.hit(r, clip, Hit::Details(row.idx));

        let indent = if self.tab == Tab::Folders {
            self.p(38)
        } else {
            self.p(16)
        };
        let bx = r.x + indent;
        if selectable {
            f.hit(
                R::new(bx - self.p(8), r.y, self.p(34), r.h),
                clip,
                Hit::Check(row.idx),
            );
            let icon = if checked { IC_CHECKED } else { IC_BOX };
            let col = if checked {
                th().accent
            } else if hot {
                th().dim
            } else {
                th().faint
            };
            c.text(icon, R::new(bx, r.y, self.p(18), r.h), fo.icon, col, LEFT);
        }
        let (cols, action) = self.column_rects(&r);
        let tx = bx + self.p(28);
        c.text(
            &s.title,
            R::new(tx, r.y + self.p(8), cols[0].x - tx - self.p(16), self.p(20)),
            fo.body,
            th().text,
            LEFT,
        );
        c.circle(
            tx + self.p(3),
            r.y + self.p(36),
            self.p(3),
            s.provider.color(),
        );
        let mut meta = s.provider.label().to_string();
        if s.client != s.provider.label() && !s.client.starts_with(s.provider.label()) {
            meta.push_str(" · ");
            meta.push_str(&s.client);
        }
        if self.tab == Tab::Sessions {
            meta.push_str(" · ");
            meta.push_str(folder_name(&s.folder));
        }
        if s.messages > 0 {
            meta.push_str(&format!(
                " · {}",
                fmt::plural(
                    s.messages as usize,
                    if s.tracks_tokens { "reply" } else { "step" },
                    if s.tracks_tokens { "replies" } else { "steps" }
                )
            ));
        }
        c.text(
            &meta,
            R::new(
                tx + self.p(12),
                r.y + self.p(28),
                cols[0].x - tx - self.p(28),
                self.p(16),
            ),
            fo.tiny,
            th().faint,
            LEFT,
        );

        let first = if self.tab == Tab::Sessions {
            time::fmt_datetime(s.started)
        } else {
            time::fmt_day_short(time::local_day(s.started))
        };
        let (tok, cost) = if s.tracks_tokens {
            (fmt::tokens(row.usage.total()), fmt::cost(row.cost))
        } else {
            ("—".to_string(), "—".to_string())
        };
        if s.tracks_tokens {
            f.tip(
                cols[1],
                clip,
                usage_tip("Tokens in this session", &row.usage),
            );
        } else {
            f.tip(
                cols[1],
                clip,
                format!("{} doesn't keep readable token counts", s.client),
            );
        }
        let vals = [
            (first, th().dim),
            (tok, th().text),
            (cost, th().dim),
            (fmt::bytes(s.bytes), th().dim),
            (time::fmt_relative(s.updated, now), th().dim),
        ];
        for (cr, (v, col)) in cols.iter().zip(vals) {
            c.text(&v, *cr, fo.small, col, RIGHT);
        }

        let btn = R::new(
            action.x + self.p(10),
            r.y + (r.h - self.p(32)) / 2,
            self.p(32),
            self.p(32),
        );
        if s.is_live(now) {
            c.circle(btn.x + self.p(8), btn.y + self.p(16), self.p(3), th().good);
            c.text(
                "Live",
                R::new(btn.x + self.p(14), btn.y, self.p(30), btn.h),
                fo.tiny,
                th().good,
                LEFT,
            );
            f.tip(
                btn,
                clip,
                "Active in the last 10 minutes, so it can't be deleted".to_string(),
            );
        } else if s.deletable() {
            let bhot = self.hot(&btn, clip);
            if bhot {
                c.rrect(btn, self.p(8) as f32, alpha(th().danger, 40));
            }
            c.text(
                IC_TRASH,
                btn,
                fo.icon,
                if bhot {
                    th().danger
                } else if hot {
                    th().dim
                } else {
                    th().faint
                },
                CENTER,
            );
            f.hit(btn, clip, Hit::Delete(row.idx));
            f.tip(
                btn,
                clip,
                match (&s.db, s.paths.is_empty()) {
                    (Some(crate::model::DbRef::OpenCode { .. }), _) => {
                        "Delete from OpenCode (asks first)".to_string()
                    }
                    (Some(_), false) => format!(
                        "Move to {TRASH_NAME} and remove from {}'s list ({})",
                        s.provider.label(),
                        fmt::bytes(s.bytes)
                    ),
                    _ => format!("Move to {TRASH_NAME} ({})", fmt::bytes(s.bytes)),
                },
            );
        } else {
            c.text(IC_LOCK, btn, fo.icon_sm, th().faint, CENTER);
            f.tip(
                btn,
                clip,
                format!("Stored inside {}'s database; delete it there", s.client),
            );
        }
    }

    fn model_row(&self, c: &mut Canvas, f: &mut Frame, r: R, mi: usize, clip: &R) {
        let fo = &self.fonts;
        let d = &self.derived;
        let m = &d.models[mi];
        if self.hot(&r, clip) {
            c.fill(r.inset(0, 1), th().hover);
        }
        let (cols, _) = self.column_rects(&r);
        let tx = r.x + self.p(18);
        let nw = cols[0].x - tx - self.p(24);
        let mr = R::new(tx, r.y + self.p(8), nw, self.p(20));
        c.text(&fmt::model(&m.model), mr, fo.body, th().text, LEFT);
        f.tip(mr, clip, m.model.clone());
        c.circle(
            tx + self.p(3),
            r.y + self.p(36),
            self.p(3),
            m.provider.color(),
        );
        let share = if d.total.total() > 0 {
            m.usage.total() as f64 / d.total.total() as f64
        } else {
            0.0
        };
        let label = format!(
            "{} · {} · {} · {:.1}% of tokens",
            m.provider.label(),
            fmt::plural(m.sessions as usize, "session", "sessions"),
            fmt::tokens(m.usage.total()),
            share * 100.0
        );
        c.text(
            &label,
            R::new(
                tx + self.p(12),
                r.y + self.p(28),
                nw - self.p(12),
                self.p(16),
            ),
            fo.tiny,
            th().faint,
            LEFT,
        );
        let u = m.usage;
        let cost = if m.priced {
            fmt::cost(m.cost)
        } else if m.cost > 0.0 {
            format!("{}+", fmt::cost(m.cost))
        } else {
            "—".to_string()
        };
        if !m.priced {
            #[cfg(target_os = "windows")]
            let tip = "No list price known. Add one in %LOCALAPPDATA%\\AgentLedger\\prices.json"
                .to_string();
            #[cfg(target_os = "linux")]
            let tip = format!(
                "No list price known. Add one in {}",
                store::file_path("prices.json").display()
            );
            f.tip(cols[5], clip, tip);
        }
        let vals = [
            (fmt::tokens(u.input), th().dim),
            (fmt::tokens(u.cache_read), th().dim),
            (fmt::tokens(u.cache_write + u.cache_write_1h), th().dim),
            (fmt::tokens(u.output), th().dim),
            (fmt::tokens(u.reasoning), th().faint),
            (cost, th().text),
        ];
        for (cr, (v, col)) in cols.iter().zip(vals) {
            c.text(&v, *cr, fo.small, col, RIGHT);
        }
    }

    fn details(&self, c: &mut Canvas, f: &mut Frame, full: R, id: usize) {
        let Some(s) = self.sessions.get(id) else {
            return;
        };
        let fo = &self.fonts;
        let w = self.p(580).min(full.w);
        let panel = R::new(full.right() - w, 0, w, full.h);
        c.fill(full, alpha(th().shadow, 105));
        f.hit(full, &full, Hit::CloseDetails);
        c.panel(panel, 0.0, th().raised, th().raised_line);
        f.hit(panel, &full, Hit::Block);
        let x = panel.x + self.p(24);
        let width = w - self.p(48);
        let close = R::new(
            panel.right() - self.p(94),
            self.p(17),
            self.p(72),
            self.p(32),
        );
        c.text("Close  ×", close, fo.small_md, th().accent, CENTER);
        f.hit(close, &full, Hit::CloseDetails);
        c.text(
            "Session details",
            R::new(x, self.p(16), width - self.p(90), self.p(32)),
            fo.h1,
            th().text,
            LEFT,
        );
        c.text(
            &s.title,
            R::new(x, self.p(61), width, self.p(26)),
            fo.body_sb,
            th().text,
            LEFT,
        );
        let d = &self.derived;
        let mut lines = vec![
            format!(
                "{}  ·  {}  ·  {}",
                s.provider.label(),
                s.client,
                fmt::bytes(s.bytes)
            ),
            s.folder.clone(),
            format!("Last active  {}", time::fmt_datetime(s.updated)),
            format!("{} – {}", time::fmt_ymd(d.from), time::fmt_ymd(d.to)),
        ];
        let mut models = std::collections::BTreeMap::<&str, (crate::model::Usage, f64, u64)>::new();
        for b in s
            .buckets
            .iter()
            .filter(|b| (d.from..=d.to).contains(&b.day))
        {
            let item = models.entry(&b.model).or_default();
            item.0.add(&b.usage);
            if let Some(cost) = b.cost {
                item.1 += cost;
            } else {
                item.2 += b.usage.total();
            }
        }
        if models.is_empty() {
            lines.push("No recorded tokens in this period".into());
        }
        for (name, (u, cost, unknown)) in models {
            lines.push(format!(
                "{}   ·   {} tokens   ·   {}",
                name,
                fmt::group(u.total()),
                fmt::cost(cost)
            ));
            lines.push(format!(
                "Input {}    Output {}    Cache {}    Reasoning {}",
                fmt::tokens(u.input),
                fmt::tokens(u.output),
                fmt::tokens(u.cache()),
                fmt::tokens(u.reasoning)
            ));
            if unknown > 0 {
                lines.push(format!("{} unpriced tokens", fmt::group(unknown)));
            }
        }
        lines.push("Storage and cleanup".into());
        lines.push(format!("Session ID   {}", s.id));
        if let Some(db) = &s.db {
            match db {
                crate::model::DbRef::OpenCode { database } => {
                    lines.push("Permanent deletion includes sub-sessions".into());
                    lines.push(database.display().to_string());
                }
                crate::model::DbRef::Antigravity { summaries } => {
                    for db in summaries {
                        lines.push(format!("Summary in {}", db.display()));
                    }
                }
            }
        }
        for p in &s.paths {
            lines.push(p.display().to_string());
        }
        let mut wrapped = Vec::new();
        for line in lines {
            let mut part = String::new();
            for ch in line.chars() {
                part.push(ch);
                if part.len() > 40 && c.measure(&part, fo.small) > width - self.p(16) {
                    wrapped.push(std::mem::take(&mut part));
                }
            }
            if !part.is_empty() {
                wrapped.push(part);
            }
        }
        let capacity = ((full.h - self.p(166)) / self.p(25)).max(1) as usize;
        let pages = wrapped.len().div_ceil(capacity).max(1);
        let page = self.detail_page.min(pages - 1);
        for (i, line) in wrapped
            .iter()
            .skip(page * capacity)
            .take(capacity)
            .enumerate()
        {
            c.text(
                line,
                R::new(x, self.p(100) + self.p(25) * i as i32, width, self.p(23)),
                fo.small,
                th().text,
                LEFT,
            );
        }
        if pages > 1 {
            for (step, label, dx, show) in [
                (-1, "‹ Back", 0, page > 0),
                (1, "Next ›", 100, page + 1 < pages),
            ] {
                if show {
                    let r = R::new(
                        x + self.p(dx),
                        panel.bottom() - self.p(52),
                        self.p(90),
                        self.p(34),
                    );
                    c.text(label, r, fo.body_md, th().accent, LEFT);
                    f.hit(r, &full, Hit::DetailPage(step));
                }
            }
        }
    }

    fn overlays(&self, c: &mut Canvas, f: &mut Frame) {
        let fo = &self.fonts;
        let (w, h) = self.client;
        let full = R::new(0, 0, w, h);

        if !self.selected.is_empty() {
            let bar = R::new(self.main_x(), h - self.p(76), self.main_w(), self.p(56));
            for i in (1..=3).rev() {
                c.rrect(
                    R::new(
                        bar.x - i * 2,
                        bar.y - i * 2 + 4,
                        bar.w + i * 4,
                        bar.h + i * 4,
                    ),
                    self.p(14) as f32,
                    alpha(th().shadow, 28),
                );
            }
            c.panel(bar, self.p(12) as f32, th().raised, th().raised_line);
            f.hit(bar, &full, Hit::Block);
            let bytes: u64 = self.selected.iter().map(|i| self.sessions[*i].bytes).sum();
            let label = format!(
                "{} selected · {}",
                fmt::plural(self.selected.len(), "session", "sessions"),
                fmt::bytes(bytes)
            );
            c.text(
                &label,
                R::new(bar.x + self.p(20), bar.y, bar.w / 2, bar.h),
                fo.body_md,
                th().text,
                LEFT,
            );
            let del = R::new(
                bar.right() - self.p(206),
                bar.y + self.p(10),
                self.p(190),
                self.p(36),
            );
            let clear = R::new(del.x - self.p(92), del.y, self.p(82), del.h);
            let dh = self.hot(&del, &full);
            c.rrect(
                del,
                self.p(9) as f32,
                if dh { 0xFFD9564F } else { 0xFFC0463F },
            );
            c.text(
                IC_TRASH,
                R::new(del.x + self.p(16), del.y, self.p(18), del.h),
                fo.icon_sm,
                0xFFFFFFFF,
                LEFT,
            );
            c.text(
                "Delete selected",
                R::new(del.x + self.p(36), del.y, del.w - self.p(40), del.h),
                fo.small_md,
                0xFFFFFFFF,
                LEFT,
            );
            if self.hot(&clear, &full) {
                c.rrect(clear, self.p(9) as f32, th().hover);
            }
            c.text("Clear", clear, fo.small_md, th().dim, CENTER);
            f.hit(del, &full, Hit::DeleteSelected);
            f.hit(clear, &full, Hit::ClearSelection);
        }

        if let Some(t) = &self.toast {
            let tw = c.measure(t, fo.small_md) + self.p(40);
            let off = if self.selected.is_empty() {
                self.p(28)
            } else {
                self.p(92)
            };
            let r = R::new(
                self.main_x() + (self.main_w() - tw) / 2,
                h - off - self.p(38),
                tw,
                self.p(38),
            );
            c.panel(r, self.p(19) as f32, th().raised, th().raised_line);
            c.text(t, r, fo.small_md, th().text, CENTER);
        }

        if let Some(m) = &self.menu {
            let mw = self.p(286);
            let ih = self.p(34).min((h - self.p(32)) / m.items.len() as i32);
            let mh = ih * m.items.len() as i32 + self.p(12);
            let mut x = if m.anchor.x < self.side_w() {
                m.anchor.x
            } else {
                m.anchor.right() - mw
            };
            let mut y = m.anchor.bottom() + self.p(4);
            if y + mh > h - self.p(8) {
                y = (m.anchor.y - mh - self.p(4)).max(self.p(8));
            }
            if m.anchor.x >= self.side_w() {
                x = x.max(self.side_w() + self.p(8));
            }
            let r = R::new(x, y, mw, mh);
            for i in (1..=4).rev() {
                c.rrect(
                    R::new(r.x - i, r.y - i + 6, r.w + 2 * i, r.h + 2 * i),
                    self.p(12) as f32,
                    alpha(th().shadow, 30),
                );
            }
            c.panel(r, self.p(10) as f32, th().raised, th().raised_line);
            f.hit(r, &full, Hit::Block);
            for (i, it) in m.items.iter().enumerate() {
                let ir = R::new(
                    r.x + self.p(6),
                    r.y + self.p(6) + i as i32 * ih,
                    r.w - self.p(12),
                    ih,
                );
                let hot = it.enabled && ir.contains(self.mouse.0, self.mouse.1);
                if hot {
                    c.rrect(
                        ir,
                        self.p(7) as f32,
                        if it.danger {
                            alpha(th().danger, 36)
                        } else {
                            th().sel
                        },
                    );
                }
                let col = if !it.enabled {
                    th().faint
                } else if it.danger {
                    th().danger
                } else {
                    th().text
                };
                let (checked, label) = match it.label.strip_prefix("✓  ") {
                    Some(t) => (true, t),
                    None => (false, it.label.trim_start()),
                };
                let checkable = it.label.starts_with("✓  ") || it.label.starts_with("     ");
                let tx = if checkable {
                    ir.x + self.p(34)
                } else {
                    ir.x + self.p(12)
                };
                if checked {
                    c.text(
                        IC_TICK,
                        R::new(ir.x + self.p(12), ir.y, self.p(16), ir.h),
                        fo.icon_sm,
                        th().accent,
                        LEFT,
                    );
                }
                c.text(
                    label,
                    R::new(tx, ir.y, ir.right() - tx - self.p(30), ir.h),
                    fo.small_md,
                    col,
                    LEFT,
                );
                if let MenuAction::Accent(Some(sw)) = it.action {
                    c.circle(ir.right() - self.p(18), ir.y + ih / 2, self.p(6), sw);
                }
                if it.enabled {
                    f.hit(ir, &full, Hit::MenuItem(i));
                }
            }
        }

        if let Some(id) = self.detail {
            self.details(c, f, full, id);
            return;
        }
        if self.export_open {
            self.export_dialog(c, f);
        } else if self.update_modal_open() {
            self.update_dialog(c, f);
        }

        // Tooltip for whatever the mouse rests on.
        if self.menu.is_none() && !self.export_open && !self.update_modal_open() {
            if let Some((_, tip)) = f
                .tips
                .iter()
                .rev()
                .find(|(r, _)| r.contains(self.mouse.0, self.mouse.1))
            {
                let lines: Vec<&str> = tip.lines().collect();
                let lw = lines
                    .iter()
                    .map(|l| c.measure(l, fo.small))
                    .max()
                    .unwrap_or(0);
                let lh = self.p(18);
                let tw = lw + self.p(24);
                let tip_h = lh * lines.len() as i32 + self.p(14);
                let mut x = self.mouse.0 + self.p(14);
                let mut y = self.mouse.1 + self.p(18);
                if x + tw > w - self.p(8) {
                    x = self.mouse.0 - tw - self.p(10);
                }
                if y + tip_h > h - self.p(8) {
                    y = self.mouse.1 - tip_h - self.p(10);
                }
                let r = R::new(x, y, tw, tip_h);
                c.panel(r, self.p(8) as f32, th().raised, th().raised_line);
                for (i, l) in lines.iter().enumerate() {
                    let col = if i == 0 && lines.len() > 1 {
                        th().dim
                    } else {
                        th().text
                    };
                    c.text(
                        l,
                        R::new(
                            r.x + self.p(12),
                            r.y + self.p(7) + i as i32 * lh,
                            lw + 4,
                            lh,
                        ),
                        fo.small,
                        col,
                        LEFT,
                    );
                }
            }
        }
    }

    // ----- input ---------------------------------------------------------

    fn hit_at(&self, x: i32, y: i32) -> Option<Hit> {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(x, y))
            .map(|(_, h)| h.clone())
    }

    fn mouse_move(&mut self, x: i32, y: i32) {
        let before = self.mouse;
        self.mouse = (x, y);
        #[cfg(target_os = "windows")]
        if !self.tracking {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                TrackMouseEvent(&mut tme);
            }
            self.tracking = true;
        }
        let hover = self.hit_at(x, y);
        let changed = hover != self.hover;
        self.hover = hover;
        if before == self.mouse {
            return;
        }
        let (bx, by) = before;
        let flips = |r: &R| r.contains(x, y) != r.contains(bx, by);
        // Tooltips follow the mouse, so any move inside one repaints.
        let tip = self
            .tip_rects
            .iter()
            .any(|r| r.contains(x, y) || r.contains(bx, by));
        if changed || tip || self.hot_rects.borrow().iter().any(flips) {
            self.invalidate();
        }
    }

    fn deletable_ids(&self, ids: &[usize]) -> Vec<usize> {
        let now = time::now();
        ids.iter()
            .copied()
            .filter(|i| {
                self.sessions
                    .get(*i)
                    .is_some_and(|s| s.deletable() && !s.is_live(now))
            })
            .collect()
    }

    fn open_folder_menu(&mut self, fi: usize) {
        let d = &self.derived;
        let Some(folder) = d.folders.get(fi) else {
            return;
        };
        let ids: Vec<usize> = folder.rows.iter().map(|ri| d.rows[*ri].idx).collect();
        let all = self.deletable_ids(&ids);
        let now = time::now();
        let old: Vec<usize> = all
            .iter()
            .copied()
            .filter(|i| now - self.sessions[*i].updated > 30 * 86_400)
            .collect();
        let empty: Vec<usize> = all
            .iter()
            .copied()
            .filter(|i| {
                self.sessions[*i].buckets.iter().all(|b| b.usage.is_zero())
                    && self.sessions[*i].tracks_tokens
            })
            .collect();
        let bytes = |v: &[usize]| fmt::bytes(v.iter().map(|i| self.sessions[*i].bytes).sum());
        let kept = ids.len() - all.len();
        let mut items = vec![MenuItem {
            label: format!(
                "Select all {}",
                fmt::plural(all.len(), "session", "sessions")
            ),
            action: MenuAction::Select(all.clone()),
            enabled: !all.is_empty(),
            danger: false,
        }];
        items.push(MenuItem {
            label: format!("Delete all {} ({})", all.len(), bytes(&all)),
            action: MenuAction::Delete(all.clone()),
            enabled: !all.is_empty(),
            danger: true,
        });
        items.push(MenuItem {
            label: format!("Delete older than 30 days ({})", old.len()),
            action: MenuAction::Delete(old.clone()),
            enabled: !old.is_empty(),
            danger: true,
        });
        items.push(MenuItem {
            label: format!("Delete sessions with no tokens ({})", empty.len()),
            action: MenuAction::Delete(empty.clone()),
            enabled: !empty.is_empty(),
            danger: true,
        });
        items.push(MenuItem {
            label: OPEN_FOLDER.to_string(),
            action: MenuAction::Open(folder.path.clone()),
            enabled: std::path::Path::new(&folder.path).is_dir(),
            danger: false,
        });
        items.push(MenuItem {
            label: "Copy folder path".to_string(),
            action: MenuAction::Copy(folder.path.clone()),
            enabled: true,
            danger: false,
        });
        if kept > 0 {
            items.push(MenuItem {
                label: format!("{} kept: live or managed by their app", kept),
                action: MenuAction::Select(Vec::new()),
                enabled: false,
                danger: false,
            });
        }
        // The anchor must match the button rect drawn in `folder_row`.
        let anchor = self
            .hits
            .iter()
            .find(|(_, h)| *h == Hit::FolderMenu(fi))
            .map(|(r, _)| *r)
            .unwrap_or_default();
        self.menu = Some(Menu { anchor, items });
        self.invalidate();
    }

    fn click(&mut self, x: i32, y: i32) -> Deferred {
        if self.confirming {
            return Deferred::Nothing;
        }
        let hit = self.hit_at(x, y);
        if let Some(menu) = self.menu.take() {
            self.invalidate();
            if let Some(Hit::MenuItem(i)) = hit {
                if let Some(item) = menu.items.into_iter().nth(i) {
                    match item.action {
                        MenuAction::Delete(ids) => return Deferred::Confirm(ids),
                        MenuAction::Select(ids) => {
                            self.selected.extend(ids);
                        }
                        #[cfg(target_os = "windows")]
                        MenuAction::Open(path) => {
                            let w = wide(&path);
                            let op = wide("open");
                            unsafe {
                                windows_sys::Win32::UI::Shell::ShellExecuteW(
                                    self.hwnd,
                                    op.as_ptr(),
                                    w.as_ptr(),
                                    std::ptr::null(),
                                    std::ptr::null(),
                                    SW_SHOWNORMAL,
                                );
                            }
                        }
                        #[cfg(target_os = "linux")]
                        MenuAction::Open(path) => self.open_folder(&path),
                        MenuAction::Copy(text) => {
                            #[cfg(target_os = "windows")]
                            copy_text(self.hwnd, &text);
                            #[cfg(target_os = "linux")]
                            self.copy_path(&text);
                            self.show_toast("Path copied");
                        }
                        MenuAction::Theme(b) => {
                            self.theme = b;
                            self.apply_theme();
                        }
                        MenuAction::Accent(a) => {
                            self.accent = a;
                            self.apply_theme();
                        }
                        MenuAction::CustomAccent => return Deferred::CustomAccent,
                        MenuAction::AutoRefresh => {
                            self.auto_refresh = !self.auto_refresh;
                            self.save_settings();
                        }
                        MenuAction::Sources => match scan::source_file() {
                            Ok(path) => {
                                #[cfg(windows)]
                                if std::process::Command::new("notepad.exe")
                                    .arg(path)
                                    .spawn()
                                    .is_err()
                                {
                                    self.show_toast("Could not open sources.json");
                                }
                                #[cfg(target_os = "linux")]
                                self.open_folder(&path.to_string_lossy());
                            }
                            Err(e) => self.show_toast(&e.to_string()),
                        },
                        MenuAction::CheckUpdate => self.begin_update_check(),
                        #[cfg(target_os = "windows")]
                        MenuAction::Elevate => return Deferred::Elevate,
                    }
                }
            }
            return Deferred::Nothing;
        }
        let Some(hit) = hit else {
            return Deferred::Nothing;
        };
        match hit {
            Hit::Agent(p) => {
                self.agents.toggle(p);
                if p == Agents::google() {
                    self.google_open = true;
                }
                self.clients_page = 0;
                self.client_filter = None;
                self.scroll = 0;
                self.scroll_to = 0;
                self.changed();
            }
            Hit::Google => {
                self.google_open = !self.google_open;
                self.invalidate();
            }
            Hit::ToggleClients => {
                self.toggle_clients();
                self.save_settings();
                self.changed();
            }
            Hit::ClientsPage => {
                self.clients_page += 1;
                self.invalidate();
            }
            Hit::Csv => return Deferred::Csv,
            Hit::Details(i) => {
                self.detail = Some(i);
                self.detail_page = 0;
                self.invalidate();
            }
            Hit::CloseDetails => {
                self.detail = None;
                self.invalidate();
            }
            Hit::DetailPage(step) => {
                self.detail_page = self.detail_page.saturating_add_signed(step as isize);
                self.invalidate();
            }
            Hit::HeatStep(step) => {
                self.heat_offset = (self.heat_offset + step).max(0);
                self.invalidate();
            }
            Hit::Client(c) => {
                self.client_filter = c;
                self.scroll = 0;
                self.scroll_to = 0;
                self.changed();
            }
            Hit::Range(r) => {
                self.heat_offset = 0;
                self.range = r;
                self.range_offset = 0;
                self.layout_edits();
                self.save_settings();
                self.changed();
            }
            Hit::RangeStep(delta) => {
                if self.range.steppable() {
                    let next = (self.range_offset + delta).min(0);
                    if next != self.range_offset {
                        self.range_offset = next;
                        self.changed();
                    }
                }
            }
            Hit::Tab(t) => {
                self.tab = t;
                self.scroll = 0;
                self.scroll_to = 0;
                self.save_settings();
                self.invalidate();
            }
            Hit::Sort(k) => {
                if self.sort == k {
                    self.desc = !self.desc;
                } else {
                    self.sort = k;
                    self.desc = k != SortKey::Name;
                }
                self.save_settings();
                self.changed();
            }
            Hit::Folder(key) => {
                if !self.expanded.remove(&key) {
                    self.expanded.insert(key);
                }
                self.invalidate();
            }
            Hit::FolderMenu(fi) => self.open_folder_menu(fi),
            Hit::Check(i) => {
                if !self.selected.remove(&i) {
                    self.selected.insert(i);
                }
                self.invalidate();
            }
            Hit::Delete(i) => return Deferred::Confirm(vec![i]),
            Hit::DeleteSelected => {
                return Deferred::Confirm(self.selected.iter().copied().collect())
            }
            Hit::ClearSelection => {
                self.selected.clear();
                self.invalidate();
            }
            Hit::Refresh => self.start_scan(),
            Hit::Export => {
                self.export_open = true;
                self.invalidate();
            }
            Hit::ExportRange(r) => {
                self.export.range = r;
                self.invalidate();
            }
            Hit::ExportCost => {
                self.export.cost = !self.export.cost;
                self.invalidate();
            }
            Hit::ExportModels => {
                self.export.models = !self.export.models;
                self.invalidate();
            }
            Hit::ExportAgent(p) => {
                if let Some(i) = self.export.hidden.iter().position(|x| *x == p) {
                    self.export.hidden.remove(i);
                } else {
                    self.export.hidden.push(p);
                }
                self.invalidate();
            }
            Hit::ExportCancel => {
                self.export_open = false;
                self.save_settings();
                self.invalidate();
            }
            Hit::ExportSave => {
                self.export_open = false;
                self.save_settings();
                self.invalidate();
                return Deferred::Export;
            }
            Hit::UpdateInstall => {
                if let crate::update::UpdateStatus::Available(info) = self.update.status() {
                    self.update.start_install(info);
                    self.start_update_poll();
                    self.invalidate();
                }
            }
            Hit::UpdateCancel => {
                self.update.dismiss();
                self.invalidate();
            }
            Hit::ThemeToggle => {
                self.theme = if self.theme.is_dark() {
                    theme::Base::Light
                } else {
                    self.last_dark
                };
                self.apply_theme();
            }
            Hit::SettingsMenu => self.open_settings_menu(),
            Hit::Chart(m) => {
                self.chart_mode = m;
                self.save_settings();
                self.invalidate();
            }
            Hit::MenuItem(_) | Hit::Block => {}
        }
        Deferred::Nothing
    }

    fn confirm_text(&mut self, ids: &[usize]) -> Option<(String, Vec<Session>)> {
        if self.scanning
            || self.confirming
            || self.detail.is_some()
            || self.export_open
            || self.update_modal_open()
        {
            return None;
        }
        let ok = self.deletable_ids(ids);
        if ok.is_empty() {
            return None;
        }
        let bytes: u64 = ok.iter().map(|i| self.sessions[*i].bytes).sum();
        let what = if ok.len() == 1 {
            format!("“{}”", self.sessions[ok[0]].title)
        } else {
            fmt::plural(ok.len(), "session", "sessions")
        };
        let skipped = ids.len() - ok.len();
        let opencode = ok
            .iter()
            .filter(|i| {
                matches!(
                    self.sessions[**i].db,
                    Some(crate::model::DbRef::OpenCode { .. })
                )
            })
            .count();
        let antigravity = ok.iter().any(|i| {
            matches!(
                self.sessions[*i].db,
                Some(crate::model::DbRef::Antigravity { .. })
            )
        });
        let mut msg = if opencode == ok.len() {
            format!("Delete {what} from OpenCode?\n\nOpenCode removes the session and its sub-sessions from its database. This can't be undone.")
        } else {
            format!(
                "Move {what} ({}) to the {TRASH_NAME}?\n\nThis removes the chat logs and their side files, so the agent can no longer resume them. You can restore the files from the {TRASH_NAME}.",
                fmt::bytes(bytes)
            )
        };
        if opencode > 0 && opencode < ok.len() {
            msg.push_str(&format!(
                "\n\n{} will be deleted through OpenCode instead, which can't be undone.",
                fmt::plural(opencode, "OpenCode session", "OpenCode sessions")
            ));
        }
        if antigravity {
            msg.push_str("\n\nAntigravity's conversation list is updated too. Close Antigravity first so it doesn't write the conversation back.");
        }
        if skipped > 0 {
            msg.push_str(&format!(
                "\n\n{} will be kept (live, or managed by their own app).",
                fmt::plural(skipped, "session", "sessions")
            ));
        }
        let targets: Vec<_> = ok.iter().map(|i| self.sessions[*i].clone()).collect();
        let mut preview = Vec::new();
        for s in &targets {
            preview.push(format!(
                "{} · {} · {}",
                s.provider.label(),
                s.title,
                fmt::bytes(s.bytes)
            ));
            for path in &s.paths {
                preview.push(format!("    {}", path.display()));
            }
            if let Some(crate::model::DbRef::OpenCode { database }) = &s.db {
                preview.push(format!("    {} · {}", database.display(), s.id));
            }
            if let Some(crate::model::DbRef::Antigravity { summaries }) = &s.db {
                for db in summaries {
                    preview.push(format!("    Summary in {}", db.display()));
                }
            }
        }
        msg.push_str(
            "\n\nThis affects entire sessions, including activity outside the date filter.\n\n",
        );
        msg.push_str(
            &preview
                .iter()
                .take(10)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n"),
        );
        if preview.len() > 10 {
            msg.push_str(&format!(
                "\n… and {} more entries. See the session details for all paths.",
                preview.len() - 10
            ));
        }
        self.confirming = true;
        Some((msg, targets))
    }

    fn finish_confirmation(&mut self, targets: Vec<Session>, approved: bool) {
        self.confirming = false;
        if !approved {
            return;
        }
        if self.scanning {
            self.show_toast("Scan in progress. Review the selection again.");
            return;
        }
        let result = crate::cleanup::execute(&targets);
        self.selected.clear();
        self.hits.clear();
        self.start_scan();
        match result {
            Ok(()) => self.show_toast(&format!(
                "Deleted {}",
                fmt::plural(targets.len(), "session", "sessions")
            )),
            Err(e) => self.show_toast(&e),
        }
    }

    fn show_toast(&mut self, t: &str) {
        self.toast = Some(t.to_string());
        #[cfg(target_os = "windows")]
        unsafe {
            SetTimer(self.hwnd, TIMER_TOAST, 4000, None);
        }
        #[cfg(target_os = "linux")]
        self.start_toast_timer();
        self.invalidate();
    }

    fn save_csv(&mut self, path: &std::path::Path) {
        if self.dirty {
            self.recompute();
        }
        match crate::report::save(path, &self.derived, &self.sessions) {
            Ok(()) => self.show_toast("Saved filtered sessions to CSV"),
            Err(e) => self.show_toast(&format!("CSV export failed: {e}")),
        }
    }

    fn card_data(&self) -> export::Card {
        let o = &self.export;
        let today = time::today();
        let view = o.range == ExportRange::View;
        let (from, to) = match o.range {
            ExportRange::View => (self.derived.from, self.derived.to),
            ExportRange::All => derive::bounds(RangeKind::All, self.custom, today, &self.sessions),
            r => (today - r.days() + 1, today),
        };
        let d = derive::derive(
            &self.sessions,
            &Filter {
                from,
                to,
                agents: if view { self.agents } else { Agents::default() },
                client: if view {
                    self.client_filter.as_deref()
                } else {
                    None
                },
                query: if view { &self.query } else { "" },
                sort: self.sort,
                desc: self.desc,
            },
        );
        let shown: Vec<Provider> = Provider::ALL
            .iter()
            .copied()
            .filter(|p| !o.hidden.contains(p))
            .collect();
        let scope = if view {
            let mut label = self.agents.title();
            if let Some(client) = &self.client_filter {
                label.push_str(" · ");
                label.push_str(client);
            }
            label
        } else if shown.len() == 1 {
            shown[0].label().into()
        } else {
            "All agents".into()
        };
        export::card_from(&d, &self.sessions, scope, &shown, o.cost, o.models)
    }

    /// Agents that have any sessions at all, for the export picker.
    fn known_agents(&self) -> Vec<Provider> {
        Provider::ALL
            .iter()
            .copied()
            .filter(|p| self.sessions.iter().any(|s| s.provider == *p))
            .collect()
    }

    fn export_dialog(&self, c: &mut Canvas, f: &mut Frame) {
        let fo = &self.fonts;
        let (w, h) = self.client;
        let full = R::new(0, 0, w, h);
        c.fill(full, alpha(0xFF000000, if th().dark { 140 } else { 90 }));
        f.hit(full, &full, Hit::Block);

        let agents = self.known_agents();
        let rows = agents.len().div_ceil(2) as i32;
        let dw = self.p(560).min(w - self.p(32));
        let dh = self.p(346) + rows * self.p(36);
        let r = R::new((w - dw) / 2, ((h - dh) / 2).max(self.p(16)), dw, dh);
        for i in (1..=5).rev() {
            c.rrect(
                R::new(r.x - i * 2, r.y - i * 2 + 8, r.w + i * 4, r.h + i * 4),
                self.p(18) as f32,
                alpha(th().shadow, 26),
            );
        }
        c.panel(r, self.p(14) as f32, th().raised, th().raised_line);
        f.hit(r, &full, Hit::Block);

        let pad = self.p(28);
        let x = r.x + pad;
        let iw = r.w - pad * 2;
        let mut y = r.y + self.p(24);
        c.text(
            "Export image",
            R::new(x, y, iw, self.p(28)),
            fo.h1,
            th().text,
            LEFT,
        );
        y += self.p(32);
        c.text(
            "Choose what goes on the share card. It is saved as a PNG and copied to the clipboard.",
            R::new(x, y, iw, self.p(20)),
            fo.small,
            th().dim,
            LEFT,
        );
        y += self.p(38);

        // Date range: wrapping chips.
        c.text(
            "DATE RANGE",
            R::new(x, y, iw, self.p(16)),
            fo.cap,
            th().faint,
            LEFT,
        );
        y += self.p(24);
        let mut cx = x;
        for rg in ExportRange::ALL {
            let label = rg.label();
            let cw = c.measure(label, fo.small_md) + self.p(26);
            if cx + cw > x + iw {
                cx = x;
                y += self.p(40);
            }
            let cr = R::new(cx, y, cw, self.p(32));
            let on = self.export.range == rg;
            let hot = cr.contains(self.mouse.0, self.mouse.1);
            let (bg, line) = if on {
                (alpha(th().accent, 46), th().accent)
            } else if hot {
                (th().hover, th().line)
            } else {
                (th().field, th().line)
            };
            c.panel(cr, self.p(16) as f32, bg, line);
            c.text(
                label,
                cr,
                fo.small_md,
                if on { th().text } else { th().dim },
                CENTER,
            );
            f.hit(cr, &full, Hit::ExportRange(rg));
            self.hot_rects.borrow_mut().push(cr);
            cx += cw + self.p(8);
        }
        y += self.p(52);

        // Agents: two columns of checkboxes.
        c.text(
            "AGENTS",
            R::new(x, y, iw, self.p(16)),
            fo.cap,
            th().faint,
            LEFT,
        );
        y += self.p(22);
        let colw = iw / 2;
        for (i, p) in agents.iter().enumerate() {
            let rr = R::new(
                x + (i as i32 % 2) * colw,
                y + (i as i32 / 2) * self.p(36),
                colw - self.p(8),
                self.p(34),
            );
            let on = !self.export.hidden.contains(p);
            self.check_row(
                c,
                f,
                rr,
                p.label(),
                Some(p.color()),
                on,
                Hit::ExportAgent(*p),
            );
        }
        y += rows * self.p(36) + self.p(16);

        c.text(
            "SHOW",
            R::new(x, y, iw, self.p(16)),
            fo.cap,
            th().faint,
            LEFT,
        );
        y += self.p(22);
        self.check_row(
            c,
            f,
            R::new(x, y, colw - self.p(8), self.p(34)),
            "Cost at API prices",
            None,
            self.export.cost,
            Hit::ExportCost,
        );
        self.check_row(
            c,
            f,
            R::new(x + colw, y, colw - self.p(8), self.p(34)),
            "Top models",
            None,
            self.export.models,
            Hit::ExportModels,
        );

        // Buttons.
        let bh = self.p(38);
        let by = r.bottom() - pad - bh + self.p(6);
        let none = agents.iter().all(|p| self.export.hidden.contains(p));
        let save = R::new(r.right() - pad - self.p(150), by, self.p(150), bh);
        let cancel = R::new(save.x - self.p(110), by, self.p(100), bh);
        let sh = !none && save.contains(self.mouse.0, self.mouse.1);
        c.panel(
            save,
            self.p(10) as f32,
            if none {
                th().field
            } else if sh {
                th().primary_hot
            } else {
                th().primary
            },
            th().primary_line,
        );
        c.text(
            IC_SHARE,
            R::new(save.x + self.p(18), save.y, self.p(18), bh),
            fo.icon_sm,
            if none { th().faint } else { th().accent },
            LEFT,
        );
        c.text(
            "Save image",
            R::new(save.x + self.p(42), save.y, save.w - self.p(48), bh),
            fo.body_sb,
            if none { th().faint } else { th().text },
            LEFT,
        );
        if cancel.contains(self.mouse.0, self.mouse.1) {
            c.rrect(cancel, self.p(10) as f32, th().hover);
        }
        c.text("Cancel", cancel, fo.body_md, th().dim, CENTER);
        if !none {
            f.hit(save, &full, Hit::ExportSave);
        }
        f.hit(cancel, &full, Hit::ExportCancel);
        self.hot_rects.borrow_mut().extend([save, cancel]);
        let hint = if none {
            "Pick at least one agent"
        } else {
            "Enter to save · Esc to cancel"
        };
        c.text(
            hint,
            R::new(x, by, cancel.x - x - self.p(8), bh),
            fo.tiny,
            th().faint,
            LEFT,
        );
    }

    fn begin_update_check(&mut self) {
        self.show_toast("Checking for updates…");
        self.update.start_check();
        self.start_update_poll();
    }

    fn start_update_poll(&self) {
        #[cfg(target_os = "windows")]
        unsafe {
            SetTimer(self.hwnd, TIMER_UPDATE, 80, None);
        }
        #[cfg(target_os = "linux")]
        self.start_update_timer();
    }

    pub(crate) fn poll_update(&mut self) -> bool {
        use crate::update::UpdateStatus;
        match self.update.status() {
            UpdateStatus::Checking | UpdateStatus::Downloading { .. } => {
                self.invalidate();
                true
            }
            UpdateStatus::UpToDate(v) => {
                self.update.dismiss();
                self.show_toast(&format!("You're on the latest version (v{v})"));
                false
            }
            UpdateStatus::Available(_) | UpdateStatus::Error(_) => {
                self.invalidate();
                false
            }
            UpdateStatus::Restarting => {
                #[cfg(target_os = "windows")]
                unsafe {
                    KillTimer(self.hwnd, TIMER_UPDATE);
                    PostQuitMessage(0);
                }
                #[cfg(target_os = "linux")]
                self.quit_app();
                false
            }
            UpdateStatus::Idle => {
                self.invalidate();
                false
            }
        }
    }

    fn update_dialog(&self, c: &mut Canvas, f: &mut Frame) {
        use crate::update::UpdateStatus;
        let fo = &self.fonts;
        let (w, h) = self.client;
        let full = R::new(0, 0, w, h);
        c.fill(full, alpha(th().shadow, 150));
        f.hit(full, &full, Hit::Block);

        let mw = self.p(440).min(w - self.p(40));
        let mh = self.p(210);
        let r = R::new((w - mw) / 2, (h - mh) / 2, mw, mh);
        for i in (1..=6).rev() {
            c.rrect(
                R::new(r.x - i, r.y - i + 8, r.w + 2 * i, r.h + 2 * i),
                self.p(16) as f32,
                alpha(th().shadow, 22),
            );
        }
        c.panel(r, self.p(14) as f32, th().raised, th().raised_line);

        let x = r.x + self.p(24);
        let cw = r.w - self.p(48);
        let mut y = r.y + self.p(22);
        let status = self.update.status();
        let (heading, subtitle) = match &status {
            UpdateStatus::Available(info) => (
                format!("Update available: v{}", info.version),
                format!(
                    "Current v{} · {} ({:.1} MB)",
                    env!("CARGO_PKG_VERSION"),
                    info.asset_name,
                    info.asset_size as f64 / 1_048_576.0
                ),
            ),
            UpdateStatus::Downloading { version, phase, .. } => {
                (format!("Updating to v{version}"), (*phase).to_string())
            }
            UpdateStatus::Restarting => (
                "Restarting…".to_string(),
                "Launching the new version.".to_string(),
            ),
            UpdateStatus::Error(err) => ("Update failed".to_string(), err.clone()),
            _ => return,
        };

        c.text(
            &heading,
            R::new(x, y, cw, self.p(24)),
            fo.h1,
            th().text,
            LEFT,
        );
        y += self.p(26);
        c.text(
            &subtitle,
            R::new(x, y, cw, self.p(20)),
            fo.small_md,
            th().dim,
            LEFT,
        );
        y += self.p(38);

        if let UpdateStatus::Downloading {
            downloaded, total, ..
        } = &status
        {
            let pct = if *total > 0 {
                (*downloaded as f64 / *total as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let bar = R::new(x, y, cw, self.p(10));
            c.panel(bar, self.p(5) as f32, th().field, th().line);
            let fill_w = ((cw as f64) * pct).round() as i32;
            if fill_w > 0 {
                c.rrect(
                    R::new(x, y, fill_w.max(self.p(10)).min(cw), self.p(10)),
                    self.p(5) as f32,
                    th().accent,
                );
            }
            let stats = if *total > 0 {
                format!(
                    "{:.0}% · {:.1} / {:.1} MB",
                    pct * 100.0,
                    *downloaded as f64 / 1_048_576.0,
                    *total as f64 / 1_048_576.0
                )
            } else {
                format!("{:.1} MB downloaded", *downloaded as f64 / 1_048_576.0)
            };
            c.text(
                &stats,
                R::new(x, y + self.p(16), cw, self.p(18)),
                fo.small,
                th().dim,
                LEFT,
            );
        }

        let bh = self.p(38);
        let by = r.bottom() - self.p(20) - bh;
        match &status {
            UpdateStatus::Available(_) => {
                let install = R::new(r.right() - self.p(24) - self.p(164), by, self.p(164), bh);
                let cancel = R::new(install.x - self.p(100), by, self.p(90), bh);
                let ih = install.contains(self.mouse.0, self.mouse.1);
                c.panel(
                    install,
                    self.p(10) as f32,
                    if ih { th().primary_hot } else { th().primary },
                    th().primary_line,
                );
                c.text("Download & install", install, fo.body_sb, th().text, CENTER);
                if cancel.contains(self.mouse.0, self.mouse.1) {
                    c.rrect(cancel, self.p(10) as f32, th().hover);
                }
                c.text("Later", cancel, fo.body_md, th().dim, CENTER);
                f.hit(install, &full, Hit::UpdateInstall);
                f.hit(cancel, &full, Hit::UpdateCancel);
                self.hot_rects.borrow_mut().extend([install, cancel]);
            }
            UpdateStatus::Downloading {
                phase: "Installing & restarting…",
                ..
            } => {}
            UpdateStatus::Downloading { .. } | UpdateStatus::Error(_) => {
                let cancel = R::new(r.right() - self.p(24) - self.p(100), by, self.p(100), bh);
                if cancel.contains(self.mouse.0, self.mouse.1) {
                    c.rrect(cancel, self.p(10) as f32, th().hover);
                }
                let lbl = if matches!(status, UpdateStatus::Error(_)) {
                    "Close"
                } else {
                    "Cancel"
                };
                c.text(lbl, cancel, fo.body_md, th().dim, CENTER);
                f.hit(cancel, &full, Hit::UpdateCancel);
                self.hot_rects.borrow_mut().push(cancel);
            }
            _ => {}
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "The checkbox row draws into the canvas and registers its hit target."
    )]
    fn check_row(
        &self,
        c: &mut Canvas,
        f: &mut Frame,
        r: R,
        label: &str,
        dot: Option<u32>,
        on: bool,
        hit: Hit,
    ) {
        let fo = &self.fonts;
        let full = R::new(0, 0, self.client.0, self.client.1);
        if r.contains(self.mouse.0, self.mouse.1) {
            c.rrect(r, self.p(8) as f32, th().hover);
        }
        self.hot_rects.borrow_mut().push(r);
        let bx = R::new(
            r.x + self.p(8),
            r.y + (r.h - self.p(18)) / 2,
            self.p(18),
            self.p(18),
        );
        if on {
            c.rrect(bx, self.p(5) as f32, th().accent);
            c.text(IC_TICK, bx, fo.icon_sm, 0xFFFFFFFF, CENTER);
        } else {
            c.panel(bx, self.p(5) as f32, th().field, th().faint);
        }
        let mut tx = bx.right() + self.p(12);
        if let Some(col) = dot {
            c.circle(tx + self.p(4), r.y + r.h / 2, self.p(4), col);
            tx += self.p(16);
        }
        c.text(
            label,
            R::new(tx, r.y, r.right() - tx, r.h),
            fo.body,
            if on { th().text } else { th().dim },
            LEFT,
        );
        f.hit(r, &full, hit);
    }

    #[cfg(target_os = "windows")]
    fn key(&mut self, vk: u16) -> Deferred {
        let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
        if self.detail.is_some() {
            if vk == VK_ESCAPE {
                self.detail = None;
                self.invalidate();
            }
            return Deferred::Nothing;
        }
        match vk {
            VK_F5 => self.start_scan(),
            VK_ESCAPE if self.export_open => {
                self.export_open = false;
                self.invalidate();
            }
            VK_RETURN if self.export_open => {
                self.export_open = false;
                self.invalidate();
                return Deferred::Export;
            }
            VK_ESCAPE => {
                if self.menu.take().is_none() {
                    self.selected.clear();
                }
                self.invalidate();
            }
            VK_DELETE if !self.selected.is_empty() => {
                return Deferred::Confirm(self.selected.iter().copied().collect())
            }
            _ if ctrl && vk == b'F' as u16 => unsafe {
                SetFocus(self.search);
            },
            _ if ctrl && vk == b'E' as u16 => {
                self.menu = None;
                self.export_open = true;
                self.invalidate();
            }
            VK_LEFT if self.range.steppable() => {
                self.range_offset -= 1;
                self.changed();
            }
            VK_RIGHT if self.range.steppable() && self.range_offset < 0 => {
                self.range_offset = (self.range_offset + 1).min(0);
                self.changed();
            }
            VK_PRIOR | VK_NEXT | VK_HOME | VK_END => {
                let page = self.client.1 - self.header_h() - self.p(60);
                let t = match vk {
                    VK_PRIOR => self.scroll_to - page,
                    VK_NEXT => self.scroll_to + page,
                    VK_HOME => 0,
                    _ => self.max_scroll,
                };
                self.scroll_toward(t);
            }
            _ => {}
        }
        Deferred::Nothing
    }

    #[cfg(target_os = "windows")]
    fn edit_changed(&mut self, id: usize) {
        let h = match id {
            ID_SEARCH => self.search,
            ID_FROM => self.from_edit,
            ID_TO => self.to_edit,
            _ => return,
        };
        self.update_edit(id, window_text(h));
    }

    fn update_edit(&mut self, id: usize, text: String) {
        match id {
            ID_SEARCH => {
                self.query = text;
                self.scroll = 0;
                self.scroll_to = 0;
                self.changed();
            }
            ID_FROM | ID_TO => {
                if let Some(day) = time::parse_ymd(&text) {
                    if id == ID_FROM {
                        self.custom.0 = day;
                    } else {
                        self.custom.1 = day;
                    }
                    self.save_settings();
                    self.changed();
                }
            }
            _ => {}
        }
    }
}

#[cfg(target_os = "windows")]
fn window_text(h: HWND) -> String {
    let n = unsafe { GetWindowTextLengthW(h) };
    let mut buf = vec![0u16; n as usize + 1];
    let got = unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..got.max(0) as usize])
}

#[cfg(target_os = "windows")]
pub fn copy_text(hwnd: HWND, text: &str) {
    use windows_sys::Win32::System::DataExchange::*;
    use windows_sys::Win32::System::Memory::*;
    let w = wide(text);
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return;
        }
        EmptyClipboard();
        let h = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
        if !h.is_null() {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                GlobalUnlock(h);
                SetClipboardData(13, h as HANDLE);
            }
        }
        CloseClipboard();
    }
}

#[cfg(target_os = "windows")]
fn save_dialog(hwnd: HWND, default_name: &str) -> Option<PathBuf> {
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let mut file = [0u16; 520];
    for (i, c) in default_name.encode_utf16().enumerate().take(500) {
        file[i] = c;
    }
    let csv = default_name.ends_with(".csv");
    let filter: Vec<u16> = (if csv {
        "CSV file\0*.csv\0\0"
    } else {
        "PNG image\0*.png\0\0"
    })
    .encode_utf16()
    .collect();
    let pictures = wide(&scan::home().join("Pictures").to_string_lossy());
    let ext = wide(if csv { "csv" } else { "png" });
    let title = wide(if csv {
        "Export filtered sessions"
    } else {
        "Export usage card"
    });
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = file.as_mut_ptr();
    ofn.nMaxFile = file.len() as u32;
    ofn.lpstrInitialDir = pictures.as_ptr();
    ofn.lpstrDefExt = ext.as_ptr();
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    if unsafe { GetSaveFileNameW(&mut ofn) } == 0 {
        return None;
    }
    let len = file.iter().position(|c| *c == 0).unwrap_or(file.len());
    Some(PathBuf::from(String::from_utf16_lossy(&file[..len])))
}

/// Windows' colour picker, seeded with `current` (0xAARRGGBB).
#[cfg(target_os = "windows")]
fn pick_color(hwnd: HWND, current: u32) -> Option<u32> {
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    thread_local! {
        static CUSTOM: RefCell<[u32; 16]> = const { RefCell::new([0x00FFFFFF; 16]) };
    }
    CUSTOM.with(|cust| {
        let mut cust = cust.borrow_mut();
        let mut cc: CHOOSECOLORW = unsafe { std::mem::zeroed() };
        cc.lStructSize = std::mem::size_of::<CHOOSECOLORW>() as u32;
        cc.hwndOwner = hwnd;
        cc.rgbResult = crate::canvas::colorref(current);
        cc.lpCustColors = cust.as_mut_ptr();
        cc.Flags = CC_RGBINIT | CC_FULLOPEN;
        if unsafe { ChooseColorW(&mut cc) } == 0 {
            return None;
        }
        Some(0xFF00_0000 | crate::canvas::colorref(cc.rgbResult))
    })
}

#[cfg(target_os = "windows")]
fn is_admin() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

/// Starts a second, elevated copy through the UAC prompt. True if it started.
#[cfg(target_os = "windows")]
fn relaunch_as_admin(hwnd: HWND) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let exe = wide(&exe.to_string_lossy());
    let verb = wide("runas");
    let r = unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            hwnd,
            verb.as_ptr(),
            exe.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    r as isize > 32
}

/// Title bar colours that follow the theme.
#[cfg(target_os = "windows")]
unsafe fn style_window(hwnd: HWND) {
    let dark: i32 = th().dark as i32;
    DwmSetWindowAttribute(hwnd, 20, &dark as *const i32 as *const _, 4);
    let caption: u32 = crate::canvas::colorref(th().side);
    DwmSetWindowAttribute(hwnd, 35, &caption as *const u32 as *const _, 4);
    let text: u32 = crate::canvas::colorref(th().text);
    DwmSetWindowAttribute(hwnd, 36, &text as *const u32 as *const _, 4);
}

#[cfg(target_os = "windows")]
fn run_deferred(hwnd: HWND, d: Deferred) {
    match d {
        Deferred::Nothing => {}
        Deferred::Csv => {
            if let Some(path) = save_dialog(
                hwnd,
                &format!("agent-sessions-{}.csv", time::fmt_ymd(time::today())),
            ) {
                with_app(|a| a.save_csv(&path));
            }
        }
        Deferred::Confirm(ids) => {
            if with_app(|a| a.scanning).unwrap_or(true) {
                with_app(|a| a.show_toast("Wait for the refresh to finish before deleting"));
                return;
            }
            let Some(Some((msg, ok))) = with_app(|a| a.confirm_text(&ids)) else {
                with_app(|a| {
                    a.show_toast(
                        "Nothing to delete: those sessions are live or managed by their app",
                    )
                });
                return;
            };
            let text = wide(&msg);
            let cap = wide("Confirm session deletion");
            let r = unsafe {
                MessageBoxW(
                    hwnd,
                    text.as_ptr(),
                    cap.as_ptr(),
                    MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2,
                )
            };
            with_app(|a| a.finish_confirmation(ok, r == IDOK));
        }
        Deferred::CustomAccent => {
            if let Some(col) = pick_color(hwnd, th().accent) {
                with_app(|a| {
                    a.accent = Some(col);
                    a.apply_theme();
                });
            }
        }
        Deferred::Elevate => {
            if relaunch_as_admin(hwnd) {
                unsafe {
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
            } else {
                with_app(|a| a.show_toast("Administrator mode was not started"));
            }
        }
        Deferred::Export => {
            let name = format!("agent-usage-{}.png", time::fmt_ymd(time::today()));
            let Some(path) = save_dialog(hwnd, &name) else {
                return;
            };
            let Some(card) = with_app(|a| a.card_data()) else {
                return;
            };
            let res = export::save(&path, &card, Some(hwnd));
            with_app(|a| match res {
                Ok(()) => a.show_toast("Saved the image and copied it to the clipboard"),
                Err(e) => a.show_toast(&format!("Couldn't save the image: {e}")),
            });
        }
    }
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if with_app(|a| a.paint(hdc)).is_none() {
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let b = CreateSolidBrush(crate::canvas::colorref(th().bg));
                FillRect(hdc, &rc, b);
                DeleteObject(b);
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_SIZE => {
            with_app(|a| {
                a.client = (lo(lp), hi(lp));
                a.layout_edits();
                a.invalidate();
            });
            0
        }
        WM_GETMINMAXINFO => {
            let mmi = lp as *mut MINMAXINFO;
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            (*mmi).ptMinTrackSize.x = 1080 * dpi / 96;
            (*mmi).ptMinTrackSize.y = 640 * dpi / 96;
            0
        }
        WM_DPICHANGED => {
            let dpi = (wp & 0xFFFF) as u32;
            with_app(|a| {
                a.scale = dpi as f32 / 96.0;
                a.set_fonts();
            });
            let r = &*(lp as *const RECT);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            0
        }
        WM_MOUSEMOVE => {
            with_app(|a| a.mouse_move(lo(lp), hi(lp)));
            0
        }
        WM_MOUSELEAVE => {
            with_app(|a| {
                a.tracking = false;
                a.mouse = (-1, -1);
                a.hover = None;
                a.invalidate();
            });
            0
        }
        WM_LBUTTONDOWN => {
            SetFocus(hwnd);
            let d = with_app(|a| a.click(lo(lp), hi(lp))).unwrap_or(Deferred::Nothing);
            run_deferred(hwnd, d);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = hi(wp as isize);
            with_app(|a| {
                if a.export_open || a.detail.is_some() {
                    return;
                }
                if a.menu.take().is_some() {
                    a.invalidate();
                }
                let step = a.p(96) * delta / 120;
                a.scroll_toward(a.scroll_to - step);
            });
            0
        }
        WM_SETCURSOR => {
            if (lp & 0xFFFF) as u32 == HTCLIENT {
                let hand =
                    with_app(|a| a.hover.as_ref().is_some_and(Hit::clickable)).unwrap_or(false);
                SetCursor(LoadCursorW(
                    std::ptr::null_mut(),
                    if hand { IDC_HAND } else { IDC_ARROW },
                ));
                return 1;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_KEYDOWN => {
            let d = with_app(|a| a.key(wp as u16)).unwrap_or(Deferred::Nothing);
            run_deferred(hwnd, d);
            0
        }
        WM_COMMAND => {
            if ((wp >> 16) & 0xFFFF) as u32 == EN_CHANGE {
                with_app(|a| a.edit_changed(wp & 0xFFFF));
            }
            0
        }
        WM_CTLCOLOREDIT => {
            let hdc = wp as HDC;
            SetTextColor(hdc, crate::canvas::colorref(th().text));
            SetBkColor(hdc, crate::canvas::colorref(th().field));
            FIELD_BRUSH.with(|b| b.get()) as LRESULT
        }
        WM_TIMER => {
            if wp == TIMER_REFRESH {
                with_app(App::auto_scan);
            }
            if wp == TIMER_SCROLL {
                with_app(|a| a.scroll_step());
            }
            if wp == TIMER_TOAST {
                KillTimer(hwnd, TIMER_TOAST);
                with_app(|a| {
                    a.toast = None;
                    a.invalidate();
                });
            }
            if wp == TIMER_UPDATE {
                let keep = with_app(|a| a.poll_update()).unwrap_or(false);
                if !keep {
                    KillTimer(hwnd, TIMER_UPDATE);
                }
            }
            0
        }
        WM_SCAN_DONE => {
            let r = Box::from_raw(lp as *mut ScanResult);
            with_app(|a| a.apply_scan(*r));
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// The window icon, drawn in code so the binary needs no resource compiler.
#[cfg(target_os = "windows")]
fn make_icon(size: i32) -> HICON {
    let px = crate::icon::pixels(size as u32);
    unsafe {
        let color = CreateBitmap(size, size, 1, 32, px.as_ptr() as *const _);
        let mask = CreateBitmap(size, size, 1, 1, std::ptr::null());
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info);
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}

#[cfg(target_os = "windows")]
pub fn run() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst = GetModuleHandleW(std::ptr::null());
        let class = wide("AgentLedgerWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: inst,
            hIcon: make_icon(32),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
            hIconSm: make_icon(16),
        };
        RegisterClassExW(&wc);
        let settings = store::read_json::<Settings>("settings.json");
        let (base, accent) = settings
            .as_ref()
            .map_or((theme::Base::Midnight, None), |s| (s.theme, s.accent));
        theme::set(theme::build(base, accent));
        FIELD_BRUSH.with(|b| b.set(CreateSolidBrush(crate::canvas::colorref(th().field))));

        let sys_dpi = GetDpiForSystem().max(96);
        let scale = sys_dpi as f32 / 96.0;
        // Open centred, and never larger than the work area (a 125% laptop
        // screen is only 864 logical pixels tall).
        let mut wa: RECT = std::mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut RECT as *mut _, 0);
        let (aw, ah) = (wa.right - wa.left, wa.bottom - wa.top);
        let ww = ((1360.0 * scale) as i32).min(aw - (24.0 * scale) as i32);
        let wh = ((880.0 * scale) as i32).min(ah - (24.0 * scale) as i32);
        let (wx, wy) = if aw > 0 {
            (wa.left + (aw - ww) / 2, wa.top + (ah - wh) / 2)
        } else {
            (CW_USEDEFAULT, CW_USEDEFAULT)
        };
        let admin = is_admin();
        let title = wide(if admin {
            "Agent Ledger (Administrator)"
        } else {
            "Agent Ledger"
        });
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            wx,
            wy,
            ww,
            wh,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            inst,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        style_window(hwnd);

        let edit_class = wide("EDIT");
        let make_edit = |id: usize, cue: &str| {
            let h = CreateWindowExW(
                0,
                edit_class.as_ptr(),
                std::ptr::null(),
                WS_CHILD | WS_VISIBLE | 0x0080, // ES_AUTOHSCROLL
                0,
                0,
                10,
                10,
                hwnd,
                id as HMENU,
                inst,
                std::ptr::null(),
            );
            let cue = wide(cue);
            SendMessageW(h, EM_SETCUEBANNER, 1, cue.as_ptr() as isize);
            h
        };
        let search = make_edit(ID_SEARCH, "Search sessions and folders   Ctrl+F");
        let from_edit = make_edit(ID_FROM, "YYYY-MM-DD");
        let to_edit = make_edit(ID_TO, "YYYY-MM-DD");

        let dpi = GetDpiForWindow(hwnd).max(96);
        let mut app = App::new(
            settings.as_ref(),
            base,
            accent,
            dpi as f32 / 96.0,
            hwnd,
            admin,
            search,
            from_edit,
            to_edit,
        );
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        app.client = (rc.right, rc.bottom);
        let (f, t) = (time::fmt_ymd(app.custom.0), time::fmt_ymd(app.custom.1));
        SetWindowTextW(from_edit, wide(&f).as_ptr());
        SetWindowTextW(to_edit, wide(&t).as_ptr());
        app.set_fonts();
        SetTimer(hwnd, TIMER_REFRESH, 60_000, None);
        app.start_scan();
        APP.with(|a| *a.borrow_mut() = Some(app));

        ShowWindow(hwnd, SW_SHOWDEFAULT);
        UpdateWindow(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        APP.with(|a| a.borrow_mut().take());
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn dashboard_interactions() {
        let null = std::ptr::null_mut();
        let mut app = App::new(
            None,
            theme::Base::Midnight,
            None,
            1.0,
            null,
            false,
            null,
            null,
            null,
        );
        let today = time::today();
        app.sessions = Provider::ALL
            .iter()
            .enumerate()
            .map(|(i, &provider)| Session {
                provider,
                client: if i < 2 {
                    "T3 Code".to_string()
                } else {
                    provider.label().to_string()
                },
                id: i.to_string(),
                title: "Example session".into(),
                folder: "Example".into(),
                started: 100,
                updated: 500,
                bytes: 1000,
                paths: vec![PathBuf::from(format!("sample-{i}.jsonl"))],
                buckets: (0..90)
                    .filter(|n| n % 4 != 0)
                    .map(|n| crate::model::Bucket {
                        day: today - n,
                        model: "sample-model".into(),
                        usage: crate::model::Usage {
                            input: ((n * 43) % 117) as u64 * 1000,
                            ..Default::default()
                        },
                        reported_cost: None,
                        cost: Some(0.13),
                    })
                    .collect(),
                tracks_tokens: true,
                messages: 2,
                db: None,
            })
            .collect();
        app.client = (1220, 810);
        assert!(!app.clients_open);
        app.toggle_clients();
        app.google_open = true;
        app.chart_mode = ChartMode::Heatmap;
        app.tab = Tab::Sessions;
        app.recompute();
        let mut c = Canvas::new();
        c.ensure(1220, 810);
        c.begin(0, 810);
        let mut f = Frame::default();
        app.draw(&mut c, &mut f);
        assert!(f.hits.iter().any(|(_, h)| *h == Hit::Csv));
        assert!(f
            .hits
            .iter()
            .any(|(_, h)| *h == Hit::Agent(Agents::google())));
        assert!(f
            .hits
            .iter()
            .any(|(_, h)| matches!(h,Hit::Client(Some(name)) if name=="T3 Code")));
        assert!(f.hits.iter().any(|(_, h)| matches!(h, Hit::Details(_))));
        let refresh = f
            .hits
            .iter()
            .find(|(_, hit)| *hit == Hit::Refresh)
            .unwrap()
            .0;
        assert!(refresh.y < app.header_h() && refresh.right() == app.main_x() + app.main_w());
        assert!(f.hits.iter().any(|(_, hit)| *hit == Hit::ToggleClients));
        app.scanning = true;
        assert!(app.confirm_text(&[0]).is_none());
        app.scanning = false;
        let (_, targets) = app.confirm_text(&[0]).unwrap();
        app.sessions.swap(0, 1);
        assert_eq!(targets[0].id, "0");
        assert!(!crate::cleanup::unchanged(&targets[0], &app.sessions[0]));
        app.finish_confirmation(targets, false);
        assert!(!app.confirming);
        app.sessions.swap(0, 1);
        app.hits = f.hits;
        let click = |app: &mut App, hit: Hit| {
            let (r, _) = app.hits.iter().find(|(_, h)| *h == hit).unwrap();
            app.click(r.x + r.w / 2, r.y + r.h / 2);
        };
        click(&mut app, Hit::Agent(Agents::only(Provider::ClaudeCode)));
        click(&mut app, Hit::Agent(Agents::only(Provider::Codex)));
        app.recompute();
        assert_eq!(app.derived.rows.len(), 2);
        assert_eq!(app.derived.clients, vec![("T3 Code".into(), 2)]);
        assert_eq!(app.card_data().tokens, app.derived.total.total());
        click(&mut app, Hit::Agent(Agents::default()));
        app.recompute();
        assert_eq!(app.derived.rows.len(), 7);
        app.client_filter = Some("T3 Code".into());
        app.toggle_clients();
        assert!(app.client_filter.is_none());
        assert!(!app.clients_open);
        assert_ne!(App::activity_color(1.0), th().accent);
        assert_ne!(App::activity_color(0.0), App::activity_color(1.0));
        if let Ok(path) = std::env::var("LEDGER_TEST_SCREEN") {
            app.chart_mode = ChartMode::Agents;
            for (base, suffix) in [
                (theme::Base::Midnight, "dark"),
                (theme::Base::Light, "light"),
            ] {
                theme::set(theme::build(base, None));
                app.draw(&mut c, &mut Frame::default());
                let path = std::path::Path::new(&path).with_extension(format!("{suffix}.png"));
                export::save(&path.with_extension("card.png"), &app.card_data(), None).unwrap();
                let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), 1220, 810);
                enc.set_color(png::ColorType::Rgb);
                enc.set_depth(png::BitDepth::Eight);
                let data: Vec<u8> = (0..810)
                    .flat_map(|y| {
                        c.row(y)
                            .iter()
                            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                    })
                    .collect();
                enc.write_header().unwrap().write_image_data(&data).unwrap();
            }
        }
    }
}
