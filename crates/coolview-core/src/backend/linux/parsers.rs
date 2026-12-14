use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};

use crate::{
    backend::delta::{
        CpuTickSnapshot, DiskCounterSnapshot, NetCounterSnapshot, ProcIoCounterSnapshot,
    },
    error::{CoreError, CoreResult},
    model::{MemorySnapshot, ProcessOrigin, ProcessState, SocketProtocol, StartupEntry, ZramInfo},
};

/// Parsed fields from `/proc/<pid>/stat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcPidStat {
    pub pid: u32,
    pub comm: String,
    pub state: ProcessState,
    pub ppid: u32,
    pub utime: u64,
    pub stime: u64,
    pub nice: i32,
    pub num_threads: u32,
    pub start_time_ticks: u64,
}

/// Parsed fields from `/proc/<pid>/smaps_rollup`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SmapsRollup {
    pub rss_bytes: u64,
    pub pss_bytes: u64,
    pub private_bytes: u64,
    pub shared_bytes: u64,
    pub swap_bytes: u64,
}

/// Raw socket record parsed from `/proc/net/{tcp,tcp6,udp,udp6}` before PID-inode resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSocketEntry {
    pub protocol: SocketProtocol,
    pub local_addr: String,
    pub local_port: u16,
    pub remote_addr: String,
    pub remote_port: u16,
    pub state: String,
    pub inode: u64,
}

/// Parsed lock record from `/proc/locks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcLockRecord {
    pub lock_type: String,
    pub mode: String,
    pub pid: u32,
    pub inode: u64,
}

/// Kernel-level counters parsed from `/proc/stat`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcStatKernelCounters {
    pub ctxt: u64,
    pub intr: u64,
    pub procs_running: u32,
    pub procs_blocked: u32,
}

/// Parses `ctxt`, `intr` (total), `procs_running`, and `procs_blocked` from `/proc/stat`.
pub fn parse_proc_stat_kernel_counters(content: &str) -> ProcStatKernelCounters {
    let mut out = ProcStatKernelCounters::default();
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("ctxt ") {
            out.ctxt = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("intr ") {
            out.intr = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("procs_running ") {
            out.procs_running = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("procs_blocked ") {
            out.procs_blocked = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
        }
    }
    out
}

/// Parses `/proc/stat` into aggregate CPU ticks and `(cpu_id, ticks)` per-core pairs.
pub fn parse_proc_stat_indexed(
    content: &str,
) -> CoreResult<(CpuTickSnapshot, Vec<(usize, CpuTickSnapshot)>)> {
    let mut total: Option<CpuTickSnapshot> = None;
    let mut cores = Vec::new();

    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("cpu ") {
            total = Some(parse_cpu_tick_line(rest)?);
        } else if line.starts_with("cpu") {
            let mut parts = line.split_whitespace();
            let Some(label) = parts.next() else {
                continue;
            };
            if label.len() > 3
                && label[3..].bytes().all(|b| b.is_ascii_digit())
                && let Ok(cpu_id) = label[3..].parse::<usize>()
            {
                let rest = line[label.len()..].trim();
                cores.push((cpu_id, parse_cpu_tick_line(rest)?));
            }
        }
    }

    let total = total.ok_or_else(|| CoreError::Parse {
        context: "/proc/stat".into(),
        message: "missing aggregate 'cpu ' line".into(),
    })?;

    Ok((total, cores))
}

/// Parses `/proc/stat` into aggregate CPU ticks and per-core CPU ticks.
pub fn parse_proc_stat(content: &str) -> CoreResult<(CpuTickSnapshot, Vec<CpuTickSnapshot>)> {
    let (total, indexed) = parse_proc_stat_indexed(content)?;
    Ok((total, indexed.into_iter().map(|(_, t)| t).collect()))
}

fn parse_cpu_tick_line(rest: &str) -> CoreResult<CpuTickSnapshot> {
    let vals: Vec<u64> = rest
        .split_whitespace()
        .filter_map(|t| t.parse::<u64>().ok())
        .collect();
    if vals.len() < 4 {
        return Err(CoreError::Parse {
            context: "/proc/stat".into(),
            message: format!("expected at least 4 cpu tick fields, got {}", vals.len()),
        });
    }
    Ok(CpuTickSnapshot {
        user: vals[0],
        nice: vals[1],
        system: vals[2],
        idle: vals[3],
        iowait: *vals.get(4).unwrap_or(&0),
        irq: *vals.get(5).unwrap_or(&0),
        softirq: *vals.get(6).unwrap_or(&0),
        steal: *vals.get(7).unwrap_or(&0),
    })
}

/// Parses `/proc/loadavg` into `[1m, 5m, 15m]`.
pub fn parse_proc_loadavg(content: &str) -> [f32; 3] {
    let mut vals = content
        .split_whitespace()
        .take(3)
        .filter_map(|s| s.parse::<f32>().ok());
    [
        vals.next().unwrap_or(0.0),
        vals.next().unwrap_or(0.0),
        vals.next().unwrap_or(0.0),
    ]
}

/// Parses `/proc/uptime` into integer uptime seconds.
pub fn parse_proc_uptime(content: &str) -> u64 {
    content
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .map(|secs| secs.max(0.0) as u64)
        .unwrap_or(0)
}

/// Parses `/proc/meminfo` into a [`MemorySnapshot`] (with `zram: None`, populated separately).
pub fn parse_proc_meminfo(content: &str) -> CoreResult<MemorySnapshot> {
    let mut mem_total_kb: Option<u64> = None;
    let mut mem_free_kb: u64 = 0;
    let mut mem_avail_kb: Option<u64> = None;
    let mut buffers_kb: u64 = 0;
    let mut cached_kb: u64 = 0;
    let mut sreclaimable_kb: u64 = 0;
    let mut swap_total_kb: u64 = 0;
    let mut swap_free_kb: u64 = 0;
    let mut dirty_kb: u64 = 0;
    let mut writeback_kb: u64 = 0;
    let mut slab_kb: u64 = 0;
    let mut anon_huge_pages_kb: u64 = 0;

    for line in content.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let val = rest
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        match key {
            "MemTotal" => mem_total_kb = Some(val),
            "MemFree" => mem_free_kb = val,
            "MemAvailable" => mem_avail_kb = Some(val),
            "Buffers" => buffers_kb = val,
            "Cached" => cached_kb = val,
            "SReclaimable" => sreclaimable_kb = val,
            "SwapTotal" => swap_total_kb = val,
            "SwapFree" => swap_free_kb = val,
            "Dirty" => dirty_kb = val,
            "Writeback" => writeback_kb = val,
            "Slab" => slab_kb = val,
            "AnonHugePages" => anon_huge_pages_kb = val,
            _ => {}
        }
    }

    let total_kb = mem_total_kb.ok_or_else(|| CoreError::Parse {
        context: "/proc/meminfo".into(),
        message: "missing MemTotal".into(),
    })?;
    let available_kb = mem_avail_kb.unwrap_or_else(|| {
        mem_free_kb
            .saturating_add(buffers_kb)
            .saturating_add(cached_kb)
    });
    let used_kb = total_kb.saturating_sub(available_kb);
    let swap_used_kb = swap_total_kb.saturating_sub(swap_free_kb);

    Ok(MemorySnapshot {
        total_bytes: total_kb.saturating_mul(1024),
        used_bytes: used_kb.saturating_mul(1024),
        available_bytes: available_kb.saturating_mul(1024),
        cached_bytes: cached_kb
            .saturating_add(sreclaimable_kb)
            .saturating_mul(1024),
        buffers_bytes: buffers_kb.saturating_mul(1024),
        swap_total_bytes: swap_total_kb.saturating_mul(1024),
        swap_used_bytes: swap_used_kb.saturating_mul(1024),
        zram: None,
        dirty_bytes: dirty_kb.saturating_mul(1024),
        writeback_bytes: writeback_kb.saturating_mul(1024),
        slab_bytes: slab_kb.saturating_mul(1024),
        anon_huge_pages_bytes: anon_huge_pages_kb.saturating_mul(1024),
    })
}

