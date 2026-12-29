//! Turns the scanned sessions plus the current filters into everything the
//! screen shows: totals, per-agent and per-model rollups, folders, chart bars.
//! Cheap enough to recompute on every filter change.

use crate::model::{folder_key, folder_name, Provider, Session, Usage};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RangeKind {
    D1,
    W1,
    M1,
    #[serde(alias = "M2")]
    M3,
    M6,
    Y1,
    All,
    Custom,
}

impl RangeKind {
    pub const ALL: [RangeKind; 8] = [
        RangeKind::D1,
        RangeKind::W1,
        RangeKind::M1,
        RangeKind::M3,
        RangeKind::M6,
        RangeKind::Y1,
        RangeKind::All,
        RangeKind::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RangeKind::D1 => "1D",
            RangeKind::W1 => "1W",
            RangeKind::M1 => "1M",
            RangeKind::M3 => "3M",
            RangeKind::M6 => "6M",
            RangeKind::Y1 => "1Y",
            RangeKind::All => "All",
            RangeKind::Custom => "Custom",
        }
    }

    pub fn long(self) -> &'static str {
        match self {
            RangeKind::D1 => "Today",
            RangeKind::W1 => "This week",
            RangeKind::M1 => "Last 30 days",
            RangeKind::M3 => "Last 3 months",
            RangeKind::M6 => "Last 6 months",
            RangeKind::Y1 => "Last 12 months",
            RangeKind::All => "All time",
            RangeKind::Custom => "Custom range",
        }
    }

    pub fn steppable(self) -> bool {
        matches!(self, RangeKind::D1 | RangeKind::W1)
    }

    pub fn subtitle(self, offset: i32, from: i32, to: i32) -> String {
        let offset = offset.min(0);
        match self {
            RangeKind::D1 => match offset {
                0 => format!("Today · {}", crate::time::fmt_day(from)),
                -1 => format!("Yesterday · {}", crate::time::fmt_day(from)),
                _ => crate::time::fmt_day(from),
            },
            RangeKind::W1 => {
                let range = format!(
                    "{} – {}",
                    crate::time::fmt_day(from),
                    crate::time::fmt_day(to)
                );
                match offset {
                    0 => format!("This week · {range}"),
                    -1 => format!("Last week · {range}"),
                    _ => format!("Week of {} · {range}", crate::time::fmt_day_short(from)),
                }
            }
            _ if from == to => format!("{} · {}", self.long(), crate::time::fmt_day(from)),
            _ => format!(
                "{} · {} – {}",
                self.long(),
                crate::time::fmt_day(from),
                crate::time::fmt_day(to)
            ),
        }
    }

    pub fn days(self) -> Option<i32> {
        match self {
            RangeKind::D1 => Some(1),
            RangeKind::W1 => Some(7),
            RangeKind::Y1 => Some(365),
            RangeKind::M6 => Some(182),
            RangeKind::M3 => Some(91),
            RangeKind::M1 => Some(30),
            RangeKind::All | RangeKind::Custom => None,
        }
    }

    pub fn parse(s: &str) -> Option<RangeKind> {
        RangeKind::ALL
            .into_iter()
            .find(|r| r.label().eq_ignore_ascii_case(s))
    }
}

/// Inclusive local-day bounds. "All" starts at the oldest activity.
pub fn bounds(kind: RangeKind, custom: (i32, i32), today: i32, sessions: &[Session]) -> (i32, i32) {
    bounds_with_offset(kind, 0, custom, today, sessions)
}

