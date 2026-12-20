# Coolview 软件源与更新规则规范（Software Sources & Update Rules）

> **适用范围**：`coolview-app`、`coolview-market`、`src-gpui`  
> **设计目标**：为 Linux 桌面环境（Debian/Ubuntu/KDE Neon、Fedora/RHEL、Arch/Manjaro 等）提供一套**统一、无损、可扩展、安全可回滚**的软件来源识别、版本检测、更新执行与卸载防护规则。

---

## 1. 核心设计原则

1. **全量无损发现（Lossless Discovery）**
   - 任何有效的 `.desktop` 桌面应用都必须被识别，不得因包管理器反查失败或非 Coolview 安装而被静默丢弃。
   - 非系统仓库维护的本地独立可执行文件与压缩包应用（如 `~/.local/bin`、`/usr/local/bin`、`~/Applications`、`/opt/*`）必须纳入管理视野。
2. **单一归属权（Single Ownership）**
   - 每个已安装实例只归属一个主来源（`AppSource` / `UpdateProvider`），避免同一软件被 APT、Flatpak、自建更新器同时修改导致冲突或损坏。
3. **系统源与第三方源职责分离**
   - **系统原生仓库软件**（APT / DNF / Pacman）由「系统源软件」页面统一做全量升级与带风险警示的依赖感知卸载。
   - **桌面应用、本地二进制、官方下载包与第三方更新**融合在「已安装」页面中，既能纵览全部应用，又能集中追踪和更新非系统源软件。
4. **最小权限与安全边界**
   - 用户目录（`~/`）内的安装、更新、回滚与清理**全程免密**（删除优先走 `gio trash`）。
   - 系统目录（`/opt`、`/usr/local/bin`、`/usr/share/applications`、系统包管理器）才触发 `pkexec` 授权，并在执行前展示完整命令预览。
5. **原子替换、强校验与零配置丢失**
   - 更新程序本体时绝不删除用户数据目录（如 `~/.config`、`~/.local/share`、`~/Android/Sdk`）。
   - 替换前完成完整性校验，替换时保留 `.coolview.bak` 备份，失败自动还原，成功支持一键回滚。

---

## 2. 软件源分层分类（Software Source Taxonomy）

Coolview 将 Linux 机器上的所有软件划分为 **4 个层级、9 类来源**：

| 层级 | 来源标识 | 典型路径 / 数据库 | 典型软件 | 默认更新通道 |
| :--- | :--- | :--- | :--- | :--- |
| **L1 系统原生仓库** | `Apt` | `/var/lib/dpkg/status`、`apt` / `pkcon` | 系统组件、KDE、LibreOffice、官方源软件 | 系统源一键升级（KDE Neon 优先 `pkcon update` / `apt-get full-upgrade`） |
| **L1 系统原生仓库** | `Dnf` | RPM DB、`dnf` | Fedora / RHEL 系仓库软件 | `dnf upgrade -y` |
| **L1 系统原生仓库** | `Pacman` | `/var/lib/pacman/local`（非 `-Qm`） | Arch 系官方源软件 | `pacman -Syu --noconfirm` |
| **L2 跨发行版沙盒** | `Flatpak` | `/var/lib/flatpak`、`~/.local/share/flatpak` | Flathub 桌面应用 | `flatpak update -y` |
| **L2 跨发行版沙盒** | `Snap` | `/snap`、`snap list` | Snap Store 应用 | `snap refresh` |
| **L3 独立与官方包** | `AppImage` | `~/Applications/*.AppImage`、`~/AppImages` | 开源/第三方便携桌面应用 | GitHub Release / Vendor Feed / 本地覆盖 |
| **L3 独立与官方包** | `LocalDesktop` / `OfficialDirectory` | `/opt/<app>`、`~/android-studio`、`~/.local/opt/*` + `.desktop` | **Android Studio**、JetBrains IDE、Blender、Firefox 官方包 | Vendor Feed / 302 Redirect / 本地压缩包一键覆盖 |
| **L3 独立与官方包** | `SideloadedPkg`（侧载 `.deb`/`.rpm` 或 Arch `-Qm`） | `dpkg`/`rpm` 存在但无有效上游仓库源 | Discord、微信、QQ、Cursor、WPS、离线 `.deb` | GitHub Release / 302 Redirect / Vendor Feed / 本地覆盖 |
| **L4 非系统二进制与工具链** | `LocalBinary` / `CargoTool` | `~/.local/bin`、`/usr/local/bin`、`~/.cargo/bin`、`~/go/bin` | `lazygit`、`rg`、`fd`、自编译 CLI 工具 | GitHub Release / crates.io / 工具链更新器 |

