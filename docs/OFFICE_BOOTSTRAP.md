# VirtualTCU 办公室笔记本开发环境一键部署指南

本文档面向 **办公室电脑上的 Antigravity（以及开发者本人）**，用于在新电脑上一次性完成 `fh6-virtual_tcu`（Rust 后端 + Vue Dashboard + Electron 桌面壳）所需全部 SDK、工具链、依赖安装与验证。

---

## 0. 给办公室 Antigravity 的执行指令

如果你是办公室电脑上新会话的 Antigravity，当用户向你提供本文件与项目目录时，请按顺序自动完成以下操作（遇到需要安装系统软件/管理员权限或外网下载时，按权限策略申请用户批准后执行）：

1. 检查本项目根目录（`fh6-virtual_tcu`）是否位于无空格纯英文路径，并验证 `git status` 与 `git remote -v`（确认 `upstream` 的 push 为 `DISABLED`，避免向只读第三方上游误推送）。
2. 检查并补齐必备 SDK：`Git`、**Visual Studio Build Tools（C++ 桌面开发工具链）**、**Rust（`stable-x86_64-pc-windows-msvc`）**、**Node.js 24 LTS**、**pnpm `10.33.0`**（Python 3.12+ 仅作可选）。
3. 刷新环境变量后在 `fh6-virtual_tcu` 根目录安装依赖并构建验证：
   - `pnpm.cmd install`（如 Electron 下载缓慢或失败，使用国内镜像重试并校验 `node_modules\electron\dist\electron.exe` 与无 BOM `path.txt`）
   - `pnpm.cmd build:dashboard`
   - `cargo test --manifest-path backend-rs/Cargo.toml`（预期 `29/29` 零警告通过）
   - `pnpm.cmd test:ui`（预期 `3/3` 通过）
   - `pnpm.cmd --filter virtual-tcu build`
   - `cargo build --manifest-path backend-rs/Cargo.toml`
4. 对生成的调试版 `backend-rs/target/debug/VirtualTCU.exe` 执行 `--backend-only` 冒烟测试（确认 `HTTP 200` 与 `stdin` 发送 `shutdown\n` 优雅退出），最后向用户报告就绪状态。

---

## 1. 解压与目录准备

将迁移压缩包 `VirtualTCU_Rust_Office_Migration.zip` 解压到**纯英文、无空格**路径，例如：
- `D:\Projects\VirtualTCU_Rust\`（解压后项目根为 `D:\Projects\VirtualTCU_Rust\fh6-virtual_tcu`）

然后在办公室电脑打开 **Antigravity**，将项目目录指向 `D:\Projects\VirtualTCU_Rust\fh6-virtual_tcu`（或上层 `VirtualTCU_Rust`）。

---

## 2. Git 只读上游安全隔离说明（必读）

本项目源自第三方公开仓库 `https://github.com/DistantSK/fh6-virtual_tcu.git`（基础提交 `7766026`，当前本地分支 `feat/rust-backend`），你**没有该上游仓库的写入/发布权限**。

迁移压缩包已在 `.git/config` 中做过安全隔离：
- `origin` 已重命名为 `upstream`（仅保留拉取地址）
- `upstream` 的推送地址已设为 `DISABLED`

请在办公室机器先确认：
```powershell
git remote -v
git branch -vv
```
预期输出类似：
```text
upstream  https://github.com/DistantSK/fh6-virtual_tcu.git (fetch)
upstream  DISABLED (push)
* feat/rust-backend 7766026 ...
```

### 日常 Git 规则
- **本地保存进度**：可以正常 `git add` / `git commit` 到本地 `feat/rust-backend` 分支（`backend-rs/.gitignore` 与根目录 `.gitignore` 已忽略 `target/`、`node_modules/`、`release/` 与运行数据）。
- **如需多设备同步**：请在 GitHub / Gitee 建一个**你自己的私有仓库**，然后绑定为新的 `origin`：
  ```powershell
  git remote add origin https://github.com/<你的用户名>/<你的私有仓库>.git
  git push -u origin feat/rust-backend
  ```
- **绝对禁止运行 `pnpm release`**：`apps/electron/package.json` 中的 `release` 脚本带 `--publish always`，会尝试向 `DistantSK/fh6-virtual_tcu` 发布。本地打包永远使用 `--publish never`。

---

## 3. 必备开发环境 SDK 安装（Windows x64）

先执行环境探测脚本，查看办公室电脑当前缺少哪些组件：
```powershell
git --version
node -v
pnpm.cmd -v
rustc --version
cargo --version
Get-ChildItem "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -ErrorAction SilentlyContinue
```

按以下顺序补齐缺失组件（建议均安装至默认路径）：

### 3.1 Git for Windows
若 `git --version` 不存在：
```powershell
winget install -e --id Git.Git
```

### 3.2 Visual Studio 2022 Build Tools（Rust MSVC 链接器必备）
Rust 在 Windows 上编译需要 MSVC 链接器（`link.exe`）与 Windows SDK。若未安装 Visual Studio（含「使用 C++ 的桌面开发」工作负载）：
```powershell
winget install -e --id Microsoft.VisualStudio.2022.BuildTools --override "--wait --quiet --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```
> 若办公室网络下静默安装受限，可从微软官网下载 Visual Studio Build Tools 安装器，勾选 **「使用 C++ 的桌面开发」**（默认勾选项即可）。

### 3.3 Rust 工具链（`stable-x86_64-pc-windows-msvc`）
若 `rustc --version` 不存在：
```powershell
winget install -e --id Rustlang.Rustup
```
安装完成后重开终端（或将 `$env:USERPROFILE\.cargo\bin` 加入当前 `PATH`），确认默认工具链为 MSVC：
```powershell
rustup toolchain install stable-x86_64-pc-windows-msvc
rustup default stable-x86_64-pc-windows-msvc
rustc --version
cargo --version
```

