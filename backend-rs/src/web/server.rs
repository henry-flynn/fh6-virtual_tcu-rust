use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use chrono::Local;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Map, Value};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio::task::JoinHandle;
use tower_http::services::ServeDir;

use crate::config::constants::defaults_map;
use crate::config::web_bind::{
    bind_error_hint, format_startup_urls, network_status, resolve_bind,
};
use crate::config::ConfigStore;
use crate::logic::TCULogic;
use crate::paths;
use crate::telemetry::log_capture::log_capture;
use crate::telemetry::log_converter::convert_replay_async;
use crate::telemetry::udp_hub::parse_udp_hub_targets;
use crate::telemetry::{TelemetryLogger, TelemetryReceiver};

const NO_UI_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Virtual TCU — Web UI unavailable</title>
</head>
<body>
  <h1>Web UI unavailable</h1>
  <p>Dashboard assets missing. Run UI build process.</p>
</body>
</html>
"#;

mod embedded_dist {
    include!(concat!(env!("OUT_DIR"), "/embedded_web_dist.rs"));
}

type ClientMap = HashMap<u64, mpsc::UnboundedSender<String>>;

struct ListenerHandle {
    bind_host: String,
    bind_port: u16,
    shutdown_tx: Option<oneshot::Sender<()>>,
    serve_task: Option<JoinHandle<()>>,
}

pub struct WebServer {
    recv: Arc<TelemetryReceiver>,
    tcu: Arc<TCULogic>,
    config: Arc<ConfigStore>,
    logger: Arc<TelemetryLogger>,
    ui_mode: String,
    custom_web_dist: Option<PathBuf>,
    on_restart: Option<Arc<dyn Fn() + Send + Sync>>,
    clients: Arc<Mutex<ClientMap>>,
    next_client_id: AtomicU64,
    listener: Mutex<ListenerHandle>,
    broadcast_task: Mutex<Option<JoinHandle<()>>>,
    log_listener_id: Mutex<Option<u64>>,
    stopped: Arc<AtomicBool>,
}

