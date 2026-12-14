use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_uint, c_ulonglong, c_void};
use std::fmt;
use std::ptr;

use crate::model::GpuSnapshot;

type NvmlReturn = c_uint;
type NvmlDevice = *mut c_void;

const NVML_SUCCESS: NvmlReturn = 0;
const NVML_ERROR_INSUFFICIENT_SIZE: NvmlReturn = 7;
const NVML_TEMPERATURE_GPU: c_uint = 0;
const NVML_VALUE_NOT_AVAILABLE_U64: u64 = u64::MAX;

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
struct NvmlUtilization {
    gpu: c_uint,
    memory: c_uint,
}

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
struct NvmlMemory {
    total: c_ulonglong,
    free: c_ulonglong,
    used: c_ulonglong,
}

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
struct NvmlProcessInfo {
    pid: c_uint,
    used_gpu_memory: c_ulonglong,
    gpu_instance_id: c_uint,
    compute_instance_id: c_uint,
}

type FnNvmlInitV2 = unsafe extern "C" fn() -> NvmlReturn;
type FnNvmlShutdown = unsafe extern "C" fn() -> NvmlReturn;
type FnNvmlDeviceGetCountV2 = unsafe extern "C" fn(*mut c_uint) -> NvmlReturn;
type FnNvmlDeviceGetHandleByIndexV2 = unsafe extern "C" fn(c_uint, *mut NvmlDevice) -> NvmlReturn;
type FnNvmlDeviceGetName = unsafe extern "C" fn(NvmlDevice, *mut c_char, c_uint) -> NvmlReturn;
type FnNvmlDeviceGetUtilizationRates =
    unsafe extern "C" fn(NvmlDevice, *mut NvmlUtilization) -> NvmlReturn;
type FnNvmlDeviceGetMemoryInfo = unsafe extern "C" fn(NvmlDevice, *mut NvmlMemory) -> NvmlReturn;
type FnNvmlDeviceGetTemperature =
    unsafe extern "C" fn(NvmlDevice, c_uint, *mut c_uint) -> NvmlReturn;
type FnNvmlDeviceGetPowerUsage = unsafe extern "C" fn(NvmlDevice, *mut c_uint) -> NvmlReturn;
type FnNvmlDeviceGetRunningProcessesV3 =
    unsafe extern "C" fn(NvmlDevice, *mut c_uint, *mut NvmlProcessInfo) -> NvmlReturn;

/// Dynamic runtime NVML loader using `dlopen("libnvidia-ml.so.1")` with zero link-time dependency.
pub struct NvmlProbe {
    handle: *mut c_void,
    shutdown: FnNvmlShutdown,
    device_get_count: FnNvmlDeviceGetCountV2,
    device_get_handle_by_index: FnNvmlDeviceGetHandleByIndexV2,
    device_get_name: Option<FnNvmlDeviceGetName>,
    device_get_utilization_rates: Option<FnNvmlDeviceGetUtilizationRates>,
    device_get_memory_info: Option<FnNvmlDeviceGetMemoryInfo>,
    device_get_temperature: Option<FnNvmlDeviceGetTemperature>,
    device_get_power_usage: Option<FnNvmlDeviceGetPowerUsage>,
    device_get_graphics_processes: Option<FnNvmlDeviceGetRunningProcessesV3>,
    device_get_compute_processes: Option<FnNvmlDeviceGetRunningProcessesV3>,
}

// SAFETY: NVML is thread-safe after initialization, and the `dlopen` handle plus resolved
// function pointers remain immutable until `Drop`.
unsafe impl Send for NvmlProbe {}
unsafe impl Sync for NvmlProbe {}

impl fmt::Debug for NvmlProbe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NvmlProbe")
            .field("loaded", &(!self.handle.is_null()))
            .field(
                "has_graphics_procs",
                &self.device_get_graphics_processes.is_some(),
            )
            .field(
                "has_compute_procs",
                &self.device_get_compute_processes.is_some(),
            )
            .finish()
    }
}