### 3.4 Node.js 24 LTS + pnpm 10.33.0
本项目 `.node-version`、`.nvmrc` 与 `package.json` 均指定 **Node 24**（`>=24.0.0`）和 **pnpm `10.33.0`**。
> **强烈建议安装 Node.js 24 LTS（而非 Node 26）**：在 Node 26 下 `electron@42.2.0` 的 `install.js` 内置 `extract-zip` 会提前退出，Node 24 LTS 可一次正常安装。

若本机不是 Node 24.x：
- 方式 1（winget 指定版本，或从 `https://nodejs.org/` 下载 **24.x LTS Windows Installer `.msi`**）：
  ```powershell
  winget install -e --id OpenJS.NodeJS.LTS
  ```
  > 注：如果执行时 `OpenJS.NodeJS.LTS` 已经升级到高于 24 的主版本，请改用 `https://nodejs.org/dist/latest-v24.x/` 下的 `node-v24.*-x64.msi` 安装包。
- 启用 Corepack 并激活锁定的 pnpm 版本：
  ```powershell
  corepack enable
  corepack prepare pnpm@10.33.0 --activate
  node -v
  pnpm.cmd -v
  ```
  > PowerShell 默认执行策略可能会拦截 `pnpm.ps1`，命令行统一使用 **`pnpm.cmd`** / **`npm.cmd`**。

### 3.5 Python 3.12+（可选）
仅当需要运行遗留 Python `pytest` 或通过 `TCU_BACKEND=python` 对比原版行为时才需要；纯 Rust 后端 + Vue + Electron 开发与打包**不依赖 Python**。

---

## 4. 项目依赖安装与全链路验证

在项目根目录 `fh6-virtual_tcu` 执行：

### 4.1 安装 Node / Electron 依赖
```powershell
pnpm.cmd install
```
若办公室网络访问 GitHub Releases 较慢导致 Electron 二进制下载失败，可切换镜像重试：
```powershell
$env:ELECTRON_MIRROR = "https://npmmirror.com/mirrors/electron/"
pnpm.cmd install
```
验证 Electron 二进制是否就绪：
```powershell
Test-Path "node_modules\electron\dist\electron.exe"
Get-Content "node_modules\electron\path.txt"
```
> 若因 Node 版本异常导致 `node_modules\electron\dist` 缺失，但缓存 zip 已存在，可将缓存 zip 解压至 `node_modules\electron\dist` 并用无 BOM UTF-8 写入 `electron.exe` 到 `node_modules\electron\path.txt`。

### 4.2 构建前端 Dashboard 与 Electron 壳
```powershell
pnpm.cmd build:dashboard
pnpm.cmd test:ui
pnpm.cmd --filter virtual-tcu build
```
预期结果：
- `virtual_tcu\web\dist\index.html` 生成成功
- `test:ui` 输出 **3/3 pass**
- `apps\electron\out\` 构建成功

### 4.3 拉取 Crate 依赖、运行 Rust 全部测试并编译 Debug 后端
首次执行 `cargo test` 时需要联网拉取 `backend-rs/Cargo.lock` 锁定的 crates（之后即可完全 `--offline` 构建）：
```powershell
cargo test --manifest-path backend-rs/Cargo.toml
cargo build --manifest-path backend-rs/Cargo.toml
```
预期结果：
- 4 组测试套件（`phase1_foundation` 9 + `phase2_pipeline_and_input` 6 + `phase3_tcu_regressions` 10 + `phase4_webserver_and_e2e` 4）**29/29 零警告通过**
- 生成 `backend-rs\target\debug\VirtualTCU.exe` 与 `backend-rs\target\debug\tcu-replay.exe`

---

## 5. 办公室无游戏环境下的常用开发/调试命令

1. **启动桌面开发版（Electron + Rust 调试版后端）**：
   ```powershell
   pnpm.cmd dev:electron
   ```
2. **仅启动 Rust 后端与 Web UI（浏览器访问 `http://127.0.0.1:8765`）**：
   ```powershell
   .\backend-rs\target\debug\VirtualTCU.exe
   ```
3. **离线回放遥测日志（无需 Forza Horizon 6）**：
   ```powershell
   cargo run --offline --bin tcu-replay --manifest-path backend-rs/Cargo.toml -- --help
   ```
4. **本地编译正式发行版并打包 Windows 安装包（务必带 `--publish never`）**：
   ```powershell
   cargo build --release --offline --manifest-path backend-rs/Cargo.toml
   pnpm.cmd build:dashboard
   pnpm.cmd --filter virtual-tcu build
   pnpm.cmd exec electron-builder --win --publish never --config electron-builder.yml
   ```
   产物位于 `apps\electron\release\VirtualTCU-13.10.2-win64.exe` 与 `VirtualTCU-13.10.2-win64.zip`。

---

## 6. 给办公室 Antigravity 的开箱 Prompt 模板

解压并用 Antigravity 打开 `fh6-virtual_tcu` 目录后，直接复制下面这段话发送即可：

```text
@docs/HANDOVER.md @docs/OFFICE_BOOTSTRAP.md
我已把项目迁移到办公室笔记本上。请严格按照 docs/OFFICE_BOOTSTRAP.md 检查本机环境、安装缺失的开发 SDK（Rust MSVC 工具链、VS C++ Build Tools、Node.js 24 LTS、pnpm 10.33.0 等），确认 git remote 处于只读上游安全隔离状态，然后完成依赖安装、全量测试（Rust 29/29 + UI 3/3）和开发构建验证。准备完成后告诉我结果，我们继续开发。
```