impl WebServer {
    pub fn new(
        recv: Arc<TelemetryReceiver>,
        tcu: Arc<TCULogic>,
        config: Arc<ConfigStore>,
        logger: Arc<TelemetryLogger>,
        ui_mode: &str,
        on_restart: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Arc<Self> {
        Self::with_web_dist(recv, tcu, config, logger, ui_mode, None, on_restart)
    }

    pub fn with_web_dist(
        recv: Arc<TelemetryReceiver>,
        tcu: Arc<TCULogic>,
        config: Arc<ConfigStore>,
        logger: Arc<TelemetryLogger>,
        ui_mode: &str,
        custom_web_dist: Option<PathBuf>,
        on_restart: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Arc<Self> {
        let (bind_host, bind_port) = resolve_bind(&config);
        Arc::new(Self {
            recv,
            tcu,
            config,
            logger,
            ui_mode: if ui_mode == "view_only" {
                "view_only".to_string()
            } else {
                "full".to_string()
            },
            custom_web_dist,
            on_restart,
            clients: Arc::new(Mutex::new(HashMap::new())),
            next_client_id: AtomicU64::new(1),
            listener: Mutex::new(ListenerHandle {
                bind_host,
                bind_port,
                shutdown_tx: None,
                serve_task: None,
            }),
            broadcast_task: Mutex::new(None),
            log_listener_id: Mutex::new(None),
            stopped: Arc::new(AtomicBool::new(false)),
        })
    }

    fn resolved_web_dist(&self) -> PathBuf {
        self.custom_web_dist
            .clone()
            .unwrap_or_else(paths::web_dist_dir)
    }

    fn dist_index(&self) -> Option<PathBuf> {
        let p = self.resolved_web_dist().join("index.html");
        p.is_file().then_some(p)
    }

    fn dist_assets_dir(&self) -> Option<PathBuf> {
        let p = self.resolved_web_dist().join("assets");
        p.is_dir().then_some(p)
    }

    fn has_embedded_fallback(&self) -> bool {
        self.custom_web_dist.is_none()
    }

    pub async fn bound_addr(&self) -> (String, u16) {
        let g = self.listener.lock().await;
        (g.bind_host.clone(), g.bind_port)
    }

    fn build_router(self: &Arc<Self>) -> Router {
        let mut router = Router::new()
            .route("/", get(index_handler))
            .route("/ws", get(ws_handler))
            .with_state(Arc::clone(self));
        if let Some(assets) = self.dist_assets_dir() {
            router = router.nest_service("/assets", ServeDir::new(assets));
        } else if self.has_embedded_fallback() {
            for &(path, mime, bytes) in embedded_dist::EMBEDDED_ASSETS {
                router = router.route(
                    path,
                    get(move || async move { (StatusCode::OK, [(header::CONTENT_TYPE, mime)], bytes) }),
                );
            }
        }
        router
    }

    async fn start_site_on(self: &Arc<Self>, host: &str, port: u16) -> Result<u16, String> {
        let addr = format!("{host}:{port}");
        let listener = TcpListener::bind(&addr)
            .await
            .map_err(|e| format!("Web UI bind failed on {host}:{port} - {}", bind_error_hint(&e)))?;
        let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
        let router = self.build_router();
        let (tx, rx) = oneshot::channel::<()>();

        let task = tokio::spawn(async move {
            let server = axum::serve(listener, router).with_graceful_shutdown(async {
                let _ = rx.await;
            });
            let _ = server.await;
        });

        let mut g = self.listener.lock().await;
        g.bind_host = host.to_string();
        g.bind_port = actual_port;
        g.shutdown_tx = Some(tx);
        g.serve_task = Some(task);
        Ok(actual_port)
    }

    async fn stop_site(&self) {
        let (tx, task) = {
            let mut g = self.listener.lock().await;
            (g.shutdown_tx.take(), g.serve_task.take())
        };
        if let Some(tx) = tx {
            let _ = tx.send(());
        }
        if let Some(mut task) = task {
            if tokio::time::timeout(Duration::from_millis(300), &mut task)
                .await
                .is_err()
            {
                task.abort();
                let _ = task.await;
            }
        }
    }

    async fn bind_with_fallback(self: &Arc<Self>, _host: &str, port: u16) -> Result<(String, u16), String> {
        let actual = self.start_site_on("127.0.0.1", port).await?;
        Ok(("127.0.0.1".to_string(), actual))
    }

    pub async fn start_on(self: &Arc<Self>, host: &str, port: u16) -> Result<(String, u16), String> {
        let (bound_host, bound_port) = self.bind_with_fallback(host, port).await?;
        let dist_dir = self.resolved_web_dist();
        if self.dist_index().is_some() {
            crate::tcu_log!("  [OK] Web UI (dist: {})", dist_dir.display());
        } else if self.has_embedded_fallback() {
            crate::tcu_log!("  [OK] Web UI (embedded assets)");
        } else {
            crate::tcu_log!("  [!] Web UI assets missing ({})", dist_dir.display());
        }

        self.install_runtime_hooks();
        Ok((bound_host, bound_port))
    }

    pub async fn start(self: &Arc<Self>) -> Result<(String, u16), String> {
        let (host, port) = resolve_bind(&self.config);
        self.start_on(&host, port).await
    }

    fn install_runtime_hooks(self: &Arc<Self>) {
        let handle = tokio::runtime::Handle::current();
        let clients_for_logs = Arc::clone(&self.clients);
        let h_logs = handle.clone();
        let lid = log_capture().add_listener(Arc::new(move |msg| {
            if let Ok(text) = serde_json::to_string(&msg) {
                let clients = Arc::clone(&clients_for_logs);
                h_logs.spawn(async move {
                    broadcast_text_to(&clients, &text).await;
                });
            }
        }));
        *self.log_listener_id.blocking_lock_or_try() = Some(lid);

        let clients_for_snap = Arc::clone(&self.clients);
        let h_snap = handle;
        self.tcu
            .fusion_logger()
            .set_on_snapshot_created(Some(Arc::new(move |reason, filename, chart_filename| {
                let mut payload = json!({
                    "type": "fusion_snapshot",
                    "reason": reason,
                    "filename": filename,
                });
                if let Some(cf) = chart_filename {
                    payload["chart_filename"] = Value::String(cf.to_string());
                }
                if let Ok(text) = serde_json::to_string(&payload) {
                    let clients = Arc::clone(&clients_for_snap);
                    h_snap.spawn(async move {
                        broadcast_text_to(&clients, &text).await;
                    });
                }
            })));

        let srv = Arc::clone(self);
        let task = tokio::spawn(async move {
            srv.broadcast_loop().await;
        });
        if let Ok(mut bt) = self.broadcast_task.try_lock() {
            *bt = Some(task);
        }
    }

    pub async fn restart_listener(self: &Arc<Self>) -> bool {
        let (host, port) = resolve_bind(&self.config);
        let (old_host, old_port) = self.bound_addr().await;
        if host == old_host && port == old_port {
            return true;
        }
        self.stop_site().await;
        match self.bind_with_fallback(&host, port).await {
            Ok(_) => {
                let urls = format_startup_urls(&self.config);
                if urls.len() > 1 {
                    println!("  [OK] Web UI rebound at {}, {}", urls[0], urls[1]);
                } else {
                    println!("  [OK] Web UI rebound at {}", urls[0]);
                }
                true
            }
            Err(e) => {
                println!("  [!] {e}");
                let _ = self.config.set_web_bind(&old_host, &json!(old_port));
                match self.start_site_on(&old_host, old_port).await {
                    Ok(_) => println!("  [OK] Web UI restored at {old_host}:{old_port}"),
                    Err(e2) => println!("  [!!] Web UI restore failed - {e2}"),
                }
                false
            }
        }
    }

    async fn broadcast_json(&self, payload: &Value) {
        if let Ok(text) = serde_json::to_string(payload) {
            broadcast_text_to(&self.clients, &text).await;
        }
    }

    async fn broadcast_loop(self: Arc<Self>) {
        let mut interval = tokio::time::interval(Duration::from_secs_f64(1.0 / 60.0));
        let mut tick: u64 = 0;
        while !self.stopped.load(Ordering::Acquire) {
            interval.tick().await;
            tick += 1;
            if tick % 2 != 0 {
                continue;
            }
            if self.clients.lock().await.is_empty() {
                continue;
            }
            let td = self.recv.latest();
            let payload_tel = json!({
                "type": "telemetry",
                "data": Value::Object(self.tcu.snapshot(td.as_ref())),
            });
            let payload_st = json!({
                "type": "state",
                "data": {
                    "mode": self.tcu.mode().as_str(),
                    "live": self.recv.is_live(),
                    "shift_count": self.tcu.shift_count(),
                    "packets_total": self.recv.packets_total(),
                }
            });
            if let (Ok(t1), Ok(t2)) = (
                serde_json::to_string(&payload_tel),
                serde_json::to_string(&payload_st),
            ) {
                let mut g = self.clients.lock().await;
                g.retain(|_, tx| tx.send(t1.clone()).is_ok() && tx.send(t2.clone()).is_ok());
            }
        }
    }

    pub async fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(lid) = self.log_listener_id.lock().await.take() {
            log_capture().remove_listener(lid);
        }
        self.tcu.fusion_logger().set_on_snapshot_created(None);
        if let Some(bt) = self.broadcast_task.lock().await.take() {
            bt.abort();
        }
        self.stop_site().await;
        self.clients.lock().await.clear();
    }

    async fn handle_client_msg(
        self: &Arc<Self>,
        msg: &Map<String, Value>,
        client_tx: &mpsc::UnboundedSender<String>,
    ) {
        let Some(t) = msg.get("type").and_then(|v| v.as_str()) else {
            return;
        };
        match t {
            "set_mode" => {
                let mode_s = msg.get("mode").and_then(|v| v.as_str()).unwrap_or("");
                self.tcu.set_mode(mode_s);
            }
            "set_config" => {
                let key = msg.get("key").and_then(|v| v.as_str()).unwrap_or("");
                let val = msg.get("value").cloned().unwrap_or(Value::Null);
                if matches!(key, "web_host" | "web_port" | "udp_port") {
                    send_json_to(
                        client_tx,
                        &json!({
                            "type": "network_changed",
                            "ok": false,
                            "error": "use_set_network",
                            "data": network_status(&self.config),
                        }),
                    );
                    return;
                }
                self.config.set(key, val.clone());
                if matches!(key, "shift_key_up" | "shift_key_down") {
                    self.tcu.refresh_shift_keys();
                }
                if key == "hud_template" {
                    self.broadcast_json(&json!({
                        "type": "config_update",
                        "data": { "hud_template": val },
                    }))
                    .await;
                }
            }
            "set_network" => {
                self.apply_network(msg).await;
            }
            "save_network_and_restart" => {
                self.save_network_and_restart(msg, client_tx).await;
            }
            "set_web_bind" => {
                let mut mapped = Map::new();
                mapped.insert(
                    "web_host".into(),
                    msg.get("host").cloned().unwrap_or_else(|| json!("")),
                );
                mapped.insert(
                    "web_port".into(),
                    msg.get("port").cloned().unwrap_or_else(|| json!(8765)),
                );
                mapped.insert(
                    "udp_port".into(),
                    json!(self.config.get_i64("udp_port", 5555)),
                );
                self.apply_network(&mapped).await;
            }
            "reset_config" => {
                self.config.reset();
                self.tcu.refresh_shift_keys();
                send_json_to(
                    client_tx,
                    &json!({
                        "type": "config_reset",
                        "data": Value::Object(self.config.data_snapshot()),
                    }),
                );
            }
            "log_start" => {
                let mode = msg
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("events");
                let fmt = msg
                    .get("format")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| self.config.get_str("log_output_format", "bin.gz"));
                if msg.get("format").is_some_and(|v| v.is_string()) {
                    self.config.set("log_output_format", Value::String(fmt.clone()));
                }
                self.logger.start(mode, &fmt);
                self.tcu
                    .fusion_logger()
                    .set_chart_on_save(fmt.eq_ignore_ascii_case("csv_chart"));
                send_json_to(
                    client_tx,
                    &json!({
                        "type": "log_status",
                        "data": self.logger.status(),
                    }),
                );
            }
            "log_stop" => {
                let save_as = msg
                    .get("save_as")
                    .and_then(|v| v.as_str())
                    .unwrap_or("file");
                let path = if save_as == "fusion_snapshot" {
                    let fmt = self.config.get_str("log_output_format", "bin.gz");
                    self.tcu
                        .fusion_logger()
                        .set_chart_on_save(fmt.eq_ignore_ascii_case("csv_chart"));
                    let reason = msg
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("manual_dump");
                    let filename = self.tcu.dump_fusion_snapshot(reason);
                    self.logger.stop(true);
                    filename.map(|f| paths::log_dir().join(f).to_string_lossy().into_owned())
                } else {
                    self.logger.stop(false)
                };
                send_json_to(
                    client_tx,
                    &json!({
                        "type": "log_status",
                        "data": self.logger.status(),
                        "last_file": path,
                    }),
                );

                if let Some(ref saved_path) = path {
                    if save_as != "fusion_snapshot" {
                        let fmt = self.config.get_str("log_output_format", "bin.gz");
                        if fmt != "bin.gz" {
                            let bin_path = PathBuf::from(saved_path);
                            if bin_path.extension().and_then(|e| e.to_str()) == Some("gz") {
                                let clients_done = Arc::clone(&self.clients);
                                let clients_err = Arc::clone(&self.clients);
                                let fmt_done = fmt.clone();
                                let fmt_err = fmt.clone();
                                let h_done = tokio::runtime::Handle::current();
                                let h_err = h_done.clone();
                                convert_replay_async(
                                    bin_path,
                                    fmt,
                                    move |files| {
                                        let names: Vec<String> = files
                                            .iter()
                                            .filter_map(|p| {
                                                p.file_name()
                                                    .map(|n| n.to_string_lossy().into_owned())
                                            })
                                            .collect();
                                        println!("[LogConverter] Converted to {fmt_done}: {names:?}");
                                        let payload = json!({
                                            "type": "log_conversion",
                                            "ok": true,
                                            "format": fmt_done,
                                            "files": names,
                                        });
                                        if let Ok(txt) = serde_json::to_string(&payload) {
                                            h_done.spawn(async move {
                                                broadcast_text_to(&clients_done, &txt).await;
                                            });
                                        }
                                    },
                                    move |err| {
                                        let payload = json!({
                                            "type": "log_conversion",
                                            "ok": false,
                                            "format": fmt_err,
                                            "error": err,
                                        });
                                        if let Ok(txt) = serde_json::to_string(&payload) {
                                            h_err.spawn(async move {
                                                broadcast_text_to(&clients_err, &txt).await;
                                            });
                                        }
                                    },
                                );
                            }
                        }
                    }
                }
            }
            "trigger_fusion_snapshot" => {
                let fmt = self.config.get_str("log_output_format", "bin.gz");
                self.tcu
                    .fusion_logger()
                    .set_chart_on_save(fmt.eq_ignore_ascii_case("csv_chart"));
                let reason = msg
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("manual_dump");
                self.tcu.dump_fusion_snapshot(reason);
            }
            "request_graph" => {
                send_json_to(
                    client_tx,
                    &json!({
                        "type": "graph_data",
                        "data": self.tcu.snapshot_graph(),
                    }),
                );
            }
            "export_profile" => {
                let exported_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
                send_json_to(
                    client_tx,
                    &json!({
                        "type": "profile_export",
                        "data": {
                            "version": "v12",
                            "exported_at": exported_at,
                            "config": Value::Object(self.config.data_snapshot()),
                        }
                    }),
                );
            }
            "restart_backend" => {
                send_json_to(client_tx, &json!({ "type": "restart_ack" }));
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Some(ref cb) = self.on_restart {
                    cb();
                }
            }
            "import_profile" => {
                let valid_defaults = defaults_map();
                let imported = msg.get("data").and_then(|v| v.as_object());
                if let Some(cfg_obj) = imported.and_then(|d| d.get("config")).and_then(|v| v.as_object()) {
                    for (k, v) in cfg_obj {
                        if valid_defaults.contains_key(k) {
                            self.config.set(k, v.clone());
                        }
                    }
                    self.tcu.refresh_shift_keys();
                    send_json_to(
                        client_tx,
                        &json!({
                            "type": "profile_imported",
                            "ok": true,
                            "data": Value::Object(self.config.data_snapshot()),
                        }),
                    );
                } else {
                    send_json_to(
                        client_tx,
                        &json!({
                            "type": "profile_imported",
                            "ok": false,
                            "error": "invalid format",
                        }),
                    );
                }
            }
            _ => {}
        }
    }