/// Parses `/sys/block/zram*/mm_stat` (first 3 columns: orig_data, compr_data, mem_used_total).
pub fn parse_zram_mm_stat(content: &str) -> Option<ZramInfo> {
    let vals: Vec<u64> = content
        .split_whitespace()
        .take(3)
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    if vals.len() < 3 {
        return None;
    }
    Some(ZramInfo {
        orig_data_bytes: vals[0],
        compr_data_bytes: vals[1],
        mem_used_total_bytes: vals[2],
    })
}

/// Parses `/proc/pressure/{cpu,memory,io}` and returns `(some_avg10, full_avg10)`.
pub fn parse_psi_file(content: &str) -> (f32, f32) {
    let mut some_avg10 = 0.0_f32;
    let mut full_avg10 = 0.0_f32;

    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(kind) = parts.next() else {
            continue;
        };
        for kv in parts {
            if let Some(val_str) = kv.strip_prefix("avg10=")
                && let Ok(v) = val_str.parse::<f32>()
            {
                match kind {
                    "some" => some_avg10 = v,
                    "full" => full_avg10 = v,
                    _ => {}
                }
            }
        }
    }

    (some_avg10, full_avg10)
}

/// Parses `/proc/<pid>/stat`, correctly handling `comm` names containing spaces or parentheses.
pub fn parse_proc_pid_stat(content: &str) -> CoreResult<ProcPidStat> {
    let open = content.find('(').ok_or_else(|| CoreError::Parse {
        context: "/proc/<pid>/stat".into(),
        message: "missing opening '('".into(),
    })?;
    let close = content.rfind(')').ok_or_else(|| CoreError::Parse {
        context: "/proc/<pid>/stat".into(),
        message: "missing closing ')'".into(),
    })?;
    if close <= open {
        return Err(CoreError::Parse {
            context: "/proc/<pid>/stat".into(),
            message: "malformed comm delimiters".into(),
        });
    }

    let pid = content[..open]
        .trim()
        .parse::<u32>()
        .map_err(|e| CoreError::Parse {
            context: "/proc/<pid>/stat".into(),
            message: format!("invalid pid: {e}"),
        })?;
    let comm = content[open + 1..close].to_string();
    let rest = content.get(close + 1..).unwrap_or("").trim();
    let fields: Vec<&str> = rest.split_whitespace().collect();
    if fields.len() < 20 {
        return Err(CoreError::Parse {
            context: "/proc/<pid>/stat".into(),
            message: format!(
                "expected at least 20 fields after comm, got {}",
                fields.len()
            ),
        });
    }

    let state = match fields[0].chars().next() {
        Some('R') => ProcessState::Running,
        Some('S') => ProcessState::Sleeping,
        Some('D') => ProcessState::DiskSleep,
        Some('T') | Some('t') => ProcessState::Stopped,
        Some('Z') => ProcessState::Zombie,
        Some('I') => ProcessState::Idle,
        _ => ProcessState::Unknown,
    };

    let parse_u64 = |idx: usize| -> u64 { fields[idx].parse::<u64>().unwrap_or(0) };

    Ok(ProcPidStat {
        pid,
        comm,
        state,
        ppid: fields[1].parse::<u32>().unwrap_or(0),
        utime: parse_u64(11),
        stime: parse_u64(12),
        nice: fields[16].parse::<i32>().unwrap_or(0),
        num_threads: fields[17].parse::<u32>().unwrap_or(1),
        start_time_ticks: parse_u64(19),
    })
}

