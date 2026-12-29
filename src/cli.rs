//! `agent-ledger --json [--range 3m | --from YYYY-MM-DD --to YYYY-MM-DD]`
//! prints the same numbers the window shows, for scripts and checks.

use crate::derive::{bounds, derive, Filter, RangeKind, SortKey};
use crate::model::folder_name;
use crate::scan::scan_all;
use crate::time::{fmt_ymd, parse_ymd, today};
use serde_json::json;

const HELP: &str =
    "Agent Ledger: sessions, tokens and API-price estimates for local AI coding agents.

Usage:
  agent-ledger                      open the window
  agent-ledger --json [options]     print a JSON summary and exit
  agent-ledger --csv FILE.csv       export sessions and exit
  agent-ledger --card FILE.png [options]
                                    save the shareable usage card and exit

Options:
  --range 1d|1w|1m|3m|6m|1y|all     date range (default 3m)
  --from YYYY-MM-DD --to YYYY-MM-DD custom range
  --no-cost --no-models             leave cost or top models off the card
";

#[cfg(target_os = "windows")]
fn attach_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    // SAFETY: ATTACH_PARENT_PROCESS is the documented selector for the parent console.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn options(args: &[String]) -> Result<(RangeKind, (i32, i32)), String> {
    let mut args = args.iter().skip(1);
    let (mut from, mut to, mut kind) = (None, None, None);
    let mut mode = None;
    let mut seen = std::collections::HashSet::new();
    while let Some(flag) = args.next() {
        if !seen.insert(flag) {
            return Err(format!("Repeated option {flag}"));
        }
        let mut value = || {
            args.next()
                .filter(|s| !s.is_empty() && !s.starts_with("--"))
                .ok_or_else(|| format!("Missing value for {flag}"))
        };
        match flag.as_str() {
            "--range" => {
                kind = Some(
                    RangeKind::parse(value()?)
                        .filter(|k| *k != RangeKind::Custom)
                        .ok_or("Invalid --range")?,
                )
            }
            "--from" | "--to" => {
                let d = parse_ymd(value()?).ok_or_else(|| format!("Invalid date for {flag}"))?;
                if flag == "--from" {
                    from = Some(d)
                } else {
                    to = Some(d)
                }
            }
            "--json" | "--card" | "--csv" => {
                if mode.replace(flag.as_str()).is_some() {
                    return Err("Choose one output mode".into());
                }
                if flag != "--json" {
                    value()?;
                }
            }
            "--no-cost" | "--no-models" => {}
            _ => return Err(format!("Unknown argument {flag}")),
        }
    }
    if mode.is_none() {
        return Err("Specify --json, --csv or --card".into());
    }
    if mode != Some("--card")
        && seen
            .iter()
            .any(|s| matches!(s.as_str(), "--no-cost" | "--no-models"))
    {
        return Err("Card options require --card".into());
    }
    match (from, to, kind) {
        (Some(a), Some(b), None) if a <= b => Ok((RangeKind::Custom, (a, b))),
        (None, None, k) => Ok((k.unwrap_or(RangeKind::M3), (0, 0))),
        _ => Err("Use --range or an ordered pair of --from and --to dates".into()),
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    attach_console();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return Ok(());
    }
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
    };
    let (kind, custom) = options(args)?;
    let t = today();
    let scan = scan_all();
    let (from, to) = bounds(kind, custom, t, &scan.sessions);
    let d = derive(
        &scan.sessions,
        &Filter {
            from,
            to,
            agents: Default::default(),
            client: None,
            query: "",
            sort: SortKey::Tokens,
            desc: true,
        },
    );
    if let Some(path) = value("--csv") {
        return crate::report::save(path.as_ref(), &d, &scan.sessions);
    }
    if let Some(path) = value("--card") {
        let cost = !args.iter().any(|a| a == "--no-cost");
        let models = !args.iter().any(|a| a == "--no-models");
        let card = crate::export::card_from(
            &d,
            &scan.sessions,
            "All agents".to_string(),
            &crate::model::Provider::ALL,
            cost,
            models,
        );
        match crate::export::save(std::path::Path::new(path), &card, None) {
            Ok(()) => println!("Saved {path}"),
            Err(e) => return Err(format!("Couldn't save {path}: {e}")),
        }
        return Ok(());
    }
    let mut clients = std::collections::BTreeMap::<&str, (u64, f64)>::new();
    for row in &d.rows {
        let client = scan.sessions[row.idx].client.as_str();
        let total = clients.entry(client).or_default();
        total.0 += row.usage.total();
        total.1 += row.cost;
    }
    let out = json!({
        "range": { "kind": kind.label(), "from": fmt_ymd(from), "to": fmt_ymd(to) },
        "scan": { "millis": scan.millis, "parsed_files": scan.parsed, "cached_files": scan.cached, "notes": scan.notes, "price_sources": scan.pricing.sources },
        "totals": {
            "sessions": d.rows.len(),
            "tokens": d.total.total(),
            "input": d.total.input,
            "output": d.total.output,
            "cache_read": d.total.cache_read,
            "cache_write": d.total.cache_write + d.total.cache_write_1h,
            "cost_usd": (d.cost * 100.0).round() / 100.0,
            "tool_reported_cost_usd": (d.reported_cost * 100.0).round() / 100.0,
            "list_price_estimate_usd": ((d.cost - d.reported_cost).max(0.0) * 100.0).round() / 100.0,
            "unpriced_tokens": d.unpriced_tokens,
            "pricing_coverage_percent": d.coverage(),
            "bytes": d.bytes,
            "active_days": d.active_days,
        },
        "agents": crate::model::Provider::ALL.iter().filter(|p| d.providers[p.index()].sessions > 0).map(|p| {
            let a = d.providers[p.index()];
            json!({ "agent": p.label(), "sessions": a.sessions, "tokens": a.usage.total(), "cost_usd": (a.cost * 100.0).round() / 100.0 })
        }).collect::<Vec<_>>(),
        "clients": d.clients.iter().map(|(name, sessions)| {
            let (tokens, cost) = clients.get(name.as_str()).copied().unwrap_or_default();
            json!({ "client": name, "sessions": sessions, "tokens": tokens, "cost_usd": (cost * 100.0).round() / 100.0 })
        }).collect::<Vec<_>>(),
        "models": d.models.iter().map(|m| json!({
            "model": m.model, "agent": m.provider.label(), "tokens": m.usage.total(),
            "cost_usd": if m.priced || m.cost > 0.0 { Some((m.cost * 100.0).round() / 100.0) } else { None },
            "fully_priced": m.priced,
        })).collect::<Vec<_>>(),
        "folders": d.folders.iter().take(50).map(|f| json!({
            "folder": f.path, "name": folder_name(&f.path), "sessions": f.rows.len(),
            "tokens": f.usage.total(), "cost_usd": (f.cost * 100.0).round() / 100.0, "bytes": f.bytes,
        })).collect::<Vec<_>>(),
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
    Ok(())
}

#[test]
fn validate_cli() {
    let parse = |args: &str| {
        options(
            &args
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>(),
        )
    };
    for args in [
        "al --json --range 2m",
        "al --card",
        "al --json --from 2026-01-01",
        "al --json --from 2026-01-02 --to 2026-01-01",
        "al --csv --range 1w",
        "al --json --range custom",
    ] {
        assert!(parse(args).is_err(), "{args}");
    }
    assert!(parse("al --csv report.csv --range 1w").is_ok());
}
