<div align="center">
  <img src="./packaging/coolview.svg" width="96" height="96" alt="Coolview 图标" />
  <h1>Coolview</h1>
  <p><strong>面向现代 Linux 桌面的新一代 GPU 加速系统状态与任务管理器</strong></p>
  <p>
    基于 <strong>Rust + <code>gpui-kit</code></strong> 原生构建（Wayland / X11 + Vulkan）&middot; 致敬并演进自 <a href="https://github.com/Ray-lea/Argus">Argus</a>
  </p>
  <p>
    <a href="./README.md">English</a> | <strong>简体中文</strong>
  </p>
  <p>
    <a href="https://github.com/pennyMorant/coolview/actions/workflows/release.yml"><img src="https://github.com/pennyMorant/coolview/actions/workflows/release.yml/badge.svg" alt="Build &amp; Release" /></a>
    <a href="https://github.com/pennyMorant/coolview/releases/tag/preview"><img src="https://img.shields.io/badge/preview-rolling%20build-38bdf8?style=flat-square" alt="Preview Build" /></a>
    <a href="https://github.com/pennyMorant/coolview/releases"><img src="https://img.shields.io/github/v/release/pennyMorant/coolview?include_prereleases&amp;style=flat-square&amp;color=22d3ee" alt="Release" /></a>
    <a href="./LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-3b82f6?style=flat-square" alt="License: MIT OR Apache-2.0" /></a>
    <img src="https://img.shields.io/badge/platform-Linux%20(Wayland%20%2F%20X11%20%2B%20Vulkan)-0f172a?style=flat-square" alt="Platform: Linux Wayland/X11 + Vulkan" />
  </p>
</div>

---