    fn hub_config_from_msg(&self, msg: &Map<String, Value>, udp_port: u16) -> (bool, String, &'static str) {
        let hub_enabled = msg
            .get("udp_hub_enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or_else(|| self.config.get_bool("udp_hub_enabled", false));
        let hub_targets = msg
            .get("udp_hub_targets")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| self.config.get_str("udp_hub_targets", "").trim().to_string());
        if hub_enabled && hub_targets.is_empty() {
            return (hub_enabled, hub_targets, "invalid_udp_hub_targets");
        }
        if hub_enabled || !hub_targets.is_empty() {
            if parse_udp_hub_targets(Some(&hub_targets), udp_port).is_err() {
                return (hub_enabled, hub_targets, "invalid_udp_hub_targets");
            }
        }
        (hub_enabled, hub_targets, "")
    }

    async fn save_network_and_restart(
        self: &Arc<Self>,
        msg: &Map<String, Value>,
        client_tx: &mpsc::UnboundedSender<String>,
    ) {
        let host = msg.get("web_host").and_then(|v| v.as_str()).unwrap_or("");
        let web_port = msg.get("web_port").cloned().unwrap_or_else(|| json!(8765));
        let udp_port = msg.get("udp_port").cloned().unwrap_or_else(|| json!(5555));
        let old_config = self.config.data_snapshot();

        if let Err(err) = self.config.set_network(host, &web_port, &udp_port) {
            send_json_to(
                client_tx,
                &json!({
                    "type": "network_changed",
                    "ok": false,
                    "error": err,
                    "data": network_status(&self.config),
                }),
            );
            return;
        }

        let udp_port_u16 = self.config.get_i64("udp_port", 5555).clamp(1, 65535) as u16;
        let (hub_enabled, hub_targets, hub_err) = self.hub_config_from_msg(msg, udp_port_u16);
        if !hub_err.is_empty() {
            self.config.replace_all_and_save(old_config);
            send_json_to(
                client_tx,
                &json!({
                    "type": "network_changed",
                    "ok": false,
                    "error": hub_err,
                    "data": network_status(&self.config),
                }),
            );
            return;
        }

        self.config.set("udp_hub_enabled", json!(hub_enabled));
        self.config.set("udp_hub_targets", json!(hub_targets));
        send_json_to(
            client_tx,
            &json!({
                "type": "network_changed",
                "ok": true,
                "data": network_status(&self.config),
            }),
        );
        send_json_to(client_tx, &json!({ "type": "restart_ack" }));
        tokio::time::sleep(Duration::from_millis(100)).await;
        if let Some(ref cb) = self.on_restart {
            cb();
        }
    }

