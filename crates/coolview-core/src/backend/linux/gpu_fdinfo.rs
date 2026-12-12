#[cfg(unix)]
use std::collections::{HashMap, HashSet};
#[cfg(unix)]
use std::fs::{self, File};
#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::time::Instant;

#[cfg(unix)]
use crate::model::ProcessIdentity;

/// Parsed Linux DRM fdinfo metrics from a single `/proc/<pid>/fdinfo/<fd>` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrmFdinfoSample {
    pub driver: String,
    pub client_id: u64,
    pub engine_ns: u64,
    pub vram_bytes: u64,
}

/// Parses Linux kernel DRM fdinfo text (e.g. `amdgpu`, `i915`, `xe`, `nouveau`).
///
/// Returns `None` if the fdinfo content does not belong to a DRM file descriptor
/// (no `drm-driver:` field).
pub fn parse_drm_fdinfo(content: &str) -> Option<DrmFdinfoSample> {
    let mut driver: Option<String> = None;
    let mut client_id: u64 = 0;
    let mut engine_ns: u64 = 0;
    let mut resident_vram: Option<u64> = None;
    let mut memory_vram: Option<u64> = None;
    let mut memory_local: Option<u64> = None;

    for line in content.lines() {
        let Some((raw_key, raw_val)) = line.split_once(':') else {
            continue;
        };
        let key = raw_key.trim();
        let val = raw_val.trim();
        if val.is_empty() {
            continue;
        }

        match key {
            "drm-driver" => {
                driver = Some(val.to_string());
            }
            "drm-client-id" => {
                if let Ok(id) = val.parse::<u64>() {
                    client_id = id;
                }
            }
            "drm-engine-gfx" | "drm-engine-render" | "drm-engine-compute" => {
                if let Some(ns) = parse_duration_ns(val) {
                    engine_ns = engine_ns.saturating_add(ns);
                }
            }
            "drm-resident-vram" => {
                if let Some(bytes) = parse_memory_bytes(val) {
                    let entry = resident_vram.get_or_insert(0);
                    *entry = entry.saturating_add(bytes);
                }
            }
            "drm-memory-vram" => {
                if let Some(bytes) = parse_memory_bytes(val) {
                    let entry = memory_vram.get_or_insert(0);
                    *entry = entry.saturating_add(bytes);
                }
            }
            "drm-memory-local" => {
                if let Some(bytes) = parse_memory_bytes(val) {
                    let entry = memory_local.get_or_insert(0);
                    *entry = entry.saturating_add(bytes);
                }
            }
            _ => {
                // Handle numbered region variants such as `drm-resident-vram0` (xe) or
                // `drm-memory-local0` (i915 discrete GPUs).
                if let Some(suffix) = key.strip_prefix("drm-resident-vram")
                    && suffix.bytes().all(|b| b.is_ascii_digit())
                    && let Some(bytes) = parse_memory_bytes(val)
                {
                    let entry = resident_vram.get_or_insert(0);
                    *entry = entry.saturating_add(bytes);
                } else if let Some(suffix) = key.strip_prefix("drm-memory-local")
                    && suffix.bytes().all(|b| b.is_ascii_digit())
                    && let Some(bytes) = parse_memory_bytes(val)
                {
                    let entry = memory_local.get_or_insert(0);
                    *entry = entry.saturating_add(bytes);
                }
            }
        }
    }

    let driver = driver?;
    let vram_bytes = resident_vram.or(memory_vram).or(memory_local).unwrap_or(0);

    Some(DrmFdinfoSample {
        driver,
        client_id,
        engine_ns,
        vram_bytes,
    })
}

fn parse_duration_ns(raw: &str) -> Option<u64> {
    let (num_str, unit) = split_number_and_unit(raw)?;
    let value = num_str.parse::<u64>().ok()?;
    match unit {
        "ns" => Some(value),
        "us" | "µs" => Some(value.saturating_mul(1_000)),
        "ms" => Some(value.saturating_mul(1_000_000)),
        "s" => Some(value.saturating_mul(1_000_000_000)),
        _ => None,
    }
}

fn parse_memory_bytes(raw: &str) -> Option<u64> {
    let (num_str, unit) = split_number_and_unit(raw)?;
    let value = num_str.parse::<u64>().ok()?;
    match unit {
        "B" | "" => Some(value),
        "KiB" | "KB" | "kB" => Some(value.saturating_mul(1024)),
        "MiB" | "MB" => Some(value.saturating_mul(1024 * 1024)),
        "GiB" | "GB" => Some(value.saturating_mul(1024 * 1024 * 1024)),
        _ => None,
    }
}

fn split_number_and_unit(raw: &str) -> Option<(&str, &str)> {
    let mut parts = raw.split_whitespace();
    let first = parts.next()?;
    if let Some(unit) = parts.next() {
        return Some((first, unit));
    }
    let split_idx = first
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(first.len());
    if split_idx == 0 {
        return None;
    }
    Some((&first[..split_idx], &first[split_idx..]))
}

