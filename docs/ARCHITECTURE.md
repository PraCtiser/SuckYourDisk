# SuckYourDisk — Windows 移植架构与三阶段实现规范

> 本项目为开源项目 `kadaliao/suck-my-disk`（MIT License，v0.14.0）的 Windows 原生移植版。采用 **Tauri v2（WebView2 + React/TypeScript/Tailwind/Canvas）1:1 复刻原版 UI/UX + 自研 Rust 原生核心引擎 `disk-core`**，兼顾极低系统资源占用、轻量易用、实时反映硬盘变化与高安全性。

## 1. 核心目标与非功能指标
- **轻量化与低资源占用**：
  - 安装包体积：复用 Windows 10/11 系统 WebView2，核心二进制与前端保持精简。
  - 紧凑内存树：复刻 `CFastScan` 设计——`< 1 MiB` 小文件汇总进父目录不建独立节点；`node_modules`、`.git`、`.venv`、`__pycache__`、`.next`、`.build`、`target`、`Pods`、`obj` 等自动折叠为单节点；遍历时顺带在目录节点上打 `SM_M_*` 位标记，避免识别器二次遍历磁盘。
  - 托盘低内存模式：关闭主窗口时销毁 WebView2 窗口实例，仅保留 Rust 托盘与实时索引后台（目标常驻内存 15–35 MB，常驻 CPU < 1%）。
- **实时反映硬盘变化**：
  - Phase 1：普通权限 `ReadDirectoryChangesW` 实时监控 + 5s/20s/60s/`STALE` 分级冷却防风暴 + 原地树 patch。
  - Phase 2：可选轻量 Windows Service（`smd-helper`），支持 NTFS `$MFT` 极速扫描（3–10 秒）+ **NTFS USN Journal**（`UsnJournalID` + `NextUsn`）离线秒级追赶；无提权或非 NTFS 卷自动无感回退。
- **前端界面与原项目 1:1 保持一致**：
  - 严格对齐 `kadaliao/suck-my-disk` 的侧边栏导航分组、类别色系、数字排版（`tabular-nums` 圆角无衬线大号弹簧数字）、卡片与毛玻璃悬浮栏、Squarified Treemap Canvas、全窗口分段呼吸圆环清理执行页、时间线堆叠柱图与折线图、多卷/外接盘页、280px 托盘迷你面板、中英双语（默认跟随系统并支持切换）及浅色/深色主题。

## 2. 颜色与视觉 Design Tokens（严格对齐原版 `AppModel.swift` / `Views/*.swift`）

### 2.1 `ThingKind` 语义色板
| Kind | 中文名 | 英文名 | 语义主色（Light / Dark） | 图标语义 |
| --- | --- | --- | --- | --- |
| `project` | 项目 | Projects | Blue (`#007AFF` / `#0A84FF`) | Hammer |
| `media` | 渲染帧 / 作品 | Render Frames | Pink (`#FF2D55` / `#FF375F`) | Film |
| `devCache` | 开发缓存 | Dev Caches | Orange (`#FF9500` / `#FF9F0A`) | Package |
| `model` | 本地模型 | Local Models | Purple (`#AF52DE` / `#BF5AF2`) | Cpu |
| `largeFile` | 大文件 | Large Files | Brown (`#A2845E` / `#AC8E68`) | Scale |
| `app` | 已安装应用 | Applications | Indigo (`#5856D6` / `#5E5CE6`) | AppWindow |
| `appData` | 应用数据 | App Data | Teal (`#30B0C7` / `#40C8E0`) | Layers |
| `browser` | 浏览器 | Browsers | Cyan (`#32ADE6` / `#64D2FF`) | Shield / Hand |
| `system` | 系统 | System | Gray (`#8E8E93` / `#98989D`) | Info |
| `files`（容量条） | 你的文件 | Your files | Green (`#34C759` / `#30D158`) | — |

### 2.2 `Tier` 风险徽章
- `lossless`：无损 / lossless（Green `#34C759`）
- `regenerable`：可再生 / rebuildable（Blue `#007AFF`）
- `yours`：进回收站 / to Recycle Bin（Orange `#FF9500`）
- `erase`：永久清除 / erased for good（Red `#FF3B30`）
- `guide`：指引 / guide（Teal `#30B0C7`，不可勾选）

