//! The window: one custom-drawn Win32 surface plus three native edit boxes.
//!
//! Drawing is immediate-mode. Every paint walks the layout, draws, and records
//! click targets (`Hit`s); mouse handling looks clicks up in that list. Modal
//! dialogs (confirmations, the save dialog) run *outside* any borrow of the
//! app state, because Windows keeps dispatching paints while they are open.

use crate::canvas::{alpha, Canvas, Fonts, R, CENTER, LEFT, PATH, RIGHT};
use crate::derive::{self, Derived, Filter, RangeKind, SortKey};
use crate::model::{folder_name, Provider, Session};
use crate::scan::{self, ScanResult};
use crate::{export, fmt, store, time, trash};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const BG: u32 = 0xFF0D0F13;
pub const SIDE: u32 = 0xFF12141A;
pub const CARD: u32 = 0xFF161920;
pub const LINE: u32 = 0xFF242833;
pub const HOVER: u32 = 0xFF1C2029;
pub const SEL: u32 = 0xFF262C3A;
pub const FIELD: u32 = 0xFF1A1E26;
pub const TEXT: u32 = 0xFFE8EAEF;
pub const DIM: u32 = 0xFFA3AAB7;
pub const FAINT: u32 = 0xFF6E7582;
pub const ACCENT: u32 = 0xFF8EA6FF;
pub const DANGER: u32 = 0xFFF0716A;
pub const GOOD: u32 = 0xFF4CC38A;

const WM_SCAN_DONE: u32 = WM_APP + 1;
const TIMER_TOAST: usize = 1;
const ID_SEARCH: usize = 101;
const ID_FROM: usize = 102;
const ID_TO: usize = 103;
const EM_SETCUEBANNER: u32 = 0x1501;
const EN_CHANGE: u32 = 0x0300;
const WM_MOUSELEAVE: u32 = 0x02A3;

// Segoe MDL2 Assets glyphs.
const IC_RIGHT: &str = "\u{E76C}";
const IC_DOWN: &str = "\u{E70D}";
const IC_UP: &str = "\u{E70E}";
const IC_MORE: &str = "\u{E712}";
const IC_TRASH: &str = "\u{E74D}";
const IC_LOCK: &str = "\u{E72E}";
const IC_BOX: &str = "\u{E739}";
const IC_CHECKED: &str = "\u{E73A}";
const IC_SEARCH: &str = "\u{E721}";
const IC_SHARE: &str = "\u{E72D}";
const IC_REFRESH: &str = "\u{E72C}";

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Tab {
    Folders,
    Sessions,
    Models,
}

#[derive(Clone, PartialEq, Debug)]
enum Hit {
    Agent(Option<Provider>),
    Client(Option<String>),
    Range(RangeKind),
    Tab(Tab),
    Sort(SortKey),
    Folder(String),
    FolderMenu(usize),
    Check(usize),
    Delete(usize),
    MenuItem(usize),
    Refresh,
    Export,
    DeleteSelected,
    ClearSelection,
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
    Export,
}

#[derive(Serialize, Deserialize)]
struct Settings {
    range: RangeKind,
    tab: Tab,
    sort: SortKey,
    desc: bool,
    custom_from: i32,
    custom_to: i32,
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

struct App {
    hwnd: HWND,
    scale: f32,
    fonts: Fonts,
    canvas: Option<Canvas>,
    client: (i32, i32),

    sessions: Vec<Session>,
    found: Vec<Provider>,
    price_sources: Vec<&'static str>,
    scanning: bool,
    scan_info: Option<(u64, usize, usize)>,
    notes: Vec<String>,

    range: RangeKind,
    custom: (i32, i32),
    provider: Option<Provider>,
    client_filter: Option<String>,
    query: String,
    tab: Tab,
    sort: SortKey,
    desc: bool,
    expanded: HashSet<String>,
    selected: HashSet<usize>,

    scroll: i32,
    max_scroll: i32,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
    mouse: (i32, i32),
    tracking: bool,
    menu: Option<Menu>,
    toast: Option<String>,

    derived: Derived,
    dirty: bool,

    search: HWND,
    from_edit: HWND,
    to_edit: HWND,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static FIELD_BRUSH: Cell<HBRUSH> = const { Cell::new(std::ptr::null_mut()) };
}

fn with_app<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn lo(l: isize) -> i32 {
    (l & 0xFFFF) as u16 as i16 as i32
}

fn hi(l: isize) -> i32 {
    ((l >> 16) & 0xFFFF) as u16 as i16 as i32
}

fn private_bytes() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut pmc: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
    pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let ok = unsafe {
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc as *mut _ as *mut PROCESS_MEMORY_COUNTERS, pmc.cb)
    };
    if ok != 0 {
        pmc.PrivateUsage as u64
    } else {
        0
    }
}