/// Parses `/proc/<pid>/statm` into `(rss_bytes, private_bytes)` where `private = rss - shared`.
pub fn parse_proc_pid_statm(content: &str, page_size: u64) -> CoreResult<(u64, u64)> {
    let vals: Vec<u64> = content
        .split_whitespace()
        .take(3)
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    if vals.len() < 3 {
        return Err(CoreError::Parse {
            context: "/proc/<pid>/statm".into(),
            message: format!("expected at least 3 fields, got {}", vals.len()),
        });
    }
    let rss_bytes = vals[1].saturating_mul(page_size);
    let shared_bytes = vals[2].saturating_mul(page_size);
    let private_bytes = rss_bytes.saturating_sub(shared_bytes);
    Ok((rss_bytes, private_bytes))
}

/// Parses `/proc/<pid>/io` into cumulative `(read_bytes, write_bytes)`.
pub fn parse_proc_pid_io(content: &str) -> ProcIoCounterSnapshot {
    let mut read_bytes = 0;
    let mut write_bytes = 0;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("read_bytes:") {
            read_bytes = rest.trim().parse::<u64>().unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("write_bytes:") {
            write_bytes = rest.trim().parse::<u64>().unwrap_or(0);
        }
    }
    ProcIoCounterSnapshot {
        read_bytes,
        write_bytes,
    }
}

/// Parses `/proc/<pid>/smaps_rollup` into exact RSS, PSS, Private, Shared, and Swap bytes.
pub fn parse_smaps_rollup(content: &str) -> CoreResult<SmapsRollup> {
    let mut rss_kb = 0_u64;
    let mut pss_kb = 0_u64;
    let mut shared_clean_kb = 0_u64;
    let mut shared_dirty_kb = 0_u64;
    let mut private_clean_kb = 0_u64;
    let mut private_dirty_kb = 0_u64;
    let mut swap_kb = 0_u64;
    let mut saw_any = false;

    for line in content.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let val = rest
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        match key {
            "Rss" => {
                rss_kb = val;
                saw_any = true;
            }
            "Pss" => {
                pss_kb = val;
                saw_any = true;
            }
            "Shared_Clean" => shared_clean_kb = val,
            "Shared_Dirty" => shared_dirty_kb = val,
            "Private_Clean" => private_clean_kb = val,
            "Private_Dirty" => private_dirty_kb = val,
            "Swap" => swap_kb = val,
            _ => {}
        }
    }

    if !saw_any {
        return Err(CoreError::Parse {
            context: "/proc/<pid>/smaps_rollup".into(),
            message: "no Rss/Pss fields found".into(),
        });
    }

    Ok(SmapsRollup {
        rss_bytes: rss_kb.saturating_mul(1024),
        pss_bytes: pss_kb.saturating_mul(1024),
        private_bytes: private_clean_kb
            .saturating_add(private_dirty_kb)
            .saturating_mul(1024),
        shared_bytes: shared_clean_kb
            .saturating_add(shared_dirty_kb)
            .saturating_mul(1024),
        swap_bytes: swap_kb.saturating_mul(1024),
    })
}

/// Parses `/proc/<pid>/cgroup` (cgroup v2 unified hierarchy) to extract the cgroup path and
/// classify the process's semantic [`ProcessOrigin`].
pub fn parse_cgroup_v2_origin(cgroup_content: &str) -> (Option<String>, ProcessOrigin) {
    let path = cgroup_content
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(ToString::to_string);

    let Some(ref cg_path) = path else {
        return (None, ProcessOrigin::CliProcess);
    };

    let origin = classify_cgroup_path(cg_path);
    (path, origin)
}

/// Unescapes systemd unit name hex escapes such as `\x2d` -> `-`.
fn unescape_systemd_name(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1] == b'x'
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 2..i + 4])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val as char);
            i += 4;
            continue;
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