---

## 3. 本地发现与去重规则（Discovery & Deduplication）

### 3.1 `.desktop` 桌面应用发现规则
1. **目录合并**：按 `$XDG_DATA_DIRS`（回退 `/usr/local/share:/usr/share`）拼接 `applications`，再合并 `~/.local/share/applications`、`/var/lib/flatpak/exports/share/applications`、`~/.local/share/flatpak/exports/share/applications`、`/var/lib/snapd/desktop/applications`，规范化去重。
2. **递归深度**：最多递归 2 层，通过 `canonicalize()` 消除符号链接重复。
3. **过滤条件**：跳过 `NoDisplay=true`、`Hidden=true` 或无有效 `Name` / `Exec` 的条目。
4. **归属反查与无损兜底**：
   - 批量调用 `dpkg -S` / `rpm -qf` / `pacman -Qo` 归属 `.desktop` 文件（使用规范路径匹配，避免 `/usr/share` 软链失效）。
   - 同一个系统包包含多个独立 `.desktop` 入口时，使用 `apt:{pkg}:{desktop_stem}` 保留全部入口。
   - 未被任何包管理器、Flatpak、Snap 认领的有效 `.desktop`，若指向 `.AppImage` 则标记为 `AppImage`，否则**一律保留为 `LocalDesktop`**（并进一步检测其 `Exec` 所在根目录是否为独立官方目录应用，如 `/opt/android-studio`）。

### 3.2 官方解压目录型应用发现规则（如 Android Studio）
当满足以下任一条件时，识别为 `TrackedTargetKind::Directory`：
1. `.desktop` 的 `Exec` 指向某独立安装根目录下的启动器（例如 `/opt/android-studio/bin/studio`、`~/android-studio/bin/studio.sh`、`~/.local/opt/clion/bin/clion`），且该根目录**不属于**系统包管理器。
2. 扫描常见独立目录（`/opt/*`、`~/.local/opt/*`、`~/Applications/*/`、`~/android-studio*`）时，目录内存在可识别的应用特征文件（如 `product-info.json`、`build.txt`、`bin/studio*`、`resources/app/package.json`）。

### 3.3 非系统源本地二进制发现规则
1. **扫描目录**：`~/.local/bin`、`/usr/local/bin`、`~/.cargo/bin`、`~/go/bin`，以及 `~/Applications`、`~/AppImages` 下的独立可执行 `.AppImage`。
2. **排除系统包归属**：对 `/usr/local/bin` 等共享路径先查系统包归属（`dpkg -S` / `rpm -qf` / `pacman -Qo`），凡归属系统包的条目跳过。
3. **去重优先级**：若某可执行文件的规范路径已被某 `.desktop` 应用的 `exec_path` 认领，则在「本地二进制」中跳过，避免同一软件出现两条记录。

