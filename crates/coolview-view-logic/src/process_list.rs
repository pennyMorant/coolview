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
    #[serde(default)]
    pub expanded_groups: HashSet<String>,
    #[serde(default)]
    pub expanded_tree_nodes: HashSet<ProcessIdentity>,
    #[serde(default)]
    pub expand_all: bool,
}

impl Default for ProcessQuery {
    fn default() -> Self {
        Self {
            mode: ProcessViewMode::AppGrouped,
            scope: ProcessScopeFilter::All,
            search: String::new(),
            sort_by: ProcessSortColumn::Cpu,
            sort_dir: SortDirection::Desc,
            expanded_groups: HashSet::new(),
            expanded_tree_nodes: HashSet::new(),
            expand_all: false,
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
    pub is_expanded: bool,
    pub child_count: usize,
    pub descendant_count: usize,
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

    let scoped: Vec<&ProcessEntry> = processes
        .iter()
        .filter(|p| matches_scope(p, query.scope))
        .collect();

    let mut rows = match query.mode {
        ProcessViewMode::Flat => {
            let filtered: Vec<&ProcessEntry> = scoped
                .into_iter()
                .filter(|p| matches_search(p, &search_lower))
                .collect();
            build_flat_rows(&filtered, total_memory_bytes, query)
        }
        ProcessViewMode::AppGrouped => {
            build_grouped_rows(&scoped, &search_lower, total_memory_bytes, query)
        }
        ProcessViewMode::Tree => build_tree_rows(&scoped, &search_lower, total_memory_bytes, query),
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
    descendant_count: usize,
    is_expanded: bool,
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
        is_expanded,
        child_count,
        descendant_count,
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
            row_from_single(p, key, 0, 0, 0, false, total_memory_bytes)
        })
        .collect();

    sort_rows(&mut rows, query.sort_by, query.sort_dir);
    rows
}

fn origin_name_tail(origin: &ProcessOrigin) -> Option<String> {
    let raw = match origin {
        ProcessOrigin::DesktopApp { app_id } | ProcessOrigin::Flatpak { app_id } => {
            app_id.strip_suffix(".desktop").unwrap_or(app_id)
        }
        ProcessOrigin::Snap { snap_name } => snap_name.as_str(),
        ProcessOrigin::UserService { unit } => unit.strip_suffix(".service").unwrap_or(unit),
        ProcessOrigin::Container { .. }
        | ProcessOrigin::SystemDaemon
        | ProcessOrigin::CliProcess => return None,
    };
    let tail = raw
        .rsplit(['.', '/', ':'])
        .next()
        .unwrap_or(raw)
        .trim()
        .to_lowercase();
    if tail.is_empty() { None } else { Some(tail) }
}

fn select_group_primary<'a>(members: &[&'a ProcessEntry]) -> &'a ProcessEntry {
    let group_pids: HashSet<u32> = members.iter().map(|m| m.id.pid).collect();
    let origin_tail = origin_name_tail(&members[0].origin);

    members
        .iter()
        .copied()
        .max_by(|a, b| {
            let a_is_root = !group_pids.contains(&a.ppid);
            let b_is_root = !group_pids.contains(&b.ppid);

            let a_matches_tail = origin_tail.as_deref().is_some_and(|tail| {
                a.display_name.to_lowercase().contains(tail) || a.name.to_lowercase().contains(tail)
            });
            let b_matches_tail = origin_tail.as_deref().is_some_and(|tail| {
                b.display_name.to_lowercase().contains(tail) || b.name.to_lowercase().contains(tail)
            });

            a_is_root
                .cmp(&b_is_root)
                .then_with(|| a_matches_tail.cmp(&b_matches_tail))
                .then_with(|| a.mem_private_bytes.cmp(&b.mem_private_bytes))
                .then_with(|| b.id.pid.cmp(&a.id.pid))
        })
        .expect("group has at least one member")
}

