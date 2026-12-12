# Coolview 代码架构设计（最终定稿 `ARCHITECTURE.md`）

本文档定义 **Coolview** 的代码级架构、Crate 边界、核心 Trait/数据结构、Linux 性能与桌面集成专项机制，以及 `gpui-kit` 渲染状态流，作为编码实现的唯一架构基准。

---

## 1. 总体架构与运行时数据流

### 1.1 分层总览（务实 4-Crate 主体 + 可选提权 Daemon）

> **设计改良**：为消除教条分层带来的 DTO 重复搬运代码，`coolview-core::model` 保持为**零 I/O 的纯领域数据结构**，允许 `coolview-view-logic` 只读引用（`coolview-view-logic` 仍严格禁止依赖任何 OS API、`coolview-app` 或 `gpui-kit`）。`coolview-daemon` 在 Phase 0–2 暂不创建，待 Phase 3 确有特权需求时再按需接入。

```mermaid
flowchart TB
    subgraph UI["src-gpui (GPUI Kit 薄渲染层)"]
        Shell["WorkspaceView (右上角 Linux CSD + 通透内嵌侧边栏)"]
        Proc["ProcessesView (圆角虚拟列表 + 行内微能量条 + 悬浮检视卡)"]
        Perf["PerformanceView (自适应 120Hz/1Hz 贝塞尔曲线 + 原地悬停时间机器)"]
        Cmd["CommandPalette (Ctrl+K 快捷命令浮层)"]
        Tray["TrayManager (D-Bus StatusNotifierWatcher 存活探测)"]
    end

    subgraph VL["coolview-view-logic (纯 Rust 视图逻辑, 0.2s 极速单测)"]
        ProcVM["ProcessViewModel (cgroup 归组/进程树/排序冻结/微能量条比例)"]
        ScrubVM["TimeMachineMapper (多时间窗切片/游标最近邻命中)"]
        Fmt["UnitFormatter (GiB/速率/频率格式化)"]
    end

    subgraph APP["coolview-app (应用编排层)"]
        Sched["SamplingScheduler (Fast/Slow/On-Demand 多级调度)"]
        Bus["TelemetryBus (watch::Sender<Arc<SystemSnapshot>>)"]
        Ipc["SingleInstanceIpc (Unix Socket --toggle 唤醒)"]
        Cfg["SettingsStore (XDG Config)"]
        Mcp["McpServer (stdio 只读 AI 诊断)"]
    end

    subgraph CORE["coolview-core (纯模型 + 采集后端 + 历史缓冲)"]
        Model["Pure Domain Models (零 I/O, 跨层共享)"]
        Hist["HistoryStore (内存 RingBuffer + 进程 Top-N 摘要)"]
        Traits["Backend Traits (读写分离: SystemBackend / Controllers)"]
        Linux["LinuxBackend ((pid,starttime) 静态缓存 / statm+按需PSS / cgroup v2)"]
        Dev["MacosBackend & MockBackend (本地开发联调)"]
    end

    subgraph DAEMON["coolview-daemon (Phase 3 可选 Polkit 提权助手)"]
        Uds["Unix Socket RPC (受限传感器 / 跨用户句柄)"]
    end

    UI --> VL
    UI --> APP
    VL -->|仅只读引用 model| Model
    APP --> CORE
    Linux -.->|可选降级调用| Uds
    Uds --> Model
```

### 1.2 采样到渲染的并发数据流

```mermaid
sequenceDiagram
    participant OS as Linux Kernel (/proc, /sys, Netlink, D-Bus)
    participant Cache as ProcessStaticCache ((pid, starttime))
    participant BG as SamplingScheduler (后台线程)
    participant Hist as HistoryStore (RingBuffer)
    participant Bus as watch::Channel (Arc<SystemSnapshot>)
    participant GPUI as TelemetryState (GPUI Entity)
    participant View as GPUI Views / Adaptive Canvas

    loop Fast Tick (默认 1s) / Slow Tick (每 3s 传感器)
        BG->>OS: 读取 /proc/stat, /proc/meminfo, /proc/pressure/*, /proc/<pid>/stat+statm
        BG->>Cache: 命中已有 (pid, starttime) 免读 cmdline/cgroup/exe
        Cache-->>BG: 返回应用归属 (Native / Flatpak / Container)
        BG->>Hist: 写入 HistoryPoint (汇总指标 + Top-10 ProcessDigest)
        BG->>Bus: send_replace(Arc::new(snapshot))
    end

    Bus-->>GPUI: 异步唤醒 (窗口后台/繁忙时自动丢弃中间过期帧)
    GPUI->>View: cx.notify() (若处于 FROZEN/右键菜单打开态，锁定行排序顺序)
    View->>View: 前台性能页+外接电源 -> 120Hz 亚帧插值；其余场景 -> 1Hz 事件驱动零功耗重绘
```

