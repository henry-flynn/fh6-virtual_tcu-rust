# Virtual TCU Rust 重写交接文档

## 1. 已完成编写或修改的文件路径及核心功能

### Rust 后端工作区（`backend-rs/`）
- `backend-rs/.gitignore`：忽略 `/target/` 与 `**/*.rs.bk` 编译产物，确保迁移及提交仓库干净。
- `backend-rs/Cargo.toml` / `backend-rs/Cargo.lock`：配置库 `virtual_tcu` 与双二进制目标 `VirtualTCU`（`src/main.rs`）、`tcu-replay`（`src/bin/replay.rs`），已完成依赖锁定。
- `backend-rs/src/lib.rs`、`backend-rs/src/clock.rs`、`backend-rs/src/paths.rs`、`backend-rs/src/bootstrap.rs`：版本常量 `13.10.2`、`Clock`/`SystemClock`/`MockClock`、开发态/打包态路径解析与遗留配置迁移、`atomic_write_str`、UTF-8 控制台编码、自重启与崩溃日志。
- `backend-rs/src/core/mode.rs`：`Mode` 枚举（`COMFORT`、`RACE`、`DRIFT`、`OFFROAD`、`MANUAL`）及 `MODE_ORDER`。
- `backend-rs/src/config/{constants.rs,web_bind.rs,store.rs}`：74 个默认配置键 `DEFAULTS`、`Cfg` 常量、IPv4 绑定校验与 URL 解析、`ConfigStore`（含 `DYNAMIC -> COMFORT` 迁移、类型强制转换、夹紧、UTF-8 BOM 兼容与原子持久化）。
- `backend-rs/src/storage/profiles.rs`：`ProfileStore` v1 Schema 持久化、老版本扁平 JSON 就地迁移、损坏/不兼容归档备份、`find_tune_key` 匹配与原子事务回滚。
- `backend-rs/src/telemetry/`：
  - `model.rs`、`parser.rs`、`car_key.rs`：324B FH6 小端包解析、派生属性、`compute_tune_signature`。
  - `receiver.rs`、`udp_hub.rs`：无 `SO_REUSEADDR` UDP 接收线程（2.5s 在线判定）与多目标广播转发（含自环阻止）。
  - `logger.rs`、`replay_reader.rs`、`replay.rs`、`log_converter.rs`、`driving_log.rs`、`fusion_logger.rs`、`snapshot_chart.rs`、`log_capture.rs`：`TCULOG01` 录制与回放（`.bin`/`.bin.gz`，`events` 60 前置 + 30 后置）、45 列回放导出（`text`/`csv`/`json`/`jsonl`/`summary`）、35 列 UTF-8 BOM 驾驶事件日志、180 帧融合快照与纯 Rust 3 面板 SVG HTML 图表、控制台日志捕获（200 条环形缓冲）。
- `backend-rs/src/state/{graph_buffer.rs,session_stats.rs,shift_history.rs,watchdog.rs}`：实时图表缓冲、会话统计、换挡历史与 5s 心跳看门狗。
- `backend-rs/src/detectors/{airtime.rs,reverse_hold.rs,yaw_transient.rs}`：滞空/落地恢复、长按挂 R/出 R、横摆瞬态锁定。
- `backend-rs/src/learning/{gear_ratio.rs,power_curve.rs,rev_limiter.rs,drive_style.rs}`：齿比标定、二次抛物线动力曲线与牵引力交叉点、Sawtooth+扭矩跌落断油学习、驾驶风格指数。
- `backend-rs/src/input/{interface.rs,win_keyboard.rs,keyboard_output.rs,vjoy_output.rs}` & `backend-rs/src/integrations/discord.rs`：`OutputInterface`、Win32 `SendInput` 注入（普通/离合协同/降挡补油/F7 轰油）、`WH_KEYBOARD_LL` 全局热键与拨片监听、`vJoyInterface.dll` 动态加载 FFI（直挂挡/序列挡/混合 F7 轰油）、Discord RPC 封装。
- `backend-rs/src/logic/{tcu.rs,replay_ab.rs}`：`TCULogic` 全状态机（5 模式、防频换挡、断油前预测升挡、冲击逃逸、熄火/超转保护、变速箱探测、漂移分槽、`resolve_car_key_locked` 分槽快照键解析、完整 `snapshot()`/`snapshot_graph()`）及 `--clutch-ab` 换挡延迟分析。
- `backend-rs/src/web/server.rs`、`backend-rs/src/app.rs`、`backend-rs/src/main.rs`、`backend-rs/src/bin/replay.rs`：Axum HTTP + WS 服务、主运行循环与热键/浏览器启动/Electron 生命周期接口（含 `watch::channel` 持久退出唤醒与 `is_shutdown_command` UTF-8 BOM 剥离 + `BufRead::read_until(b'\n')`）、离线回放 CLI。
- 测试与产物：`backend-rs/tests/{phase1_foundation.rs,phase2_pipeline_and_input.rs,phase3_tcu_regressions.rs,phase4_webserver_and_e2e.rs}`（共 **29 项测试**，含 `test_snapshot_resolves_split_slot_from_raw_telemetry` 分槽快照回归测试、`is_shutdown_command` BOM/CRLF 单测与 Windows 不关闭 `stdin` 子进程端到端测试，`cargo test --offline` **29/29 零警告通过**）；Release 构建产出 `backend-rs/target/release/VirtualTCU.exe` 与 `tcu-replay.exe`。