### 2.3 侧边栏导航结构（宽 220px，最小 200px）
- 顶部：`概览 / Overview`
- 分组「可以清理 / Reclaim」：`项目`、`渲染帧`、`开发缓存`、`本地模型`、`大文件`、`已安装应用`、`应用数据`
- 分组「隐私 / Privacy」：`浏览器`
- 分组「透视 / Explore」：`全盘`、`时间线`
- 分组「其他磁盘 / Other Disks」（本地数据盘如 D:/E: 与热插拔外接盘动态列出）
- 底部：设置入口 + 更新提示卡片 `UpdateCard`

## 3. Cargo Workspace 与前后端目录结构

```text
D:\AIGenerateAPP\SuckYourDisk\
├── Cargo.toml                  # workspace: crates/disk-core, crates/smd-cli, crates/smd-helper, src-tauri
├── package.json                # React 19 + TypeScript + Vite + Tailwind CSS v4 + lucide-react + @tauri-apps/api
├── src/                        # 1:1 复刻前端
├── src-tauri/                  # Tauri v2 宿主（IPC、托盘、低内存关窗销毁、thumb:// 协议、热插拔、更新）
└── crates/
    ├── disk-core/              # 核心引擎库（扫描、紧凑树、实时索引、识别器、安全执行器、SQLite 存储）
    ├── smd-cli/                # 独立 CLI `smd.exe`（共享索引与报告，支持 --json）
    └── smd-helper/             # Phase 2 可选 Windows Service（MFT/USN/提权卸载，受限 Named Pipe）
```

## 4. 三阶段交付边界与验收标准

### Phase 1（MVP）
1. **Rust `disk-core`**：
   - `models.rs`：完整的 `ThingKind`、`Tier`、`ReclaimAction`、`ReclaimItem`、`Thing`、`Report`、`VolumeInfo`、`LiveState`、`ScanProgress`、`CleanRunSnapshot` 等可序列化类型。
   - `tree.rs`：紧凑扁平树 `ScanTree`（`< 1 MiB` 聚合、折叠目录、27 个 `SM_M_*` 标记位、二进制索引快照 `SMDIDXW1` 持久化读写）。
   - `scanner/walker.rs`：多线程 Win32 高速遍历器（`\\?\` 长路径、物理占用优先、ReparsePoint/Junction/Symlink 零穿透、OneDrive 云占位符 `RECALL_ON_DATA_ACCESS`/`OFFLINE`/`CLOUD` 跳过不触发下载、后台低 I/O 优先级、实时进度回调与取消）。
   - `live/mod.rs` + `live/rdcw.rs`：`ReadDirectoryChangesW` 实时监听 + `LiveIndex` 三段式无锁 patch + 5s/20s/60s/`STALE` 分级冷却防风暴。
   - `activity.rs`：真实活跃度（Claude Code、Codex、pi、PowerShell PSReadLine、Git Bash、Recent）。
   - 6 大核心识别器 + `Planner`：项目（含 `git check-ignore` 与恢复命令）、开发缓存（uv/npm/pnpm/bun/yarn/pip/cargo/nuget/gradle/maven/scoop/winget/Docker VHDX）、本地模型（Ollama/HF/ModelScope/LM Studio）、大文件（含 NTFS `Zone.Identifier` 下载来源读取）、应用数据只读指引（WeChat/QQ/Feishu/Chrome/Notion/MobileSync）、系统核算（`$Recycle.Bin`、`hiberfil.sys`、`pagefile.sys`、`swapfile.sys`、`SoftwareDistribution`、`WinSxS`、不可访问差值）。
   - `reclaim/`：安全守卫（禁止目录、符号链接拒绝、fail-closed `git ls-files`）、Windows Restart Manager 占用检测 + `(PID, create_time)` 防 PID 复用、Win32 删除、`IFileOperation` 移入回收站、工具命令执行、可中断清理与 SQLite `journal` 记录。
   - `store.rs`：SQLite `smd.sqlite`（`history`、`volume_history`、`thing_history`、`journal`）+ 报告缓存。
2. **`smd-cli`（`smd.exe`）**：支持 `scan`、`status`、`things`、`clean`（支持 `--dry-run`）、`volumes`、`history` 与 `--json` 输出。
3. **Tauri v2 + React 前端**：1:1 复刻侧边栏、首次扫描页、概览页、分类列表页、Squarified Treemap Canvas 全盘页、确认弹窗（5 分组）、全屏分段呼吸圆环清理执行页、状态胶囊、设置弹窗、中英双语、浅色/深色主题、`--demo` 演示数据模式、`SHOpenFolderAndSelectItems` 资源管理器定位、`thumb://` 原生缩略图协议。
4. **验收**：`cargo test --workspace` 全绿、`npm run build` & `tsc --noEmit` 全绿、`cargo check --workspace` 全绿、`smd.exe --help` 与 demo/单测可运行。