    async fn apply_network(self: &Arc<Self>, msg: &Map<String, Value>) {
        let host = msg.get("web_host").and_then(|v| v.as_str()).unwrap_or("");
        let web_port = msg.get("web_port").cloned().unwrap_or_else(|| json!(8765));
        let udp_port = msg.get("udp_port").cloned().unwrap_or_else(|| json!(5555));
        let old_udp = self.recv.bound_port();
        let old_web = self.bound_addr().await;

        if let Err(err) = self.config.set_network(host, &web_port, &udp_port) {
            self.broadcast_json(&json!({
                "type": "network_changed",
                "ok": false,
                "error": err,
                "data": network_status(&self.config),
            }))
            .await;
            return;
        }

        let new_udp = self.config.get_i64("udp_port", 5555).clamp(1, 65535) as u16;
        if old_udp != 0 && new_udp != old_udp && !self.recv.restart() {
            let _ = self
                .config
                .set_network(&old_web.0, &json!(old_web.1), &json!(old_udp));
            self.broadcast_json(&json!({
                "type": "network_changed",
                "ok": false,
                "error": "udp_bind_failed",
                "data": network_status(&self.config),
            }))
            .await;
            return;
        }

        let new_web = resolve_bind(&self.config);
        if new_web == old_web {
            self.broadcast_json(&json!({
                "type": "network_changed",
                "ok": true,
                "data": network_status(&self.config),
            }))
            .await;
            return;
        }

        self.broadcast_json(&json!({
            "type": "network_changed",
            "ok": true,
            "data": network_status(&self.config),
        }))
        .await;
        tokio::time::sleep(Duration::from_millis(100)).await;

        if !self.restart_listener().await {
            self.broadcast_json(&json!({
                "type": "network_changed",
                "ok": false,
                "error": "bind_failed",
                "data": network_status(&self.config),
            }))
            .await;
        }
    }
}