### 原项目集成与文档
- `apps/electron/src/main/backend-lifecycle.ts`：`resolveBackendCommand()` 已改为默认优先拉起 Rust 后端 `backend-rs/target/{release,debug}/VirtualTCU.exe --backend-only`（仅当显式设置 `TCU_BACKEND=python` 时回退 Python）。
- `electron-builder.yml` & `apps/electron/electron-builder.yml`：`extraResources` 已切换为打包 `backend-rs/target/release/VirtualTCU.exe` 与 `virtual_tcu/web/dist`（至 `resources/backend/` 与 `resources/backend/web/dist/`）。
- `scripts/sync-version.mjs`：补充同步 `backend-rs/Cargo.toml` 与 `backend-rs/src/lib.rs` 版本号。
- `package.json`：新增 `build:backend:rs` 与 `test:rs` 脚本。
- `docs/OFFICE_BOOTSTRAP.md`：办公室电脑一键环境部署、只读上游安全隔离及全链路验证指南。

---

## 2. 已确认的 `:8765` WebSocket / 遥测协议与数据结构约定

- **UDP 遥测输入（默认 `:5555`）**：324B 小端 `FH6 Car Dash` 二进制包（`<324` 丢弃，`>324` 截尾接受；`gear > 10` 置 `is_shifting = true`；`speed_ms` 不在 `[0, 200)` 时回退速度矢量模长）；`tune_signature = (max_rpm << 16) | (idle << 6) | ((drivetrain & 0x3) << 3) | (num_cylinders & 0x7)`（`idle` 不做位掩码截断，需 1:1 保持）。
- **配置文件**：`tcu_config.json`（74 键，加载时剥离 UTF-8 BOM；`set()` 对 `current_mode` 转大写、其余字符串转小写并校验夹紧，网络三键仅允许 `set_network`/`set_web_bind` 修改）；`tcu_profiles.json`（`{"version": 1, "active_profile": ..., "profiles": {...}}`）。
- **二进制回放格式（`TCULOG01`）**：8B 魔数 `TCULOG01` + 连续 `<IH`（`rel_ms: u32`, `packet_len: u16`）+ 原始包体（`.bin` 或 gzip `.bin.gz`）。
- **HTTP（默认 `127.0.0.1:8765`）**：`GET /` 返回 `web/dist/index.html`（缺失时返回 HTTP `503`），`GET /assets/*` 挂载静态资源，升级路由 `GET /ws`。
- **WebSocket（`/ws`）**：
  - 建连首帧 `init`：`{mode, live, shift_count, packets_total, config, defaults, log_status, system_logs, web_urls, effective_output_mode, ui_mode}`。
  - 服务端推送：30Hz 成对发送 `telemetry`（含全部 48+ 状态与学习字段，如 `transmission_type` 在无包时为 `"unknown"`、`car_ordinal<=0` 时为 `null`）+ `state`；事件触发推送 `system_log`、`fusion_snapshot`、`log_conversion`、`config_update`、`network_changed`、`restart_ack`。
  - 客户端指令（13 类）：`set_mode`、`set_config`、`set_network`、`save_network_and_restart`、`set_web_bind`、`reset_config`、`log_start`、`log_stop`、`trigger_fusion_snapshot`、`request_graph`、`export_profile`、`import_profile`、`restart_backend`。
- **Electron 进程契约**：`--backend-only` 下，输出 `[OK] Web UI at http://...`，延迟 500ms 后打印并刷新 `[backend-ready]`；监听 `stdin` 的 EOF 或 `shutdown\n` 触发优雅退出；`--data-dir <PATH>` 可覆盖可写数据目录。

---

## 3. 当前工作状态与验收结果（2026-12-02 14:50）

