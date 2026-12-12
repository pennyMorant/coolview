//! Process list grouping, cycle-safe tree building, filtering, sorting, and freeze-order stability.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use coolview_core::model::{ProcessEntry, ProcessIdentity, ProcessOrigin};
use serde::{Deserialize, Serialize};

use crate::format::avatar_initials;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ProcessViewMode {
    #[default]
    AppGrouped,
    Tree,
    Flat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ProcessScopeFilter {
    #[default]
    All,
    DesktopApps,
    SandboxAndContainers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ProcessSortColumn {
    Name,
    #[default]
    Cpu,
    MemoryPrivate,
    Gpu,
    DiskIo,
    Pid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SortDirection {
    Asc,
    #[default]
    Desc,
}

impl SortDirection {
    pub fn toggle(&mut self) {
        *self = match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum HeatLevel {
    None,
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessQuery {
    pub mode: ProcessViewMode,
    pub scope: ProcessScopeFilter,
    pub search: String,
    pub sort_by: ProcessSortColumn,
    pub sort_dir: SortDirection,
}

impl Default for ProcessQuery {
    fn default() -> Self {
        Self {
            mode: ProcessViewMode::AppGrouped,
            scope: ProcessScopeFilter::All,
            search: String::new(),
            sort_by: ProcessSortColumn::Cpu,
            sort_dir: SortDirection::Desc,
        }
    }
}

/// Preserves row ordering when frozen (e.g. context menu open or user pressed Freeze)
/// so rows never jump under the cursor while metrics keep updating in place.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrderFreezeState {
    pub is_frozen: bool,
    pub frozen_keys: Vec<String>,
}

impl OrderFreezeState {
    pub fn freeze(&mut self) {
        self.is_frozen = true;
    }

    pub fn unfreeze(&mut self) {
        self.is_frozen = false;
    }

    pub fn toggle(&mut self) {
        self.is_frozen = !self.is_frozen;
    }

    pub fn set_frozen(&mut self, frozen: bool) {
        self.is_frozen = frozen;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessRowViewModel {
    pub row_key: String,
    pub primary_id: ProcessIdentity,
    pub display_name: String,
    pub subtitle_tag: String,
    pub avatar_initials: String,
    pub origin: ProcessOrigin,
    pub depth: usize,
    pub is_group: bool,
    pub child_count: usize,
    pub cpu_pct: f32,
    pub cpu_bar_ratio: f32,
    pub mem_private_bytes: u64,
    pub mem_bar_ratio: f32,
    pub gpu_pct: f32,
    pub disk_total_bps: u64,
    pub cpu_heat: HeatLevel,
    pub mem_heat: HeatLevel,
    pub pid: u32,
}

pub fn cpu_heat_level(cpu_pct: f32) -> HeatLevel {
    if !cpu_pct.is_finite() || cpu_pct < 5.0 {
        HeatLevel::None
    } else if cpu_pct < 25.0 {
        HeatLevel::Low
    } else if cpu_pct < 55.0 {
        HeatLevel::Medium
    } else if cpu_pct < 85.0 {
        HeatLevel::High
    } else {
        HeatLevel::Critical
    }
}

pub fn mem_heat_level(mem_bar_ratio: f32) -> HeatLevel {
    if !mem_bar_ratio.is_finite() || mem_bar_ratio < 0.02 {
        HeatLevel::None
    } else if mem_bar_ratio < 0.08 {
        HeatLevel::Low
    } else if mem_bar_ratio < 0.20 {
        HeatLevel::Medium
    } else if mem_bar_ratio < 0.40 {
        HeatLevel::High
    } else {
        HeatLevel::Critical
    }
}

/// Build display-ready process rows from raw `ProcessEntry` items.
pub fn build_process_rows(
    processes: &[ProcessEntry],
    total_memory_bytes: u64,
    query: &ProcessQuery,
    freeze: &mut OrderFreezeState,
) -> Vec<ProcessRowViewModel> {
    let search_lower = query.search.trim().to_lowercase();

    let filtered: Vec<&ProcessEntry> = processes
        .iter()
        .filter(|p| matches_scope(p, query.scope))
        .filter(|p| matches_search(p, &search_lower))
        .collect();

    let mut rows = match query.mode {
        ProcessViewMode::Flat => build_flat_rows(&filtered, total_memory_bytes, query),
        ProcessViewMode::AppGrouped => build_grouped_rows(&filtered, total_memory_bytes, query),
        ProcessViewMode::Tree => build_tree_rows(&filtered, total_memory_bytes, query),
    };

    apply_order_freeze(&mut rows, freeze);
    rows
}

fn matches_scope(proc_entry: &ProcessEntry, scope: ProcessScopeFilter) -> bool {
    match scope {
        ProcessScopeFilter::All => true,
        ProcessScopeFilter::DesktopApps => proc_entry.origin.is_desktop_app(),
        ProcessScopeFilter::SandboxAndContainers => proc_entry.origin.is_sandbox_or_container(),
    }
}

fn matches_search(proc_entry: &ProcessEntry, search_lower: &str) -> bool {
    if search_lower.is_empty() {
        return true;
    }
    proc_entry
        .display_name
        .to_lowercase()
        .contains(search_lower)
        || proc_entry.name.to_lowercase().contains(search_lower)
        || proc_entry.cmdline.to_lowercase().contains(search_lower)
        || proc_entry.user.to_lowercase().contains(search_lower)
        || proc_entry
            .origin
            .badge_label()
            .to_lowercase()
            .contains(search_lower)
        || proc_entry.id.pid.to_string().contains(search_lower)
}

fn ratio_for_mem(mem_private_bytes: u64, total_memory_bytes: u64) -> f32 {
    if total_memory_bytes == 0 {
        0.0
    } else {
        (mem_private_bytes as f64 / total_memory_bytes as f64).clamp(0.0, 1.0) as f32
    }
}

fn ratio_for_cpu(cpu_pct: f32) -> f32 {
    if !cpu_pct.is_finite() {
        0.0
    } else {
        (cpu_pct / 100.0).clamp(0.0, 1.0)
    }
}

fn row_from_single(
    p: &ProcessEntry,
    row_key: String,
    depth: usize,
    child_count: usize,
    total_memory_bytes: u64,
) -> ProcessRowViewModel {
    let disk_total_bps = p.disk_read_bps.saturating_add(p.disk_write_bps);
    let cpu_bar_ratio = ratio_for_cpu(p.cpu_pct);
    let mem_bar_ratio = ratio_for_mem(p.mem_private_bytes, total_memory_bytes);

    ProcessRowViewModel {
        row_key,
        primary_id: p.id,
        display_name: p.display_name.clone(),
        subtitle_tag: p.origin.badge_label().to_string(),
        avatar_initials: avatar_initials(&p.display_name),
        origin: p.origin.clone(),
        depth,
        is_group: false,
        child_count,
        cpu_pct: p.cpu_pct,
        cpu_bar_ratio,
        mem_private_bytes: p.mem_private_bytes,
        mem_bar_ratio,
        gpu_pct: p.gpu_pct,
        disk_total_bps,
        cpu_heat: cpu_heat_level(p.cpu_pct),
        mem_heat: mem_heat_level(mem_bar_ratio),
        pid: p.id.pid,
    }
}

fn build_flat_rows(
    filtered: &[&ProcessEntry],
    total_memory_bytes: u64,
    query: &ProcessQuery,
) -> Vec<ProcessRowViewModel> {
    let mut rows: Vec<ProcessRowViewModel> = filtered
        .iter()
        .map(|p| {
            let key = format!("pid:{}:{}", p.id.pid, p.id.start_time_ticks);
            row_from_single(p, key, 0, 0, total_memory_bytes)
        })
        .collect();

    sort_rows(&mut rows, query.sort_by, query.sort_dir);
    rows
}

fn build_grouped_rows(
    filtered: &[&ProcessEntry],
    total_memory_bytes: u64,
    query: &ProcessQuery,
) -> Vec<ProcessRowViewModel> {
    let mut groups: BTreeMap<String, Vec<&ProcessEntry>> = BTreeMap::new();
    for &p in filtered {
        let key = p.origin.group_key(&p.display_name);
        groups.entry(key).or_default().push(p);
    }

    let mut rows = Vec::with_capacity(groups.len());
    for (group_key, members) in groups {
        if members.len() == 1 {
            rows.push(row_from_single(
                members[0],
                group_key,
                0,
                0,
                total_memory_bytes,
            ));
            continue;
        }

        // Choose the most representative process as the primary row identity:
        // highest private memory, then highest CPU, then lowest PID.
        let primary = members
            .iter()
            .copied()
            .max_by(|a, b| {
                a.mem_private_bytes
                    .cmp(&b.mem_private_bytes)
                    .then_with(|| a.cpu_pct.partial_cmp(&b.cpu_pct).unwrap_or(Ordering::Equal))
                    .then_with(|| b.id.pid.cmp(&a.id.pid))
            })
            .expect("group has at least two members");

        let mut cpu_pct = 0.0_f32;
        let mut mem_private_bytes = 0_u64;
        let mut gpu_pct = 0.0_f32;
        let mut disk_total_bps = 0_u64;

        for m in &members {
            cpu_pct += m.cpu_pct;
            mem_private_bytes = mem_private_bytes.saturating_add(m.mem_private_bytes);
            gpu_pct += m.gpu_pct;
            disk_total_bps = disk_total_bps
                .saturating_add(m.disk_read_bps)
                .saturating_add(m.disk_write_bps);
        }

        let cpu_bar_ratio = ratio_for_cpu(cpu_pct);
        let mem_bar_ratio = ratio_for_mem(mem_private_bytes, total_memory_bytes);

        rows.push(ProcessRowViewModel {
            row_key: group_key,
            primary_id: primary.id,
            display_name: primary.display_name.clone(),
            subtitle_tag: format!("{} · {} procs", primary.origin.badge_label(), members.len()),
            avatar_initials: avatar_initials(&primary.display_name),
            origin: primary.origin.clone(),
            depth: 0,
            is_group: true,
            child_count: members.len(),
            cpu_pct,
            cpu_bar_ratio,
            mem_private_bytes,
            mem_bar_ratio,
            gpu_pct,
            disk_total_bps,
            cpu_heat: cpu_heat_level(cpu_pct),
            mem_heat: mem_heat_level(mem_bar_ratio),
            pid: primary.id.pid,
        });
    }

    sort_rows(&mut rows, query.sort_by, query.sort_dir);
    rows
}

fn build_tree_rows(
    filtered: &[&ProcessEntry],
    total_memory_bytes: u64,
    query: &ProcessQuery,
) -> Vec<ProcessRowViewModel> {
    let mut by_pid: HashMap<u32, &ProcessEntry> = HashMap::with_capacity(filtered.len());
    for &p in filtered {
        by_pid.insert(p.id.pid, p);
    }

    let mut children_map: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut roots: Vec<u32> = Vec::new();

    for &p in filtered {
        let pid = p.id.pid;
        let ppid = p.ppid;
        if ppid != pid && by_pid.contains_key(&ppid) {
            children_map.entry(ppid).or_default().push(pid);
        } else {
            roots.push(pid);
        }
    }

    let cmp_pids = |a_pid: &u32, b_pid: &u32| -> Ordering {
        let a = by_pid[a_pid];
        let b = by_pid[b_pid];
        compare_entries(a, b, query.sort_by, query.sort_dir)
    };

    roots.sort_by(&cmp_pids);
    for children in children_map.values_mut() {
        children.sort_by(&cmp_pids);
    }

    let mut visited: HashSet<u32> = HashSet::with_capacity(filtered.len());
    let mut rows: Vec<ProcessRowViewModel> = Vec::with_capacity(filtered.len());

    // Iterative DFS to guarantee both cycle safety and stack safety on deep trees.
    let traverse =
        |start_pid: u32, visited: &mut HashSet<u32>, rows: &mut Vec<ProcessRowViewModel>| {
            let mut stack: Vec<(u32, usize)> = vec![(start_pid, 0)];
            while let Some((pid, depth)) = stack.pop() {
                if !visited.insert(pid) {
                    continue;
                }
                if let Some(&entry) = by_pid.get(&pid) {
                    let direct_children = children_map.get(&pid);
                    let child_count = direct_children.map_or(0, Vec::len);
                    let key = format!("pid:{}:{}", entry.id.pid, entry.id.start_time_ticks);
                    rows.push(row_from_single(
                        entry,
                        key,
                        depth,
                        child_count,
                        total_memory_bytes,
                    ));

                    if let Some(children) = direct_children {
                        for &child_pid in children.iter().rev() {
                            if !visited.contains(&child_pid) {
                                stack.push((child_pid, depth + 1));
                            }
                        }
                    }
                }
            }
        };

    for root_pid in roots {
        traverse(root_pid, &mut visited, &mut rows);
    }

    // Handle any disconnected pure cycles (e.g. A -> B -> A) deterministically.
    if visited.len() < by_pid.len() {
        let mut remaining: Vec<u32> = by_pid
            .keys()
            .copied()
            .filter(|pid| !visited.contains(pid))
            .collect();
        remaining.sort_by(&cmp_pids);

        for pid in remaining {
            if !visited.contains(&pid) {
                traverse(pid, &mut visited, &mut rows);
            }
        }
    }

    rows
}

fn compare_entries(
    a: &ProcessEntry,
    b: &ProcessEntry,
    sort_by: ProcessSortColumn,
    sort_dir: SortDirection,
) -> Ordering {
    let base = match sort_by {
        ProcessSortColumn::Name => a
            .display_name
            .to_lowercase()
            .cmp(&b.display_name.to_lowercase()),
        ProcessSortColumn::Cpu => cmp_f32(a.cpu_pct, b.cpu_pct),
        ProcessSortColumn::MemoryPrivate => a.mem_private_bytes.cmp(&b.mem_private_bytes),
        ProcessSortColumn::Gpu => cmp_f32(a.gpu_pct, b.gpu_pct),
        ProcessSortColumn::DiskIo => a
            .disk_read_bps
            .saturating_add(a.disk_write_bps)
            .cmp(&b.disk_read_bps.saturating_add(b.disk_write_bps)),
        ProcessSortColumn::Pid => a.id.pid.cmp(&b.id.pid),
    };

    let directed = match sort_dir {
        SortDirection::Asc => base,
        SortDirection::Desc => base.reverse(),
    };

    directed.then_with(|| a.id.pid.cmp(&b.id.pid))
}

fn sort_rows(
    rows: &mut [ProcessRowViewModel],
    sort_by: ProcessSortColumn,
    sort_dir: SortDirection,
) {
    rows.sort_by(|a, b| {
        let base = match sort_by {
            ProcessSortColumn::Name => a
                .display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase()),
            ProcessSortColumn::Cpu => cmp_f32(a.cpu_pct, b.cpu_pct),
            ProcessSortColumn::MemoryPrivate => a.mem_private_bytes.cmp(&b.mem_private_bytes),
            ProcessSortColumn::Gpu => cmp_f32(a.gpu_pct, b.gpu_pct),
            ProcessSortColumn::DiskIo => a.disk_total_bps.cmp(&b.disk_total_bps),
            ProcessSortColumn::Pid => a.pid.cmp(&b.pid),
        };

        let directed = match sort_dir {
            SortDirection::Asc => base,
            SortDirection::Desc => base.reverse(),
        };

        directed
            .then_with(|| a.pid.cmp(&b.pid))
            .then_with(|| a.row_key.cmp(&b.row_key))
    });
}

fn cmp_f32(a: f32, b: f32) -> Ordering {
    let a_val = if a.is_finite() { a } else { 0.0 };
    let b_val = if b.is_finite() { b } else { 0.0 };
    a_val.partial_cmp(&b_val).unwrap_or(Ordering::Equal)
}

fn apply_order_freeze(rows: &mut Vec<ProcessRowViewModel>, freeze: &mut OrderFreezeState) {
    if !freeze.is_frozen {
        freeze.frozen_keys = rows.iter().map(|r| r.row_key.clone()).collect();
        return;
    }

    if freeze.frozen_keys.is_empty() {
        freeze.frozen_keys = rows.iter().map(|r| r.row_key.clone()).collect();
        return;
    }

    let mut row_map: HashMap<String, ProcessRowViewModel> = HashMap::with_capacity(rows.len());
    let mut incoming_order: Vec<String> = Vec::with_capacity(rows.len());

    for row in rows.drain(..) {
        incoming_order.push(row.row_key.clone());
        row_map.insert(row.row_key.clone(), row);
    }

    let mut ordered = Vec::with_capacity(row_map.len());
    for key in &freeze.frozen_keys {
        if let Some(row) = row_map.remove(key) {
            ordered.push(row);
        }
    }

    // Append any newly spawned rows in their current sorted order and record them
    // so they remain stable on subsequent frozen refreshes.
    for key in incoming_order {
        if let Some(row) = row_map.remove(&key) {
            freeze.frozen_keys.push(row.row_key.clone());
            ordered.push(row);
        }
    }

    *rows = ordered;
}

#[cfg(test)]
mod tests {
    use super::*;
    use coolview_core::model::ProcessState;

    fn make_proc(
        pid: u32,
        ppid: u32,
        name: &str,
        origin: ProcessOrigin,
        cpu_pct: f32,
        mem_private_bytes: u64,
    ) -> ProcessEntry {
        ProcessEntry {
            id: ProcessIdentity {
                pid,
                start_time_ticks: pid as u64 * 100,
            },
            ppid,
            uid: 1000,
            user: "alice".to_string(),
            name: name.to_string(),
            display_name: name.to_string(),
            exe: Some(format!("/usr/bin/{name}")),
            cmdline: format!("/usr/bin/{name} --flag"),
            cgroup_path: None,
            origin,
            state: ProcessState::Running,
            cpu_pct,
            mem_private_bytes,
            mem_rss_bytes: mem_private_bytes,
            disk_read_bps: 0,
            disk_write_bps: 0,
            gpu_pct: 0.0,
            gpu_mem_bytes: 0,
            threads: 4,
            nice: 0,
        }
    }

    #[test]
    fn groups_processes_by_cgroup_origin() {
        let procs = vec![
            make_proc(
                101,
                1,
                "Firefox",
                ProcessOrigin::Flatpak {
                    app_id: "org.mozilla.firefox".into(),
                },
                12.5,
                400_000_000,
            ),
            make_proc(
                102,
                101,
                "Web Content",
                ProcessOrigin::Flatpak {
                    app_id: "org.mozilla.firefox".into(),
                },
                27.5,
                600_000_000,
            ),
            make_proc(
                201,
                1,
                "postgres",
                ProcessOrigin::Container {
                    runtime: "docker".into(),
                    id: "abc123".into(),
                },
                5.0,
                200_000_000,
            ),
        ];

        let query = ProcessQuery {
            mode: ProcessViewMode::AppGrouped,
            ..ProcessQuery::default()
        };
        let mut freeze = OrderFreezeState::default();
        let rows = build_process_rows(&procs, 16_000_000_000, &query, &mut freeze);

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].row_key, "flatpak:org.mozilla.firefox");
        assert!(rows[0].is_group);
        assert_eq!(rows[0].child_count, 2);
        assert!((rows[0].cpu_pct - 40.0).abs() < 0.01);
        assert_eq!(rows[0].mem_private_bytes, 1_000_000_000);
        assert_eq!(rows[0].pid, 102); // highest private mem member

        assert_eq!(rows[1].row_key, "container:docker:abc123");
        assert!(!rows[1].is_group);
        assert_eq!(rows[1].child_count, 0);
    }

    #[test]
    fn builds_cycle_safe_process_tree() {
        // Normal tree: 1 -> 10 -> 11, plus a pure cycle: 20 <-> 21, plus self-loop 30 -> 30.
        let procs = vec![
            make_proc(1, 0, "systemd", ProcessOrigin::SystemDaemon, 1.0, 10_000),
            make_proc(10, 1, "bash", ProcessOrigin::CliProcess, 2.0, 20_000),
            make_proc(11, 10, "cargo", ProcessOrigin::CliProcess, 50.0, 30_000),
            make_proc(20, 21, "cycle_a", ProcessOrigin::CliProcess, 10.0, 15_000),
            make_proc(21, 20, "cycle_b", ProcessOrigin::CliProcess, 5.0, 15_000),
            make_proc(30, 30, "self_loop", ProcessOrigin::CliProcess, 3.0, 10_000),
        ];

        let query = ProcessQuery {
            mode: ProcessViewMode::Tree,
            sort_by: ProcessSortColumn::Pid,
            sort_dir: SortDirection::Asc,
            ..ProcessQuery::default()
        };
        let mut freeze = OrderFreezeState::default();
        let rows = build_process_rows(&procs, 1_000_000, &query, &mut freeze);

        assert_eq!(rows.len(), 6);
        let pids_and_depths: Vec<(u32, usize)> = rows.iter().map(|r| (r.pid, r.depth)).collect();
        assert_eq!(
            pids_and_depths,
            vec![(1, 0), (10, 1), (11, 2), (30, 0), (20, 0), (21, 1)]
        );
    }

    #[test]
    fn filters_by_scope_and_search() {
        let procs = vec![
            make_proc(
                10,
                1,
                "Blender",
                ProcessOrigin::DesktopApp {
                    app_id: "blender.desktop".into(),
                },
                30.0,
                500_000,
            ),
            make_proc(
                20,
                1,
                "Spotify",
                ProcessOrigin::Flatpak {
                    app_id: "com.spotify.Client".into(),
                },
                10.0,
                300_000,
            ),
            make_proc(
                30,
                1,
                "redis-server",
                ProcessOrigin::Container {
                    runtime: "podman".into(),
                    id: "c1".into(),
                },
                8.0,
                200_000,
            ),
            make_proc(40, 1, "sshd", ProcessOrigin::SystemDaemon, 1.0, 50_000),
        ];

        let mut freeze = OrderFreezeState::default();

        let desktop_q = ProcessQuery {
            mode: ProcessViewMode::Flat,
            scope: ProcessScopeFilter::DesktopApps,
            ..ProcessQuery::default()
        };
        let desktop_rows = build_process_rows(&procs, 1_000_000, &desktop_q, &mut freeze);
        assert_eq!(desktop_rows.len(), 2);

        let sandbox_q = ProcessQuery {
            mode: ProcessViewMode::Flat,
            scope: ProcessScopeFilter::SandboxAndContainers,
            ..ProcessQuery::default()
        };
        let sandbox_rows = build_process_rows(&procs, 1_000_000, &sandbox_q, &mut freeze);
        assert_eq!(sandbox_rows.len(), 2);

        let search_q = ProcessQuery {
            mode: ProcessViewMode::Flat,
            search: "redis".into(),
            ..ProcessQuery::default()
        };
        let search_rows = build_process_rows(&procs, 1_000_000, &search_q, &mut freeze);
        assert_eq!(search_rows.len(), 1);
        assert_eq!(search_rows[0].display_name, "redis-server");
    }

    #[test]
    fn preserves_row_order_when_frozen_while_updating_metrics() {
        let frame1 = vec![
            make_proc(1, 0, "alpha", ProcessOrigin::CliProcess, 80.0, 100),
            make_proc(2, 0, "beta", ProcessOrigin::CliProcess, 20.0, 100),
        ];

        let query = ProcessQuery {
            mode: ProcessViewMode::Flat,
            sort_by: ProcessSortColumn::Cpu,
            sort_dir: SortDirection::Desc,
            ..ProcessQuery::default()
        };

        let mut freeze = OrderFreezeState::default();
        let rows1 = build_process_rows(&frame1, 1000, &query, &mut freeze);
        assert_eq!(rows1[0].display_name, "alpha");
        assert_eq!(rows1[1].display_name, "beta");

        // User opens context menu -> freeze order.
        freeze.freeze();

        // On next tick, beta spikes above alpha, and gamma spawns.
        let frame2 = vec![
            make_proc(1, 0, "alpha", ProcessOrigin::CliProcess, 5.0, 100),
            make_proc(2, 0, "beta", ProcessOrigin::CliProcess, 95.0, 100),
            make_proc(3, 0, "gamma", ProcessOrigin::CliProcess, 99.0, 100),
        ];

        let rows2 = build_process_rows(&frame2, 1000, &query, &mut freeze);
        assert_eq!(rows2.len(), 3);
        // Existing rows MUST stay in frozen order (alpha, beta), new row appended at end.
        assert_eq!(rows2[0].display_name, "alpha");
        assert!((rows2[0].cpu_pct - 5.0).abs() < 0.01);
        assert_eq!(rows2[1].display_name, "beta");
        assert!((rows2[1].cpu_pct - 95.0).abs() < 0.01);
        assert_eq!(rows2[2].display_name, "gamma");

        // Unfreezing restores live CPU-descending order.
        freeze.unfreeze();
        let rows3 = build_process_rows(&frame2, 1000, &query, &mut freeze);
        assert_eq!(rows3[0].display_name, "gamma");
        assert_eq!(rows3[1].display_name, "beta");
        assert_eq!(rows3[2].display_name, "alpha");
    }
}