#[cfg(unix)]
const DRM_FD_RESCAN_ACTIVE_TICKS: u64 = 3;
#[cfg(unix)]
const DRM_FD_RESCAN_IDLE_TICKS: u64 = 6;

#[cfg(unix)]
#[derive(Debug, Default)]
struct CachedProcDrmFds {
    drm_fd_names: Vec<String>,
    last_scan_tick: u64,
}

/// Tracks per-process DRM engine busy time deltas across sampling ticks on Linux.
///
/// Caches each process's `/dev/dri/*` file descriptor numbers via `readlink(/proc/<pid>/fd/*)`
/// so steady-state ticks only open ~10-30 `/proc/<pid>/fdinfo/<fd>` files system-wide instead
/// of scanning tens of thousands of non-DRM file descriptors every second.
#[cfg(unix)]
#[derive(Debug, Default)]
pub struct DrmFdinfoTracker {
    prev_engine_ns: HashMap<(ProcessIdentity, u64), u64>,
    prev_sample_time: Option<Instant>,
    cached_drm_fds: HashMap<ProcessIdentity, CachedProcDrmFds>,
    tick_counter: u64,
    scratch: String,
}

#[cfg(unix)]
impl DrmFdinfoTracker {
    pub fn new() -> Self {
        Self {
            prev_engine_ns: HashMap::new(),
            prev_sample_time: None,
            cached_drm_fds: HashMap::new(),
            tick_counter: 0,
            scratch: String::with_capacity(2048),
        }
    }

    /// Scans cached DRM FDs in `/proc/<pid>/fdinfo/<fd>` for user-space processes,
    /// deduplicating DRM clients by `drm-client-id`, and returns `(gpu_pct, vram_bytes)`.
    ///
    /// Each input tuple is `(ProcessIdentity, mem_rss_bytes)`. Kernel threads
    /// (`mem_rss_bytes == 0`) are skipped immediately.
    pub fn sample_process_gpu(
        &mut self,
        procs: &[(ProcessIdentity, u64)],
    ) -> HashMap<ProcessIdentity, (f32, u64)> {
        let now = Instant::now();
        let elapsed_ns = self
            .prev_sample_time
            .map(|prev| now.saturating_duration_since(prev).as_nanos() as u64)
            .unwrap_or(0);
        self.prev_sample_time = Some(now);
        self.tick_counter = self.tick_counter.wrapping_add(1);
        let tick = self.tick_counter;

        let mut alive: HashSet<ProcessIdentity> = HashSet::with_capacity(procs.len());
        let mut next_engine_ns: HashMap<(ProcessIdentity, u64), u64> = HashMap::new();
        let mut results: HashMap<ProcessIdentity, (f32, u64)> = HashMap::new();

        for &(id, mem_rss_bytes) in procs {
            // Kernel threads have 0 RSS and never hold DRM render nodes.
            if mem_rss_bytes == 0 {
                continue;
            }
            alive.insert(id);

            let needs_scan = match self.cached_drm_fds.get(&id) {
                None => true,
                Some(cached) => {
                    let rescan_interval = if cached.drm_fd_names.is_empty() {
                        DRM_FD_RESCAN_IDLE_TICKS
                    } else {
                        DRM_FD_RESCAN_ACTIVE_TICKS
                    };
                    tick.saturating_sub(cached.last_scan_tick) >= rescan_interval
                }
            };

            if needs_scan {
                let drm_fd_names = discover_process_drm_fds(id.pid);
                self.cached_drm_fds.insert(
                    id,
                    CachedProcDrmFds {
                        drm_fd_names,
                        last_scan_tick: tick,
                    },
                );
            }

            let Some(cached) = self.cached_drm_fds.get(&id) else {
                continue;
            };
            if cached.drm_fd_names.is_empty() {
                continue;
            }

            let mut clients: HashMap<u64, DrmFdinfoSample> = HashMap::new();
            for fd_name in &cached.drm_fd_names {
                self.scratch.clear();
                let fdinfo_path = format!("/proc/{}/fdinfo/{fd_name}", id.pid);
                let Ok(mut file) = File::open(&fdinfo_path) else {
                    continue;
                };
                if file.read_to_string(&mut self.scratch).is_err() {
                    continue;
                }
                if let Some(sample) = parse_drm_fdinfo(&self.scratch) {
                    // Multiple fds can reference the same DRM client; deduplicate by client_id.
                    clients.entry(sample.client_id).or_insert(sample);
                }
            }

            if clients.is_empty() {
                continue;
            }

            let mut proc_delta_ns = 0_u64;
            let mut proc_vram_bytes = 0_u64;

            for (client_id, sample) in clients {
                proc_vram_bytes = proc_vram_bytes.saturating_add(sample.vram_bytes);
                let key = (id, client_id);
                if let Some(&prev_ns) = self.prev_engine_ns.get(&key) {
                    proc_delta_ns =
                        proc_delta_ns.saturating_add(sample.engine_ns.saturating_sub(prev_ns));
                }
                next_engine_ns.insert(key, sample.engine_ns);
            }

            let gpu_pct = if elapsed_ns > 0 && proc_delta_ns > 0 {
                ((proc_delta_ns as f64 / elapsed_ns as f64) * 100.0).clamp(0.0, 100.0) as f32
            } else {
                0.0
            };

            if gpu_pct > 0.0 || proc_vram_bytes > 0 {
                results.insert(id, (gpu_pct, proc_vram_bytes));
            }
        }

        self.cached_drm_fds.retain(|id, _| alive.contains(id));
        self.prev_engine_ns = next_engine_ns;
        results
    }
}