fn build_grouped_rows(
    scoped: &[&ProcessEntry],
    search_lower: &str,
    total_memory_bytes: u64,
    query: &ProcessQuery,
) -> Vec<ProcessRowViewModel> {
    let mut groups: BTreeMap<String, Vec<&ProcessEntry>> = BTreeMap::new();
    for &p in scoped {
        let key = p.origin.group_key(&p.display_name);
        groups.entry(key).or_default().push(p);
    }

    let mut group_entries: Vec<(ProcessRowViewModel, Vec<&ProcessEntry>)> =
        Vec::with_capacity(groups.len());

    for (group_key, members) in groups {
        if !search_lower.is_empty() && !members.iter().any(|m| matches_search(m, search_lower)) {
            continue;
        }

        if members.len() == 1 {
            let row = row_from_single(members[0], group_key, 0, 0, 0, false, total_memory_bytes);
            group_entries.push((row, Vec::new()));
            continue;
        }

        let primary = select_group_primary(&members);
        let is_expanded = query.expand_all
            || !search_lower.is_empty()
            || query.expanded_groups.contains(&group_key);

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

        let header = ProcessRowViewModel {
            row_key: group_key,
            primary_id: primary.id,
            display_name: primary.display_name.clone(),
            subtitle_tag: format!("{} · {} procs", primary.origin.badge_label(), members.len()),
            avatar_initials: avatar_initials(&primary.display_name),
            origin: primary.origin.clone(),
            depth: 0,
            is_group: true,
            is_expanded,
            child_count: members.len(),
            descendant_count: members.len(),
            cpu_pct,
            cpu_bar_ratio,
            mem_private_bytes,
            mem_bar_ratio,
            gpu_pct,
            disk_total_bps,
            cpu_heat: cpu_heat_level(cpu_pct),
            mem_heat: mem_heat_level(mem_bar_ratio),
            pid: primary.id.pid,
        };

        group_entries.push((header, if is_expanded { members } else { Vec::new() }));
    }

    group_entries.sort_by(|(a, _), (b, _)| compare_rows(a, b, query.sort_by, query.sort_dir));

    let mut rows = Vec::with_capacity(group_entries.len());
    for (header, members) in group_entries {
        let group_key = header.row_key.clone();
        let expanded = header.is_expanded;
        rows.push(header);

        if expanded && !members.is_empty() {
            let mut member_rows: Vec<ProcessRowViewModel> = members
                .into_iter()
                .map(|m| {
                    let key = format!(
                        "group-member:{group_key}:{}:{}",
                        m.id.pid, m.id.start_time_ticks
                    );
                    row_from_single(m, key, 1, 0, 0, false, total_memory_bytes)
                })
                .collect();
            sort_rows(&mut member_rows, query.sort_by, query.sort_dir);
            rows.extend(member_rows);
        }
    }

    rows
}

#[derive(Debug, Clone, Copy, Default)]
struct SubtreeAgg {
    cpu_pct: f32,
    mem_private_bytes: u64,
    gpu_pct: f32,
    disk_total_bps: u64,
    descendant_count: usize,
}

