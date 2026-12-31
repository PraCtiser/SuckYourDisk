# SuckYourDisk

面向 Windows 的轻量级实时磁盘空间分析与安全清理工具（桌面端 + 同源 CLI + 可选极速 MFT/USN 索引服务）。

A lightweight, real-time disk usage analyzer and safe cleanup tool for Windows — built with **Rust + Tauri v2 (WebView2) + React/TypeScript**.

> [!WARNING]
> **Vibe Coding 风险提示 / Vibe Coding Disclaimer**
>
> 本项目是一个 **Vibe Coding（AI 辅助编程）项目**。尽管内置了多道安全守卫与自动化测试，但磁盘扫描、文件清理与软件卸载属于涉及本机数据的敏感操作，仍可能存在未覆盖的边界场景、识别误差或系统兼容性风险。
> - 执行任何清理或卸载前，请务必在确认列表中仔细核对目标路径、操作类型与恢复命令，并做好重要数据备份；
> - 建议先使用 `--demo` 演示模式或只读扫描熟悉界面与识别结果；
> - **非常欢迎提交 [Issue](https://github.com/PraCtiser/SuckYourDisk/issues) 反馈 Bug、误判场景或功能建议，也欢迎 PR 共同完善本项目！**
>
> *English Note*: This project is developed via **Vibe Coding (AI-assisted coding)**. While multiple safety guards and automated tests are in place, disk cleanup and uninstallation are sensitive operations and may still contain edge-case bugs or unexpected behavior. Always review every item carefully before confirming cleanup and keep backups of important data. Feedback, bug reports, and suggestions are warmly welcomed via [GitHub Issues](https://github.com/PraCtiser/SuckYourDisk/issues)!

---

## 与原项目的关系与致谢 / Upstream Relationship & Acknowledgments

本项目是开源 macOS 项目 **[`kadaliao/suck-my-disk`](https://github.com/kadaliao/suck-my-disk)**（MIT License，Copyright © 2026 Kada Liao）的**独立社区 Windows 移植版**。

- **独立性声明**：本仓库由社区独立开发与维护，**与原仓库作者无官方隶属或背书关系**。
- **实现差异**：由于原项目为 100% 原生 macOS（SwiftUI + Swift 6 + C / `getattrlistbulk` / `FSEvents`）应用，本项目未直接复制其 macOS 原生代码，而是在充分尊重并沿用原项目产品哲学、语义识别体系、诚实净释放核算、多道安全守卫与 1:1 界面交互设计的基础上，针对 Windows 平台（Win32 / NTFS `$MFT` / USN Journal / `ReadDirectoryChangesW` / Restart Manager / Registry & MSIX / `IFileOperation` / WebView2）从零原生重写。
- **开源协议**：与原项目保持一致，采用 **MIT License**（见 [`LICENSE`](./LICENSE)），并在 [`NOTICE`](./NOTICE) 中完整保留对原项目与原作者的致谢与独立声明。

> **English Note**: SuckYourDisk is an independent, community-maintained Windows native port inspired by [`kadaliao/suck-my-disk`](https://github.com/kadaliao/suck-my-disk) (MIT License, Copyright © 2026 Kada Liao). It is not affiliated with or officially endorsed by the upstream author. All Windows engine, service, CLI, and Tauri/React UI code in this repository is rewritten from scratch for Windows.

---

## 核心特性 / Key Features

- **极速紧凑扫描与实时增量更新**
  - 紧凑扁平内存树（`< 1 MiB` 小文件聚合、`node_modules`/`.git`/`.venv`/`target` 等目录自动折叠、27 位目录特征标记、`SMDIDXW1` 二进制索引快照）。
  - 双扫描引擎：普通权限下使用多线程 `\\?\` 长路径安全遍历器（自动跳过 Junction/Symlink 防死循环、保护 OneDrive 云占位符不触发下载）；配合可选轻量 Windows Service（`smd-helper`）支持 **NTFS `$MFT` 极速扫描**与 **NTFS USN Journal 离线秒级追赶**；无提权或非 NTFS 卷自动回退 `ReadDirectoryChangesW` 实时更新。
- **9 大语义识别与诚实净释放核算**
  - **项目产物**：自动识别 Git/清单项目与沉睡状态（结合 Claude Code / Codex / pi / PowerShell / Git Bash / Recent 活跃度），精准标注恢复命令（`pnpm install`、`uv sync`、`cargo build` 等）。
  - **开发缓存与本地模型**：uv / npm / pnpm / bun / yarn / pip / Cargo / NuGet / Gradle / Maven / Scoop / Winget / Docker WSL2 VHDX，以及 Ollama / Hugging Face / ModelScope / LM Studio。
  - **硬链接共享精算**：基于 NTFS `FileIdInfo` + `NumberOfLinks` 精确核算净可释放空间（避免 `uv cache` ↔ `.venv` 虚报）。
  - **大文件与渲染帧序列**：大文件读取 NTFS `Zone.Identifier` 下载来源；纯 Rust 解析 JPEG/PNG EXIF 排除相机连拍，并解析 MP4/MOV/MKV/WebM 匹配成片视频。
  - **Windows 应用识别与安全卸载**：扫描 `HKLM`/`HKCU` Uninstall 注册表与 MSIX/Appx，提供“仅清缓存”与“标准卸载（兼容 UAC、Job Object 子进程等待与残留数据移入回收站）”双档。
  - **默认隐私保护的浏览器清理**：默认全盘扫描仅统计内存树中的缓存体积，**绝不自动访问 Cookies/历史记录数据库**；仅在用户于「浏览器」页显式点击「扫描浏览器记录」后才以只读 `immutable=1` 统计，擦除时严格保护密码（`Login Data`）、书签、银行卡/地址与扩展。
- **多道安全守卫执行器**
  - 系统目录、同步根目录、密钥与 `.git` 禁删保护；符号链接/Junction 拒绝；项目产物删除前 `git ls-files` 二次校验（fail-closed）；Windows Restart Manager 占用检测；`IFileOperation` 移入回收站；支持随时中止并实测释放空间。
- **1:1 克制界面与低内存托盘模式**
  - 概览、分类列表、Bruls-Huizing-van Wijk Squarified Treemap 全盘方块图、5 类堆叠时间线趋势、多分区/外接盘热插拔（`WM_DEVICECHANGE`）、5 分组清理确认与全窗口呼吸圆环执行页。
  - 复刻低内存托盘模式：关闭主窗口时可销毁 WebView2 仅保留 Rust 托盘与实时后台，单击托盘弹出 280px 迷你面板。
- **同源命令行工具 `smd`**
  - 共享核心引擎与本地索引快照，支持 `--json` 输出供脚本与 AI Agent 调用。

---

## 目录结构 / Project Structure

```text
SuckYourDisk/
├── crates/
│   ├── disk-core/     # 核心 Rust 引擎（扫描、MFT/USN、硬链接精算、9 大识别器、安全执行器、SQLite 存储）
│   ├── smd-cli/       # 同源 CLI 工具 (smd.exe)
│   └── smd-helper/    # 可选轻量 Windows Service (smd-helper.exe，受限 DACL Named Pipe)
├── src-tauri/         # Tauri v2 桌面宿主（异步 IPC、托盘低内存、thumb:// 协议、热插拔监听）
├── src/               # React 19 + TypeScript + Tailwind CSS + HTML5 Canvas 前端
└── docs/
    └── ARCHITECTURE.md
```

---

## 本地构建与运行 / Build & Run

### 环境要求
- Windows 10 / 11 (x64) + WebView2 Runtime（系统通常已内置）
- Rust Toolchain (`x86_64-pc-windows-msvc`, 1.85+)
- Node.js 20+ & npm

### 构建步骤

```powershell
# 1. 安装前端依赖并构建静态资源
npm install
npm run build

# 2. 运行全量测试（Rust + 前端 Squarify 算法）
cargo test --workspace
node --test src/lib/squarify.test.mjs

# 3. 编译 Release 产物
cargo build --workspace --release
```

编译产物位于 `target\release\`：
- `suck-your-disk.exe` — 桌面主程序（可加 `--demo` 进入零写盘演示模式）
- `smd.exe` — 命令行工具（`smd.exe --help`、`smd.exe volumes --json`、`smd.exe things --json`）
- `smd-helper.exe` — 可选 MFT/USN 索引服务（管理员权限运行 `smd-helper.exe install` 安装，`smd-helper.exe uninstall` 卸载）

---

### Windows 多工作区构建

在仓库根目录运行下列可选命令。无需改动全局配置，CI 和常规开发仍可直接使用 `npm ci`、`npm run build` 和 Cargo。

| 命令 | 用途 |
| --- | --- |
| `node tools/workspace.mjs test` | 构建前端并运行 `cargo test --workspace --locked` |
| `node tools/workspace.mjs frontend` | 仅构建前端，输出到当前工作区的 dist |
| `node tools/workspace.mjs cargo build --locked --workspace --release` | 复用 Rust 构建缓存，可将 cargo 后的参数换成其他 Cargo 命令 |
| `node tools/workspace.mjs archive <附件目录>` | 按当前 package.json 版本和 SHA256SUMS.txt 校验 NSIS、MSI、便携 ZIP 并归档到主工作区 releases/v版本号，已有同名文件必须一致 |

脚本通过 Git 公共目录定位主工作区。主工作区在 D 盘时，Cargo 下载缓存和构建输出都在 D 盘的项目 .cache 下。串行任务使用 target/shared，并发任务使用独立的 parallel-N 目录。每个任务占用一个 .busy 文件，异常中止后先核对其中的 PID、工作区和子进程，确认退出后才移除对应标记。同一个工作区的 dist 只允许一个构建写入。

前端按 package.json、package-lock.json、Node 版本、平台、架构和 NODE_ENV 分组。首次运行用 npm ci 安装，后续在同一依赖目录下创建临时副本，通过 Node 的父目录解析复用依赖。主工作区同卷时使用项目 .cache，其他工作区使用同卷的 %LOCALAPPDATA%/SuckYourDisk-build。构建成功或报错后移除本次临时副本，保留依赖和 dist。此模式仅复制前端输入，Tailwind 扫描范围可能与完整仓库不同。正式发布仍使用完整检出的标准构建流程。

## License

MIT License — see [`LICENSE`](./LICENSE).