### Phase 2（极速与实时完全体）
1. **NTFS MFT 极速扫描引擎 (`scanner/mft.rs`)**：利用 `FSCTL_GET_NTFS_VOLUME_DATA` + `FSCTL_ENUM_USN_DATA`（与底层 NTFS 元数据读取）高速建树；无管理员权限或非 NTFS 自动无缝降级至 `walker.rs`。
2. **NTFS USN Journal 离线追赶 (`live/usn.rs`)**：读取 `FSCTL_QUERY_USN_JOURNAL` / `FSCTL_READ_USN_JOURNAL`，持久化 `(volume_guid, usn_journal_id, next_usn)`，重启时毫秒级重放离线变更；日志回绕/ID 变更自动触发全盘重扫。
3. **NTFS 硬链接共享精确核算 (`scanner/shared.rs`)**：通过 `GetFileInformationByHandleEx(FileIdInfo)` + `NumberOfLinks` 去重并实现 `SharedAccounting` 精确净可释放集合求交（重点覆盖 `uv cache` ↔ `.venv` 与 `WinSxS`）。
4. **可选轻量 Windows Service (`crates/smd-helper`)**：支持作为 Windows Service 或受限按需提权助手运行，通过 DACL 限权 Named Pipe（`\\.\pipe\SuckYourDiskHelper`）提供只读 MFT/USN 桥接与受检提权操作；内置安全校验与安装/卸载/状态查询命令；设置页提供一键状态展示与控制。
5. **低内存托盘与多卷热插拔**：
   - 关闭主窗口时销毁 WebView2 窗口仅保留 Rust 托盘常驻（可在设置中切换），托盘单击弹出 280px 1:1 `TrayPanel` 迷你面板；
   - 监听 Windows `WM_DEVICECHANGE` 实现外接盘热插拔检测 + 多本地分区（C:/D:/E:）统一独立索引与 `ExternalDiskView`（可以清理 / 方块图切换）。
6. **验收**：`cargo test --workspace`、`cargo build --workspace`（含 `smd-helper.exe`、`smd.exe`、`suck-your-disk.exe`）、`npm run build` 全部通过。

### Phase 3（深度生态补齐）
1. **已安装应用识别与安全卸载 (`recognizers/apps.rs`)**：扫描 `HKLM/HKCU`（含 `WOW6432Node`）Uninstall 注册表 + MSIX/Appx + 常见绿色软件目录，关联 `LocalAppData`/`RoamingAppData`/`ProgramData`；提供“仅清缓存”与“标准卸载（调官方卸载器/Appx API + 残留移入回收站）”双档，自动跳过运行中应用并标明风险警告。
2. **浏览器隐私清理 (`recognizers/browsers.rs`)**：支持 Chrome / Edge / Brave / Arc / Vivaldi / Opera / Firefox；只读 `immutable=1` 统计历史/下载/Cookie/表单/会话条数；清理时检测后台常驻进程，采用 `BEGIN EXCLUSIVE` + `PRAGMA secure_delete = ON` + `VACUUM` 精准擦除，严禁触碰密码/书签/地址/银行卡/扩展。
3. **渲染帧序列识别 (`recognizers/media_frames.rs`)**：纯 Rust 读取图片尺寸与 EXIF 排除相机连拍；解析附近 MP4/MOV/MKV 视频容器时长与帧率，按帧数 ≈ 时长×帧率（误差 ≤ 3 帧或 0.5%）判定已成片，仅匹配到成片时预选直接删除，否则默认进回收站。
4. **时间线每日追踪 (`TimelineView.tsx` + `store.rs`)**：每日快照入 SQLite（`history` + `thing_history`），前端 1:1 实现可点击切换日期的每日堆叠柱状图、可用空间折线图与当日逐项增长对比折叠明细。
5. **自动更新与完整验收**：GitHub Releases 检查更新（含 SHA256 校验与安装触发、`UpdateCard` 侧边栏提示与设置页开关）、完整中英双语校对、全量单元/集成测试与 Release 构建验收。