impl App {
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
        self.menu.is_none() && r.contains(self.mouse.0, self.mouse.1) && clip.contains(self.mouse.0, self.mouse.1)
    }

    fn save_settings(&self) {
        store::write_json(
            "settings.json",
            &Settings {
                range: self.range,
                tab: self.tab,
                sort: self.sort,
                desc: self.desc,
                custom_from: self.custom.0,
                custom_to: self.custom.1,
            },
        );
    }

    fn invalidate(&self) {
        unsafe {
            InvalidateRect(self.hwnd, std::ptr::null(), 0);
        }
    }

    fn recompute(&mut self) {
        let (from, to) = derive::bounds(self.range, self.custom, time::today(), &self.sessions);
        self.derived = derive::derive(
            &self.sessions,
            &Filter {
                from,
                to,
                provider: self.provider,
                client: self.client_filter.as_deref(),
                query: &self.query,
                sort: self.sort,
                desc: self.desc,
            },
        );
        self.dirty = false;
    }

    fn changed(&mut self) {
        self.dirty = true;
        self.invalidate();
    }

    fn start_scan(&mut self) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        let hwnd = self.hwnd as isize;
        std::thread::spawn(move || {
            let r = Box::new(scan::scan_all());
            unsafe {
                if PostMessageW(hwnd as HWND, WM_SCAN_DONE, 0, Box::into_raw(r) as isize) == 0 {
                    // Window already gone; nothing to show.
                }
            }
        });
        self.invalidate();
    }

    fn apply_scan(&mut self, r: ScanResult) {
        self.scanning = false;
        self.sessions = r.sessions;
        let mut found: Vec<Provider> = self.sessions.iter().map(|s| s.provider).collect();
        found.sort();
        found.dedup();
        self.found = found;
        self.price_sources = r.pricing.sources;
        self.scan_info = Some((r.millis, r.parsed, r.cached));
        self.notes = r.notes;
        self.selected.clear();
        self.menu = None;
        self.changed();
    }

    fn layout_edits(&self) {
        let fh = self.p(20);
        let s = self.search_rect();
        let (a, b) = self.date_rects();
        let place = |h: HWND, r: R, left: i32| unsafe {
            MoveWindow(h, r.x + left, r.y + (r.h - fh) / 2, r.w - left - self.p(10), fh, 1);
        };
        place(self.search, s, self.p(36));
        place(self.from_edit, a, self.p(12));
        place(self.to_edit, b, self.p(12));
        let show = if self.range == RangeKind::Custom { SW_SHOW } else { SW_HIDE };
        unsafe {
            ShowWindow(self.from_edit, show);
            ShowWindow(self.to_edit, show);
        }
    }

    fn set_fonts(&mut self) {
        self.fonts = Fonts::new(self.scale);
        for h in [self.search, self.from_edit, self.to_edit] {
            unsafe {
                SendMessageW(h, WM_SETFONT, self.fonts.body as usize, 1);
            }
        }
        self.layout_edits();
    }

    // ----- painting ------------------------------------------------------

    fn paint(&mut self, hdc: HDC) {
        if self.dirty {
            self.recompute();
        }
        let (w, h) = self.client;
        if w <= 0 || h <= 0 {
            return;
        }
        let strip = self.p(96).max(48);
        let mut c = self.canvas.take().unwrap_or_else(Canvas::new);
        c.ensure(w, strip);
        let mut first: Option<Frame> = None;
        let mut y = 0;
        while y < h {
            let sh = strip.min(h - y);
            c.begin(y, sh);
            let mut f = Frame::default();
            self.draw(&mut c, &mut f);
            c.blit(hdc);
            if first.is_none() {
                first = Some(f);
            }
            y += sh;
        }
        self.canvas = Some(c);
        if let Some(f) = first {
            self.hits = f.hits;
            let content = f.bottom + self.scroll + self.p(28);
            self.max_scroll = (content - h).max(0);
            if self.scroll > self.max_scroll {
                self.scroll = self.max_scroll;
                self.invalidate();
            }
        }
    }

    fn draw(&self, c: &mut Canvas, f: &mut Frame) {
        let (w, h) = self.client;
        c.fill(R::new(0, 0, w, h), BG);
        self.sidebar(c, f);
        self.header(c, f);

        let clip = R::new(self.side_w(), self.header_h(), w - self.side_w(), h - self.header_h());
        c.set_clip(clip);
        let mut y = self.header_h() + self.p(6) - self.scroll;
        if self.sessions.is_empty() {
            let msg = if self.scanning { "Reading session logs…" } else { "No agent history found on this PC yet." };
            c.text(msg, R::new(self.main_x(), y + self.p(80), self.main_w(), self.p(24)), self.fonts.body, DIM, CENTER);
            if !self.scanning {
                let sub = "Agent Ledger reads Claude Code, Codex, OpenCode, Gemini CLI and Antigravity logs from your user profile.";
                c.text(sub, R::new(self.main_x(), y + self.p(108), self.main_w(), self.p(20)), self.fonts.small, FAINT, CENTER);
            }
            f.bottom = y + self.p(140);
        } else {
            y = self.cards(c, f, y, &clip);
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
        c.fill(full, SIDE);
        c.fill(R::new(sw - 1, 0, 1, h), LINE);
        let fo = &self.fonts;

        // Mark: three rising bars.
        let m = R::new(self.p(20), self.p(22), self.p(30), self.p(30));
        c.rrect(m, self.p(8) as f32, 0xFF1F2430);
        let bw = self.p(5);
        for (i, (hh, col)) in [(9.0, Provider::GeminiCli.color()), (15.0, Provider::Codex.color()), (20.0, Provider::ClaudeCode.color())]
            .iter()
            .enumerate()
        {
            let bh = self.p(*hh);
            let x = m.x + self.p(6) + i as i32 * (bw + self.p(2));
            c.rrect(R::new(x, m.bottom() - self.p(5) - bh, bw, bh), 1.5 * self.scale, *col);
        }
        c.text("Agent Ledger", R::new(self.p(60), self.p(20), sw - self.p(70), self.p(20)), fo.body_sb, TEXT, LEFT);
        let sub = if self.scanning {
            "Reading logs…".to_string()
        } else if let Some((ms, parsed, _)) = self.scan_info {
            format!("{} · read in {:.1} s{}", fmt::plural(self.sessions.len(), "session", "sessions"), ms as f64 / 1000.0, if parsed == 0 { " (cached)" } else { "" })
        } else {
            String::new()
        };
        c.text(&sub, R::new(self.p(60), self.p(39), sw - self.p(70), self.p(16)), fo.tiny, FAINT, LEFT);

        let d = &self.derived;
        let mut y = self.p(80);
        c.text("AGENTS", R::new(self.p(22), y, sw, self.p(16)), fo.cap, FAINT, LEFT);
        y += self.p(22);
        let mut rows: Vec<(Option<Provider>, String, u32, &derive::Agg)> =
            vec![(None, "All agents".to_string(), TEXT, &d.all)];
        for p in &self.found {
            rows.push((Some(*p), p.label().to_string(), p.color(), &d.providers[p.index()]));
        }
        for (p, label, color, agg) in rows {
            let r = R::new(self.p(10), y, sw - self.p(20), self.p(50));
            let selected = self.provider == p;
            if selected {
                c.rrect(r, self.p(8) as f32, SEL);
            } else if self.hot(&r, &full) {
                c.rrect(r, self.p(8) as f32, HOVER);
            }
            let cy = r.y + self.p(17);
            if p.is_some() {
                c.circle(r.x + self.p(14), cy, self.p(4), color);
            } else {
                c.circle(r.x + self.p(14), cy, self.p(5), DIM);
                c.circle(r.x + self.p(14), cy, self.p(3), if selected { SEL } else { SIDE });
            }
            c.text(&label, R::new(r.x + self.p(28), r.y + self.p(7), r.w - self.p(110), self.p(20)), fo.body_md, TEXT, LEFT);
            let tracks = p != Some(Provider::Antigravity);
            let right = if tracks { fmt::tokens(agg.usage.total()) } else { String::new() };
            c.text(&right, R::new(r.right() - self.p(92), r.y + self.p(7), self.p(80), self.p(20)), fo.small_md, DIM, RIGHT);
            let line2 = if tracks {
                format!("{} · {}", fmt::cost(agg.cost), fmt::plural(agg.sessions as usize, "session", "sessions"))
            } else {
                format!("{} · no token data", fmt::plural(agg.sessions as usize, "session", "sessions"))
            };
            c.text(&line2, R::new(r.x + self.p(28), r.y + self.p(27), r.w - self.p(40), self.p(16)), fo.tiny, FAINT, LEFT);
            f.hit(r, &full, Hit::Agent(p));
            y += self.p(52);
        }

        if d.clients.len() > 1 || self.client_filter.is_some() {
            y += self.p(14);
            c.text("CLIENTS", R::new(self.p(22), y, sw, self.p(16)), fo.cap, FAINT, LEFT);
            y += self.p(22);
            let bottom_limit = h - self.p(150);
            for (name, n) in &d.clients {
                if y + self.p(30) > bottom_limit {
                    break;
                }
                let r = R::new(self.p(10), y, sw - self.p(20), self.p(30));
                let selected = self.client_filter.as_deref() == Some(name.as_str());
                if selected {
                    c.rrect(r, self.p(7) as f32, SEL);
                } else if self.hot(&r, &full) {
                    c.rrect(r, self.p(7) as f32, HOVER);
                }
                c.text(name, R::new(r.x + self.p(14), r.y, r.w - self.p(60), r.h), fo.small, if selected { TEXT } else { DIM }, LEFT);
                c.text(&n.to_string(), R::new(r.right() - self.p(52), r.y, self.p(40), r.h), fo.tiny, FAINT, RIGHT);
                f.hit(r, &full, Hit::Client(if selected { None } else { Some(name.clone()) }));
                y += self.p(31);
            }
        }

        // Bottom actions.
        let bx = self.p(16);
        let bw = sw - self.p(32);
        let export = R::new(bx, h - self.p(128), bw, self.p(36));
        let refresh = R::new(bx, h - self.p(86), bw, self.p(36));
        for (r, icon, label, hit, primary) in [
            (export, IC_SHARE, "Export image", Hit::Export, true),
            (refresh, IC_REFRESH, if self.scanning { "Refreshing…" } else { "Refresh" }, Hit::Refresh, false),
        ] {
            let hot = self.hot(&r, &full);
            let (bg, border) = if primary {
                (if hot { 0xFF2C3550 } else { 0xFF232A3F }, 0xFF34405F)
            } else {
                (if hot { HOVER } else { SIDE }, LINE)
            };
            c.panel(r, self.p(9) as f32, bg, border);
            let tw = c.measure(label, fo.small_md) + self.p(24);
            let x0 = r.x + (r.w - tw) / 2;
            c.text(icon, R::new(x0, r.y, self.p(18), r.h), fo.icon_sm, if primary { ACCENT } else { DIM }, LEFT);
            c.text(label, R::new(x0 + self.p(24), r.y, tw, r.h), fo.small_md, TEXT, LEFT);
            if !label.is_empty() && hit == Hit::Refresh {
                c.text("F5", R::new(r.right() - self.p(40), r.y, self.p(28), r.h), fo.tiny, FAINT, RIGHT);
            }
            f.hit(r, &full, hit);
        }
        let mem = format!("Memory {} · no background tasks", fmt::bytes(private_bytes()));
        c.text(&mem, R::new(bx, h - self.p(40), bw, self.p(16)), fo.tiny, FAINT, LEFT);
        let src = format!("Prices: {}", self.price_sources.join(" + "));
        c.text(&src, R::new(bx, h - self.p(24), bw, self.p(16)), fo.tiny, FAINT, LEFT);
    }

    fn segmented(&self, c: &mut Canvas, f: &mut Frame, right: i32, y: i32, items: &[(String, Hit, bool)]) -> R {
        let fo = &self.fonts;
        let widths: Vec<i32> = items.iter().map(|(l, _, _)| c.measure(l, fo.small_md) + self.p(24)).collect();
        let total: i32 = widths.iter().sum::<i32>() + self.p(6);
        let box_ = R::new(right - total, y, total, self.p(34));
        c.panel(box_, self.p(10) as f32, FIELD, LINE);
        let full = R::new(0, 0, self.client.0, self.client.1);
        let mut x = box_.x + self.p(3);
        for ((label, hit, selected), w) in items.iter().zip(widths) {
            let r = R::new(x, box_.y + self.p(3), w, box_.h - self.p(6));
            if *selected {
                c.rrect(r, self.p(7) as f32, SEL);
            } else if self.hot(&r, &full) {
                c.rrect(r, self.p(7) as f32, HOVER);
            }
            c.text(label, r, fo.small_md, if *selected { TEXT } else { DIM }, CENTER);
            f.hit(r, &full, hit.clone());
            x += w;
        }
        box_
    }

    fn header(&self, c: &mut Canvas, f: &mut Frame) {
        let fo = &self.fonts;
        let d = &self.derived;
        let x = self.main_x();
        let right = x + self.main_w();
        let mut title = match self.provider {
            Some(p) => p.label().to_string(),
            None => "All agents".to_string(),
        };
        if let Some(cl) = &self.client_filter {
            title = format!("{title} · {cl}");
        }
        c.text(&title, R::new(x, self.p(20), self.main_w() / 2, self.p(30)), fo.h1, TEXT, LEFT);
        let sub = format!("{} · {} – {}", self.range.long(), time::fmt_day(d.from), time::fmt_day(d.to));
        c.text(&sub, R::new(x, self.p(51), self.main_w() / 2, self.p(18)), fo.small, FAINT, LEFT);

        let chips: Vec<(String, Hit, bool)> = RangeKind::ALL
            .iter()
            .map(|r| (r.label().to_string(), Hit::Range(*r), *r == self.range))
            .collect();
        self.segmented(c, f, right, self.p(24), &chips);

        let s = self.search_rect();
        c.panel(s, self.p(9) as f32, FIELD, LINE);
        c.text(IC_SEARCH, R::new(s.x + self.p(12), s.y, self.p(18), s.h), fo.icon_sm, FAINT, LEFT);
        if self.range == RangeKind::Custom {
            let (a, b) = self.date_rects();
            c.panel(a, self.p(9) as f32, FIELD, LINE);
            c.panel(b, self.p(9) as f32, FIELD, LINE);
            c.text("to", R::new(a.right(), a.y, b.x - a.right(), a.h), fo.small, FAINT, CENTER);
        }

        let n = |v: usize| if v > 0 { format!(" {v}") } else { String::new() };
        let tabs = [
            (format!("Folders{}", n(d.folders.len())), Hit::Tab(Tab::Folders), self.tab == Tab::Folders),
            (format!("Sessions{}", n(d.rows.len())), Hit::Tab(Tab::Sessions), self.tab == Tab::Sessions),
            (format!("Models{}", n(d.models.len())), Hit::Tab(Tab::Models), self.tab == Tab::Models),
        ];
        self.segmented(c, f, right, s.y, &tabs);
        c.fill(R::new(self.side_w(), self.header_h() - 1, self.client.0 - self.side_w(), 1), LINE);
    }

    fn cards(&self, c: &mut Canvas, _f: &mut Frame, y: i32, _clip: &R) -> i32 {
        let fo = &self.fonts;
        let d = &self.derived;
        let gap = self.p(12);
        let w = (self.main_w() - 3 * gap) / 4;
        let h = self.p(104);
        let t = d.total;
        let cost_sub = if d.unpriced_tokens > 0 {
            format!("{} tokens have no list price", fmt::tokens(d.unpriced_tokens))
        } else if d.total.total() == 0 {
            "nothing billed in this range".to_string()
        } else {
            "if billed at API list prices".to_string()
        };
        let cards = [
            ("Tokens", fmt::tokens(t.total()), format!("in {} · out {} · cache {}", fmt::tokens(t.input), fmt::tokens(t.output), fmt::tokens(t.cache())), ACCENT),
            ("API value", fmt::cost(d.cost), cost_sub, GOOD),
            ("Sessions", fmt::group(d.rows.len() as u64), format!("{} · {} active days", fmt::plural(d.folders.len(), "folder", "folders"), d.active_days), Provider::ClaudeCode.color()),
            ("On disk", fmt::bytes(d.bytes), "logs, checkpoints and tool output".to_string(), Provider::Antigravity.color()),
        ];
        for (i, (label, value, sub, tint)) in cards.iter().enumerate() {
            let r = R::new(self.main_x() + i as i32 * (w + gap), y, w, h);
            if !c.visible(&r) {
                continue;
            }
            c.panel(r, self.p(12) as f32, CARD, LINE);
            c.rrect(R::new(r.x + self.p(16), r.y + self.p(19), self.p(6), self.p(6)), 3.0 * self.scale, *tint);
            c.text(label, R::new(r.x + self.p(28), r.y + self.p(13), r.w - self.p(40), self.p(18)), fo.small_md, DIM, LEFT);
            c.text(value, R::new(r.x + self.p(16), r.y + self.p(36), r.w - self.p(32), self.p(36)), fo.num, TEXT, LEFT);
            c.text(sub, R::new(r.x + self.p(16), r.y + self.p(75), r.w - self.p(32), self.p(16)), fo.tiny, FAINT, LEFT);
        }
        y + h
    }

    fn chart(&self, c: &mut Canvas, f: &mut Frame, y: i32, clip: &R) -> i32 {
        let fo = &self.fonts;
        let d = &self.derived;
        let card = R::new(self.main_x(), y, self.main_w(), self.p(212));
        if !c.visible(&card) {
            return card.bottom();
        }
        c.panel(card, self.p(12) as f32, CARD, LINE);
        let title = match d.bar_days {
            1 => "Tokens per day".to_string(),
            7 => "Tokens per week".to_string(),
            n => format!("Tokens per {n} days"),
        };
        c.text(&title, R::new(card.x + self.p(18), card.y + self.p(14), self.p(240), self.p(20)), fo.body_sb, TEXT, LEFT);

        let mut per = [0u64; 5];
        for b in &d.bars {
            for (i, t) in b.tokens.iter().enumerate() {
                per[i] += t;
            }
        }
        let mut lx = card.right() - self.p(18);
        for p in Provider::ALL.iter().rev() {
            if per[p.index()] == 0 {
                continue;
            }
            let tw = c.measure(p.label(), fo.tiny);
            lx -= tw;
            c.text(p.label(), R::new(lx, card.y + self.p(14), tw + 2, self.p(20)), fo.tiny, DIM, LEFT);
            lx -= self.p(14);
            c.circle(lx + self.p(5), card.y + self.p(24), self.p(4), p.color());
            lx -= self.p(14);
        }

        let plot = R::new(card.x + self.p(18), card.y + self.p(50), card.w - self.p(36) - self.p(44), card.h - self.p(50) - self.p(36));
        let max = d.bars.iter().map(|b| b.total()).max().unwrap_or(0);
        for i in 0..=3 {
            let gy = plot.bottom() - plot.h * i / 3;
            c.fill(R::new(plot.x, gy, plot.w, 1), if i == 0 { LINE } else { alpha(LINE, 140) });
            if i > 0 && max > 0 {
                let v = max * i as u64 / 3;
                c.text(&fmt::tokens(v), R::new(plot.right() + self.p(6), gy - self.p(8), self.p(44), self.p(16)), fo.tiny, FAINT, LEFT);
            }
        }
        if max == 0 {
            c.text("No token activity in this range", plot, fo.small, FAINT, CENTER);
        }
        let n = d.bars.len().max(1);
        let slot = plot.w as f32 / n as f32;
        let bw = ((slot * 0.68).round() as i32).clamp(1, self.p(22));
        for (i, b) in d.bars.iter().enumerate() {
            let sx = plot.x + (i as f32 * slot) as i32;
            let ex = plot.x + ((i + 1) as f32 * slot) as i32;
            let col = R::new(sx, plot.y - self.p(6), (ex - sx).max(1), plot.h + self.p(6));
            let hot = self.hot(&col, clip);
            if hot {
                c.rrect(col, self.p(4) as f32, alpha(0xFFFFFF, 12));
            }
            let total = b.total();
            if total > 0 && max > 0 {
                let bx = sx + ((slot - bw as f32) / 2.0) as i32;
                let full = ((total as f64 / max as f64) * plot.h as f64).round().max(2.0) as i32;
                let rad = (bw as f32 / 2.0).min(3.0 * self.scale);
                // Top segment first, extended downwards, so only the top is rounded.
                let mut segs: Vec<(u32, i32)> = Vec::new();
                for p in Provider::ALL {
                    let t = b.tokens[p.index()];
                    if t > 0 {
                        segs.push((p.color(), ((t as f64 / total as f64) * full as f64).round() as i32));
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
            f.tip(col, clip, format!("{label}\n{} tokens · {}", fmt::tokens(total), fmt::cost(b.cost)));
        }
        // X labels: first, middle, last.
        if let (Some(first), Some(last)) = (d.bars.first(), d.bars.last()) {
            let ly = plot.bottom() + self.p(8);
            c.text(&time::fmt_day_short(first.from), R::new(plot.x, ly, self.p(120), self.p(16)), fo.tiny, FAINT, LEFT);
            c.text(&time::fmt_day_short(last.to), R::new(plot.right() - self.p(120), ly, self.p(120), self.p(16)), fo.tiny, FAINT, RIGHT);
            if d.bars.len() > 4 {
                let mid = &d.bars[d.bars.len() / 2];
                let mx = plot.x + (d.bars.len() / 2) as i32 * plot.w / d.bars.len() as i32;
                c.text(&time::fmt_day_short(mid.from), R::new(mx - self.p(60), ly, self.p(120), self.p(16)), fo.tiny, FAINT, CENTER);
            }
        }
        card.bottom()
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
                ("Input", 92, None),
                ("Output", 92, None),
                ("Cache", 92, None),
                ("Sessions", 80, None),
                ("Cost", 96, None),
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
        let body_h: i32 = if lines.is_empty() { self.p(110) } else { lines.iter().map(|(k, _)| row_h(*k)).sum() };
        let card = R::new(x, y, w, head_h + body_h + self.p(6));
        c.panel(card, self.p(12) as f32, CARD, LINE);

        // Header.
        let head = R::new(x, y, w, head_h);
        let (cols, _) = self.column_rects(&head);
        let name_label = match self.tab {
            Tab::Folders => "Folder",
            Tab::Sessions => "Session",
            Tab::Models => "Model",
        };
        let name_r = R::new(x + self.p(18), y, cols[0].x - x - self.p(26), head_h);
        let mut heads: Vec<(R, &str, Option<SortKey>, u32)> = vec![(name_r, name_label, Some(SortKey::Name), LEFT)];
        if self.tab == Tab::Models {
            heads[0].2 = None;
        }
        for (r, (label, _, key)) in cols.iter().zip(self.columns()) {
            heads.push((*r, label, key, RIGHT));
        }
        for (r, label, key, align) in heads {
            let active = key.is_some() && key == Some(self.sort);
            let color = if active { TEXT } else if key.is_some() && self.hot(&r, clip) { DIM } else { FAINT };
            let up = label.to_uppercase();
            if active {
                let tw = c.measure(&up, fo.cap);
                let arrow = if self.desc { IC_DOWN } else { IC_UP };
                let ax = if align == RIGHT { r.right() - tw - self.p(16) } else { r.x + tw + self.p(5) };
                c.text(arrow, R::new(ax, r.y, self.p(12), r.h), fo.icon_sm, ACCENT, LEFT);
                let tr = if align == RIGHT { r } else { R::new(r.x, r.y, tw + 2, r.h) };
                c.text(&up, tr, fo.cap, color, align);
            } else {
                c.text(&up, r, fo.cap, color, align);
            }
            if let Some(k) = key {
                f.hit(r, clip, Hit::Sort(k));
            }
        }
        c.fill(R::new(x + 1, y + head_h - 1, w - 2, 1), LINE);

        let mut ry = y + head_h;
        if lines.is_empty() {
            let msg = match self.tab {
                Tab::Models => "No token usage in this range",
                _ if !self.query.trim().is_empty() => "No sessions match your search",
                _ => "No sessions in this range",
            };
            c.text(msg, R::new(x, ry, w, self.p(110)), fo.body, FAINT, CENTER);
            return card.bottom();
        }
        let now = time::now();
        for (i, (kind, idx)) in lines.iter().enumerate() {
            let h = row_h(*kind);
            let r = R::new(x + 1, ry, w - 2, h);
            if r.bottom() >= clip.y && r.y <= clip.bottom() {
                if i > 0 {
                    c.fill(R::new(x + self.p(16), ry, w - self.p(32), 1), alpha(LINE, 170));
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
            c.fill(r.inset(0, 1), HOVER);
        }
        f.hit(r, clip, Hit::Folder(folder.key.clone()));
        c.text(if open { IC_DOWN } else { IC_RIGHT }, R::new(r.x + self.p(16), r.y, self.p(14), r.h), fo.icon_sm, DIM, LEFT);
        let (cols, action) = self.column_rects(&r);
        let nx = r.x + self.p(38);
        let name = folder_name(&folder.path);
        let maxw = cols[0].x - nx - self.p(40);
        let tw = c.measure(name, fo.body_sb).min(maxw);
        c.text(name, R::new(nx, r.y + self.p(9), maxw, self.p(20)), fo.body_sb, TEXT, LEFT);
        let mut dx = nx + tw + self.p(10);
        for p in Provider::ALL {
            if folder.providers & (1 << p.index()) != 0 {
                c.circle(dx + self.p(3), r.y + self.p(19), self.p(3), p.color());
                dx += self.p(10);
            }
        }
        c.text(&folder.path, R::new(nx, r.y + self.p(30), cols[0].x - nx - self.p(16), self.p(16)), fo.tiny, FAINT, PATH);
        let has_tokens = folder.rows.iter().any(|ri| self.sessions[d.rows[*ri].idx].tracks_tokens);
        let vals = [
            (folder.rows.len().to_string(), DIM),
            (if has_tokens { fmt::tokens(folder.usage.total()) } else { "—".into() }, TEXT),
            (if has_tokens { fmt::cost(folder.cost) } else { "—".into() }, TEXT),
            (fmt::bytes(folder.bytes), DIM),
            (time::fmt_relative(folder.updated, time::now()), DIM),
        ];
        for (cr, (v, col)) in cols.iter().zip(vals) {
            c.text(&v, *cr, fo.body, col, RIGHT);
        }
        let btn = R::new(action.x + self.p(10), r.y + (r.h - self.p(32)) / 2, self.p(32), self.p(32));
        let menu_open = self.menu.as_ref().is_some_and(|m| m.anchor == btn);
        if self.hot(&btn, clip) || menu_open {
            c.rrect(btn, self.p(8) as f32, SEL);
        }
        c.text(IC_MORE, btn, fo.icon, if menu_open { TEXT } else { DIM }, CENTER);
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
            c.fill(r.inset(0, 1), alpha(ACCENT, 22));
        } else if hot {
            c.fill(r.inset(0, 1), HOVER);
        }
        f.hit(r, clip, if selectable { Hit::Check(row.idx) } else { Hit::Block });

        let indent = if self.tab == Tab::Folders { self.p(38) } else { self.p(16) };
        let bx = r.x + indent;
        if selectable {
            let icon = if checked { IC_CHECKED } else { IC_BOX };
            let col = if checked { ACCENT } else if hot { DIM } else { FAINT };
            c.text(icon, R::new(bx, r.y, self.p(18), r.h), fo.icon, col, LEFT);
        }
        let (cols, action) = self.column_rects(&r);
        let tx = bx + self.p(28);
        c.text(&s.title, R::new(tx, r.y + self.p(8), cols[0].x - tx - self.p(16), self.p(20)), fo.body, TEXT, LEFT);
        c.circle(tx + self.p(3), r.y + self.p(36), self.p(3), s.provider.color());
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
            meta.push_str(&format!(" · {}", fmt::plural(s.messages as usize, if s.tracks_tokens { "reply" } else { "step" }, if s.tracks_tokens { "replies" } else { "steps" })));
        }
        c.text(&meta, R::new(tx + self.p(12), r.y + self.p(28), cols[0].x - tx - self.p(28), self.p(16)), fo.tiny, FAINT, LEFT);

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
        if !s.tracks_tokens {
            f.tip(cols[1], clip, "Antigravity doesn't keep readable token counts".to_string());
        }
        let vals = [(first, DIM), (tok, TEXT), (cost, DIM), (fmt::bytes(s.bytes), DIM), (time::fmt_relative(s.updated, now), DIM)];
        for (cr, (v, col)) in cols.iter().zip(vals) {
            c.text(&v, *cr, fo.small, col, RIGHT);
        }

        let btn = R::new(action.x + self.p(10), r.y + (r.h - self.p(32)) / 2, self.p(32), self.p(32));
        if s.is_live(now) {
            c.circle(btn.x + self.p(8), btn.y + self.p(16), self.p(3), GOOD);
            c.text("Live", R::new(btn.x + self.p(14), btn.y, self.p(30), btn.h), fo.tiny, GOOD, LEFT);
            f.tip(btn, clip, "Active in the last 10 minutes, so it can't be deleted".to_string());
        } else if s.deletable() {
            let bhot = self.hot(&btn, clip);
            if bhot {
                c.rrect(btn, self.p(8) as f32, alpha(DANGER, 40));
            }
            c.text(IC_TRASH, btn, fo.icon, if bhot { DANGER } else if hot { DIM } else { FAINT }, CENTER);
            f.hit(btn, clip, Hit::Delete(row.idx));
            f.tip(btn, clip, format!("Move to Recycle Bin ({})", fmt::bytes(s.bytes)));
        } else {
            c.text(IC_LOCK, btn, fo.icon_sm, FAINT, CENTER);
            f.tip(btn, clip, format!("Stored inside {}'s database; delete it there", s.client));
        }
    }

    fn model_row(&self, c: &mut Canvas, f: &mut Frame, r: R, mi: usize, clip: &R) {
        let fo = &self.fonts;
        let d = &self.derived;
        let m = &d.models[mi];
        if self.hot(&r, clip) {
            c.fill(r.inset(0, 1), HOVER);
        }
        let (cols, _) = self.column_rects(&r);
        let tx = r.x + self.p(18);
        let nw = cols[0].x - tx - self.p(24);
        c.text(&m.model, R::new(tx, r.y + self.p(8), nw, self.p(20)), fo.body, TEXT, LEFT);
        c.circle(tx + self.p(3), r.y + self.p(36), self.p(3), m.provider.color());
        let share = if d.total.total() > 0 { m.usage.total() as f64 / d.total.total() as f64 } else { 0.0 };
        let label = format!("{} · {} · {:.1}% of tokens", m.provider.label(), fmt::tokens(m.usage.total()), share * 100.0);
        c.text(&label, R::new(tx + self.p(12), r.y + self.p(28), nw - self.p(12), self.p(16)), fo.tiny, FAINT, LEFT);
        let u = m.usage;
        let cost = if m.priced { fmt::cost(m.cost) } else { "—".to_string() };
        if !m.priced {
            f.tip(cols[4], clip, "No list price known. Add one in %LOCALAPPDATA%\\AgentLedger\\prices.json".to_string());
        }
        let vals = [
            (fmt::tokens(u.input), DIM),
            (fmt::tokens(u.output), DIM),
            (fmt::tokens(u.cache()), DIM),
            (m.sessions.to_string(), DIM),
            (cost, TEXT),
        ];
        for (cr, (v, col)) in cols.iter().zip(vals) {
            c.text(&v, *cr, fo.small, col, RIGHT);
        }
    }

    fn overlays(&self, c: &mut Canvas, f: &mut Frame) {
        let fo = &self.fonts;
        let (w, h) = self.client;
        let full = R::new(0, 0, w, h);

        if !self.selected.is_empty() {
            let bar = R::new(self.main_x(), h - self.p(76), self.main_w(), self.p(56));
            for i in (1..=3).rev() {
                c.rrect(R::new(bar.x - i * 2, bar.y - i * 2 + 4, bar.w + i * 4, bar.h + i * 4), self.p(14) as f32, alpha(0, 28));
            }
            c.panel(bar, self.p(12) as f32, 0xFF1E2330, 0xFF323A4C);
            f.hit(bar, &full, Hit::Block);
            let bytes: u64 = self.selected.iter().map(|i| self.sessions[*i].bytes).sum();
            let label = format!("{} selected · {}", fmt::plural(self.selected.len(), "session", "sessions"), fmt::bytes(bytes));
            c.text(&label, R::new(bar.x + self.p(20), bar.y, bar.w / 2, bar.h), fo.body_md, TEXT, LEFT);
            let del = R::new(bar.right() - self.p(206), bar.y + self.p(10), self.p(190), self.p(36));
            let clear = R::new(del.x - self.p(92), del.y, self.p(82), del.h);
            let dh = self.hot(&del, &full);
            c.rrect(del, self.p(9) as f32, if dh { 0xFFD9564F } else { 0xFFC0463F });
            c.text(IC_TRASH, R::new(del.x + self.p(16), del.y, self.p(18), del.h), fo.icon_sm, 0xFFFFFFFF, LEFT);
            c.text("Move to Recycle Bin", R::new(del.x + self.p(36), del.y, del.w - self.p(40), del.h), fo.small_md, 0xFFFFFFFF, LEFT);
            if self.hot(&clear, &full) {
                c.rrect(clear, self.p(9) as f32, HOVER);
            }
            c.text("Clear", clear, fo.small_md, DIM, CENTER);
            f.hit(del, &full, Hit::DeleteSelected);
            f.hit(clear, &full, Hit::ClearSelection);
        }

        if let Some(t) = &self.toast {
            let tw = c.measure(t, fo.small_md) + self.p(40);
            let off = if self.selected.is_empty() { self.p(28) } else { self.p(92) };
            let r = R::new(self.main_x() + (self.main_w() - tw) / 2, h - off - self.p(38), tw, self.p(38));
            c.panel(r, self.p(19) as f32, 0xFF262D3D, 0xFF37415A);
            c.text(t, r, fo.small_md, TEXT, CENTER);
        }

        if let Some(m) = &self.menu {
            let mw = self.p(286);
            let ih = self.p(34);
            let mh = ih * m.items.len() as i32 + self.p(12);
            let mut x = m.anchor.right() - mw;
            let mut y = m.anchor.bottom() + self.p(4);
            if y + mh > h - self.p(8) {
                y = m.anchor.y - mh - self.p(4);
            }
            x = x.max(self.side_w() + self.p(8));
            let r = R::new(x, y, mw, mh);
            for i in (1..=4).rev() {
                c.rrect(R::new(r.x - i, r.y - i + 6, r.w + 2 * i, r.h + 2 * i), self.p(12) as f32, alpha(0, 30));
            }
            c.panel(r, self.p(10) as f32, 0xFF1D212B, 0xFF333A4A);
            f.hit(r, &full, Hit::Block);
            for (i, it) in m.items.iter().enumerate() {
                let ir = R::new(r.x + self.p(6), r.y + self.p(6) + i as i32 * ih, r.w - self.p(12), ih);
                let hot = it.enabled && ir.contains(self.mouse.0, self.mouse.1);
                if hot {
                    c.rrect(ir, self.p(7) as f32, if it.danger { alpha(DANGER, 36) } else { SEL });
                }
                let col = if !it.enabled { FAINT } else if it.danger { DANGER } else { TEXT };
                c.text(&it.label, R::new(ir.x + self.p(12), ir.y, ir.w - self.p(20), ir.h), fo.small_md, col, LEFT);
                if it.enabled {
                    f.hit(ir, &full, Hit::MenuItem(i));
                }
            }
        }

        // Tooltip for whatever the mouse rests on.
        if self.menu.is_none() {
            if let Some((_, tip)) = f.tips.iter().rev().find(|(r, _)| r.contains(self.mouse.0, self.mouse.1)) {
                let lines: Vec<&str> = tip.lines().collect();
                let lw = lines.iter().map(|l| c.measure(l, fo.small)).max().unwrap_or(0);
                let lh = self.p(18);
                let tw = lw + self.p(24);
                let th = lh * lines.len() as i32 + self.p(14);
                let mut x = self.mouse.0 + self.p(14);
                let mut y = self.mouse.1 + self.p(18);
                if x + tw > w - self.p(8) {
                    x = self.mouse.0 - tw - self.p(10);
                }
                if y + th > h - self.p(8) {
                    y = self.mouse.1 - th - self.p(10);
                }
                let r = R::new(x, y, tw, th);
                c.panel(r, self.p(8) as f32, 0xFF232835, 0xFF394257);
                for (i, l) in lines.iter().enumerate() {
                    let col = if i == 0 && lines.len() > 1 { DIM } else { TEXT };
                    c.text(l, R::new(r.x + self.p(12), r.y + self.p(7) + i as i32 * lh, lw + 4, lh), fo.small, col, LEFT);
                }
            }
        }
    }

    // ----- input ---------------------------------------------------------

    fn hit_at(&self, x: i32, y: i32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, h)| h.clone())
    }

    fn mouse_move(&mut self, x: i32, y: i32) {
        let before = self.mouse;
        self.mouse = (x, y);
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
        self.hover = self.hit_at(x, y);
        if before != self.mouse {
            self.invalidate();
        }
    }

    fn deletable_ids(&self, ids: &[usize]) -> Vec<usize> {
        let now = time::now();
        ids.iter()
            .copied()
            .filter(|i| self.sessions.get(*i).is_some_and(|s| s.deletable() && !s.is_live(now)))
            .collect()
    }

    fn open_folder_menu(&mut self, fi: usize) {
        let d = &self.derived;
        let Some(folder) = d.folders.get(fi) else { return };
        let ids: Vec<usize> = folder.rows.iter().map(|ri| d.rows[*ri].idx).collect();
        let all = self.deletable_ids(&ids);
        let now = time::now();
        let old: Vec<usize> = all.iter().copied().filter(|i| now - self.sessions[*i].updated > 30 * 86_400).collect();
        let empty: Vec<usize> = all
            .iter()
            .copied()
            .filter(|i| self.sessions[*i].buckets.iter().all(|b| b.usage.is_zero()) && self.sessions[*i].tracks_tokens)
            .collect();
        let bytes = |v: &[usize]| fmt::bytes(v.iter().map(|i| self.sessions[*i].bytes).sum());
        let kept = ids.len() - all.len();
        let mut items = vec![MenuItem {
            label: format!("Select all {}", fmt::plural(all.len(), "session", "sessions")),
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
            label: "Open folder in Explorer".to_string(),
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
                        MenuAction::Open(path) => {
                            let w = wide(&path);
                            let op = wide("open");
                            unsafe {
                                windows_sys::Win32::UI::Shell::ShellExecuteW(self.hwnd, op.as_ptr(), w.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
                            }
                        }
                        MenuAction::Copy(text) => {
                            copy_text(self.hwnd, &text);
                            self.show_toast("Path copied");
                        }
                    }
                }
            }
            return Deferred::Nothing;
        }
        let Some(hit) = hit else { return Deferred::Nothing };
        match hit {
            Hit::Agent(p) => {
                self.provider = if self.provider == p { None } else { p };
                self.client_filter = None;
                self.scroll = 0;
                self.changed();
            }
            Hit::Client(c) => {
                self.client_filter = c;
                self.scroll = 0;
                self.changed();
            }
            Hit::Range(r) => {
                self.range = r;
                self.layout_edits();
                self.save_settings();
                self.changed();
            }
            Hit::Tab(t) => {
                self.tab = t;
                self.scroll = 0;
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
            Hit::DeleteSelected => return Deferred::Confirm(self.selected.iter().copied().collect()),
            Hit::ClearSelection => {
                self.selected.clear();
                self.invalidate();
            }
            Hit::Refresh => self.start_scan(),
            Hit::Export => return Deferred::Export,
            Hit::MenuItem(_) | Hit::Block => {}
        }
        Deferred::Nothing
    }

    fn confirm_text(&self, ids: &[usize]) -> Option<(String, Vec<usize>)> {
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
        let mut msg = format!(
            "Move {what} ({}) to the Recycle Bin?\n\nThis removes the chat logs and their side files, so the agent can no longer resume them. You can restore them from the Recycle Bin.",
            fmt::bytes(bytes)
        );
        if skipped > 0 {
            msg.push_str(&format!("\n\n{} will be kept (live, or managed by their own app).", fmt::plural(skipped, "session", "sessions")));
        }
        Some((msg, ok))
    }

    fn delete(&mut self, ids: Vec<usize>) {
        let paths: Vec<PathBuf> = ids.iter().flat_map(|i| self.sessions[*i].paths.clone()).collect();
        let bytes: u64 = ids.iter().map(|i| self.sessions[*i].bytes).sum();
        match trash::recycle(&paths) {
            Ok(()) => {
                let gone: HashSet<usize> = ids.iter().copied().collect();
                let mut i = 0;
                self.sessions.retain(|_| {
                    let keep = !gone.contains(&i);
                    i += 1;
                    keep
                });
                self.selected.clear();
                self.show_toast(&format!("Moved {} ({}) to the Recycle Bin", fmt::plural(ids.len(), "session", "sessions"), fmt::bytes(bytes)));
                self.changed();
            }
            Err(e) => self.show_toast(&e),
        }
    }

    fn show_toast(&mut self, t: &str) {
        self.toast = Some(t.to_string());
        unsafe {
            SetTimer(self.hwnd, TIMER_TOAST, 4000, None);
        }
        self.invalidate();
    }

    fn card_data(&self) -> export::Card {
        let scope = match (&self.provider, &self.client_filter) {
            (Some(p), _) => p.label().to_string(),
            (None, Some(c)) => c.clone(),
            _ => "All agents".to_string(),
        };
        export::card_from(&self.derived, scope, self.provider)
    }

    fn key(&mut self, vk: u16) -> Deferred {
        let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
        match vk {
            VK_F5 => self.start_scan(),
            VK_ESCAPE => {
                if self.menu.take().is_none() {
                    self.selected.clear();
                }
                self.invalidate();
            }
            VK_DELETE if !self.selected.is_empty() => return Deferred::Confirm(self.selected.iter().copied().collect()),
            _ if ctrl && vk == b'F' as u16 => unsafe {
                SetFocus(self.search);
            },
            _ if ctrl && vk == b'E' as u16 => return Deferred::Export,
            VK_PRIOR | VK_NEXT | VK_HOME | VK_END => {
                let page = self.client.1 - self.header_h() - self.p(60);
                self.scroll = match vk {
                    VK_PRIOR => self.scroll - page,
                    VK_NEXT => self.scroll + page,
                    VK_HOME => 0,
                    _ => self.max_scroll,
                }
                .clamp(0, self.max_scroll);
                self.invalidate();
            }
            _ => {}
        }
        Deferred::Nothing
    }

    fn edit_changed(&mut self, id: usize) {
        let h = match id {
            ID_SEARCH => self.search,
            ID_FROM => self.from_edit,
            ID_TO => self.to_edit,
            _ => return,
        };
        let text = window_text(h);
        match id {
            ID_SEARCH => {
                self.query = text;
                self.scroll = 0;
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

fn window_text(h: HWND) -> String {
    let n = unsafe { GetWindowTextLengthW(h) };
    let mut buf = vec![0u16; n as usize + 1];
    let got = unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..got.max(0) as usize])
}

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

fn save_dialog(hwnd: HWND, default_name: &str) -> Option<PathBuf> {
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let mut file = [0u16; 520];
    for (i, c) in default_name.encode_utf16().enumerate().take(500) {
        file[i] = c;
    }
    let filter: Vec<u16> = "PNG image\0*.png\0\0".encode_utf16().collect();
    let pictures = wide(&scan::home().join("Pictures").to_string_lossy());
    let ext = wide("png");
    let title = wide("Export usage card");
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

fn run_deferred(hwnd: HWND, d: Deferred) {
    match d {
        Deferred::Nothing => {}
        Deferred::Confirm(ids) => {
            let Some(Some((msg, ok))) = with_app(|a| a.confirm_text(&ids)) else {
                with_app(|a| a.show_toast("Nothing to delete: those sessions are live or managed by their app"));
                return;
            };
            let text = wide(&msg);
            let cap = wide("Agent Ledger");
            let r = unsafe { MessageBoxW(hwnd, text.as_ptr(), cap.as_ptr(), MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2) };
            if r == IDOK {
                with_app(|a| a.delete(ok));
            }
        }
        Deferred::Export => {
            let name = format!("agent-usage-{}.png", time::fmt_ymd(time::today()));
            let Some(path) = save_dialog(hwnd, &name) else { return };
            let Some(card) = with_app(|a| a.card_data()) else { return };
            let res = export::save(&path, &card, Some(hwnd));
            with_app(|a| match res {
                Ok(()) => a.show_toast("Saved the image and copied it to the clipboard"),
                Err(e) => a.show_toast(&format!("Couldn't save the image: {e}")),
            });
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if with_app(|a| a.paint(hdc)).is_none() {
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let b = CreateSolidBrush(crate::canvas::colorref(BG));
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
            SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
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
                a.menu = None;
                let step = a.p(56) * delta / 120;
                a.scroll = (a.scroll - step).clamp(0, a.max_scroll);
                let (x, y) = a.mouse;
                a.hover = a.hit_at(x, y);
                a.invalidate();
            });
            0
        }
        WM_SETCURSOR => {
            if (lp & 0xFFFF) as u32 == HTCLIENT {
                let hand = with_app(|a| a.hover.as_ref().is_some_and(Hit::clickable)).unwrap_or(false);
                SetCursor(LoadCursorW(std::ptr::null_mut(), if hand { IDC_HAND } else { IDC_ARROW }));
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
            SetTextColor(hdc, crate::canvas::colorref(TEXT));
            SetBkColor(hdc, crate::canvas::colorref(FIELD));
            FIELD_BRUSH.with(|b| b.get()) as LRESULT
        }
        WM_TIMER => {
            if wp == TIMER_TOAST {
                KillTimer(hwnd, TIMER_TOAST);
                with_app(|a| {
                    a.toast = None;
                    a.invalidate();
                });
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
fn make_icon(size: i32) -> HICON {
    let mut px = vec![0u32; (size * size) as usize];
    let s = size as f32;
    let rad = s * 0.24;
    let cov_rr = |x: f32, y: f32, l: f32, t: f32, r: f32, b: f32, rad: f32| -> f32 {
        let dx = (l + rad - x).max(x - (r - rad)).max(0.0);
        let dy = (t + rad - y).max(y - (b - rad)).max(0.0);
        (rad - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0)
    };
    let bars = [
        (0.22, 0.52, Provider::GeminiCli.color()),
        (0.42, 0.34, Provider::Codex.color()),
        (0.62, 0.18, Provider::ClaudeCode.color()),
    ];
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let a = cov_rr(fx, fy, 0.0, 0.0, s, s, rad);
            if a <= 0.0 {
                continue;
            }
            let mut col = 0x1F2430u32;
            for (bx, top, c) in bars {
                let l = s * bx;
                let cv = cov_rr(fx, fy, l, s * top, l + s * 0.16, s * 0.82, s * 0.05);
                if cv > 0.0 {
                    let m = (cv * 256.0) as u32;
                    let base = 0x1F2430u32;
                    let rb = (((c & 0xFF00FF) * m + (base & 0xFF00FF) * (256 - m)) >> 8) & 0xFF00FF;
                    let g = (((c & 0xFF00) * m + (base & 0xFF00) * (256 - m)) >> 8) & 0xFF00;
                    col = rb | g;
                }
            }
            px[(y * size + x) as usize] = (col & 0xFFFFFF) | (((a * 255.0) as u32) << 24);
        }
    }
    unsafe {
        let color = CreateBitmap(size, size, 1, 32, px.as_ptr() as *const _);
        let mask = CreateBitmap(size, size, 1, 1, std::ptr::null());
        let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}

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
        FIELD_BRUSH.with(|b| b.set(CreateSolidBrush(crate::canvas::colorref(FIELD))));

        let sys_dpi = GetDpiForSystem().max(96);
        let scale = sys_dpi as f32 / 96.0;
        // Open centred, and never larger than the work area (a 125% laptop
        // screen is only 864 logical pixels tall).
        let mut wa: RECT = std::mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut RECT as *mut _, 0);
        let (aw, ah) = (wa.right - wa.left, wa.bottom - wa.top);
        let ww = ((1360.0 * scale) as i32).min(aw - (24.0 * scale) as i32);
        let wh = ((880.0 * scale) as i32).min(ah - (24.0 * scale) as i32);
        let (wx, wy) = if aw > 0 { (wa.left + (aw - ww) / 2, wa.top + (ah - wh) / 2) } else { (CW_USEDEFAULT, CW_USEDEFAULT) };
        let title = wide("Agent Ledger");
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
        let dark: i32 = 1;
        DwmSetWindowAttribute(hwnd, 20, &dark as *const i32 as *const _, 4);
        let caption: u32 = crate::canvas::colorref(SIDE);
        DwmSetWindowAttribute(hwnd, 35, &caption as *const u32 as *const _, 4);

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
        let settings = store::read_json::<Settings>("settings.json");
        let today = time::today();
        let mut app = App {
            hwnd,
            scale: dpi as f32 / 96.0,
            fonts: Fonts::new(dpi as f32 / 96.0),
            canvas: None,
            client: (0, 0),
            sessions: Vec::new(),
            found: Vec::new(),
            price_sources: Vec::new(),
            scanning: false,
            scan_info: None,
            notes: Vec::new(),
            range: settings.as_ref().map_or(RangeKind::M3, |s| s.range),
            custom: settings.as_ref().map_or((today - 29, today), |s| (s.custom_from, s.custom_to)),
            provider: None,
            client_filter: None,
            query: String::new(),
            tab: settings.as_ref().map_or(Tab::Folders, |s| s.tab),
            sort: settings.as_ref().map_or(SortKey::Updated, |s| s.sort),
            desc: settings.as_ref().is_none_or(|s| s.desc),
            expanded: HashSet::new(),
            selected: HashSet::new(),
            scroll: 0,
            max_scroll: 0,
            hits: Vec::new(),
            hover: None,
            mouse: (-1, -1),
            tracking: false,
            menu: None,
            toast: None,
            derived: Derived::default(),
            dirty: true,
            search,
            from_edit,
            to_edit,
        };
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        app.client = (rc.right, rc.bottom);
        let (f, t) = (time::fmt_ymd(app.custom.0), time::fmt_ymd(app.custom.1));
        SetWindowTextW(from_edit, wide(&f).as_ptr());
        SetWindowTextW(to_edit, wide(&t).as_ptr());
        app.set_fonts();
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