/// Classifies a Linux cgroup v2 path into a semantic [`ProcessOrigin`].
pub fn classify_cgroup_path(cg_path: &str) -> ProcessOrigin {
    let segments: Vec<&str> = cg_path.split('/').filter(|s| !s.is_empty()).collect();

    // 1. Check container runtimes anywhere in path segments.
    for (idx, seg) in segments.iter().enumerate() {
        if let Some(rest) = seg.strip_prefix("docker-") {
            let id = rest.trim_end_matches(".scope");
            let short = &id[..id.len().min(12)];
            return ProcessOrigin::Container {
                runtime: "docker".into(),
                id: short.to_string(),
            };
        }
        if *seg == "docker"
            && let Some(next) = segments.get(idx + 1)
        {
            let short = &next[..next.len().min(12)];
            return ProcessOrigin::Container {
                runtime: "docker".into(),
                id: short.to_string(),
            };
        }
        if let Some(rest) = seg.strip_prefix("libpod-") {
            let id = rest.trim_end_matches(".scope");
            let short = &id[..id.len().min(12)];
            return ProcessOrigin::Container {
                runtime: "podman".into(),
                id: short.to_string(),
            };
        }
        if let Some(rest) = seg.strip_prefix("cri-containerd-") {
            let id = rest.trim_end_matches(".scope");
            let short = &id[..id.len().min(12)];
            return ProcessOrigin::Container {
                runtime: "containerd".into(),
                id: short.to_string(),
            };
        }
        if *seg == "machine.slice"
            && let Some(next) = segments.get(idx + 1)
        {
            let name = next
                .strip_prefix("machine-")
                .unwrap_or(next)
                .trim_end_matches(".scope");
            return ProcessOrigin::Container {
                runtime: "systemd-machined".into(),
                id: unescape_systemd_name(name),
            };
        }
    }

    // 2. Check Flatpak / Snap / DesktopApp scopes.
    for seg in &segments {
        if let Some(rest) = seg.strip_prefix("app-flatpak-") {
            let stripped = rest.trim_end_matches(".scope").trim_end_matches(".service");
            let app_id = strip_trailing_instance_id(stripped);
            return ProcessOrigin::Flatpak {
                app_id: unescape_systemd_name(app_id),
            };
        }
        if let Some(rest) = seg.strip_prefix("snap.") {
            let snap_name = rest.split('.').next().unwrap_or(rest);
            if !snap_name.is_empty() {
                return ProcessOrigin::Snap {
                    snap_name: unescape_systemd_name(snap_name),
                };
            }
        }
        if let Some(rest) = seg.strip_prefix("app-")
            && (seg.ends_with(".scope") || seg.ends_with(".service"))
        {
            let stripped = rest.trim_end_matches(".scope").trim_end_matches(".service");
            // Strip optional desktop launcher prefix: app-gnome-<id>-<rand>, app-kde-<id>-<rand>, app-dbus-<id>-<rand>
            let without_launcher = strip_desktop_launcher_prefix(stripped);
            // Handle `@autostart` suffix if present
            let without_at = without_launcher
                .split('@')
                .next()
                .unwrap_or(without_launcher);
            let app_id = strip_trailing_instance_id(without_at);
            if !app_id.is_empty() {
                return ProcessOrigin::DesktopApp {
                    app_id: unescape_systemd_name(app_id),
                };
            }
        }
    }

    // 3. Check systemd --user services.
    let in_user_manager = segments
        .iter()
        .any(|s| s.starts_with("user@") && s.ends_with(".service"));
    if in_user_manager
        && let Some(last) = segments.last()
        && last.ends_with(".service")
        && !last.starts_with("user@")
    {
        return ProcessOrigin::UserService {
            unit: (*last).to_string(),
        };
    }

    // 4. Check system daemons.
    if segments
        .first()
        .is_some_and(|s| *s == "system.slice" || *s == "init.scope")
    {
        return ProcessOrigin::SystemDaemon;
    }

    ProcessOrigin::CliProcess
}

fn strip_desktop_launcher_prefix(s: &str) -> &str {
    for prefix in [
        "gnome-",
        "kde-",
        "dbus-",
        "glib-",
        "org.freedesktop.impl.portal-",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            return rest;
        }
    }
    s
}

fn strip_trailing_instance_id(s: &str) -> &str {
    // systemd scopes end with `-<pid_or_hex>` (e.g. `org.mozilla.firefox-3200` or `dev.zed.Zed-a1b2c3d4`)
    if let Some((head, tail)) = s.rsplit_once('-')
        && !head.is_empty()
        && !tail.is_empty()
        && tail.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return head;
    }
    s
}

/// Parses `/proc/diskstats` into whole-disk counters (excluding loop/ram/partition entries).
pub fn parse_proc_diskstats(content: &str) -> Vec<(String, DiskCounterSnapshot)> {
    let mut out = Vec::new();
    for line in content.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 13 {
            continue;
        }
        let name = fields[2];
        if !is_whole_disk_device(name) {
            continue;
        }
        let reads_completed = fields[3].parse::<u64>().unwrap_or(0);
        let sectors_read = fields[5].parse::<u64>().unwrap_or(0);
        let read_ms = fields[6].parse::<u64>().unwrap_or(0);
        let writes_completed = fields[7].parse::<u64>().unwrap_or(0);
        let sectors_written = fields[9].parse::<u64>().unwrap_or(0);
        let write_ms = fields[10].parse::<u64>().unwrap_or(0);
        let in_flight = fields[11].parse::<u32>().unwrap_or(0);
        let io_ms = fields[12].parse::<u64>().unwrap_or(0);
        out.push((
            name.to_string(),
            DiskCounterSnapshot {
                read_bytes: sectors_read.saturating_mul(512),
                write_bytes: sectors_written.saturating_mul(512),
                io_ms,
                reads_completed,
                writes_completed,
                read_ms,
                write_ms,
                in_flight,
            },
        ));
    }
    out
}

fn is_whole_disk_device(name: &str) -> bool {
    if name.starts_with("loop")
        || name.starts_with("ram")
        || name.starts_with("zram")
        || name.starts_with("dm-")
        || name.starts_with("sr")
    {
        return false;
    }
    // NVMe: `nvme0n1` is whole disk, `nvme0n1p1` is a partition.
    if name.starts_with("nvme") {
        return !name.contains('p');
    }
    // MMC: `mmcblk0` is whole disk, `mmcblk0p1` is a partition.
    if name.starts_with("mmcblk") {
        return !name.contains('p');
    }
    // sdX / vdX / hdX / xvdX: whole disk ends in ASCII letter, partition ends in digit.
    if name.starts_with("sd")
        || name.starts_with("vd")
        || name.starts_with("hd")
        || name.starts_with("xvd")
    {
        return name.bytes().last().is_some_and(|b| b.is_ascii_alphabetic());
    }
    false
}