---

## 2. 各 Crate 目录组织与核心接口

### 2.1 `crates/coolview-core`

```text
crates/coolview-core/src/
├── lib.rs
├── error.rs
├── model/                      # 纯数据结构层（无任何 OS / IO 依赖）
│   ├── mod.rs
│   ├── snapshot.rs             # SystemSnapshot, CpuSnapshot, MemorySnapshot, ZramInfo, PsiMetrics
│   ├── process.rs              # ProcessIdentity(pid, starttime), ProcessEntry, ProcessOrigin, ProcessMemoryDetail
│   ├── hardware.rs             # GpuSnapshot, DiskSnapshot, NetworkSnapshot, SensorReading, BatteryInfo
│   ├── service.rs              # SystemdUnit, StartupEntry
│   └── lock.rs                 # FileLockMatch, NetworkSocketEntry
├── history/
│   ├── mod.rs
│   └── ring_buffer.rs          # RingBuffer<HistoryPoint> (含 Top-N ProcessDigest，支持时间机器悬停回放)
└── backend/
    ├── mod.rs
    ├── traits.rs               # SystemBackend, ProcessController, ServiceController
    ├── delta.rs                # 跨平台增量速率/百分比计算器
    ├── linux/
    │   ├── mod.rs              # LinuxBackend
    │   ├── static_cache.rs     # ProcessStaticCache: HashMap<ProcessIdentity, Arc<ProcessStaticMeta>>
    │   ├── cgroup_app.rs       # 解析 cgroup v2 识别 Native / Flatpak / Snap / Docker / Podman
    │   ├── proc_cpu_psi.rs     # /proc/stat + cpufreq + /proc/pressure/{cpu,memory,io}
    │   ├── proc_mem_zram.rs    # /proc/meminfo + /sys/block/zram* 压缩比统计
    │   ├── proc_list.rs        # 复用 ScratchBuf 读 stat/statm (RSS - Shared) + 按需单点读 smaps_rollup (PSS)
    │   ├── sys_hwmon.rs        # /sys/class/hwmon + intel-rapl
    │   ├── gpu_drm.rs          # AMD/Intel DRM sysfs + /proc/<pid>/fdinfo 单进程 GPU
    │   ├── gpu_nvml.rs         # libloading 动态加载 libnvidia-ml.so.1
    │   ├── disk_net.rs         # /proc/diskstats + /proc/net/dev + Netlink sock_diag
    │   ├── systemd.rs          # zbus 访问 org.freedesktop.systemd1
    │   └── file_locks.rs       # /proc/<pid>/fd + /proc/locks
    ├── macos/                  # macOS 本地开发真实数据后端
    └── mock/                   # 确定性波形 + 容器/Flatpak/尖峰模拟后端 (--mock)
```

#### 核心标识与两级内存接口设计

```rust
/// 联合主键：彻底防止 PID 快速回绕导致的静态缓存串号与右键误杀进程
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub start_time_ticks: u64,
}

/// 进程运行环境语义标签（由 cgroup v2 路径与容器特征自动推导）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessOrigin {
    DesktopApp { app_id: String },      // 标准 XDG / systemd app-*.scope
    Flatpak { app_id: String },         // app-flatpak-<id>-*.scope (穿透 bwrap 识别真实应用)
    Snap { snap_name: String },
    Container { runtime: String, id: String }, // docker / libpod / machine.slice
    UserService { unit: String },
    SystemDaemon,
    CliProcess,
}

pub trait SystemBackend: Send + Sync {
    fn static_info(&self) -> CoreResult<HostStaticInfo>;
    /// 高频常规采样（进程内存仅通过极轻量的 statm 读取 Private = RSS - Shared 及 RSS）
    fn sample(&mut self, mask: SampleMask) -> CoreResult<SystemSnapshot>;
    /// 按需单点精查（仅对右侧悬浮检视卡当前选中的单个进程读取 smaps_rollup 获取精准 PSS / Swap）
    fn inspect_process_detail(&self, id: ProcessIdentity) -> CoreResult<ProcessMemoryDetail>;

    fn list_sockets(&self) -> CoreResult<Vec<NetworkSocketEntry>> { Ok(vec![]) }
    fn list_services(&self) -> CoreResult<Vec<SystemdUnit>> { Ok(vec![]) }
    fn find_file_locks(&self, target: &Path) -> CoreResult<Vec<FileLockMatch>> { Ok(vec![]) }
}
```

---

### 2.2 `crates/coolview-app`

