use crate::{derive::Derived, model::Session, time::fmt_ymd};
use std::{io::Write, path::Path};

fn cell(s: &str) -> String {
    if s.trim_start().starts_with(['=', '+', '-', '@']) || s.starts_with(['\t', '\r', '\n']) {
        format!("'{s}")
    } else {
        s.to_owned()
    }
}

pub fn save(path: &Path, d: &Derived, sessions: &[Session]) -> Result<(), String> {
    let mut file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    file.write_all(b"\xef\xbb\xbf").map_err(|e| e.to_string())?;
    write_csv(file, d, sessions).map_err(|e| e.to_string())
}

fn write_csv(out: impl Write, d: &Derived, sessions: &[Session]) -> csv::Result<()> {
    let mut w = csv::Writer::from_writer(out);
    w.write_record([
        "from",
        "to",
        "agent",
        "client",
        "session_id",
        "title",
        "folder",
        "input",
        "output_including_reasoning",
        "reasoning",
        "cache_read",
        "cache_write",
        "total_tokens",
        "cost_usd",
        "unpriced_tokens",
        "bytes",
    ])?;
    for row in &d.rows {
        let s = &sessions[row.idx];
        let u = row.usage;
        let unpriced: u64 = s
            .buckets
            .iter()
            .filter(|b| b.cost.is_none() && (d.from..=d.to).contains(&b.day))
            .map(|b| b.usage.total())
            .sum();
        w.write_record([
            fmt_ymd(d.from),
            fmt_ymd(d.to),
            s.provider.label().into(),
            cell(&s.client),
            cell(&s.id),
            cell(&s.title),
            cell(&s.folder),
            u.input.to_string(),
            u.output.to_string(),
            u.reasoning.to_string(),
            u.cache_read.to_string(),
            (u.cache_write + u.cache_write_1h).to_string(),
            u.total().to_string(),
            format!("{:.8}", row.cost),
            unpriced.to_string(),
            s.bytes.to_string(),
        ])?;
    }
    Ok(w.flush()?)
}
#[test]
fn formula_protection() {
    assert_eq!(cell(" =1+1"), "' =1+1");
    assert_eq!(cell("example"), "example");
}
