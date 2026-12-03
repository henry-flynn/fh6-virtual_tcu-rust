# Virtual TCU Rust

原项目说明 —— https://github.com/Forza-Love/fh6-virtual_tcu/blob/main/README.zh-CN.md  
修改版项目说明 —— https://github.com/DistantSK/fh6-virtual_tcu/blob/main/README.md

---

面向《极限竞速：地平线 6》（Forza Horizon 6）的外部自适应手自一体变速箱控制器。本项目基于 DistantSK 的修改版（v13.10.2）Python 源码开发，使用 **纯 Rust 后端 + 原生 Windows GUI / Win32 悬浮窗** 彻底重构，兼具极低内存占用、单文件开箱即用与可选内嵌 Web 遥测仪表盘。

## 本项目相比原项目和修改版项目的改动点

### 1. 架构与原生客户端重构
- **纯 Rust 后端 + 原生桌面界面**：移除 Python 运行时与 Electron 桌面壳，后端逻辑（`backend-rs`）与原生界面（`desktop-rs`，基于 `egui` + `Win32 API` + `tiny-skia`）编译为单个原生 EXE（`Virtual_TCU_Rust.exe`）。
- **极低资源占用**：采用只读文件共享映射加载系统字体并定期裁剪冷页面，常驻私有工作集内存由原 Electron 架构的约 100 MB 大幅降至 **~21–30 MB**；单文件体积约 **8.6 MB**（NSIS 安装包约 **3.0 MB**）。
- **Win32 原生悬浮窗与系统托盘**：使用分层窗口渲染高 DPI 透明 HUD 悬浮窗，支持拖拽定位、一键穿透点击与托盘右键菜单同步退出，主窗口关闭或最小化后自动收入托盘。

### 2. 核心算法继承与输入精简
- **完整保留换挡与学习核心**：原封不动继承修改版的 60 Hz 遥测闭环、按车学习（齿比、功率曲线、牵引力交叉点、`F7` 停车重测断油转速、变速箱自动探测与降档补油）。
- **移除 vJoy，专注键盘注入与 UDP 转发**：删除 vJoy 输入支持，保留零冲突键盘换挡注入（默认 `E` 升挡 / `Q` 降挡）与多目标 UDP 遥测转发。

### 3. 配置隔离与交互细节改进
- **独立用户数据目录**：配置、车辆档案与日志保存在独立的 **`%APPDATA%\Virtual_TCU_Rust\`**（包括直运行 Release 单文件与安装版），避免与旧版 Python / Electron 遗留的 `%APPDATA%\VirtualTCU` 配置互相覆盖。
- **离合辅助默认关闭**：`feat_clutch_assist` 初始默认值为关闭（`false`），启动时 HUD 同步显示灰色 `CLUTCH OFF`。
- **窗口焦点热键 + 防抖**：在全局 `WH_KEYBOARD_LL` 钩子之外接入主窗口内快捷键监听与 400 ms 共享防抖，解决焦点在主窗口上时 `F7`/`F8`/`F9`/`F10` 无响应的问题（输入文本或组合键时自动避让）。

### 4. 新增可选本机 WEB 遥测（默认关闭）
- **独立「WEB 遥测」选项卡**：位于「高级」与「日志」之间，默认关闭服务（不创建后台 Tokio 线程、不占用端口），需要时可一键开启。
- **仅限本机安全输出**：去除局域网 `0.0.0.0` 监听模式，仅绑定 `127.0.0.1`（端口默认 `8765`，支持 `1024–65535` 热修改），界面直接展示访问链接、WebSocket 路径与一键复制按钮。
- **单文件内嵌前端 + 窗口等比缩放**：编译期自动将 Vue 仪表盘打包产物内嵌进主程序（无外部目录依赖）；Web 仪表盘页面支持随浏览器窗口大小等比例缩放，始终保持完整的左/中/右三栏布局不折叠、不裁切。

---

## 下载与使用

- **系统要求**：Windows 10 / 11（x64）。如游戏以管理员权限运行，请同样以管理员权限运行本程序以确保全局键盘注入生效。
- **下载**：前往 [Releases](https://github.com/henry-flynn/fh6-virtual_tcu-rust/releases) 下载：
  - `Virtual_TCU_Rust_v1.0.0_Setup.exe`：标准 Windows 安装程序（含开始菜单/桌面快捷方式与卸载项，卸载时保留 `%APPDATA%\Virtual_TCU_Rust` 数据）；
  - `Virtual_TCU_Rust.exe`：绿色便携单文件版本。
- **游戏内设置（Forza Horizon 6）**：
  1. 在游戏 **设置 → HUD 与游戏选项** 中开启 **数据输出（Data Out）**；
  2. 目标 IP 填 `127.0.0.1`，目标端口填 **`5555`**（需与程序「高级」页的遥测 UDP 端口一致）。
- **常用全局热键**：
  - `F9`：切换驾驶模式（日常 / 赛道 / 漂移 / 越野 / 手动）
  - `F7`：停车状态下重置当前车型学习档案并自动测算断油转速
  - `F8`：手动保存融合遥测快照
  - `F10`：切换离合辅助开关

---

## 从源码编译

### 环境要求
- **Rust**：MSVC 工具链（`stable-x86_64-pc-windows-msvc`）
- **Node.js ≥ 24** & **pnpm ≥ 10.33.0**（用于构建内嵌的 Web 仪表盘页面）
- **NSIS 3.x**（可选，仅构建 Windows 安装包时需要）

### 编译步骤
```powershell
# 1. 安装前端依赖并构建 Web 仪表盘产物到 web-dist/
pnpm install
pnpm typecheck
pnpm build:dashboard