/// Parses `/proc/net/dev` into `(interface_name, NetCounterSnapshot)` pairs.
pub fn parse_proc_net_dev(content: &str) -> Vec<(String, NetCounterSnapshot)> {
    let mut out = Vec::new();
    for line in content.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface.trim();
        if iface.is_empty() {
            continue;
        }
        let cols: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|s| s.parse::<u64>().ok())
            .collect();
        if cols.len() >= 9 {
            out.push((
                iface.to_string(),
                NetCounterSnapshot {
                    rx_bytes: cols[0],
                    tx_bytes: cols[8],
                    rx_packets: *cols.get(1).unwrap_or(&0),
                    tx_packets: *cols.get(9).unwrap_or(&0),
                    rx_errors: *cols.get(2).unwrap_or(&0),
                    tx_errors: *cols.get(10).unwrap_or(&0),
                    rx_drops: *cols.get(3).unwrap_or(&0),
                    tx_drops: *cols.get(11).unwrap_or(&0),
                },
            ));
        }
    }
    out
}

/// Parses `/proc/net/route` to find the default IPv4 gateway (destination `00000000`).
pub fn parse_proc_net_route_gateway(content: &str) -> Option<String> {
    for line in content.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 3 || cols[1] != "00000000" {
            continue;
        }
        let gw_hex = cols[2];
        if gw_hex.len() != 8 {
            continue;
        }
        if let Ok(word) = u32::from_str_radix(gw_hex, 16)
            && word != 0
        {
            return Some(Ipv4Addr::from(word.to_le_bytes()).to_string());
        }
    }
    None
}

/// Parses `/etc/resolv.conf` and returns up to 3 unique `nameserver` IP addresses.
pub fn parse_resolv_conf_dns(content: &str) -> Vec<String> {
    let mut servers = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let mut parts = line.split_whitespace();
        if parts.next() == Some("nameserver")
            && let Some(ip) = parts.next()
            && !ip.is_empty()
            && !servers.iter().any(|existing: &String| existing == ip)
        {
            servers.push(ip.to_string());
            if servers.len() >= 3 {
                break;
            }
        }
    }
    servers
}

/// Parses `/proc/net/wireless` and returns a map of interface name -> Wi-Fi signal level in dBm.
pub fn parse_proc_net_wireless(content: &str) -> HashMap<String, i32> {
    let mut out = HashMap::new();
    for line in content.lines().skip(2) {
        let Some((iface, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface.trim();
        if iface.is_empty() {
            continue;
        }
        let cols: Vec<&str> = rest.split_whitespace().collect();
        if cols.len() < 3 {
            continue;
        }
        let raw_level = cols[2].trim_end_matches('.');
        if let Ok(val) = raw_level.parse::<f32>() {
            let dbm = if val > 63.0 && val <= 255.0 {
                (val - 256.0).round() as i32
            } else {
                val.round() as i32
            };
            out.insert(iface.to_string(), dbm);
        }
    }
    out
}

/// Extracts the active `[bracketed]` Transparent Huge Pages mode from
/// `/sys/kernel/mm/transparent_hugepage/enabled` (e.g. `"always [madvise] never"` -> `Some("madvise")`).
pub fn parse_thp_enabled(raw: &str) -> Option<String> {
    if let Some(start) = raw.find('[')
        && let Some(end_rel) = raw[start + 1..].find(']')
    {
        let mode = raw[start + 1..start + 1 + end_rel].trim();
        if !mode.is_empty() {
            return Some(mode.to_string());
        }
    }
    let trimmed = raw.trim();
    if !trimmed.is_empty() && !trimmed.contains(' ') {
        Some(trimmed.to_string())
    } else {
        None
    }
}

/// Parses `/proc/net/{tcp,tcp6,udp,udp6}` into raw socket entries with inode numbers.
pub fn parse_proc_net_sockets(content: &str, protocol: SocketProtocol) -> Vec<RawSocketEntry> {
    let is_v6 = matches!(protocol, SocketProtocol::Tcp6 | SocketProtocol::Udp6);
    let mut out = Vec::new();

    for line in content.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 {
            continue;
        }
        let Some((local_addr, local_port)) = parse_hex_endpoint(cols[1], is_v6) else {
            continue;
        };
        let Some((remote_addr, remote_port)) = parse_hex_endpoint(cols[2], is_v6) else {
            continue;
        };
        let state = decode_tcp_state(cols[3]).to_string();
        let inode = cols[9].parse::<u64>().unwrap_or(0);

        out.push(RawSocketEntry {
            protocol,
            local_addr,
            local_port,
            remote_addr,
            remote_port,
            state,
            inode,
        });
    }

    out
}

fn parse_hex_endpoint(raw: &str, is_v6: bool) -> Option<(String, u16)> {
    let (addr_hex, port_hex) = raw.split_once(':')?;
    let port = u16::from_str_radix(port_hex, 16).ok()?;
    let addr = if is_v6 {
        if addr_hex.len() != 32 {
            return None;
        }
        let mut octets = [0u8; 16];
        for word_idx in 0..4 {
            let chunk = &addr_hex[word_idx * 8..(word_idx + 1) * 8];
            let word = u32::from_str_radix(chunk, 16).ok()?;
            let bytes = word.to_le_bytes();
            octets[word_idx * 4..word_idx * 4 + 4].copy_from_slice(&bytes);
        }
        Ipv6Addr::from(octets).to_string()
    } else {
        if addr_hex.len() != 8 {
            return None;
        }
        let word = u32::from_str_radix(addr_hex, 16).ok()?;
        Ipv4Addr::from(word.to_le_bytes()).to_string()
    };
    Some((addr, port))
}

fn decode_tcp_state(hex_code: &str) -> &'static str {
    match hex_code {
        "01" => "ESTABLISHED",
        "02" => "SYN_SENT",
        "03" => "SYN_RECV",
        "04" => "FIN_WAIT1",
        "05" => "FIN_WAIT2",
        "06" => "TIME_WAIT",
        "07" => "CLOSE",
        "08" => "CLOSE_WAIT",
        "09" => "LAST_ACK",
        "0A" | "0a" => "LISTEN",
        "0B" | "0b" => "CLOSING",
        _ => "UNKNOWN",
    }
}