#[cfg(unix)]
fn discover_process_drm_fds(pid: u32) -> Vec<String> {
    let Ok(fd_dir) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    let mut drm_fds = Vec::new();
    for entry in fd_dir.flatten() {
        if let Ok(target) = fs::read_link(entry.path())
            && target.to_str().is_some_and(|s| s.starts_with("/dev/dri/"))
            && let Some(fd_name) = entry.file_name().to_str()
        {
            drm_fds.push(fd_name.to_string());
        }
    }
    drm_fds
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_amdgpu_fdinfo_prefers_resident_vram_and_sums_engines() {
        let fixture = "\
pos:\t0
flags:\t02100002
mnt_id:\t24
ino:\t10452
drm-driver:\tamdgpu
drm-client-id:\t42
drm-pdev:\t0000:03:00.0
pasid:\t32769
drm-memory-vram:\t524288 KiB
drm-memory-gtt:\t131072 KiB
drm-memory-cpu:\t65536 KiB
drm-resident-vram:\t262144 KiB
drm-resident-gtt:\t65536 KiB
drm-engine-gfx:\t125000000 ns
drm-engine-compute:\t25000 us
drm-engine-dma:\t999999 ns
";

        let sample = parse_drm_fdinfo(fixture).expect("should parse amdgpu fdinfo");
        assert_eq!(sample.driver, "amdgpu");
        assert_eq!(sample.client_id, 42);
        // 125_000_000 ns + 25_000 * 1_000 ns = 150_000_000 ns
        assert_eq!(sample.engine_ns, 150_000_000);
        // Prefers drm-resident-vram (262144 KiB) over drm-memory-vram (524288 KiB)
        assert_eq!(sample.vram_bytes, 262_144 * 1024);
    }

    #[test]
    fn parses_i915_fdinfo_with_render_engine_and_local_memory() {
        let fixture = "\
pos:\t0
flags:\t02100002
mnt_id:\t23
ino:\t8821
drm-driver:\ti915
drm-client-id:\t17
drm-pdev:\t0000:00:02.0
drm-engine-render:\t420 ms
drm-memory-local:\t128 MiB
drm-memory-system:\t64 MiB
";

        let sample = parse_drm_fdinfo(fixture).expect("should parse i915 fdinfo");
        assert_eq!(sample.driver, "i915");
        assert_eq!(sample.client_id, 17);
        assert_eq!(sample.engine_ns, 420_000_000);
        assert_eq!(sample.vram_bytes, 128 * 1024 * 1024);
    }

    #[test]
    fn parses_xe_fdinfo_with_numbered_vram_and_gigabytes() {
        let fixture = "\
pos:\t0
flags:\t02000002
drm-driver:\txe
drm-client-id:\t99
drm-pdev:\t0000:03:00.0
drm-resident-vram0:\t2 GiB
drm-engine-render:\t500000 ns
drm-engine-compute:\t500 us
";

        let sample = parse_drm_fdinfo(fixture).expect("should parse xe fdinfo");
        assert_eq!(sample.driver, "xe");
        assert_eq!(sample.client_id, 99);
        assert_eq!(sample.engine_ns, 1_000_000);
        assert_eq!(sample.vram_bytes, 2 * 1024 * 1024 * 1024);
    }

    #[test]
    fn falls_back_to_memory_vram_and_handles_bytes_unit() {
        let fixture = "\
drm-driver:\tnouveau
drm-client-id:\t7
drm-memory-vram:\t4096 B
drm-engine-gfx:\t100 ns
";

        let sample = parse_drm_fdinfo(fixture).expect("should parse nouveau fdinfo");
        assert_eq!(sample.driver, "nouveau");
        assert_eq!(sample.client_id, 7);
        assert_eq!(sample.engine_ns, 100);
        assert_eq!(sample.vram_bytes, 4096);
    }

    #[test]
    fn returns_none_for_non_drm_fdinfo() {
        let regular_file_fdinfo = "\
pos:\t1024
flags:\t0100000
mnt_id:\t32
ino:\t54321
";
        assert_eq!(parse_drm_fdinfo(regular_file_fdinfo), None);
    }
}