# 2. 运行 Rust 单元测试与集成测试
cargo test --manifest-path backend-rs/Cargo.toml
cargo test --manifest-path desktop-rs/Cargo.toml

# 3. 编译 Release 单文件（输出至 desktop-rs\target\release\Virtual_TCU_Rust.exe）
cargo build --release --manifest-path desktop-rs/Cargo.toml

# 4.（可选）打包 Windows 安装程序
makensis /V3 packaging\Virtual_TCU_Rust.nsi
```

---

## 仓库结构

```text
.
├── backend-rs/          # Rust 核心库（UDP 遥测、换挡与学习算法、日志、可选 Web 服务）
├── desktop-rs/          # Rust 原生桌面 GUI + Win32 托盘与透明 HUD 悬浮窗
├── apps/dashboard/      # Vue 3 Web 遥测仪表盘源码（构建后内嵌进桌面端 EXE）
├── packages/            # Web UI 共享组件与类型定义（shared / ui）
├── packaging/           # NSIS Windows 安装脚本（Virtual_TCU_Rust.nsi）
├── .github/workflows/   # GitHub Actions 自动 CI 测试与 Tag Release 发布工作流
└── LICENSE              # GNU Affero General Public License v3.0
```

---

## 声明与致谢

- 原始项目作者：[Quirrel-zh](https://github.com/Quirrel-zh)
- 牵引力交叉升档算法作者：[qq00qq00](https://github.com/qq00qq00)
- 变速箱类型自动检测 & 降档补油更新作者：[DistantSK](https://github.com/DistantSK)
- Rust 改写工程作者：[henry-flynn](https://github.com/henry-flynn)
- 前/后端架构设计、代码实现、内存与交互优化由 **Google Antigravity** 完成。

本项目遵循 [GNU AGPL-3.0](LICENSE) 开源许可证发布。

本工具完全基于遥测数据，不读取、不修改、不注入任何游戏进程内存。<br>
本项目代码完全由 Google Antigravity 构建，本人一行代码也没写，如果给你 OS 干炸了或者游戏封号了请详询 Google。<br>
本人职业不是开发，不会经常维护 github 项目，所以如果您有 PR 的需求，请自行 fork 之后发布，感谢您对本项目感兴趣。<br>
本项目不得用于任何商业用途。