trait MutexCompat<T> {
    fn blocking_lock_or_try(&self) -> tokio::sync::MutexGuard<'_, T>;
}

impl<T> MutexCompat<T> for Mutex<T> {
    fn blocking_lock_or_try(&self) -> tokio::sync::MutexGuard<'_, T> {
        self.try_lock().expect("uncontended WebServer mutex")
    }
}

fn send_json_to(tx: &mpsc::UnboundedSender<String>, payload: &Value) {
    if let Ok(text) = serde_json::to_string(payload) {
        let _ = tx.send(text);
    }
}

async fn broadcast_text_to(clients: &Arc<Mutex<ClientMap>>, text: &str) {
    let mut g = clients.lock().await;
    g.retain(|_, tx| tx.send(text.to_string()).is_ok());
}

async fn index_handler(State(srv): State<Arc<WebServer>>) -> Response {
    if let Some(dist) = srv.dist_index() {
        if let Ok(html) = tokio::fs::read_to_string(dist).await {
            return (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                html,
            )
                .into_response();
        }
    }
    if srv.has_embedded_fallback() {
        if let Some(html) = embedded_dist::EMBEDDED_INDEX_HTML {
            return (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                html,
            )
                .into_response();
        }
    }
    (StatusCode::SERVICE_UNAVAILABLE, Html(NO_UI_HTML)).into_response()
}

