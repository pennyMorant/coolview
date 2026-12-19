use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServiceScope {
    System,
    User,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemdUnit {
    pub name: String,
    pub description: String,
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub scope: ServiceScope,
    pub memory_bytes: Option<u64>,
    pub main_pid: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartupEntry {
    pub name: String,
    pub exec: String,
    pub source_path: String,
    pub enabled: bool,
    pub is_system_wide: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BootUnitTiming {
    pub unit: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BootTimingReport {
    pub available: bool,
    pub firmware_ms: Option<u64>,
    pub loader_ms: Option<u64>,
    pub kernel_ms: Option<u64>,
    pub initrd_ms: Option<u64>,
    pub userspace_ms: Option<u64>,
    pub total_ms: Option<u64>,
    pub top_units: Vec<BootUnitTiming>,
    pub note: Option<String>,
}
