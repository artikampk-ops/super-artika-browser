//! Memory of this app's whole process tree (shell + every WebView2 / WebKit child process).
//! RSS / working set double-counts shared pages; the same method is used by
//! scripts/measure-tree.* for ARTIKA 1.3.14, so the comparison is like for like.

use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use sysinfo::{Pid, ProcessesToUpdate, System};

#[derive(Debug, Clone, Serialize)]
pub struct ProcessGroup {
    pub name: String,
    pub count: usize,
    pub rss_mb: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Sample {
    pub total_rss_mb: f64,
    pub processes: usize,
    pub system_total_mb: f64,
    pub system_available_mb: f64,
    pub groups: Vec<ProcessGroup>,
}

const MB: f64 = 1024.0 * 1024.0;

pub fn sample(sys: &mut System) -> Sample {
    sys.refresh_memory();
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let me = Pid::from_u32(std::process::id());
    let mut tree: HashSet<Pid> = HashSet::from([me]);
    loop {
        let before = tree.len();
        for (pid, process) in sys.processes() {
            // On Linux every thread is listed too, with its process's memory: skip them.
            if process.thread_kind().is_some() {
                continue;
            }
            if let Some(parent) = process.parent() {
                if tree.contains(&parent) {
                    tree.insert(*pid);
                }
            }
        }
        if tree.len() == before {
            break;
        }
    }
    let mut groups: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    let mut total = 0u64;
    for pid in &tree {
        if let Some(process) = sys.process(*pid) {
            let bytes = process.memory();
            total += bytes;
            let entry = groups
                .entry(process.name().to_string_lossy().into_owned())
                .or_insert((0, 0));
            entry.0 += 1;
            entry.1 += bytes;
        }
    }
    Sample {
        total_rss_mb: total as f64 / MB,
        processes: tree.len(),
        system_total_mb: sys.total_memory() as f64 / MB,
        system_available_mb: sys.available_memory() as f64 / MB,
        groups: groups
            .into_iter()
            .map(|(name, (count, bytes))| ProcessGroup { name, count, rss_mb: bytes as f64 / MB })
            .collect(),
    }
}