### 3.4 多源冲突归属优先级（同一软件存在多个来源时）
若同一软件标识命中多个发现规则，按以下优先级确定主来源，禁止跨源误更新：
1. **Coolview 显式托管记录**（`managed_apps.json` / `tracked_apps.json`）
2. **沙盒包**（`Flatpak` / `Snap`）
3. **系统仓库原生包**（`Apt` / `Dnf` / `Pacman`，且在 `apt-cache policy` 中存在有效远程源）
4. **侧载原生包**（`SideloadedDeb` / `SideloadedRpm` / `ArchForeign`，已安装但无远程仓库源）
5. **独立目录 / AppImage**（`Directory` / `AppImage`）
6. **本地二进制 / 工具链**（`LocalBinary` / `CargoTool`）

---

## 4. 更新源提供器规则（Update Provider Specification）

为解决「并非所有软件都在 GitHub 发 Release」的问题，所有非系统源更新统一抽象为 **7 种 Provider**：

### P1. `system_repo`（系统仓库批量通道）
- **APT（Ubuntu / Debian）**：默认 `apt-get update && apt-get upgrade -y`；开启「完整升级」时执行 `apt-get full-upgrade -y`。
- **APT（KDE Neon 特化）**：系统识别到 `ID=neon` 时，默认优先使用 `pkcon refresh && pkcon update -y`（KDE Neon 官方推荐），无 `pkcon` 时回退 `apt-get full-upgrade -y`。
- **DNF**：`dnf upgrade -y`。
- **Pacman**：`pacman -Syu --noconfirm`。
- **Flatpak / Snap**：`flatpak update -y` / `snap refresh`。

### P2. `github_release`（GitHub Releases）
- 支持可选 GitHub Token（提升限额至 5000 req/h）、`ETag` 条件缓存（`304 Not Modified` 不计配额）、4 并发 Worker 扫描。
- 支持每软件独立配置：
  - `include_prerelease: bool`（是否包含 Beta / RC / Nightly）
  - `asset_pattern: Option<String>`（通配符或子串过滤，区分 GTK3/GTK4、Wayland/X11、glibc/musl）
  - `preferred_format: Option<String>`（优先 `AppImage` / `deb` / `rpm` / `tar.gz` / `tar.xz`）
- **严格架构校验**：`x86_64`（`amd64`/`x64`）与 `aarch64`（`arm64`）严格匹配，自动排除 `.sig`、`.asc`、`.sha256`、`macOS`/`Windows`/源码包。

### P3. `gitlab_release` / `codeberg_release`（其他开源托管平台）
- 对接 GitLab Releases REST API（`/api/v4/projects/:id/releases`）与 Gitea/Codeberg Releases API（`/api/v1/repos/:owner/:repo/releases`），复用与 `github_release` 相同的资产评分、架构过滤和校验逻辑。

### P4. `vendor_feed`（官方结构化 Feed —— 解决 Android Studio / JetBrains 等）
适用于不走 GitHub、但提供官方 JSON / XML 发布清单的大型软件：
- **Android Studio（`android_studio` 内置适配器）**：
  - 数据源：Google 官方发布清单（如 `releases-list.json` / `updates.xml`）。
  - 通道选择：`Release`（默认稳定版）/ `Beta` / `Canary`。
  - 提取字段：`version`（如 `2024.3.1.13`）、`build`（如 `AI-243.22562.218...`）、Linux `tar.gz` 下载链接、文件大小与 `sha256` 校验值。
- **JetBrains 全家桶（`jetbrains` 内置适配器）**：
  - 数据源：JetBrains 官方 Releases API（按产品码 `code` 如 `IIU`/`IIC`/`CL`/`RR`/`PY`/`WS`/`GO` 查询 `type=release`）。
  - 架构映射：`x86_64` -> `linux`，`aarch64` -> `linuxARM64`。
  - 提取字段：`version`、`build`、`downloads.linux.link`、`downloads.linux.checksumLink`（自动拉取 `.sha256`）。
- **通用声明式 Feed（`json_feed` / `html_regex`）**：
  - 支持通过规则文件配置 `feed_url`、`version_json_path`（或 `version_regex`）、`download_url_template`、`checksum_url_template`，无需改代码即可扩展任意官网软件（如 Blender、Firefox、Cursor、Sublime Text）。