```text
crates/coolview-app/src/
├── lib.rs
├── hub.rs                  # AppHub 统一门面
├── scheduler.rs            # Fast/Slow/On-Demand 调度器
├── single_instance.rs      # Unix Domain Socket 单实例锁与 `--toggle` 窗口唤醒
├── settings.rs             # XDG 配置持久化
└── mcp.rs                  # 只读 stdio MCP Server (coolview --mcp)
```

- **Wayland 全局快捷键与单实例方案 (`single_instance.rs`)**：
  - 启动时绑定 `$XDG_RUNTIME_DIR/coolview.sock`；
  - 若已有实例运行，执行 `coolview --toggle` 会向该 Socket 发送 `ToggleWindow` 指令并立即退出，完美配合用户在 GNOME / KDE / Hyprland / Niri 中自定义系统快捷键（如 `Ctrl+Shift+Esc`）。

---

### 2.3 `crates/coolview-view-logic`

```text
crates/coolview-view-logic/src/
├── lib.rs
├── process_list.rs         # 应用归组/进程树构建、冻结排序 (OrderSnapshot)、微能量条归一化比例
├── time_machine.rs         # 多时间窗曲线重采样 + 鼠标悬停最近采样点与 Top-N 进程检索
└── format.rs               # 统一数值与单位格式化
```

- **防误点「排序冻结」状态机 (`OrderSnapshot`)**：
  - 当 `is_frozen == true`（用户点击右上角 `FROZEN`、按 `Space`、或当前有右键上下文菜单处于展开态）时，`build_process_rows` 保持上一帧已确定的 `Vec<ProcessIdentity>` 行顺序不变，仅原地刷新各行的 CPU/内存数值（已退出进程标记为淡出或移除，新进程追加至末尾），彻底消除高频重排下的误点击。

---

### 2.4 `src-gpui`（定稿 UI 组件映射）

```text
src-gpui/src/
├── main.rs                 # CLI (--mock / --mcp / --toggle)、单实例检查、gpui-kit 初始化
├── state.rs                # TelemetryState (GPUI Entity) + Focus/Battery 自适应帧率状态
├── theme.rs                # 通透层级语义色板 + 柔和曲线渐变色
├── workspace.rs            # 主窗口壳：内嵌侧边栏 (4 工作区 + 硬件脉搏卡 + PSI 胶囊) + 右上角 Linux CSD 控制键
├── tray.rs                 # 启动时探测 D-Bus org.kde.StatusNotifierWatcher，无宿主自动禁用“关闭到托盘”
├── command_palette.rs      # Ctrl+K 毛玻璃命令面板
├── views/
│   ├── processes.rs        # 分段胶囊栏 + 无网格圆角虚拟列表 + 右侧悬浮玻璃检视卡 (Floating Inspector)
│   ├── performance.rs      # 发光贝塞尔曲线 + 60s/15m/1h/24h 切换 + 悬停时间机器气泡 + 多核负载条网格
│   ├── services.rs         # systemd 服务、容器单元与 XDG 自启管理
│   └── diagnostics.rs      # Netlink 端口/连接反查 + 拖拽文件查占用
└── widgets/
    ├── spline_chart.rs     # 自适应帧率 (120Hz 亚帧平移 vs 1Hz 事件重绘) 贝塞尔面积图 + 十字准星游标
    ├── mini_sparkline.rs   # 侧边栏脉搏卡与检视卡 30s 迷你平滑曲线
    └── micro_bar.rs        # 进程行内 4px 圆角能量条
```

---

## 3. 七大核心工程红线汇总

1. **零 I/O 阻塞渲染**：`Render::render()` 内严禁任何 `/proc` 读取、D-Bus 调用或阻塞锁。
2. **`(pid, starttime)` 静态缓存**：进程的 `cmdline`、`exe`、`cgroup` 生命周期内仅在首次发现时解析一次，常规千进程采样目标耗时 **1–3 ms**。
3. **两级内存采集**：列表高频只读 `statm`（`RSS - Shared` 独占内存），绝不全量轮询 `smaps_rollup`；精准 PSS 仅对检视卡当前选中的单个进程按需读取。
4. **自适应高刷省电**：仅在「`PerformanceView` 激活 + 窗口聚焦 + 非电池/省电模式」下请求 `request_animation_frame` 连续高刷；其余状态严格退化为 1Hz 快照驱动重绘。
5. **穿透沙盒与容器识别**：基于 `cgroup v2` 自动还原 Flatpak 应用真实身份并标记 Docker/Podman 容器进程。
6. **Wayland 幽灵进程防护**：运行期探测 `StatusNotifierWatcher`，无系统托盘宿主（如未装扩展的原生 GNOME）时自动禁止“关闭窗口隐藏到后台”。
7. **交互防抖防误杀**：一切选中与信号操作绑定 `ProcessIdentity(pid, starttime)`，右键菜单展开期间强制冻结行排序。