/// Parses an XDG autostart `.desktop` file into a [`StartupEntry`].
pub fn parse_desktop_entry(
    content: &str,
    source_path: &str,
    is_system_wide: bool,
) -> Option<StartupEntry> {
    let mut in_desktop_entry = false;
    let mut name: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut hidden = false;
    let mut autostart_enabled = true;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_desktop_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        if let Some((key, val)) = line.split_once('=') {
            let key = key.trim();
            let val = val.trim();
            match key {
                "Name" if name.is_none() => name = Some(val.to_string()),
                "Exec" => exec = Some(val.to_string()),
                "Hidden" => hidden = val.eq_ignore_ascii_case("true"),
                "X-GNOME-Autostart-enabled" => {
                    autostart_enabled = !val.eq_ignore_ascii_case("false");
                }
                _ => {}
            }
        }
    }

    let name = name?;
    let exec = exec?;

    Some(StartupEntry {
        name,
        exec,
        source_path: source_path.to_string(),
        enabled: !hidden && autostart_enabled,
        is_system_wide,
    })
}

/// Parses `/proc/locks` into structured [`ProcLockRecord`] entries.
pub fn parse_proc_locks(content: &str) -> Vec<ProcLockRecord> {
    let mut out = Vec::new();
    for line in content.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 6 {
            continue;
        }
        let lock_type = cols[1].to_string();
        let mode = format!("{} {}", cols[1], cols[3]);
        let Ok(pid) = cols[4].parse::<u32>() else {
            continue;
        };
        let Some(inode) = cols[5]
            .rsplit(':')
            .next()
            .and_then(|s| s.parse::<u64>().ok())
        else {
            continue;
        };
        out.push(ProcLockRecord {
            lock_type,
            mode,
            pid,
            inode,
        });
    }
    out
}