### P5. `redirect_url`（官方固定链接 302 探测）
适用于官网只提供「始终指向最新版」的固定下载 URL 的软件（如 **Discord、VS Code、Telegram Desktop、Postman**）：
- 发起 `HEAD`（或 `Range: bytes=0-0`）请求，跟随 301/302 重定向获取最终 `Location`。
- 用规则中定义的 `version_regex` 从最终 URL 或 `Content-Disposition` 文件名提取版本号（例如 `discord-0.0.85.deb` -> `0.0.85`）。
- 若版本号高于本地版本，则直接将该最终 URL 作为下载地址。

### P6. `toolchain_registry`（语言与生态工具链）
- **Cargo**（`~/.cargo/.crates2.json`）：查询 crates.io 最新稳定版，支持 `cargo install <crate> --locked`。
- **扩展位**：`pipx`（PyPI JSON API）、`uv tool`、`npm -g`（npm registry）、`go install`（Go module proxy）、`rustup`。

### P7. `local_archive_manual`（本地离线压缩包 / 安装包一键覆盖升级 —— 通用兜底）
针对**无公开 API、需要官网登录、存在人机验证、或用户手动从镜像/网盘下载**的软件：
- 允许用户为任意已安装目录/AppImage/二进制软件绑定「官网下载页 URL（仅用于一键打开/复制）」。
- 在界面提供**「从本地包升级…」**入口：用户选择已下载的 `.tar.gz` / `.tar.xz` / `.tar.zst` / `.zip` / `.AppImage` / `.deb` / `.rpm`，Coolview 自动走与在线更新完全一致的**校验、解压、目录原子替换、权限处理与 `.coolview.bak` 备份回滚**流程。

---

## 5. 本地版本探测与比较规则（Version Detection & Comparison）

### 5.1 本地版本探测优先级链
按「准确度高 -> 开销低 -> 兼容性广」顺序依次尝试，命中即止：
1. **Coolview 托管元数据**：`managed_apps.json` / `tracked_apps.json` 中记录的已安装版本与构建号。
2. **目录内官方元数据文件**（`Directory` 目标首选，零进程启动开销）：
   - `product-info.json`（Android Studio、全系 JetBrains IDE）：读取 `version` 与 `buildNumber`。
   - `build.txt`：读取构建号回退。
   - `resources/app/package.json`（Electron 应用）：读取 `version`。
   - `version` / `VERSION` / `version.txt`：读取首行有效版本号。
3. **系统包管理器数据库**（侧载 `.deb`/`.rpm`）：`dpkg-query -W -f='${Version}'` / `rpm -q --qf '%{VERSION}-%{RELEASE}'` / `pacman -Q`。
4. **文件名版本解析**：从 `AppName-1.2.3-x86_64.AppImage` 或目录名 `android-studio-2024.3.1` 提取版本。
5. **受控 CLI 探测**（仅限 `LocalBinary` 且在非 GUI 白名单内）：执行 `--version` / `-V`（强制 `2s` 超时、无 TTY、禁止触发 GUI 启动）。

### 5.2 版本规范化与比较规则
1. **清洗规则**：去除前导 `v` / `V` / `release-` / 软件名前缀；忽略构建元数据 `+...`；支持 Debian Epoch（如 `1:2.3.4-1`）。
2. **格式兼容**：同时支持 **SemVer**（`1.2.3`）、**CalVer**（`2024.3.1`、`2025.04`）、**四段式构建号**（Android Studio `2024.3.1.13`）与 **Pre-release**（`alpha < beta < rc < stable`）。
3. **跳过版本（`ignored_version`）**：若远端最新版本等于用户已跳过的版本号，则不计入可更新角标，但仍保留在列表中允许随时取消跳过。
4. **内置自更新器协同**：若检测到某软件本地版本**高于** Coolview 上次记录的版本（说明用户通过软件内置更新器升级了，如 Android Studio Patch Update），Coolview 自动同步最新本地版本并清除过期更新提示，不强制覆盖。