fn build_tree_rows(
    scoped: &[&ProcessEntry],
    search_lower: &str,
    total_memory_bytes: u64,
    query: &ProcessQuery,
) -> Vec<ProcessRowViewModel> {
    let mut by_pid: HashMap<u32, &ProcessEntry> = HashMap::with_capacity(scoped.len());
    for &p in scoped {
        by_pid.insert(p.id.pid, p);
    }

    let mut raw_children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut roots: Vec<u32> = Vec::new();

    for &p in scoped {
        let pid = p.id.pid;
        let ppid = p.ppid;
        if ppid != pid && by_pid.contains_key(&ppid) {
            raw_children.entry(ppid).or_default().push(pid);
        } else {
            roots.push(pid);
        }
    }

    // Build a deterministic cycle-free spanning forest from natural roots first,
    // then any disconnected pure cycles (e.g. A -> B -> A).
    let mut seen: HashSet<u32> = HashSet::with_capacity(scoped.len());
    let mut tree_children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut tree_parent: HashMap<u32, u32> = HashMap::new();

    let build_component = |start_pid: u32,
                           seen: &mut HashSet<u32>,
                           tree_children: &mut HashMap<u32, Vec<u32>>,
                           tree_parent: &mut HashMap<u32, u32>| {
        if !seen.insert(start_pid) {
            return;
        }
        let mut stack = vec![start_pid];
        while let Some(pid) = stack.pop() {
            if let Some(children) = raw_children.get(&pid) {
                for &child_pid in children {
                    if seen.insert(child_pid) {
                        tree_children.entry(pid).or_default().push(child_pid);
                        tree_parent.insert(child_pid, pid);
                        stack.push(child_pid);
                    }
                }
            }
        }
    };

    for &root_pid in &roots {
        build_component(root_pid, &mut seen, &mut tree_children, &mut tree_parent);
    }

    let mut cycle_roots: Vec<u32> = Vec::new();
    if seen.len() < by_pid.len() {
        let mut remaining: Vec<u32> = by_pid
            .keys()
            .copied()
            .filter(|pid| !seen.contains(pid))
            .collect();
        remaining
            .sort_by(|a, b| compare_entries(by_pid[a], by_pid[b], query.sort_by, query.sort_dir));
        for pid in remaining {
            if !seen.contains(&pid) {
                cycle_roots.push(pid);
                build_component(pid, &mut seen, &mut tree_children, &mut tree_parent);
            }
        }
    }

    // Compute cycle-safe subtree aggregates via iterative post-order traversal.
    let mut aggs: HashMap<u32, SubtreeAgg> = HashMap::with_capacity(by_pid.len());
    for &root_pid in roots.iter().chain(cycle_roots.iter()) {
        let mut stack: Vec<(u32, bool)> = vec![(root_pid, false)];
        while let Some((pid, post)) = stack.pop() {
            if post {
                let entry = by_pid[&pid];
                let mut agg = SubtreeAgg {
                    cpu_pct: entry.cpu_pct,
                    mem_private_bytes: entry.mem_private_bytes,
                    gpu_pct: entry.gpu_pct,
                    disk_total_bps: entry.disk_read_bps.saturating_add(entry.disk_write_bps),
                    descendant_count: 0,
                };
                if let Some(children) = tree_children.get(&pid) {
                    for &child_pid in children {
                        if let Some(child_agg) = aggs.get(&child_pid) {
                            agg.cpu_pct += child_agg.cpu_pct;
                            agg.mem_private_bytes = agg
                                .mem_private_bytes
                                .saturating_add(child_agg.mem_private_bytes);
                            agg.gpu_pct += child_agg.gpu_pct;
                            agg.disk_total_bps =
                                agg.disk_total_bps.saturating_add(child_agg.disk_total_bps);
                            agg.descendant_count += 1 + child_agg.descendant_count;
                        }
                    }
                }
                aggs.insert(pid, agg);
            } else {
                stack.push((pid, true));
                if let Some(children) = tree_children.get(&pid) {
                    for &child_pid in children {
                        stack.push((child_pid, false));
                    }
                }
            }
        }
    }

    // Search filtering & ancestor auto-expand.
    let mut visible_pids: HashSet<u32> = HashSet::new();
    let mut search_auto_expand_pids: HashSet<u32> = HashSet::new();
    if !search_lower.is_empty() {
        for (&pid, &entry) in &by_pid {
            if matches_search(entry, search_lower) {
                visible_pids.insert(pid);
                // Include ancestors and auto-expand them so matching child branches are revealed.
                let mut cur = pid;
                while let Some(&parent) = tree_parent.get(&cur) {
                    visible_pids.insert(parent);
                    search_auto_expand_pids.insert(parent);
                    cur = parent;
                }
                // Include descendants of a directly matched node so it remains expandable.
                let mut desc_stack = vec![pid];
                while let Some(d_pid) = desc_stack.pop() {
                    if let Some(children) = tree_children.get(&d_pid) {
                        for &c_pid in children {
                            if visible_pids.insert(c_pid) {
                                desc_stack.push(c_pid);
                            }
                        }
                    }
                }
            }
        }
    }

    // Sort roots and sibling children by subtree aggregates so expanding/collapsing
    // a node keeps it in the exact same position.
    let cmp_tree_pids = |a_pid: &u32, b_pid: &u32| -> Ordering {
        let a = by_pid[a_pid];
        let b = by_pid[b_pid];
        let agg_a = aggs.get(a_pid).copied().unwrap_or_default();
        let agg_b = aggs.get(b_pid).copied().unwrap_or_default();

        let directed = match query.sort_by {
            ProcessSortColumn::Name => {
                let base = a
                    .display_name
                    .to_lowercase()
                    .cmp(&b.display_name.to_lowercase());
                match query.sort_dir {
                    SortDirection::Asc => base,
                    SortDirection::Desc => base.reverse(),
                }
            }
            ProcessSortColumn::Cpu => cmp_cpu_deadzone(
                agg_a.cpu_pct,
                agg_a.mem_private_bytes,
                agg_b.cpu_pct,
                agg_b.mem_private_bytes,
                query.sort_dir,
            ),
            ProcessSortColumn::MemoryPrivate => {
                let base = agg_a.mem_private_bytes.cmp(&agg_b.mem_private_bytes);
                match query.sort_dir {
                    SortDirection::Asc => base,
                    SortDirection::Desc => base.reverse(),
                }
            }
            ProcessSortColumn::Gpu => {
                let base = cmp_f32(agg_a.gpu_pct, agg_b.gpu_pct);
                match query.sort_dir {
                    SortDirection::Asc => base,
                    SortDirection::Desc => base.reverse(),
                }
            }
            ProcessSortColumn::DiskIo => {
                let base = agg_a.disk_total_bps.cmp(&agg_b.disk_total_bps);
                match query.sort_dir {
                    SortDirection::Asc => base,
                    SortDirection::Desc => base.reverse(),
                }
            }
            ProcessSortColumn::Pid => {
                let base = a.id.pid.cmp(&b.id.pid);
                match query.sort_dir {
                    SortDirection::Asc => base,
                    SortDirection::Desc => base.reverse(),
                }
            }
        };

        directed.then_with(|| a.id.pid.cmp(&b.id.pid))
    };

    roots.sort_by(&cmp_tree_pids);
    cycle_roots.sort_by(&cmp_tree_pids);
    for children in tree_children.values_mut() {
        children.sort_by(&cmp_tree_pids);
    }

    let mut rows: Vec<ProcessRowViewModel> = Vec::with_capacity(scoped.len());
    let has_search = !search_lower.is_empty();

    for &root_pid in roots.iter().chain(cycle_roots.iter()) {
        if has_search && !visible_pids.contains(&root_pid) {
            continue;
        }
        let mut stack: Vec<(u32, usize)> = vec![(root_pid, 0)];
        while let Some((pid, depth)) = stack.pop() {
            if has_search && !visible_pids.contains(&pid) {
                continue;
            }
            if let Some(&entry) = by_pid.get(&pid) {
                let direct_children = tree_children.get(&pid);
                let child_count = direct_children.map_or(0, Vec::len);
                let agg = aggs.get(&pid).copied().unwrap_or_default();
                let descendant_count = agg.descendant_count;
                let is_expanded = descendant_count > 0
                    && (query.expand_all
                        || search_auto_expand_pids.contains(&pid)
                        || query.expanded_tree_nodes.contains(&entry.id));

                let (cpu_pct, mem_private_bytes, gpu_pct, disk_total_bps) =
                    if descendant_count > 0 && !is_expanded {
                        (
                            agg.cpu_pct,
                            agg.mem_private_bytes,
                            agg.gpu_pct,
                            agg.disk_total_bps,
                        )
                    } else {
                        (
                            entry.cpu_pct,
                            entry.mem_private_bytes,
                            entry.gpu_pct,
                            entry.disk_read_bps.saturating_add(entry.disk_write_bps),
                        )
                    };

                let cpu_bar_ratio = ratio_for_cpu(cpu_pct);
                let mem_bar_ratio = ratio_for_mem(mem_private_bytes, total_memory_bytes);
                let key = format!("pid:{}:{}", entry.id.pid, entry.id.start_time_ticks);

                rows.push(ProcessRowViewModel {
                    row_key: key,
                    primary_id: entry.id,
                    display_name: entry.display_name.clone(),
                    subtitle_tag: entry.origin.badge_label().to_string(),
                    avatar_initials: avatar_initials(&entry.display_name),
                    origin: entry.origin.clone(),
                    depth,
                    is_group: false,
                    is_expanded,
                    child_count,
                    descendant_count,
                    cpu_pct,
                    cpu_bar_ratio,
                    mem_private_bytes,
                    mem_bar_ratio,
                    gpu_pct,
                    disk_total_bps,
                    cpu_heat: cpu_heat_level(cpu_pct),
                    mem_heat: mem_heat_level(mem_bar_ratio),
                    pid: entry.id.pid,
                });

                if is_expanded && let Some(children) = direct_children {
                    for &child_pid in children.iter().rev() {
                        if !has_search || visible_pids.contains(&child_pid) {
                            stack.push((child_pid, depth + 1));
                        }
                    }
                }
            }
        }
    }

    rows
}

