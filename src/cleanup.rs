//! Confirmation owns stable targets. A changed scan never redirects an approval.
use crate::{
    model::{DbRef, Session},
    scan, time, trash,
};
use std::path::Path;

fn inactive(path: &Path, now: i64) -> std::io::Result<bool> {
    if !path.is_absolute() {
        return Ok(false);
    }
    let m = std::fs::symlink_metadata(path)?;
    if m.is_symlink() || now - time::system_time(m.modified()?) < 600 {
        return Ok(false);
    }
    if m.is_dir() {
        for item in std::fs::read_dir(path)? {
            if !inactive(&item?.path(), now)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

pub(crate) fn unchanged(s: &Session, fresh: &Session) -> bool {
    s.provider == fresh.provider
        && s.id == fresh.id
        && s.started == fresh.started
        && s.updated == fresh.updated
        && s.title == fresh.title
        && s.bytes == fresh.bytes
        && s.messages == fresh.messages
        && s.db == fresh.db
        && s.paths.len() == fresh.paths.len()
        && s.paths.iter().all(|p| fresh.paths.contains(p))
}

pub fn execute(targets: &[Session]) -> Result<(), String> {
    // Re-read provider databases and discover newly created logs and sidecars.
    let fresh = scan::scan_refresh(targets);
    let mut skipped = 0;
    for s in targets {
        let now = time::now();
        if !s.deletable()
            || s.updated <= 0
            || s.is_live(now)
            || !fresh.sessions.iter().any(|current| unchanged(s, current))
            || !s.paths.iter().all(|p| inactive(p, now).unwrap_or(false))
        {
            skipped += 1;
            continue;
        }
        if let Some(DbRef::OpenCode { database }) = &s.db {
            let current = scan::opencode::scan_db(database)?;
            if !current
                .iter()
                .any(|other| unchanged(s, other) && !other.is_live(time::now()))
            {
                skipped += 1;
                continue;
            }
            trash::opencode_delete(&s.id, database)?;
        } else {
            trash::recycle(&s.paths)?;
            if let Some(DbRef::Antigravity { summaries }) = &s.db {
                scan::antigravity::forget(&s.id, summaries)?;
            }
        }
    }
    if skipped > 0 {
        return Err(format!(
            "Skipped {skipped} changed, active or unverifiable sessions. Refreshing…"
        ));
    }
    Ok(())
}

#[test]
fn protect_recent_files() {
    let p = std::env::temp_dir().join(format!("ledger-activity-{}", std::process::id()));
    std::fs::File::create_new(&p).unwrap();
    assert!(!inactive(&p, time::now()).unwrap());
    assert!(inactive(&p, time::now() + 601).unwrap());
    std::fs::remove_file(&p).unwrap();
    assert!(inactive(&p, time::now()).is_err());
}