---

## 6. 下载、校验、原子替换与回滚规则（Execution & Safety）

### 6.1 下载与完整性校验
1. **Magic Bytes 预检**：下载完成后先校验文件头魔数（ELF `\x7fELF`、Gzip `\x1f\x8b`、XZ `\xfd7zXZ`、Zstd `(\xb5/\xfd`、ZIP `PK\x03\x04`、Debian `!<arch>\n`、RPM `\xed\xab\xee\xdb`），坚决拦截 404/登录页 HTML 文件。
2. **SHA-256 校验**：
   - 若 Provider 提供了官方 `sha256` 字段或 checksums 文件（如 Android Studio、JetBrains、GitHub Release `SHA256SUMS`），必须校验通过才允许进入安装阶段；校验失败立即中止并删除临时文件。
   - 若上游未提供校验文件，则在任务日志中明确记录「上游未提供 SHA-256，已通过文件头与压缩包完整性校验」。

### 6.2 分形态更新执行规范

#### A. `Directory` 目录型软件（Android Studio / JetBrains 等核心流程）
1. **解压到同挂载点临时目录**：在目标父目录创建 `<target>.coolview.staging.<pid>`（确保与目标目录同文件系统，`rename` 为真正的原子操作）。
2. **自动剥离单层顶层目录**：若解压结果仅包含单一顶层文件夹（例如 `android-studio/`），自动剥离该层，使内部文件（`bin/`、`lib/`、`product-info.json`）直接位于 staging 根目录。
3. **健康探针校验**：若规则配置了 `verify_entry`（如 `bin/studio` 或 `bin/studio.sh`），验证该文件存在且具备可执行权限；否则中止并清理 staging，**绝不触碰原目录**。
4. **用户自定义文件保留**：若规则声明了 `preserve_files`（如 `bin/studio64.vmoptions`、`bin/idea.properties`），在切换前将其从旧目录复制保留到新目录。
5. **原子切换与备份**：
   - 清理更早的旧备份 `<target>.coolview.bak`（若存在）。
   - 执行原子替换：`mv <target> <target>.coolview.bak && mv <staging> <target>`。
   - 权限自适应：目标父目录当前用户可写（如 `~/android-studio`）则直接执行；不可写（如 `/opt/android-studio`）则生成单条受控命令通过 `pkexec` 一次性提权执行。
6. **失败自动还原**：若第 5 步中任一步失败，立即将 `<target>.coolview.bak` 还原回 `<target>`。
7. **`.desktop` 同步**：若启动路径或图标路径发生变化，自动更新对应用户级 `.desktop` 文件（不覆盖系统级只读文件）。

#### B. `AppImage` 单文件便携应用
- 下载至同目录临时文件 -> `chmod +x` -> 备份旧文件为 `<file>.coolview.bak` -> 原子替换 -> 若文件名含版本号则同步更新 `.desktop` 中的 `Exec=` -> 写入 `managed_apps.json`。

#### C. `Binary` 单文件本地二进制
- 若下载包为压缩包，先解压并按 `binary_name` 定位 ELF 可执行文件 -> 校验可执行头 -> 备份旧二进制为 `<bin>.coolview.bak` -> 原子替换（`/usr/local/bin` 走 `pkexec`，`~/.local/bin` 免密）。

#### D. `DebPackage` / `RpmPackage` 侧载原生包
- 单次更新调用 `pkexec apt-get install -y --allow-downgrades ./pkg.deb`（或 `pkexec dnf install -y ./pkg.rpm`）。
- 批量更新多个 `.deb` 或 `.rpm` 时，**合并为单次包管理器命令**，避免弹出多次密码授权框。

#### E. `CargoCrate` 工具链
- 执行 `cargo install <crate> --locked`（保留当前环境变量与补全后的 `PATH`）。