/// Inclusive local-day bounds with an optional week/day offset (`<= 0`).
pub fn bounds_with_offset(
    kind: RangeKind,
    offset: i32,
    custom: (i32, i32),
    today: i32,
    sessions: &[Session],
) -> (i32, i32) {
    let offset = offset.min(0);
    match kind {
        RangeKind::D1 => {
            let day = today + offset;
            (day, day)
        }
        RangeKind::W1 => {
            // 1970-01-01 (day 0) was a Thursday, so (day + 3) mod 7 gives Mon=0..Sun=6.
            let dow = (today + 3).rem_euclid(7);
            let monday = today - dow + offset * 7;
            (monday, monday + 6)
        }
        RangeKind::Custom => (custom.0.min(custom.1), custom.0.max(custom.1)),
        RangeKind::All => {
            let first = sessions
                .iter()
                .map(|s| {
                    s.buckets
                        .first()
                        .map(|b| b.day)
                        .unwrap_or_else(|| crate::time::local_day(s.started))
                })
                // A missing timestamp must not stretch "All" back to 1970.
                .filter(|d| *d > 0)
                .min()
                .unwrap_or(today - 29);
            (first.min(today - 6), today)
        }
        k => (today - k.days().unwrap_or(30) + 1, today),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortKey {
    Name,
    Count,
    Tokens,
    Cost,
    Size,
    Opened,
    Updated,
}

pub struct Filter<'a> {
    pub from: i32,
    pub to: i32,
    pub agents: Agents,
    pub client: Option<&'a str>,
    pub query: &'a str,
    pub sort: SortKey,
    pub desc: bool,
}

#[derive(Clone, Copy)]
pub struct Row {
    pub idx: usize,
    pub usage: Usage,
    pub cost: f64,
}

pub struct FolderAgg {
    pub path: String,
    pub key: String,
    /// Indexes into `Derived::rows`, in the rows' sort order.
    pub rows: Vec<usize>,
    pub usage: Usage,
    pub cost: f64,
    pub bytes: u64,
    pub started: i64,
    pub updated: i64,
    pub providers: u8,
}

pub struct ModelAgg {
    pub model: String,
    pub provider: Provider,
    pub usage: Usage,
    pub cost: f64,
    pub priced: bool,
    pub sessions: u32,
}

#[derive(Clone, Copy, Default)]
pub struct Agg {
    pub usage: Usage,
    pub cost: f64,
    pub sessions: u32,
}

#[derive(Clone, Copy, Default)]
pub struct Bar {
    pub from: i32,
    pub to: i32,
    pub tokens: [u64; crate::model::PROVIDERS],
    /// The same tokens split by kind (input, cache, output).
    pub usage: Usage,
    pub cost: f64,
}

impl Bar {
    pub fn total(&self) -> u64 {
        self.tokens.iter().sum()
    }
}

#[derive(Default)]
pub struct Derived {
    pub from: i32,
    pub to: i32,
    pub rows: Vec<Row>,
    pub folders: Vec<FolderAgg>,
    pub models: Vec<ModelAgg>,
    /// Per agent, before the agent and client filters (for the sidebar).
    pub providers: [Agg; crate::model::PROVIDERS],
    pub all: Agg,
    /// Clients within the agent filter, before the client filter.
    pub clients: Vec<(String, u32)>,
    pub total: Usage,
    pub cost: f64,
    pub bytes: u64,
    pub reported_cost: f64,
    pub unpriced_tokens: u64,
    pub unpriced_models: Vec<String>,
    pub bars: Vec<Bar>,
    pub bar_days: i32,
    pub active_days: u32,
    pub daily: Vec<u64>,
    pub untracked: u32,
}

fn contains_ci(hay: &str, needle_lower: &str) -> bool {
    needle_lower.is_empty() || hay.to_lowercase().contains(needle_lower)
}

pub fn derive(sessions: &[Session], f: &Filter) -> Derived {
    let mut d = Derived {
        from: f.from,
        to: f.to,
        ..Default::default()
    };
    let q = f.query.trim().to_lowercase();
    let ndays = (f.to - f.from + 1).max(1);
    d.bar_days = (ndays + 119) / 120;
    let nbars = ((ndays + d.bar_days - 1) / d.bar_days) as usize;
    d.bars = (0..nbars)
        .map(|i| {
            let from = f.from + i as i32 * d.bar_days;
            Bar {
                from,
                to: (from + d.bar_days - 1).min(f.to),
                ..Default::default()
            }
        })
        .collect();
    d.daily = vec![0; ndays as usize];
    let mut clients: HashMap<&str, u32> = HashMap::new();
    let mut models: HashMap<(&str, Provider), ModelAgg> = HashMap::new();

    for (idx, s) in sessions.iter().enumerate() {
        let mut usage = Usage::default();
        let mut cost = 0.0;
        let mut hit = false;
        for b in &s.buckets {
            if b.day >= f.from && b.day <= f.to {
                usage.add(&b.usage);
                cost += b.cost.unwrap_or(0.0);
                hit = true;
            }
        }
        if !hit {
            let a = crate::time::local_day(s.updated);
            let z = crate::time::local_day(s.started);
            hit = (a >= f.from && a <= f.to) || (z >= f.from && z <= f.to);
        }
        if !hit || !(contains_ci(&s.title, &q) || contains_ci(&s.folder, &q)) {
            continue;
        }
        for agg in [&mut d.all, &mut d.providers[s.provider.index()]] {
            agg.usage.add(&usage);
            agg.cost += cost;
            agg.sessions += 1;
        }
        if !f.agents.includes(s.provider) {
            continue;
        }
        *clients.entry(s.client.as_str()).or_default() += 1;
        if f.client.is_some_and(|c| c != s.client) {
            continue;
        }

        d.total.add(&usage);
        d.cost += cost;
        d.bytes += s.bytes;
        if !s.tracks_tokens {
            d.untracked += 1;
        }
        let mut seen_models: Vec<&str> = Vec::new();
        for b in s
            .buckets
            .iter()
            .filter(|b| b.day >= f.from && b.day <= f.to)
        {
            d.reported_cost += b.reported_cost.unwrap_or(0.0);
            let m = models
                .entry((b.model.as_str(), s.provider))
                .or_insert_with(|| ModelAgg {
                    model: b.model.clone(),
                    provider: s.provider,
                    usage: Usage::default(),
                    cost: 0.0,
                    priced: true,
                    sessions: 0,
                });
            m.usage.add(&b.usage);
            match b.cost {
                Some(c) => m.cost += c,
                None => {
                    m.priced = false;
                    d.unpriced_tokens += b.usage.total();
                }
            }
            if !seen_models.contains(&b.model.as_str()) {
                seen_models.push(&b.model);
                m.sessions += 1;
            }
            let i = (b.day - f.from) as usize;
            let bar = &mut d.bars[i / d.bar_days as usize];
            bar.tokens[s.provider.index()] += b.usage.total();
            bar.usage.add(&b.usage);
            bar.cost += b.cost.unwrap_or(0.0);
            if !b.usage.is_zero() {
                d.daily[i] += b.usage.total();
            }
        }
        d.rows.push(Row { idx, usage, cost });
    }
    d.active_days = d.daily.iter().filter(|a| **a > 0).count() as u32;

    let mut cl: Vec<(String, u32)> = clients
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    cl.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    d.clients = cl;

    let mut ms: Vec<ModelAgg> = models.into_values().collect();
    ms.sort_by(|a, b| {
        b.cost
            .partial_cmp(&a.cost)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.usage.total().cmp(&a.usage.total()))
    });
    d.unpriced_models = ms
        .iter()
        .filter(|m| !m.priced)
        .map(|m| m.model.clone())
        .collect();
    d.models = ms;

    sort_rows(&mut d.rows, sessions, f.sort, f.desc);

    let mut by_key: HashMap<String, usize> = HashMap::new();
    for (ri, r) in d.rows.iter().enumerate() {
        let s = &sessions[r.idx];
        let key = folder_key(&s.folder);
        let fi = *by_key.entry(key.clone()).or_insert_with(|| {
            d.folders.push(FolderAgg {
                path: s.folder.clone(),
                key,
                rows: Vec::new(),
                usage: Usage::default(),
                cost: 0.0,
                bytes: 0,
                started: s.started,
                updated: 0,
                providers: 0,
            });
            d.folders.len() - 1
        });
        let fo = &mut d.folders[fi];
        fo.rows.push(ri);
        fo.usage.add(&r.usage);
        fo.cost += r.cost;
        fo.bytes += s.bytes;
        fo.started = fo.started.min(s.started);
        fo.updated = fo.updated.max(s.updated);
        fo.providers |= 1 << s.provider.index();
    }
    let (sort, desc) = (f.sort, f.desc);
    d.folders.sort_by(|a, b| {
        use std::cmp::Ordering;
        let o = match sort {
            SortKey::Name => folder_name(&a.path)
                .to_lowercase()
                .cmp(&folder_name(&b.path).to_lowercase()),
            SortKey::Count => a.rows.len().cmp(&b.rows.len()),
            SortKey::Tokens => a.usage.total().cmp(&b.usage.total()),
            SortKey::Cost => a.cost.partial_cmp(&b.cost).unwrap_or(Ordering::Equal),
            SortKey::Size => a.bytes.cmp(&b.bytes),
            SortKey::Opened => a.started.cmp(&b.started),
            SortKey::Updated => a.updated.cmp(&b.updated),
        };
        if desc {
            o.reverse()
        } else {
            o
        }
    });
    d
}