impl NvmlProbe {
    /// Attempts to dynamically load `libnvidia-ml.so.1` and initialize NVML.
    ///
    /// Returns `None` gracefully when the NVIDIA driver / NVML library is not installed.
    pub fn try_load() -> Option<Self> {
        let handle = unsafe { libc::dlopen(c"libnvidia-ml.so.1".as_ptr(), libc::RTLD_LAZY) };
        if handle.is_null() {
            return None;
        }

        let load_probe = || -> Option<Self> {
            let init: FnNvmlInitV2 = unsafe { load_symbol(handle, c"nvmlInit_v2") }?;
            let shutdown: FnNvmlShutdown = unsafe { load_symbol(handle, c"nvmlShutdown") }?;
            let device_get_count: FnNvmlDeviceGetCountV2 =
                unsafe { load_symbol(handle, c"nvmlDeviceGetCount_v2") }?;
            let device_get_handle_by_index: FnNvmlDeviceGetHandleByIndexV2 =
                unsafe { load_symbol(handle, c"nvmlDeviceGetHandleByIndex_v2") }?;

            let device_get_name = unsafe { load_symbol(handle, c"nvmlDeviceGetName") };
            let device_get_utilization_rates =
                unsafe { load_symbol(handle, c"nvmlDeviceGetUtilizationRates") };
            let device_get_memory_info = unsafe { load_symbol(handle, c"nvmlDeviceGetMemoryInfo") };
            let device_get_temperature =
                unsafe { load_symbol(handle, c"nvmlDeviceGetTemperature") };
            let device_get_power_usage = unsafe { load_symbol(handle, c"nvmlDeviceGetPowerUsage") };
            let device_get_graphics_processes =
                unsafe { load_symbol(handle, c"nvmlDeviceGetGraphicsRunningProcesses_v3") };
            let device_get_compute_processes =
                unsafe { load_symbol(handle, c"nvmlDeviceGetComputeRunningProcesses_v3") };

            let rc = unsafe { init() };
            if rc != NVML_SUCCESS {
                return None;
            }

            Some(Self {
                handle,
                shutdown,
                device_get_count,
                device_get_handle_by_index,
                device_get_name,
                device_get_utilization_rates,
                device_get_memory_info,
                device_get_temperature,
                device_get_power_usage,
                device_get_graphics_processes,
                device_get_compute_processes,
            })
        };

        let probe = load_probe();
        if probe.is_none() {
            unsafe {
                libc::dlclose(handle);
            }
        }
        probe
    }