**Coolview** 是一款专为**现代 Linux 桌面（Wayland / X11 + Vulkan）**打造的零 WebView 原生系统遥测中心与进程管理器。项目基于 **Rust** 与 **`gpui-kit`** 构建，融合现代空间毛玻璃层次美学、Linux 原生右上角窗口控制规范（CSD）与 [Argus](https://github.com/Ray-lea/Argus) 的高刷遥测工程哲学——常驻内存稳定在 **30–60 MB**，千级进程单轮增量采样耗时仅 **1–3 ms**。

## 核心特性亮点

- **自适应 120Hz / 1Hz GPU 贝塞尔曲线 + 原地「时间机器」悬停回溯**
  - **智能省电高刷**：仅在「性能工作区激活 + 窗口前台聚焦 + 外接电源」时开启 **60/120Hz 亚帧平滑插值曲线**；切回进程列表、窗口失焦或使用电池供电时自动退化为 **1Hz 事件驱动重绘**，后台待机 GPU 占用归零。
  - **原地悬停时间机器（Hover Scrubbing）**：性能图表与历史归档合一，支持一键切换 `60s / 15m / 1h / 24h` 持久化历史时间窗，鼠标直接在曲线上悬停划动即可弹出毛玻璃气泡，回看任意负载尖峰时刻的**罪魁祸首 Top 进程**与 PSI 阻塞指标。
- **Linux `cgroup v2` 语义化应用与容器归组**
  - 深度解析 `systemd` 与 `cgroup v2` 单元路径，自动穿透 `bwrap` 沙盒还原 **Flatpak** 应用真实身份（`app-flatpak-*`），并精准标记 **Docker / Podman** 容器进程、原生桌面应用与系统守护服务。
- **两级零卡顿内存统计 + ZRAM 压缩比 + Linux PSI 压力监控**
  - **第一级（1Hz 列表高频采样）**：仅读取极轻量的 `/proc/<pid>/statm` 计算进程**独占内存（`Private = RSS - Shared`）**，绝不全量扫描 `smaps` 阻塞内核。
  - **第二级（悬浮检视卡按需精查）**：仅对右侧悬浮检视卡（Floating Inspector）当前选中的单个进程按需读取 `/proc/<pid>/smaps_rollup`，生成精准的 **独占 Private / 共享 PSS / Swap** 三色构成条；同时原生展示 **ZRAM 实时压缩比**与 **Linux PSI**（`/proc/pressure/{cpu,memory,io}`）系统停顿健康度。
- **零闭源编译依赖的多 GPU 遥测（总览 + 单进程）**
  - 同时支持核显与独显：AMD / Intel 通过 DRM `sysfs` 与 `/proc/<pid>/fdinfo/*` 获取总览及单进程 GPU 占用；NVIDIA 通过运行期动态加载（`dlopen`）`libnvidia-ml.so.1`（**NVML**）采集利用率、显存、温度与功耗——**零编译期闭源驱动头文件硬依赖**。
- **防误杀「排序冻结」交互 + 拖拽文件锁反查**
  - 按下 `Space` 键，或在任意进程行上**打开右键上下文菜单期间自动进入 `FROZEN` 状态**，锁定当前列表行位置（仅原地刷新数值，杜绝高频跳动导致误杀），且所有信号操作严格绑定联合主键 `ProcessIdentity(pid, starttime)` 防止 PID 回绕串号。
  - 支持将文件或目录直接拖入窗口（或通过诊断工作区 / `Ctrl+K` 全局命令面板）检索 `/proc/<pid>/fd`、`maps` 与 `/proc/locks` 占用进程，并内置基于 Netlink `sock_diag` 的毫秒级端口监听进程反查。
- **内置只读 AI 诊断服务（`coolview --mcp`）+ Wayland 单实例秒级唤起（`coolview --toggle`）**
  - 执行 `coolview --mcp` 即可通过 `stdio` 启动零副作用的只读 **MCP（Model Context Protocol）** 服务，供本地 AI 客户端排查系统卡顿尖峰与异常服务。
  - 通过 `$XDG_RUNTIME_DIR/coolview.sock` 实现单实例 IPC 唤醒，并在启动时自动探测 D-Bus `StatusNotifierWatcher` 托盘宿主，彻底防止在无托盘扩展的原生 GNOME 下关闭窗口变成后台幽灵进程。

---

## 安装指南

Coolview 在 [GitHub Releases](https://github.com/pennyMorant/coolview/releases) 提供双通道自动构建安装包：
- **Preview 抢先预览版（[`preview`](https://github.com/pennyMorant/coolview/releases/tag/preview)）**：每次推送到 `main` 分支（或推送 `v*-preview*` / `v*-rc*` 标签）时全自动构建更新。
- **Stable 正式发行版（`Latest`）**：每当推送正式语义化版本标签（如 `v0.1.0`）时自动发布。

### 一行命令自动安装（自动识别发行版 + 自动创建带 Logo 桌面启动器）

```bash
# Ubuntu/Debian 自动安装原生 .deb，Fedora/openSUSE 自动安装原生 .rpm，其余发行版自动安装至 ~/Applications 并创建桌面图标与启动器
curl -fsSL https://raw.githubusercontent.com/pennyMorant/coolview/main/packaging/install.sh | sh
```

### 一键体验最新 Preview 预览版（`AppImage` / `.deb` / `.rpm`）

```bash
# 通用免安装 AppImage（任意主流发行版直接运行）
curl -LO https://github.com/pennyMorant/coolview/releases/download/preview/Coolview-preview-x86_64.AppImage
chmod +x Coolview-preview-x86_64.AppImage
./Coolview-preview-x86_64.AppImage

# Debian / Ubuntu (.deb)
curl -LO https://github.com/pennyMorant/coolview/releases/download/preview/coolview_preview_amd64.deb
sudo apt install ./coolview_preview_amd64.deb

# Fedora / RHEL / openSUSE (.rpm)
sudo dnf install https://github.com/pennyMorant/coolview/releases/download/preview/coolview-preview.x86_64.rpm
```

### 安装 Stable 正式版（`vX.Y.Z`）

#### Debian / Ubuntu (`.deb`)

```bash
curl -LO https://github.com/pennyMorant/coolview/releases/latest/download/coolview_0.1.0_amd64.deb
sudo apt install ./coolview_0.1.0_amd64.deb
```

#### Fedora / RHEL / openSUSE (`.rpm`)

```bash
# Fedora / RHEL
sudo dnf install https://github.com/pennyMorant/coolview/releases/latest/download/coolview-0.1.0.x86_64.rpm

# openSUSE Tumbleweed / Leap
sudo zypper install https://github.com/pennyMorant/coolview/releases/latest/download/coolview-0.1.0.x86_64.rpm
```

#### 通用免安装包 (`AppImage`)

```bash
curl -LO https://github.com/pennyMorant/coolview/releases/latest/download/Coolview-0.1.0-x86_64.AppImage
chmod +x Coolview-0.1.0-x86_64.AppImage
./Coolview-0.1.0-x86_64.AppImage
```

### Arch Linux (`PKGBUILD` / AUR)

通过 AUR 助手安装（发布至 AUR 后）：

```bash
paru -S coolview
```

或直接使用仓库内置的 [`packaging/aur/PKGBUILD`](./packaging/aur/PKGBUILD) 本地构建安装：

```bash
git clone https://github.com/pennyMorant/coolview.git
cd coolview/packaging/aur
makepkg -si
```

### Flatpak

仓库在 [`packaging/flatpak/io.github.pennymorant.Coolview.yml`](./packaging/flatpak/io.github.pennymorant.Coolview.yml) 提供了完整的 Flatpak 清单模板：

```bash
flatpak-builder --user --install --force-clean build-flatpak \
  packaging/flatpak/io.github.pennymorant.Coolview.yml
flatpak run io.github.pennymorant.Coolview
```

> **关于 Flatpak 沙盒的说明**：Flatpak 默认在独立的 PID 命名空间中运行应用，沙盒内的 `/proc` 无法直接枚举全部宿主机进程或向宿主机进程发送 `SIGTERM`/`SIGKILL` 信号。如需完整的宿主机任务管理、单进程 `fdinfo` GPU 监控与文件锁反查体验，推荐优先安装 `.deb`、`.rpm`、`PKGBUILD` 或 `AppImage` 版本。

### 从源码编译

请确保已安装支持 Rust Edition 2024 的稳定版工具链（Rust `1.85+`）以及 Vulkan / Wayland / XKB 系统开发头文件：

```bash
# Debian / Ubuntu
sudo apt install build-essential pkg-config libvulkan-dev libwayland-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libfontconfig1-dev

# Fedora
sudo dnf install gcc pkgconf-pkg-config vulkan-loader-devel wayland-devel \
  libxkbcommon-devel libxkbcommon-x11-devel libxcb-devel fontconfig-devel

# Arch Linux
sudo pacman -S --needed base-devel pkgconf vulkan-icd-loader vulkan-headers \
  wayland libxkbcommon libxcb fontconfig
```

编译并安装：

```bash
git clone https://github.com/pennyMorant/coolview.git
cd coolview
cargo build --release -p coolview
sudo install -Dm755 target/release/coolview /usr/local/bin/coolview
coolview --install-desktop
```

---

## 全局快捷键配置（绑定 `Ctrl+Shift+Esc` 执行 `coolview --toggle`）

由于 Wayland 安全模型禁止普通客户端监听全局键盘，Coolview 采用单实例 Unix Socket（`$XDG_RUNTIME_DIR/coolview.sock`）提供毫秒级窗口唤醒能力。只需在桌面环境中将 **`Ctrl+Shift+Esc`** 绑定到 `coolview --toggle`，即可随时呼出或隐藏窗口：

### GNOME

打开 **设置（Settings）&rarr; 键盘（Keyboard）&rarr; 查看及自定义快捷键 &rarr; 自定义快捷键**，点击 **`+`**：

- **名称**：`Coolview`
- **命令**：`coolview --toggle`
- **快捷键**：`Ctrl+Shift+Escape`

或使用 `gsettings` 一键写入：

```bash
gsettings set org.gnome.settings-daemon.plugins.media-keys custom-keybindings \
  "['/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/coolview/']"
gsettings set org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/coolview/ \
  name 'Coolview'
gsettings set org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/coolview/ \
  command 'coolview --toggle'
gsettings set org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/coolview/ \
  binding '<Control><Shift>Escape'
```

### KDE Plasma

1. 打开 **系统设置 &rarr; 键盘 &rarr; 快捷键（Shortcuts）**。
2. 点击 **新增（Add New）&rarr; 命令或脚本（Command or Script）**。
3. 命令填写 `coolview --toggle`，名称设为 **Coolview**，并绑定快捷键 **`Ctrl+Shift+Esc`**。

### Hyprland

在 `~/.config/hypr/hyprland.conf` 中添加：

```ini
bind = CTRL SHIFT, Escape, exec, coolview --toggle
```

---

## AI 本地性能诊断（`coolview --mcp`）

Coolview 内置基于 `stdio` 的**纯只读** JSON-RPC 2.0 [MCP（Model Context Protocol）](https://modelcontextprotocol.io) 服务端，不暴露任何杀进程、改配置或网络监听端口，安全供本地 AI 助手调用。

### 客户端配置示例（Claude Desktop / Cursor / Windsurf / Zed）

将以下片段加入客户端的 MCP 配置文件（如 `~/.config/Claude/claude_desktop_config.json` 或 `.cursor/mcp.json`）：

```json
{
  "mcpServers": {
    "coolview": {
      "command": "/usr/bin/coolview",
      "args": ["--mcp"]
    }
  }
}
```

### 提供的只读诊断工具

| 工具名称 | 功能说明 |
| :--- | :--- |
| `get_system_overview` | 获取主机 CPU（利用率/频率/温度/功耗）、内存与 ZRAM 压缩比、Linux PSI 阻塞率、GPU、磁盘/网络吞吐及电池概览。 |
| `list_top_processes` | 按 `cpu`、`memory`（独占 Private 内存）、`disk` 或 `gpu` 排序返回前 `1..=100` 个高占用进程及其 `cgroup v2` 来源标签（如 `Flatpak`、`Docker`）。 |
| `query_history_spikes` | 在 `10s..=24h` 历史环形缓冲中检索负载尖峰，返回尖峰时刻的 PSI 指标与当时记录的 Top 罪魁祸首进程摘要。 |
| `list_services` | 枚举 System 与 User 级 `systemd` 服务状态，支持按关键字 `filter` 与 `active_only` 过滤。 |

---

## 命令行参数

```text
Usage: coolview [OPTIONS]

Options:
      --mock     启用确定性模拟遥测后端（用于跨平台 UI 联调与测试）
      --mcp      以无头 stdio 模式运行只读 MCP AI 诊断服务端
      --toggle   通过单实例 Unix Socket IPC 唤醒或切换运行中的 Coolview 窗口
  -h, --help     显示帮助信息
  -V, --version  显示版本号
```

---

## 架构与参与贡献

Coolview 采用务实的 4-Crate Cargo Workspace 分层（`coolview-core`、`coolview-view-logic`、`coolview-app`、`src-gpui`），消除冗余 DTO 搬运税，纯 Rust 视图逻辑单测耗时 `<0.2s`。

- 代码级架构与并发数据流规范：[`ARCHITECTURE.md`](./ARCHITECTURE.md)
- 产品与 Linux 专项设计文档：[`DEVELOPMENT.md`](./DEVELOPMENT.md)
- 贡献指南、`--mock` 跨平台开发工作流与 PR 检查清单：[`CONTRIBUTING.md`](./CONTRIBUTING.md)

## 开源许可

本项目采用双许可证授权，您可以根据需要任选其一：

- **MIT 许可证**（[`LICENSE-MIT`](./LICENSE-MIT) 或 <https://opensource.org/licenses/MIT>）
- **Apache 许可证 2.0**（[`LICENSE-APACHE`](./LICENSE-APACHE) 或 <https://www.apache.org/licenses/LICENSE-2.0>）