fn cmp_cpu_deadzone(
    a_cpu: f32,
    a_mem: u64,
    b_cpu: f32,
    b_mem: u64,
    sort_dir: SortDirection,
) -> Ordering {
    let a_val = if a_cpu.is_finite() {
        a_cpu.max(0.0)
    } else {
        0.0
    };
    let b_val = if b_cpu.is_finite() {
        b_cpu.max(0.0)
    } else {
        0.0
    };

    if a_val < 1.0 && b_val < 1.0 {
        let a_bucket = (a_val * 2.0).floor() as u32;
        let b_bucket = (b_val * 2.0).floor() as u32;
        let bucket_cmp = match sort_dir {
            SortDirection::Asc => a_bucket.cmp(&b_bucket),
            SortDirection::Desc => b_bucket.cmp(&a_bucket),
        };
        bucket_cmp.then_with(|| b_mem.cmp(&a_mem))
    } else {
        let base = cmp_f32(a_val, b_val);
        match sort_dir {
            SortDirection::Asc => base,
            SortDirection::Desc => base.reverse(),
        }
    }
}

fn compare_entries(
    a: &ProcessEntry,
    b: &ProcessEntry,
    sort_by: ProcessSortColumn,
    sort_dir: SortDirection,
) -> Ordering {
    let directed = match sort_by {
        ProcessSortColumn::Name => {
            let base = a
                .display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase());
            match sort_dir {
                SortDirection::Asc => base,
                SortDirection::Desc => base.reverse(),
            }
        }
        ProcessSortColumn::Cpu => cmp_cpu_deadzone(
            a.cpu_pct,
            a.mem_private_bytes,
            b.cpu_pct,
            b.mem_private_bytes,
            sort_dir,
        ),
        ProcessSortColumn::MemoryPrivate => {
            let base = a.mem_private_bytes.cmp(&b.mem_private_bytes);
            match sort_dir {
                SortDirection::Asc => base,
                SortDirection::Desc => base.reverse(),
            }
        }
        ProcessSortColumn::Gpu => {
            let base = cmp_f32(a.gpu_pct, b.gpu_pct);
            match sort_dir {
                SortDirection::Asc => base,
                SortDirection::Desc => base.reverse(),
            }
        }
        ProcessSortColumn::DiskIo => {
            let base = a
                .disk_read_bps
                .saturating_add(a.disk_write_bps)
                .cmp(&b.disk_read_bps.saturating_add(b.disk_write_bps));
            match sort_dir {
                SortDirection::Asc => base,
                SortDirection::Desc => base.reverse(),
            }
        }
        ProcessSortColumn::Pid => {
            let base = a.id.pid.cmp(&b.id.pid);
            match sort_dir {
                SortDirection::Asc => base,
                SortDirection::Desc => base.reverse(),
            }
        }
    };

    directed.then_with(|| a.id.pid.cmp(&b.id.pid))
}

