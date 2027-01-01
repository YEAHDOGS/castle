use super::{DAY_MS, Entry, Event, Global, LOG_FILE, group, level, now_ms};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};

#[derive(Deserialize, Default)]
pub struct GlobalQuery {
    limit: Option<usize>,
    offset: Option<usize>,
    snapshot: Option<u64>,
    group: Option<String>,
    q: Option<String>,
    actions: Option<String>,
    since: Option<u64>,
    until: Option<u64>,
}

impl Global {
    pub fn page(&self, query: GlobalQuery) -> io::Result<Value> {
        let limit = query.limit.unwrap_or(500).clamp(1, 5000);
        let offset = query.offset.unwrap_or_default();
        let end = self.record.record_len()?;
        let snapshot = query.snapshot.unwrap_or(end).min(end);
        let needle = query.q.as_deref().unwrap_or_default().trim().to_lowercase();
        let actions: Vec<_> = query
            .actions
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .collect();
        let mut entries = Vec::new();
        let mut matches = Vec::new();
        let mut ended: Option<Event> = None;
        let mut starts = Vec::new();
        let (mut cuts, mut drops) = (0usize, 0usize);
        let cutoff = now_ms().saturating_sub(30 * DAY_MS);
        if snapshot > 0 {
            // Backfilled events can arrive out of order. Sort compact file positions,
            // then materialize only the requested page. Appends cannot shift later pages.
            let file = File::open(self.dir().join(LOG_FILE))?;
            let mut reader = BufReader::new(file.take(snapshot));
            let mut line = Vec::new();
            let mut pos = 0;
            loop {
                line.clear();
                let n = reader.read_until(b'\n', &mut line)?;
                if n == 0 {
                    break;
                }
                let start = pos;
                pos += n as u64;
                let Ok(e) = serde_json::from_slice::<Entry>(&line) else {
                    continue;
                };
                let action = e.action.as_str();
                if e.at >= cutoff {
                    cuts += usize::from(action == "box.power-lost");
                    drops += usize::from(action == "network.lost");
                }
                if action == "box.started" {
                    starts.push(e.at);
                }
                if matches!(action, "box.power-lost" | "box.shutdown")
                    && ended
                        .as_ref()
                        .is_none_or(|last| (e.at, e.seq) > (last.at, last.seq))
                {
                    ended = Some(e.clone().into());
                }
                if query
                    .group
                    .as_deref()
                    .is_some_and(|g| !g.is_empty() && group(action) != g)
                    || query.since.is_some_and(|t| e.at < t)
                    || query.until.is_some_and(|t| e.at >= t)
                {
                    continue;
                }
                if !needle.is_empty()
                    && !actions.contains(&action)
                    && !action.to_lowercase().contains(&needle)
                    && !level(action).contains(&needle)
                    && !e.detail.to_lowercase().contains(&needle)
                {
                    continue;
                }
                matches.push((e.at, e.seq, start));
            }
            matches.sort_unstable_by(|a, b| b.cmp(a));
            let mut file = BufReader::new(reader.into_inner().into_inner());
            for &(_, _, pos) in matches.iter().skip(offset).take(limit) {
                file.seek(SeekFrom::Start(pos))?;
                line.clear();
                file.read_until(b'\n', &mut line)?;
                entries.push(Event::from(serde_json::from_slice::<Entry>(&line)?));
            }
        }
        let restarted = ended
            .as_ref()
            .and_then(|last| starts.into_iter().filter(|t| *t > last.at).min());
        Ok(json!({
            "entries": entries, "total": matches.len(), "snapshot": snapshot,
            "boot": self.boot, "bootedAt": self.booted_at, "castleStartedAt": self.started_at,
            "summary": { "ended": ended, "restarted": restarted, "powerCuts": cuts, "drops": drops }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_reach_old_records_and_stay_stable_across_appends() {
        let dir = std::env::temp_dir().join(format!("castle-log-pages-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut file = std::io::BufWriter::new(File::create(dir.join(LOG_FILE)).unwrap());
        for seq in 1..=5002 {
            serde_json::to_writer(
                &mut file,
                &Entry {
                    seq,
                    at: seq / 2,
                    action: "network.lost".into(),
                    detail: format!("Record {seq}"),
                    prev: String::new(),
                    hash: String::new(),
                },
            )
            .unwrap();
            std::io::Write::write_all(&mut file, b"\n").unwrap();
        }
        drop(file);
        let log = Global::open(dir.clone()).unwrap();
        let first = log
            .page(GlobalQuery {
                limit: Some(2),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(first["total"], 5002);
        assert_eq!(first["entries"][0]["seq"], 5002);
        log.note("box.started", "new");
        let last = log
            .page(GlobalQuery {
                snapshot: first["snapshot"].as_u64(),
                offset: Some(5000),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(last["entries"][1]["seq"], 1);
        let found = log
            .page(GlobalQuery {
                q: Some("RECORD 1".into()),
                group: Some("network".into()),
                until: Some(1),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(found["total"], 1);
        assert_eq!(found["entries"][0]["seq"], 1);
        std::fs::remove_file(dir.join(LOG_FILE)).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