    /// Samples all NVIDIA GPUs and per-PID VRAM usage (in bytes).
    pub fn sample(&self) -> (Vec<GpuSnapshot>, HashMap<u32, u64>) {
        let mut count: c_uint = 0;
        let rc = unsafe { (self.device_get_count)(&mut count) };
        if rc != NVML_SUCCESS || count == 0 {
            return (Vec::new(), HashMap::new());
        }

        let mut gpus = Vec::with_capacity(count as usize);
        let mut total_pid_vram: HashMap<u32, u64> = HashMap::new();

        for idx in 0..count {
            let mut dev: NvmlDevice = ptr::null_mut();
            if unsafe { (self.device_get_handle_by_index)(idx, &mut dev) } != NVML_SUCCESS
                || dev.is_null()
            {
                continue;
            }

            let name = self
                .query_device_name(dev)
                .unwrap_or_else(|| format!("NVIDIA GPU {idx}"));

            let busy_pct = self
                .device_get_utilization_rates
                .and_then(|f| {
                    let mut util = NvmlUtilization::default();
                    let status = unsafe { f(dev, &mut util) };
                    (status == NVML_SUCCESS).then_some((util.gpu as f32).clamp(0.0, 100.0))
                })
                .unwrap_or(0.0);

            let (vram_used_bytes, vram_total_bytes) = self
                .device_get_memory_info
                .and_then(|f| {
                    let mut mem = NvmlMemory::default();
                    let status = unsafe { f(dev, &mut mem) };
                    (status == NVML_SUCCESS).then_some((mem.used, mem.total))
                })
                .unwrap_or((0, 0));

            let temp_celsius = self.device_get_temperature.and_then(|f| {
                let mut temp: c_uint = 0;
                let status = unsafe { f(dev, NVML_TEMPERATURE_GPU, &mut temp) };
                (status == NVML_SUCCESS).then_some(temp as f32)
            });

            let power_watts = self.device_get_power_usage.and_then(|f| {
                let mut milliwatts: c_uint = 0;
                let status = unsafe { f(dev, &mut milliwatts) };
                (status == NVML_SUCCESS).then_some(milliwatts as f32 / 1000.0)
            });

            // Deduplicate graphics & compute entries for the same PID on a single GPU,
            // then sum across multiple GPUs.
            let mut gpu_pid_vram: HashMap<u32, u64> = HashMap::new();
            if let Some(f) = self.device_get_graphics_processes {
                collect_running_processes(dev, f, &mut gpu_pid_vram);
            }
            if let Some(f) = self.device_get_compute_processes {
                collect_running_processes(dev, f, &mut gpu_pid_vram);
            }
            for (pid, mem_bytes) in gpu_pid_vram {
                let entry = total_pid_vram.entry(pid).or_insert(0);
                *entry = entry.saturating_add(mem_bytes);
            }

            gpus.push(GpuSnapshot {
                id: format!("nvidia-{idx}"),
                name,
                vendor: "NVIDIA".to_string(),
                driver: "nvidia".to_string(),
                busy_pct,
                vram_used_bytes,
                vram_total_bytes,
                temp_celsius,
                power_watts,
                is_discrete: Some(true),
                pcie_link: None,
                pcie_max_link: None,
                rebar_enabled: None,
                fan_rpm: None,
            });
        }

        (gpus, total_pid_vram)
    }

    fn query_device_name(&self, dev: NvmlDevice) -> Option<String> {
        let f = self.device_get_name?;
        let mut buf = [0 as c_char; 96];
        let rc = unsafe { f(dev, buf.as_mut_ptr(), buf.len() as c_uint) };
        if rc != NVML_SUCCESS {
            return None;
        }
        buf[buf.len() - 1] = 0;
        let name = unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .trim()
            .to_string();
        (!name.is_empty()).then_some(name)
    }
}

impl Drop for NvmlProbe {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
            libc::dlclose(self.handle);
        }
    }
}

fn collect_running_processes(
    dev: NvmlDevice,
    query_fn: FnNvmlDeviceGetRunningProcessesV3,
    out: &mut HashMap<u32, u64>,
) {
    let mut count: c_uint = 0;
    let first_rc = unsafe { query_fn(dev, &mut count, ptr::null_mut()) };
    if first_rc != NVML_ERROR_INSUFFICIENT_SIZE || count == 0 {
        return;
    }

    // Add a small margin in case new GPU processes start between the size query and the read.
    let mut cap = count.saturating_add(8);
    let mut infos = vec![NvmlProcessInfo::default(); cap as usize];
    let rc = unsafe { query_fn(dev, &mut cap, infos.as_mut_ptr()) };
    if rc != NVML_SUCCESS {
        return;
    }

    let valid_len = (cap as usize).min(infos.len());
    for info in &infos[..valid_len] {
        let mem_bytes = if info.used_gpu_memory == NVML_VALUE_NOT_AVAILABLE_U64 {
            0
        } else {
            info.used_gpu_memory
        };
        out.entry(info.pid)
            .and_modify(|existing| *existing = (*existing).max(mem_bytes))
            .or_insert(mem_bytes);
    }
}

/// Resolves a symbol from an open dynamic library handle and transmutes it to a function pointer.
///
/// # Safety
/// `handle` must be a valid handle returned by `libc::dlopen`, and `T` must be a function pointer
/// type matching the exact C ABI signature of `symbol`.
unsafe fn load_symbol<T: Copy>(handle: *mut c_void, symbol: &CStr) -> Option<T> {
    let ptr = unsafe { libc::dlsym(handle, symbol.as_ptr()) };
    if ptr.is_null() {
        return None;
    }
    Some(unsafe { std::mem::transmute_copy(&ptr) })
}