### 6.3 一键回滚与备份清理
- 任何保留了 `.coolview.bak`（文件或目录）的更新项，在界面自动标记 `has_rollback_backup = true`，提供「一键回滚」按钮。
- 回滚逻辑：将当前损坏版本移至临时目录 -> 将 `.coolview.bak` 原子恢复回原路径 -> 删除临时目录 -> 刷新版本与 `.desktop`。
- 提供「清理更新备份」入口以释放大体积目录（如 Android Studio 旧版约 1~2 GB）的磁盘空间。

---

## 7. 系统源卸载三级安全防护规则（System Package Safety）

| 风险等级 | 判定条件 | UI 行为与交互要求 |
| :--- | :--- | :--- |
| **`Normal`（普通应用）** | 非关键包，且 `dry-run`（`apt-get -s remove` / `dnf --assumeno` / `pacman -R --print`）受影响包数量 `<= 5` 且不含受保护包 | 允许直接卸载，弹窗展示完整受影响包列表与命令预览 |
| **`Warning`（高风险警示）** | 属于桌面环境/驱动/音频/网络/引导相关组件（如 `plasma-*`、`kde-*`、`mesa*`、`nvidia-*`、`pipewire*`、`network-manager*`、`xorg*`、`wayland*`），**或 `dry-run` 影响超过 5 个包** | 标黄警示，弹窗列出全部将被连带移除的依赖包，**必须手动勾选「我已了解可能破坏桌面或系统功能」风险确认框**后才可解锁执行按钮 |
| **`CriticalLocked`（核心锁定）** | 操作系统基石组件（`systemd`、`libc6`、`glibc`、`apt`、`dpkg`、`dnf`、`rpm`、`pacman`、`sudo`、`polkit`、`dbus`、`openssh-server`、`bash`、`coreutils`、`grub*`、`shim*`）以及**当前正在运行的内核** `linux-image-$(uname -r)` | **禁止在 UI 直接卸载**，按钮锁定为「核心受保护 · 复制命令」，仅允许高级用户复制命令后在终端自行评估 |

**内核/驱动升级重启提醒**：当系统一键升级包含 `linux-image-*`、`linux-headers-*`、`nvidia-*`、`mesa*`、`systemd`、`dbus`、`firmware-*` 时，升级完成后在顶部展示「内核/驱动已更新，建议重启系统以生效」横幅。

---

## 8. 声明式更新规则 Schema（可扩展规则文件）

为支持未来零代码新增官方软件，Coolview 定义统一 TOML 规则格式：
- 内置规则：`crates/coolview-market/rules/builtin_rules.toml`
- 用户自定义覆盖规则：`~/.config/coolview/update_rules.d/*.toml`（同 `id` 优先覆盖内置规则）

### 8.1 规则字段定义

```toml
# 规则唯一标识（lowercase kebab-case）
id = "android-studio"
name = "Android Studio"
category = "dev_tools"            # ai_agents | dev_tools | browsers_net | productivity | media_creative | ...
target_kind = "directory"         # directory | appimage | binary | deb | rpm | cargo

[detect]
# 按顺序探测本地安装位置
desktop_ids = ["jetbrains-studio.desktop", "android-studio.desktop"]
search_dirs = ["/opt/android-studio", "~/android-studio", "~/.local/opt/android-studio", "~/Applications/android-studio"]
version_source = "product_info_json"   # product_info_json | build_txt | package_json | version_file | dpkg | rpm | filename | cli
version_file = "product-info.json"
verify_entry = "bin/studio"            # 兼容回退 ["bin/studio", "bin/studio.sh"]

[provider]
kind = "vendor_feed"                   # github_release | gitlab_release | vendor_feed | redirect_url | crates_io | manual_download
adapter = "android_studio"             # 内置适配器名，或 "json_feed" / "html_regex"
channel = "release"                    # release | beta | canary
homepage = "https://developer.android.com/studio"

[install]
archive_format = "tar.gz"              # tar.gz | tar.xz | tar.zst | zip | appimage | deb | rpm
strip_top_dir = true                   # 解压时自动剥离单一顶层目录
preserve_files = ["bin/studio64.vmoptions", "bin/idea.properties"]
require_sha256 = true                  # 上游提供 SHA-256 时强制校验
backup_for_rollback = true             # 保留 .coolview.bak
```