/// Extracts unique file-backed mapping paths from `/proc/<pid>/maps`.
pub fn parse_proc_pid_maps_paths(content: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut paths = Vec::new();
    for line in content.lines() {
        // Format: addr perms offset dev inode [pathname]
        let mut cols = line.splitn(6, char::is_whitespace);
        let _addr = cols.next();
        let _perms = cols.next();
        let _offset = cols.next();
        let _dev = cols.next();
        let _inode = cols.next();
        if let Some(rest) = cols.next() {
            let path = rest.trim();
            if path.starts_with('/') && seen.insert(path.to_string()) {
                paths.push(path.to_string());
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat_aggregate_and_cores() {
        let fixture = "\
cpu  10132 290 3084 46828 166 0 251 0 0 0
cpu0 5000 100 1500 23000 80 0 120 0 0 0
cpu1 5132 190 1584 23828 86 0 131 0 0 0
intr 123456 0 0
ctxt 987654
";
        let (total, cores) = parse_proc_stat(fixture).expect("parse /proc/stat");
        assert_eq!(total.user, 10132);
        assert_eq!(total.nice, 290);
        assert_eq!(total.system, 3084);
        assert_eq!(total.idle, 46828);
        assert_eq!(total.iowait, 166);
        assert_eq!(total.softirq, 251);
        assert_eq!(cores.len(), 2);
        assert_eq!(cores[0].user, 5000);
        assert_eq!(cores[1].idle, 23828);
    }

    #[test]
    fn parses_meminfo_and_zram() {
        let meminfo = "\
MemTotal:       32654336 kB
MemFree:         4000000 kB
MemAvailable:   18000000 kB
Buffers:          500000 kB
Cached:          6000000 kB
SReclaimable:     500000 kB
SwapTotal:       8388608 kB
SwapFree:        6388608 kB
Dirty:              4096 kB
Writeback:           512 kB
Slab:            1200000 kB
AnonHugePages:   2048000 kB
";
        let mem = parse_proc_meminfo(meminfo).expect("parse meminfo");
        assert_eq!(mem.total_bytes, 32_654_336 * 1024);
        assert_eq!(mem.available_bytes, 18_000_000 * 1024);
        assert_eq!(mem.used_bytes, (32_654_336 - 18_000_000) * 1024);
        assert_eq!(mem.cached_bytes, 6_500_000 * 1024);
        assert_eq!(mem.swap_used_bytes, 2_000_000 * 1024);
        assert_eq!(mem.dirty_bytes, 4_096 * 1024);
        assert_eq!(mem.writeback_bytes, 512 * 1024);
        assert_eq!(mem.slab_bytes, 1_200_000 * 1024);
        assert_eq!(mem.anon_huge_pages_bytes, 2_048_000 * 1024);

        let zram_raw = "2663383040 859155819 901120000 0 920000000 1200 45 0\n";
        let zram = parse_zram_mm_stat(zram_raw).expect("parse zram");
        assert_eq!(zram.orig_data_bytes, 2_663_383_040);
        assert!((zram.compression_ratio() - 3.1).abs() < 0.05);
    }

    #[test]
    fn parses_psi_metrics() {
        let cpu_psi = "some avg10=2.34 avg60=1.10 avg300=0.45 total=99201\n";
        assert_eq!(parse_psi_file(cpu_psi), (2.34, 0.0));

        let io_psi = "\
some avg10=1.75 avg60=0.90 avg300=0.30 total=40210
full avg10=0.42 avg60=0.20 avg300=0.10 total=12000
";
        assert_eq!(parse_psi_file(io_psi), (1.75, 0.42));
    }

    #[test]
    fn parses_proc_pid_stat_with_spaces_and_parens_in_comm() {
        let fixture = "3245 (Isolated Web (Co)) R 3200 3200 3200 0 -1 4194304 100 0 0 0 420 115 0 0 20 0 24 0 314200 500000000 12000 18446744073709551615\n";
        let stat = parse_proc_pid_stat(fixture).expect("parse pid stat");
        assert_eq!(stat.pid, 3245);
        assert_eq!(stat.comm, "Isolated Web (Co)");
        assert_eq!(stat.state, ProcessState::Running);
        assert_eq!(stat.ppid, 3200);
        assert_eq!(stat.utime, 420);
        assert_eq!(stat.stime, 115);
        assert_eq!(stat.nice, 0);
        assert_eq!(stat.num_threads, 24);
        assert_eq!(stat.start_time_ticks, 314200);
    }

    #[test]
    fn parses_statm_io_and_smaps_rollup() {
        let (rss, priv_bytes) =
            parse_proc_pid_statm("50000 10000 2500 100 0 4000 0", 4096).expect("statm");
        assert_eq!(rss, 10_000 * 4096);
        assert_eq!(priv_bytes, 7_500 * 4096);

        let io =
            parse_proc_pid_io("rchar: 999\nwchar: 888\nread_bytes: 40960\nwrite_bytes: 8192\n");
        assert_eq!(io.read_bytes, 40960);
        assert_eq!(io.write_bytes, 8192);

        let smaps = "\
555555554000-7ffffffff000 ---p 00000000 00:00 0 [rollup]
Rss:              120000 kB
Pss:               92000 kB
Shared_Clean:      30000 kB
Shared_Dirty:      10000 kB
Private_Clean:     20000 kB
Private_Dirty:     60000 kB
Swap:               4096 kB
";
        let rollup = parse_smaps_rollup(smaps).expect("smaps_rollup");
        assert_eq!(rollup.rss_bytes, 120_000 * 1024);
        assert_eq!(rollup.pss_bytes, 92_000 * 1024);
        assert_eq!(rollup.private_bytes, 80_000 * 1024);
        assert_eq!(rollup.shared_bytes, 40_000 * 1024);
        assert_eq!(rollup.swap_bytes, 4096 * 1024);
    }

    #[test]
    fn classifies_cgroup_v2_origins() {
        let (_, flatpak) = parse_cgroup_v2_origin(
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-flatpak-org.mozilla.firefox-3200.scope\n",
        );
        assert_eq!(
            flatpak,
            ProcessOrigin::Flatpak {
                app_id: "org.mozilla.firefox".into()
            }
        );

        let (_, snap) = parse_cgroup_v2_origin(
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/snap.code.code-8812.scope\n",
        );
        assert_eq!(
            snap,
            ProcessOrigin::Snap {
                snap_name: "code".into()
            }
        );

        let (_, desktop) = parse_cgroup_v2_origin(
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-gnome-dev.zed.Zed-2100.scope\n",
        );
        assert_eq!(
            desktop,
            ProcessOrigin::DesktopApp {
                app_id: "dev.zed.Zed".into()
            }
        );

        let (_, docker) =
            parse_cgroup_v2_origin("0::/system.slice/docker-9a4f2c8b1e2d3f4a5b6c7d8e.scope\n");
        assert_eq!(
            docker,
            ProcessOrigin::Container {
                runtime: "docker".into(),
                id: "9a4f2c8b1e2d".into()
            }
        );

        let (_, podman) = parse_cgroup_v2_origin(
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/libpod-abcdef1234567890.scope\n",
        );
        assert_eq!(
            podman,
            ProcessOrigin::Container {
                runtime: "podman".into(),
                id: "abcdef123456".into()
            }
        );

        let (_, machine) =
            parse_cgroup_v2_origin("0::/machine.slice/machine-qemu\\x2d1\\x2dfedora.scope\n");
        assert_eq!(
            machine,
            ProcessOrigin::Container {
                runtime: "systemd-machined".into(),
                id: "qemu-1-fedora".into()
            }
        );

        let (_, user_svc) = parse_cgroup_v2_origin(
            "0::/user.slice/user-1000.slice/user@1000.service/session.slice/pipewire.service\n",
        );
        assert_eq!(
            user_svc,
            ProcessOrigin::UserService {
                unit: "pipewire.service".into()
            }
        );

        let (_, sys_daemon) = parse_cgroup_v2_origin("0::/system.slice/NetworkManager.service\n");
        assert_eq!(sys_daemon, ProcessOrigin::SystemDaemon);

        let (_, cli) = parse_cgroup_v2_origin("0::/user.slice/user-1000.slice/session-2.scope\n");
        assert_eq!(cli, ProcessOrigin::CliProcess);
    }

    #[test]
    fn parses_diskstats_netdev_and_sockets() {
        let diskstats = "\
 259       0 nvme0n1 1000 10 2048 50 500 5 4096 80 0 120 130
 259       1 nvme0n1p1 100 0 200 5 50 0 400 8 0 12 13
   7       0 loop0 10 0 20 1 0 0 0 0 0 1 1
   8       0 sda 200 0 1000 10 100 0 2000 20 0 30 30
";
        let disks = parse_proc_diskstats(diskstats);
        assert_eq!(disks.len(), 2);
        assert_eq!(disks[0].0, "nvme0n1");
        assert_eq!(disks[0].1.read_bytes, 2048 * 512);
        assert_eq!(disks[0].1.write_bytes, 4096 * 512);
        assert_eq!(disks[0].1.io_ms, 120);
        assert_eq!(disks[1].0, "sda");

        let netdev = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 123456    100    0    0    0     0          0         0   123456    100    0    0    0     0       0          0
 wlan0: 9876543  5000    3    7    0     0          0         0  1234567   2000    1    2    0     0       0          0
";
        let nets = parse_proc_net_dev(netdev);
        assert_eq!(nets.len(), 2);
        assert_eq!(nets[1].0, "wlan0");
        assert_eq!(nets[1].1.rx_bytes, 9_876_543);
        assert_eq!(nets[1].1.tx_bytes, 1_234_567);
        assert_eq!(nets[1].1.rx_packets, 5_000);
        assert_eq!(nets[1].1.tx_packets, 2_000);
        assert_eq!(nets[1].1.rx_errors, 3);
        assert_eq!(nets[1].1.rx_drops, 7);
        assert_eq!(nets[1].1.tx_errors, 1);
        assert_eq!(nets[1].1.tx_drops, 2);

        let tcp = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1538 00000000:0000 0A 00000000:00000000 00:00000000 00000000   999        0 55123 1 0000000000000000 100 0 0 10 0
";
        let sockets = parse_proc_net_sockets(tcp, SocketProtocol::Tcp);
        assert_eq!(sockets.len(), 1);
        assert_eq!(sockets[0].local_addr, "127.0.0.1");
        assert_eq!(sockets[0].local_port, 5432);
        assert_eq!(sockets[0].state, "LISTEN");
        assert_eq!(sockets[0].inode, 55123);
    }

    #[test]
    fn parses_desktop_entry_locks_and_maps() {
        let desktop = "\
[Desktop Entry]
Type=Application
Name=Coolview
Exec=/usr/bin/coolview --background
X-GNOME-Autostart-enabled=true
";
        let entry = parse_desktop_entry(
            desktop,
            "/home/alex/.config/autostart/coolview.desktop",
            false,
        )
        .expect("desktop entry");
        assert_eq!(entry.name, "Coolview");
        assert_eq!(entry.exec, "/usr/bin/coolview --background");
        assert!(entry.enabled);
        assert!(!entry.is_system_wide);

        let locks = parse_proc_locks("1: POSIX  ADVISORY  WRITE 4100 08:02:1234567 0 EOF\n");
        assert_eq!(locks.len(), 1);
        assert_eq!(locks[0].pid, 4100);
        assert_eq!(locks[0].inode, 1234567);
        assert_eq!(locks[0].mode, "POSIX WRITE");

        let maps = "\
555555554000-555555558000 r-xp 00000000 08:02 1234 /usr/bin/coolview
7f1234000000-7f1234020000 r--p 00000000 08:02 5678 /usr/lib/libc.so.6
7f1234020000-7f1234030000 rw-p 00020000 08:02 5678 /usr/lib/libc.so.6
7ffd00000000-7ffd00021000 rw-p 00000000 00:00 0 [stack]
";
        let paths = parse_proc_pid_maps_paths(maps);
        assert_eq!(paths, vec!["/usr/bin/coolview", "/usr/lib/libc.so.6"]);
    }

    #[test]
    fn parses_proc_stat_kernel_counters() {
        let fixture = "\
cpu  10132 290 3084 46828 166 0 251 0 0 0
intr 12345678 0 0 42 19
ctxt 987654321
btime 1700000000
processes 45000
procs_running 4
procs_blocked 1
";
        let kc = parse_proc_stat_kernel_counters(fixture);
        assert_eq!(kc.ctxt, 987_654_321);
        assert_eq!(kc.intr, 12_345_678);
        assert_eq!(kc.procs_running, 4);
        assert_eq!(kc.procs_blocked, 1);
    }

    #[test]
    fn parses_proc_net_route_gateway_ipv4() {
        let route = "\
Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
wlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0
wlan0\t0001A8C0\t00000000\t0001\t0\t0\t600\t00FFFFFF\t0\t0\t0
";
        assert_eq!(
            parse_proc_net_route_gateway(route).as_deref(),
            Some("192.168.1.1")
        );
        assert_eq!(parse_proc_net_route_gateway("Iface\tDestination\n"), None);
    }

    #[test]
    fn parses_resolv_conf_dns_servers() {
        let resolv = "\
# Generated by NetworkManager
search home.arpa
nameserver 1.1.1.1
nameserver 8.8.8.8
nameserver 1.1.1.1
nameserver 9.9.9.9
nameserver 2606:4700:4700::1111
";
        assert_eq!(
            parse_resolv_conf_dns(resolv),
            vec!["1.1.1.1", "8.8.8.8", "9.9.9.9"]
        );
    }

    #[test]
    fn parses_proc_net_wireless_signal_dbm() {
        let wireless = "\
Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE
 face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22
 wlan0: 0000   58.  -52.  -256        0      0      0      0      0        0
 wlp3s0: 0000   44.  196.  -256       0      0      0      0      0        0
";
        let map = parse_proc_net_wireless(wireless);
        assert_eq!(map.get("wlan0").copied(), Some(-52));
        assert_eq!(map.get("wlp3s0").copied(), Some(-60));
    }

    #[test]
    fn parses_thp_enabled_mode() {
        assert_eq!(
            parse_thp_enabled("always [madvise] never").as_deref(),
            Some("madvise")
        );
        assert_eq!(
            parse_thp_enabled("[always] madvise never").as_deref(),
            Some("always")
        );
        assert_eq!(
            parse_thp_enabled("always madvise [never]").as_deref(),
            Some("never")
        );
        assert_eq!(parse_thp_enabled(""), None);
    }
}
