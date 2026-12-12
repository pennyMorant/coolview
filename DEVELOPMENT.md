# Coolview 开发指南与产品方案（最终定稿）

> **Coolview** 是面向**现代 Linux 桌面（Wayland / X11 + Vulkan）**的新一代 GPU 加速系统状态与任务管理器。项目融合 **macOS 现代空间层级美学** 与 **[Ray-lea/Argus](https://github.com/Ray-lea/Argus) 的高刷遥测工程哲学**，基于 **Rust + `gpui-kit`** 构建，不背负老旧非 Vulkan 设备包袱，同时支持在 macOS 上本地开发与 UI 联调。
>
> 详细的代码级分层、核心 Trait/数据结构、并发数据流与 Linux 专项优化见 [ARCHITECTURE.md](./ARCHITECTURE.md)。

---

## 1. 核心工程理念（继承自 Argus 并针对 Linux 演进）

1. **严格但务实的 Workspace 分层（零 DTO 搬运税）**
   - 拆分为 **`coolview-core`（纯领域模型 + OS 采集 + 历史引擎）**、**`coolview-app`（采样调度 + 配置 + 单实例 IPC + MCP）**、**`coolview-view-logic`（零 UI 依赖的纯视图逻辑）** 和 **`src-gpui`（薄渲染层）**；Phase 3 按需引入可选提权服务 **`coolview-daemon`**。
   - `coolview-view-logic` 直接只读共享 `coolview-core::model` 纯数据结构（免除冗余 DTO 转换），但严禁依赖任何 OS 系统调用与 `gpui-kit`，确保树构建、应用分组、排序过滤与图表计算可在 `0.2s` 内完成纯 Rust 单元测试。
2. **采集与渲染解耦 + 自适应省电帧率**
   - 后台以 `500ms / 1s / 2s` 产出不可变快照 `Arc<SystemSnapshot>`，通过 `watch` 通道零锁竞争推送前端；
   - **自适应高刷策略**：仅在「性能页激活 + 窗口前台聚焦 + 非省电/电池供电」时开启 **60/120Hz 亚帧平滑流动曲线**；切回进程页、窗口失焦或电池供电时自动切换为 **1Hz 事件驱动重绘**，后台待机 GPU 占用归零。
3. **「性能曲线」与「历史时间机器」合一**
   - 内存环形缓冲与本地归档同步保存每个采样点的 **Top-N 进程轻量摘要**；
   - 无需跳转割裂的历史页面，直接在性能曲线上切换 `60s / 15m / 1h / 24h` 并**鼠标悬停划动（Hover Scrubbing）**，即可原地弹出毛玻璃气泡回看任意尖峰时刻的罪魁祸首进程。
4. **极致轻量与零 WebView 开销**
   - 纯 Rust + `gpui-kit` 原生 GPU 渲染，常驻内存控制在 **30–60 MB**，常规千级进程单轮增量采样耗时控制在 **1–3 ms**（基于 `(pid, starttime)` 静态信息缓存）。
5. **AI 原生只读诊断（`coolview --mcp`）**
   - 通过 `stdio` 暴露只读 MCP 工具，供本地 AI 客户端查询系统概览、PSI 卡顿尖峰、历史 Top 进程与异常服务。

---

## 2. UI / UX 设计规范（macOS 空间层次 × Argus 流动遥测 × Linux 原生规范）

1. **窗口装饰与导航骨架（Linux Native CSD）**
   - **右上角 Linux 现代窗口控制键**：采用符合现代 Linux 桌面习惯的右上角极简几何控制键（最小化 `─` / 最大化 `□` / 关闭 `✕`），**不使用** macOS 左上角红黄绿交通灯；左上角为 `Coolview` 品牌标识与 `Ctrl+K` 命令面板入口。
   - **一体化通透内嵌侧边栏（Inset Sidebar）**：收敛为 **4 个高内聚工作区**——`应用与进程`、`性能与时间轴`、`服务与容器`、`网络与文件锁`。
   - **侧边栏实时硬件脉搏卡**：侧边栏下半部常驻 CPU 微缩平滑曲线（Mini Sparkline）、内存+ZRAM 双色分段条、GPU 状态卡，以及底部 **Linux PSI 阻塞健康度指示胶囊**。
2. **顶部交互栏**
   - 采用微阴影内嵌分段胶囊（Segmented Pill Control）切换 `应用归组 / 进程树 / 全部进程` 及 `全部 / 桌面应用 / Flatpak·容器`；
   - 右侧常驻圆角搜索框与 **`LIVE / FROZEN` 灵动状态胶囊**（支持按 `Space` 或弹出右键菜单时**自动冻结列表排序位置**，彻底杜绝列表跳动导致误杀进程）。
3. **去网格化进程列表 + 悬浮玻璃检视卡（Floating Inspector Card）**
   - 摒弃传统死板的表格边框与刺眼的大面积底色热力图，采用**无边框圆角悬浮选中行 + 应用彩色圆角图标 + 等宽数字下方的 4px 纤细能量条**；
   - 点击任意应用/进程，右侧展示圆角**悬浮检视卡**：包含该进程专属的 **近 30s 实时贝塞尔曲线**、按需读取 `smaps_rollup` 生成的 **内存三色构成条（独占 Private / 共享分摊 / ZRAM）**、完整 `systemd cgroup v2` 单元路径及胶囊操作按钮。
4. **全局快捷命令面板（`Ctrl+K`）**
   - 类 Raycast / Zed 毛玻璃浮层：支持一键搜进程、按端口号反查监听进程（如 `:5432`）、启停 systemd 服务、切换采样频率或冻结列表。

---

## 3. Linux 原生采集与专项优化方案

| 模块 | Linux 内核 / 桌面数据源 | 关键工程策略 |
| :--- | :--- | :--- |
| **CPU 与核心拓扑** | `/proc/stat`, `/sys/devices/system/cpu/*/cpufreq`, `topology` | 识别大小核与频率；增量 ticks 计算百分比 |
| **温度 / 功耗 / 风扇** | `/sys/class/hwmon/*`, `intel-rapl` | 归入 `Slow Tick` 低频采集；受限 RAPL 走可选 daemon |
| **两级内存与 ZRAM** | `/proc/meminfo`, `/proc/<pid>/statm`, `smaps_rollup`, `/sys/block/zram*` | 列表高频只读 `statm`（展示 **`RSS - Shared` 独占内存**）；**仅检视卡选中进程按需读 `smaps_rollup` (PSS)**；独立展示 ZRAM 压缩比 |
| **Linux PSI 压力监控** | `/proc/pressure/{cpu,memory,io}` | 量化真实系统停顿阻塞率，优于单纯看利用率百分比 |
| **进程与 cgroup 语义归组** | `/proc/<pid>/{stat,io,cmdline,cgroup}` | **`(pid, starttime)` 静态缓存**免重复 I/O；解析 cgroup v2 自动区分 **原生应用 / Flatpak (`app-flatpak-*`) / Docker·Podman 容器** |
| **GPU（总览 + 单进程）** | AMD/Intel: DRM sysfs + `/proc/<pid>/fdinfo/*`；NVIDIA: 动态加载 `libnvidia-ml.so.1` | 零编译期闭源驱动硬依赖，自动适配核显与独显 |
| **磁盘 I/O 与 SMART** | `/proc/diskstats`, `udisks2` D-Bus | 主进程免 root 读取健康度与温度 |
| **网络流量与连接** | `/proc/net/dev`, **Netlink `sock_diag`** | Netlink 毫秒级枚举活跃 TCP/UDP Socket 并关联 PID |
| **服务与开机自启** | `zbus` (`org.freedesktop.systemd1`) + XDG Autostart | 统一管理 System / User 级 systemd 服务与桌面自启项 |
| **文件占用查询** | `/proc/<pid>/fd`, `/proc/<pid>/maps`, `/proc/locks` | 支持将文件/目录直接拖入窗口定位占用进程 |
| **Wayland 桌面集成** | 单实例 Unix Socket + `StatusNotifierWatcher` D-Bus + XDG Portal | 支持绑定系统快捷键执行 `coolview --toggle` 秒级唤起；**自动检测托盘宿主是否存在，防止原生 GNOME 下关闭窗口变幽灵进程** |

---

## 4. 分阶段开发路线图

### Phase 0：工程脚手架与 UI 骨架闭环
- [ ] 初始化 Cargo Workspace（`coolview-core`, `coolview-app`, `coolview-view-logic`, `src-gpui`）
- [ ] 搭建定稿版 UI 骨架：右上角 Linux CSD 控制栏、通透内嵌侧边栏（4 大工作区 + 硬件脉搏卡）、分段胶囊栏、`LIVE/FROZEN` 开关与深浅主题
- [ ] 完成 `SystemBackend` trait、`MockBackend` / `MacosBackend` 及 `watch` 数据流闭环

### Phase 1：MVP —— 应用/进程工作台与流动性能图表
- [ ] 实现 `LinuxBackend` 核心采集（CPU、两级内存+ZRAM、PSI、磁盘/网络速率、带 `(pid, starttime)` 静态缓存的进程采集与 cgroup v2 应用/容器识别）
- [ ] 实现虚拟滚动圆角进程列表（行内微能量条、右键自动冻结排序、右侧悬浮检视卡、信号/Nice 控制）
- [ ] 实现自适应帧率 **发光贝塞尔性能曲线** + 16/N 核负载均衡网格

### Phase 2：硬件传感器、GPU、时间机器回溯与托盘
- [ ] 接入 `hwmon` 传感器、电池信息，以及 AMD/Intel DRM (`fdinfo`) + NVIDIA 动态 NVML 单进程 GPU 监控
- [ ] 打通性能曲线上的 **原地悬停时间机器（Hover Scrubber + 历史 Top 进程毛玻璃卡片）** 与多时间窗（`60s / 15m / 1h / 24h`）
- [ ] 实现单实例 Unix Socket (`--toggle`)、D-Bus 托盘宿主探测与系统托盘图标

### Phase 3：服务容器、网络文件锁与 `Ctrl+K` 命令面板
- [ ] 实现 `systemd` 服务/开机自启页、Netlink 网络连接与拖拽文件查锁页
- [ ] 实现 `Ctrl+K` 全局命令面板
- [ ] 按需引入 `coolview-daemon`（Polkit 提权读取受限传感器与跨用户句柄）

### Phase 4：AI 诊断与 Linux 发行打包
- [ ] 实现 `coolview --mcp` 只读本地 AI 性能诊断接口
- [ ] 构建 Linux 现代发行包（Flatpak / AppImage / `.deb` / Arch AUR）