- **1997 Honda Civic Type R（`car_ordinal=1273`，D 500 FWD）分槽快照 Bug 已修复并验收**：
  - 修复 `backend-rs/src/logic/tcu.rs`：新增 `TCULogic::resolve_car_key_locked`（`profile_tune_id == 0` 时优先通过 `tune_id_by_base` / 同基础键 `current_car_key` 解析真实分槽 `CarKey`），替换 `learn_status_locked` 与 `snapshot_locked` 中的 `td.car_key()`；将 `g.last_td = Some(td.clone())` 移至 `sync_profile_tune_id_locked` 之后并在 `split_tune_profile_locked` 中同步更新。
  - 在 `backend-rs/tests/phase3_tcu_regressions.rs` 新增 `test_snapshot_resolves_split_slot_from_raw_telemetry`。
  - 使用真实 `%APPDATA%\VirtualTCU` 数据实车/测试验证通过：`%APPDATA%\VirtualTCU` 无 `crash.log`，`tcu_config.json`（74 键）与 `tcu_profiles.json`（280 条档案，含 `1273_1_500_1796180101` 5 挡学习记录与 `racing_transmission=false`）完整无异常。
- **全套测试与 13.10.2 发行版打包验收通过**：
  - `cargo test --offline --manifest-path backend-rs/Cargo.toml`：**29/29 零警告通过**。
  - `cargo build --release --offline --manifest-path backend-rs/Cargo.toml`：零警告构建完成（`VirtualTCU.exe` SHA-256：`EA5F56D850F093F61A3DE551192DACAEF7BC2AC171FAA28F2D741EAFDB35B4CC`）。
  - `pnpm.cmd test:ui`：**3/3 通过**；`pnpm.cmd --filter virtual-tcu build` 构建成功。
  - `pnpm.cmd exec electron-builder --win --publish never --config electron-builder.yml` 产出：
    - `apps/electron/release/VirtualTCU-13.10.2-win64.exe`（`111,855,290` bytes，SHA-256：`30377AED2A49995FF3E7A59C9F9B274643DFDCAE7282DD1EDBD6FB7B43A6D503`）
    - `apps/electron/release/VirtualTCU-13.10.2-win64.zip`（`155,459,454` bytes，SHA-256：`1A29F4887056B33B057BA8813D42B25C7BD6DACB6BE5B3E49CC835221AD241AE`）
  - 冻结态冒烟验证：`apps/electron/release/win-unpacked/resources/backend/VirtualTCU.exe` 与 `target/release/VirtualTCU.exe` SHA-256 一致；`--backend-only` 下返回 `HTTP 200`，不关闭 `stdin` 写入 `shutdown\n` 后 `480 ms` 内 `ExitCode=0` 正常退出。
- **Git 仓库与只读上游说明**：
  - 原仓库克隆自第三方只读上游 `https://github.com/DistantSK/fh6-virtual_tcu.git`（基线提交 `7766026`，当前本地分支 `feat/rust-backend`），**无上游仓库写入/发布权限**。
  - 为防止跨机迁移后误推或误触发 GitHub Release 发布：迁移压缩包副本已将原 `origin` 重命名为 `upstream` 并把 `pushurl` 设为 `DISABLED`（`origin` 留空，方便后续绑定你自己的私有远端）；日常打包**禁止**执行 `package.json` 中的 `release` 脚本（其使用 `--publish always` 指向 `DistantSK/fh6-virtual_tcu`），始终使用 `--publish never`。

---

## 4. 办公室新会话接手后的建议动作

1. **首次在办公室笔记本打开项目时**：
   - 先按 [OFFICE_BOOTSTRAP.md](OFFICE_BOOTSTRAP.md) 完成办公室环境部署（Rust `stable-x86_64-pc-windows-msvc` + VS Build Tools C++ 工具链 + Node.js 24 LTS + `pnpm 10.33.0` + 项目依赖与验证）。
   - 确认 `cargo test --manifest-path backend-rs/Cargo.toml`（29/29）、`pnpm.cmd test:ui`（3/3）、`pnpm.cmd build:dashboard`、`pnpm.cmd --filter virtual-tcu build` 全部通过。
2. **确认环境就绪后**：
   - 即可在办公室电脑无游戏环境下继续 Rust 后端开发、使用 `tcu-replay` 对 `.bin`/`.bin.gz` 遥测日志做离线回放与参数调优、调试 Web Dashboard / Electron 界面及打包 Windows 发行版。
   - 如需保存自己的改动历史，可在本地 `feat/rust-backend` 分支创建提交或绑定你自己的私有 GitHub/Gitee 仓库作为 `origin`（切勿向 `upstream` 推送）。