pub fn sort_rows(rows: &mut [Row], sessions: &[Session], sort: SortKey, desc: bool) {
    rows.sort_by(|a, b| {
        use std::cmp::Ordering;
        let (x, y) = (&sessions[a.idx], &sessions[b.idx]);
        let o = match sort {
            SortKey::Name => x.title.to_lowercase().cmp(&y.title.to_lowercase()),
            SortKey::Count => x.messages.cmp(&y.messages),
            SortKey::Tokens => a.usage.total().cmp(&b.usage.total()),
            SortKey::Cost => a.cost.partial_cmp(&b.cost).unwrap_or(Ordering::Equal),
            SortKey::Size => x.bytes.cmp(&y.bytes),
            SortKey::Opened => x.started.cmp(&y.started),
            SortKey::Updated => x.updated.cmp(&y.updated),
        }
        .then(y.updated.cmp(&x.updated));
        if desc {
            o.reverse()
        } else {
            o
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Bucket, Session};

    fn session(p: Provider, folder: &str, day: i32, tokens: u64, cost: f64) -> Session {
        Session {
            provider: p,
            client: "c".into(),
            id: format!("{folder}{day}"),
            title: format!("t{day}"),
            folder: folder.into(),
            started: day as i64 * 86_400,
            updated: day as i64 * 86_400,
            bytes: 10,
            paths: vec![],
            buckets: vec![Bucket {
                day,
                model: "m".into(),
                usage: Usage {
                    input: tokens,
                    ..Default::default()
                },
                reported_cost: None,
                cost: Some(cost),
            }],
            tracks_tokens: true,
            messages: 1,
            db: None,
        }
    }

    #[test]
    fn multi_agent_and_client_intersection() {
        let mut data = vec![
            session(Provider::ClaudeCode, "claude", 105, 10, 1.0),
            session(Provider::Codex, "codex", 106, 20, 2.0),
            session(Provider::Codex, "wrapper", 105, 40, 4.0),
            session(Provider::Antigravity, "app", 103, 80, 8.0),
            session(Provider::GeminiCli, "gemini", 106, 160, 16.0),
            session(Provider::AntigravityCli, "cli", 102, 320, 32.0),
        ];
        data[0].client = "T3 Code".into();
        data[2].client = "T3 Code".into();
        data[1].buckets[0].cost = None;
        let mut f = Filter {
            from: 100,
            to: 250,
            agents: Agents::only(Provider::ClaudeCode),
            client: None,
            query: "",
            sort: SortKey::Tokens,
            desc: true,
        };
        f.agents.toggle(Agents::only(Provider::Codex));
        let d = derive(&data, &f);
        assert_eq!(d.total.total(), 70);
        assert_eq!(d.daily[5], 50);
        assert_eq!(d.daily[6], 20);
        assert_eq!(d.active_days, 2);
        assert_eq!(d.unpriced_tokens, 20);
        assert!((d.coverage().unwrap() - 5000.0 / 70.0).abs() < 0.001);
        f.client = Some("T3 Code");
        assert_eq!(derive(&data, &f).total.total(), 50);
        f.client = None;
        f.agents = Agents::google();
        assert_eq!(derive(&data, &f).total.total(), 560);
        f.agents.toggle(Agents::only(Provider::AntigravityCli));
        assert_eq!(derive(&data, &f).total.total(), 240);
        f.agents.toggle(Agents::default());
        assert_eq!(derive(&data, &f).total.total(), 630);
    }
    #[test]
    fn filters_by_range_and_agent_and_groups_folders() {
        let s = vec![
            session(Provider::ClaudeCode, "C:\\a", 100, 10, 1.0),
            session(Provider::ClaudeCode, "C:\\a", 105, 20, 2.0),
            session(Provider::Codex, "C:\\b", 105, 40, 4.0),
            session(Provider::Codex, "C:\\b", 50, 80, 8.0),
        ];
        let f = Filter {
            from: 100,
            to: 110,
            agents: Agents::only(Provider::ClaudeCode),
            client: None,
            query: "",
            sort: SortKey::Tokens,
            desc: true,
        };
        let d = derive(&s, &f);
        assert_eq!(d.rows.len(), 2);
        assert_eq!(d.total.total(), 30);
        assert_eq!(
            d.all.usage.total(),
            70,
            "sidebar total ignores the agent filter"
        );
        assert_eq!(d.providers[Provider::Codex.index()].sessions, 1);
        assert_eq!(d.folders.len(), 1);
        assert_eq!(d.folders[0].rows.len(), 2);
        assert!((d.cost - 3.0).abs() < 1e-9);
        assert_eq!(d.active_days, 2);
        assert_eq!(s[d.rows[0].idx].title, "t105");
    }

    #[test]
    fn day_and_week_bounds_step_backward_and_omit_2m() {
        // 2026-12-26 is a Saturday; Monday of that week is 2026-12-21, Sunday is 2026-12-27.
        let sat = crate::time::parse_ymd("2026-12-26").unwrap();
        let mon = crate::time::parse_ymd("2026-12-21").unwrap();
        let sun = crate::time::parse_ymd("2026-12-27").unwrap();
        assert_eq!(
            bounds_with_offset(RangeKind::W1, 0, (0, 0), sat, &[]),
            (mon, sun)
        );
        assert_eq!(
            bounds_with_offset(RangeKind::W1, -1, (0, 0), sat, &[]),
            (mon - 7, sun - 7)
        );
        assert_eq!(
            bounds_with_offset(RangeKind::D1, 0, (0, 0), sat, &[]),
            (sat, sat)
        );
        assert_eq!(
            bounds_with_offset(RangeKind::D1, -1, (0, 0), sat, &[]),
            (sat - 1, sat - 1)
        );
        // Future offsets clamp to 0.
        assert_eq!(
            bounds_with_offset(RangeKind::W1, 3, (0, 0), sat, &[]),
            (mon, sun)
        );
        assert_eq!(RangeKind::parse("2m"), None);
        assert_eq!(RangeKind::parse("1d"), Some(RangeKind::D1));
        assert_eq!(RangeKind::parse("1w"), Some(RangeKind::W1));
        // Legacy saved settings with "M2" deserialize cleanly to M3.
        let migrated: RangeKind = serde_json::from_str("\"M2\"").unwrap();
        assert_eq!(migrated, RangeKind::M3);
    }
}

// Zero means the unfiltered view, including providers discovered on refresh.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Agents(u16);
impl Agents {
    pub fn only(p: Provider) -> Self {
        Self(1 << p.index())
    }
    pub fn google() -> Self {
        Self(
            Self::only(Provider::GeminiCli).0
                | Self::only(Provider::AntigravityCli).0
                | Self::only(Provider::Antigravity).0,
        )
    }
    pub fn includes(self, p: Provider) -> bool {
        self.0 == 0 || self.0 & Self::only(p).0 != 0
    }
    pub fn selected(self, group: Self) -> bool {
        if group.0 == 0 {
            self.0 == 0
        } else {
            self.0 & group.0 == group.0
        }
    }
    pub fn toggle(&mut self, group: Self) {
        if group.0 == 0 {
            self.0 = 0;
        } else if self.selected(group) {
            self.0 &= !group.0;
        } else {
            self.0 |= group.0;
        }
    }
    pub fn title(self) -> String {
        if self.0 == 0 {
            return "All agents".into();
        }
        let mut labels = Vec::new();
        for p in Provider::ALL {
            if self.includes(p) {
                if self.selected(Self::google()) && Self::google().includes(p) {
                    if p == Provider::Antigravity {
                        labels.push("Google");
                    }
                } else {
                    labels.push(p.label());
                }
            }
        }
        labels.join(" + ")
    }
}
impl Derived {
    pub fn coverage(&self) -> Option<f64> {
        let t = self.total.total();
        (t != 0).then(|| 100.0 * t.saturating_sub(self.unpriced_tokens) as f64 / t as f64)
    }
}