fn compare_rows(
    a: &ProcessRowViewModel,
    b: &ProcessRowViewModel,
    sort_by: ProcessSortColumn,
    sort_dir: SortDirection,
) -> Ordering {
    let directed = match sort_by {
        ProcessSortColumn::Name => {
            let base = a
                .display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase());
            match sort_dir {
                SortDirection::Asc => base,
                SortDirection::Desc => base.reverse(),
            }
        }
        ProcessSortColumn::Cpu => cmp_cpu_deadzone(
            a.cpu_pct,
            a.mem_private_bytes,
            b.cpu_pct,
            b.mem_private_bytes,
            sort_dir,
        ),
        ProcessSortColumn::MemoryPrivate => {
            let base = a.mem_private_bytes.cmp(&b.mem_private_bytes);
            match sort_dir {
                SortDirection::Asc => base,
                SortDirection::Desc => base.reverse(),
            }
        }
        ProcessSortColumn::Gpu => {
            let base = cmp_f32(a.gpu_pct, b.gpu_pct);
            match sort_dir {
                SortDirection::Asc => base,
                SortDirection::Desc => base.reverse(),
            }
        }
        ProcessSortColumn::DiskIo => {
            let base = a.disk_total_bps.cmp(&b.disk_total_bps);
            match sort_dir {
                SortDirection::Asc => base,
                SortDirection::Desc => base.reverse(),
            }
        }
        ProcessSortColumn::Pid => {
            let base = a.pid.cmp(&b.pid);
            match sort_dir {
                SortDirection::Asc => base,
                SortDirection::Desc => base.reverse(),
            }
        }
    };

    directed
        .then_with(|| a.pid.cmp(&b.pid))
        .then_with(|| a.row_key.cmp(&b.row_key))
}