### 8.2 典型官方软件规则示例

```toml
# 示例 1：JetBrains RustRover（官方 Releases API + 目录原子替换）
[[rules]]
id = "jetbrains-rustrover"
name = "RustRover"
target_kind = "directory"

[rules.detect]
desktop_ids = ["jetbrains-rustrover.desktop"]
search_dirs = ["/opt/RustRover*", "~/Applications/RustRover*", "~/.local/opt/RustRover*"]
version_source = "product_info_json"
verify_entry = "bin/rustrover"

[rules.provider]
kind = "vendor_feed"
adapter = "jetbrains"
product_code = "RR"
channel = "release"

[rules.install]
archive_format = "tar.gz"
strip_top_dir = true
preserve_files = ["bin/rustrover64.vmoptions"]
require_sha256 = true
backup_for_rollback = true


# 示例 2：Discord（官方 302 重定向探测 + 侧载 DEB 升级）
[[rules]]
id = "discord"
name = "Discord"
target_kind = "deb"

[rules.detect]
package_names = ["discord"]
version_source = "dpkg"

[rules.provider]
kind = "redirect_url"
url = "https://discord.com/api/download?platform=linux&format=deb"
version_regex = "discord-([0-9]+\\.[0-9]+\\.[0-9]+)\\.deb"

[rules.install]
archive_format = "deb"
backup_for_rollback = false


# 示例 3：Telegram Desktop（GitHub Releases + 官方 tar.xz 目录替换）
[[rules]]
id = "telegram-desktop"
name = "Telegram Desktop"
target_kind = "directory"

[rules.detect]
desktop_ids = ["org.telegram.desktop.desktop", "telegramdesktop.desktop"]
search_dirs = ["/opt/Telegram", "~/Applications/Telegram", "~/.local/opt/Telegram"]
version_source = "cli"
version_args = ["--version"]
verify_entry = "Telegram"

[rules.provider]
kind = "github_release"
repo = "telegramdesktop/tdesktop"
asset_pattern = "tsetup.*.tar.xz"

[rules.install]
archive_format = "tar.xz"
strip_top_dir = true
backup_for_rollback = true


# 示例 4：闭源/无公开 API 软件（本地手动下载压缩包一键覆盖升级）
[[rules]]
id = "custom-vendor-tarball"
name = "Custom Official App"
target_kind = "directory"

[rules.detect]
search_dirs = ["~/Applications/CustomApp"]
version_source = "version_file"
version_file = "VERSION"

[rules.provider]
kind = "manual_download"
homepage = "https://example.com/download"

[rules.install]
strip_top_dir = true
backup_for_rollback = true
```

---

## 9. 可观测性与异常恢复规范

1. **实时流式日志**：所有下载、校验、解压、提权、包管理器输出都接入统一 `MarketTask` 终端流，自动清理 ANSI 控制码并持久化最近任务历史。
2. **优雅取消**：下载与长耗时任务支持随时取消，取消后自动清理未完成的临时文件与 staging 目录。
3. **异常重启自愈**：若应用在更新任务运行中异常退出，下次启动加载任务历史时自动将残留 `Running` 任务收敛为 `Cancelled`，不阻塞后续新任务。
4. **明确错误分级**：区分「网络不可达 / 超时」、「GitHub API 限流（提示配置 Token）」、「SHA-256 校验失败」、「权限被拒绝（Polkit 取消）」、「目标目录被占用」，给出直接可执行的修复建议。