async fn ws_handler(ws: WebSocketUpgrade, State(srv): State<Arc<WebServer>>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_ws(socket, srv))
}

async fn handle_ws(socket: WebSocket, srv: Arc<WebServer>) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let client_id = srv.next_client_id.fetch_add(1, Ordering::AcqRel);
    srv.clients.lock().await.insert(client_id, tx.clone());

    let init_payload = json!({
        "type": "init",
        "data": {
            "mode": srv.tcu.mode().as_str(),
            "live": srv.recv.is_live(),
            "shift_count": srv.tcu.shift_count(),
            "packets_total": srv.recv.packets_total(),
            "config": Value::Object(srv.config.data_snapshot()),
            "defaults": Value::Object(defaults_map()),
            "log_status": srv.logger.status(),
            "system_logs": Value::Array(log_capture().snapshot()),
            "web_urls": network_status(&srv.config),
            "effective_output_mode": srv.tcu.effective_output_mode(),
            "ui_mode": srv.ui_mode,
        }
    });
    send_json_to(&tx, &init_payload);

    let send_task = tokio::spawn(async move {
        while let Some(text) = rx.recv().await {
            if ws_tx.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });

    while let Some(Ok(msg)) = ws_rx.next().await {
        match msg {
            Message::Text(txt) => {
                if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&txt) {
                    srv.handle_client_msg(&obj, &tx).await;
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    srv.clients.lock().await.remove(&client_id);
    send_task.abort();
}