fn sort_rows(
    rows: &mut [ProcessRowViewModel],
    sort_by: ProcessSortColumn,
    sort_dir: SortDirection,
) {
    rows.sort_by(|a, b| compare_rows(a, b, sort_by, sort_dir));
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
        assert!(!rows[0].is_expanded);
        assert_eq!(rows[0].child_count, 2);
        assert_eq!(rows[0].descendant_count, 2);
        assert!((rows[0].cpu_pct - 40.0).abs() < 0.01);
        assert_eq!(rows[0].mem_private_bytes, 1_000_000_000);
        // Stable primary selection picks the top-level parent ("Firefox"), not high-mem child "Web Content".
        assert_eq!(rows[0].pid, 101);
        assert_eq!(rows[0].display_name, "Firefox");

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
            expand_all: true,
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
    fn collapsed_tree_aggregates_subtree_and_expands_on_demand() {
        let procs = vec![
            make_proc(100, 1, "chrome", ProcessOrigin::CliProcess, 5.0, 200_000),
            make_proc(
                101,
                100,
                "renderer-1",
                ProcessOrigin::CliProcess,
                15.0,
                500_000,
            ),
            make_proc(
                102,
                100,
                "renderer-2",
                ProcessOrigin::CliProcess,
                10.0,
                300_000,
            ),
            make_proc(200, 1, "idle-app", ProcessOrigin::CliProcess, 8.0, 100_000),
        ];

        // Default collapsed: chrome aggregates 5+15+10 = 30% CPU and 1_000_000 bytes, sorting above idle-app.
        let mut query = ProcessQuery {
            mode: ProcessViewMode::Tree,
            sort_by: ProcessSortColumn::Cpu,
            sort_dir: SortDirection::Desc,
            ..ProcessQuery::default()
        };
        let mut freeze = OrderFreezeState::default();
        let collapsed = build_process_rows(&procs, 10_000_000, &query, &mut freeze);

        assert_eq!(collapsed.len(), 2);
        assert_eq!(collapsed[0].pid, 100);
        assert!(!collapsed[0].is_expanded);
        assert_eq!(collapsed[0].descendant_count, 2);
        assert!((collapsed[0].cpu_pct - 30.0).abs() < 0.01);
        assert_eq!(collapsed[0].mem_private_bytes, 1_000_000);
        assert_eq!(collapsed[1].pid, 200);

        // Expand chrome: chrome stays at index 0 (sorted by subtree totals), shows its own metrics,
        // and reveals its children at depth 1 sorted by CPU desc.
        query.expanded_tree_nodes.insert(procs[0].id);
        let expanded = build_process_rows(&procs, 10_000_000, &query, &mut freeze);

        assert_eq!(expanded.len(), 4);
        assert_eq!(expanded[0].pid, 100);
        assert!(expanded[0].is_expanded);
        assert_eq!(expanded[0].depth, 0);
        assert!((expanded[0].cpu_pct - 5.0).abs() < 0.01);
        assert_eq!(expanded[0].mem_private_bytes, 200_000);

        assert_eq!(expanded[1].pid, 101);
        assert_eq!(expanded[1].depth, 1);
        assert_eq!(expanded[2].pid, 102);
        assert_eq!(expanded[2].depth, 1);
        assert_eq!(expanded[3].pid, 200);
        assert_eq!(expanded[3].depth, 0);
    }

    #[test]
    fn app_grouped_stabilizes_primary_name_and_expands_members() {
        let origin = ProcessOrigin::DesktopApp {
            app_id: "code.desktop".into(),
        };
        let procs = vec![
            make_proc(500, 1, "code", origin.clone(), 4.0, 250_000),
            make_proc(501, 500, "node", origin.clone(), 20.0, 900_000),
            make_proc(502, 500, "rg", origin.clone(), 12.0, 100_000),
        ];

        let mut query = ProcessQuery {
            mode: ProcessViewMode::AppGrouped,
            sort_by: ProcessSortColumn::Cpu,
            sort_dir: SortDirection::Desc,
            ..ProcessQuery::default()
        };
        let mut freeze = OrderFreezeState::default();

        let collapsed = build_process_rows(&procs, 10_000_000, &query, &mut freeze);
        assert_eq!(collapsed.len(), 1);
        assert_eq!(collapsed[0].display_name, "code");
        assert_eq!(collapsed[0].pid, 500);
        assert!(!collapsed[0].is_expanded);
        assert_eq!(collapsed[0].child_count, 3);
        assert_eq!(collapsed[0].descendant_count, 3);

        query.expanded_groups.insert("app:code.desktop".into());
        let expanded = build_process_rows(&procs, 10_000_000, &query, &mut freeze);
        assert_eq!(expanded.len(), 4);
        assert!(expanded[0].is_group);
        assert!(expanded[0].is_expanded);
        assert_eq!(expanded[0].depth, 0);

        // Member rows appear immediately below at depth 1 sorted by CPU desc (node, rg, code).
        assert_eq!(expanded[1].depth, 1);
        assert!(!expanded[1].is_group);
        assert_eq!(expanded[1].display_name, "node");
        assert!(
            expanded[1]
                .row_key
                .starts_with("group-member:app:code.desktop:501:")
        );
        assert_eq!(expanded[2].depth, 1);
        assert_eq!(expanded[2].display_name, "rg");
        assert_eq!(expanded[3].depth, 1);
        assert_eq!(expanded[3].display_name, "code");
    }

    #[test]
    fn tree_search_auto_expands_matching_child_branch() {
        let procs = vec![
            make_proc(1, 0, "systemd", ProcessOrigin::SystemDaemon, 1.0, 10_000),
            make_proc(10, 1, "bash", ProcessOrigin::CliProcess, 2.0, 20_000),
            make_proc(11, 10, "cargo", ProcessOrigin::CliProcess, 50.0, 30_000),
            make_proc(20, 1, "sshd", ProcessOrigin::SystemDaemon, 0.5, 15_000),
        ];

        let query = ProcessQuery {
            mode: ProcessViewMode::Tree,
            search: "cargo".into(),
            ..ProcessQuery::default()
        };
        let mut freeze = OrderFreezeState::default();
        let rows = build_process_rows(&procs, 1_000_000, &query, &mut freeze);

        let pids_and_depths: Vec<(u32, usize, bool)> = rows
            .iter()
            .map(|r| (r.pid, r.depth, r.is_expanded))
            .collect();
        assert_eq!(
            pids_and_depths,
            vec![(1, 0, true), (10, 1, true), (11, 2, false)]
        );
    }

    #[test]
    fn cpu_deadzone_stabilizes_idle_processes_by_memory_desc() {
        let procs = vec![
            make_proc(
                10,
                1,
                "tiny-jitter",
                ProcessOrigin::CliProcess,
                0.42,
                50_000,
            ),
            make_proc(20, 1, "big-idle", ProcessOrigin::CliProcess, 0.12, 900_000),
            make_proc(30, 1, "mid-idle", ProcessOrigin::CliProcess, 0.65, 100_000),
        ];

        let query = ProcessQuery {
            mode: ProcessViewMode::Flat,
            sort_by: ProcessSortColumn::Cpu,
            sort_dir: SortDirection::Desc,
            ..ProcessQuery::default()
        };
        let mut freeze = OrderFreezeState::default();
        let rows = build_process_rows(&procs, 10_000_000, &query, &mut freeze);

        // 0.65 is in [0.5, 1.0) bucket 1 -> first.
        // 0.12 and 0.42 are both in [0.0, 0.5) bucket 0 -> tie broken by mem desc -> big-idle before tiny-jitter.
        let pids: Vec<u32> = rows.iter().map(|r| r.pid).collect();
        assert_eq!(pids, vec![30, 20, 10]);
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
