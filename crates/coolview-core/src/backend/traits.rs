use std::path::Path;

use crate::{
    error::{CoreError, CoreResult},
    model::{
        BootTimingReport, FileLockMatch, HostStaticInfo, IoPriorityClass, NetworkSocketEntry,
        ProcessIdentity, ProcessMemoryDetail, ProcessSignal, ServiceScope, StartupEntry,
        SystemSnapshot, SystemdUnit,
    },
};

/// Dynamic sampling mask controlled by SamplingScheduler based on active UI view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleMask {
    pub processes: bool,
    pub sensors: bool,
    pub gpu: bool,
    pub disks_and_net: bool,
}

impl Default for SampleMask {
    fn default() -> Self {
        Self {
            processes: true,
            sensors: true,
            gpu: true,
            disks_and_net: true,
        }
    }
}

/// Read-only system telemetry port implemented by LinuxBackend, MacosBackend, and MockBackend.
pub trait SystemBackend: Send + Sync {
    fn static_info(&self) -> CoreResult<HostStaticInfo>;

    fn sample(&mut self, mask: SampleMask) -> CoreResult<SystemSnapshot>;

    /// On-demand deep inspection for a single selected process (e.g. /proc/<pid>/smaps_rollup).
    fn inspect_process_detail(&self, id: ProcessIdentity) -> CoreResult<ProcessMemoryDetail>;

    fn list_sockets(&self) -> CoreResult<Vec<NetworkSocketEntry>> {
        Ok(Vec::new())
    }

    fn list_services(&self) -> CoreResult<Vec<SystemdUnit>> {
        Ok(Vec::new())
    }

    fn list_startup_entries(&self) -> CoreResult<Vec<StartupEntry>> {
        Ok(Vec::new())
    }

    fn find_file_locks(&self, _target: &Path) -> CoreResult<Vec<FileLockMatch>> {
        Ok(Vec::new())
    }

    fn boot_timing(&self) -> CoreResult<BootTimingReport> {
        Ok(BootTimingReport {
            available: false,
            ..Default::default()
        })
    }
}

/// Privileged / mutating process controls kept separate from read-only telemetry.
pub trait ProcessController: Send + Sync {
    fn send_signal(&self, id: ProcessIdentity, signal: ProcessSignal) -> CoreResult<()>;

    fn set_nice(&self, id: ProcessIdentity, nice: i32) -> CoreResult<()>;

    fn set_cpu_affinity(&self, _id: ProcessIdentity, _cores: &[usize]) -> CoreResult<()> {
        Err(CoreError::Unsupported(
            "CPU affinity is only supported on Linux".into(),
        ))
    }

    fn set_ionice(
        &self,
        _id: ProcessIdentity,
        _class: IoPriorityClass,
        _level: u8,
    ) -> CoreResult<()> {
        Err(CoreError::Unsupported(
            "I/O priority is only supported on Linux".into(),
        ))
    }
}

/// Service control port (e.g., systemd D-Bus on Linux).
pub trait ServiceController: Send + Sync {
    fn start(&self, unit: &str, scope: ServiceScope) -> CoreResult<()>;
    fn stop(&self, unit: &str, scope: ServiceScope) -> CoreResult<()>;
    fn restart(&self, unit: &str, scope: ServiceScope) -> CoreResult<()>;
    fn disable_unit(&self, _unit: &str, _scope: ServiceScope) -> CoreResult<()> {
        Err(CoreError::Unsupported(
            "Disabling systemd units is only supported on Linux".into(),
        ))
    }
    fn read_service_logs(
        &self,
        unit: &str,
        scope: ServiceScope,
        lines: usize,
    ) -> CoreResult<String>;
    fn set_startup_enabled(&self, entry: &StartupEntry, enabled: bool) -> CoreResult<()>;
}
