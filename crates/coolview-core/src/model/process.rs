use serde::{Deserialize, Serialize};

/// Composite identity preventing PID reuse misidentification and accidental kills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub start_time_ticks: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProcessState {
    Running,
    Sleeping,
    DiskSleep,
    Stopped,
    Zombie,
    Idle,
    Unknown,
}

/// Semantic origin derived from Linux cgroup v2 path / container runtime markers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProcessOrigin {
    DesktopApp { app_id: String },
    Flatpak { app_id: String },
    Snap { snap_name: String },
    Container { runtime: String, id: String },
    UserService { unit: String },
    SystemDaemon,
    CliProcess,
}

impl ProcessOrigin {
    pub fn is_sandbox_or_container(&self) -> bool {
        matches!(
            self,
            Self::Flatpak { .. } | Self::Snap { .. } | Self::Container { .. }
        )
    }

    pub fn is_desktop_app(&self) -> bool {
        matches!(
            self,
            Self::DesktopApp { .. } | Self::Flatpak { .. } | Self::Snap { .. }
        )
    }

    pub fn badge_label(&self) -> &'static str {
        match self {
            Self::DesktopApp { .. } => "Native App",
            Self::Flatpak { .. } => "Flatpak",
            Self::Snap { .. } => "Snap",
            Self::Container { .. } => "Container",
            Self::UserService { .. } => "systemd --user",
            Self::SystemDaemon => "System Daemon",
            Self::CliProcess => "CLI / Process",
        }
    }

    pub fn group_key(&self, fallback_name: &str) -> String {
        match self {
            Self::DesktopApp { app_id } => format!("app:{app_id}"),
            Self::Flatpak { app_id } => format!("flatpak:{app_id}"),
            Self::Snap { snap_name } => format!("snap:{snap_name}"),
            Self::Container { runtime, id } => format!("container:{runtime}:{id}"),
            Self::UserService { unit } => format!("service:{unit}"),
            Self::SystemDaemon | Self::CliProcess => format!("proc:{fallback_name}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessEntry {
    pub id: ProcessIdentity,
    pub ppid: u32,
    pub uid: u32,
    pub user: String,
    pub name: String,
    pub display_name: String,
    pub exe: Option<String>,
    pub cmdline: String,
    pub cgroup_path: Option<String>,
    pub origin: ProcessOrigin,
    pub state: ProcessState,
    pub cpu_pct: f32,
    /// Private memory approximation (RSS - Shared) from lightweight /proc/<pid>/statm.
    pub mem_private_bytes: u64,
    /// Resident Set Size from /proc/<pid>/statm.
    pub mem_rss_bytes: u64,
    pub disk_read_bps: u64,
    pub disk_write_bps: u64,
    pub gpu_pct: f32,
    pub gpu_mem_bytes: u64,
    pub threads: u32,
    pub nice: i32,
}

/// Lightweight process summary stored inside each HistoryPoint for Time-Machine scrubbing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessDigest {
    pub id: ProcessIdentity,
    pub name: String,
    pub origin_badge: String,
    pub cpu_pct: f32,
    pub mem_private_bytes: u64,
    pub disk_total_bps: u64,
    pub gpu_pct: f32,
}

/// Detailed on-demand memory & descriptor info for the Floating Inspector Card (from smaps_rollup).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessMemoryDetail {
    pub id: ProcessIdentity,
    pub rss_bytes: u64,
    pub pss_bytes: u64,
    pub private_bytes: u64,
    pub shared_bytes: u64,
    pub swap_bytes: u64,
    pub open_fds: usize,
    pub open_files_preview: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub environ: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProcessSignal {
    Term,
    Kill,
    Stop,
    Cont,
    Hup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IoPriorityClass {
    RealTime,
    BestEffort,
    Idle,
}
