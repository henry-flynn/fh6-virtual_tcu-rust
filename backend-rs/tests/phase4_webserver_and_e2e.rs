use std::fs;
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::client_async;
use tokio_tungstenite::tungstenite::Message;

use virtual_tcu::app::{clutch_assist_enabled, is_shutdown_command, toggle_clutch_assist};
use virtual_tcu::config::ConfigStore;
use virtual_tcu::input::OutputInterface;
use virtual_tcu::logic::TCULogic;
use virtual_tcu::storage::ProfileStore;
use virtual_tcu::telemetry::{TelemetryLogger, TelemetryReceiver};
use virtual_tcu::web::WebServer;

struct DummyOut;
impl OutputInterface for DummyOut {
    fn key_up(&self) -> String {
        "e".into()
    }
    fn key_down(&self) -> String {
        "q".into()
    }
    fn is_self_press(&self, _key: &str) -> bool {
        false
    }
    fn shift_to(&self, _from_gear: u8, _target_gear: u8) {}
    fn shutdown(&self) {}
}

fn free_tcp_port() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

async fn http_get(port: u16, path: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let resp = String::from_utf8_lossy(&buf).into_owned();
    let status_line = resp.lines().next().unwrap_or("");
    let code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let body = resp.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (code, body)
}

async fn recv_until_type(
    ws_rx: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
    target_type: &str,
) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for WS message type={target_type}");
        let msg = tokio::time::timeout(remaining, ws_rx.next())
            .await
            .expect("WS recv timeout")
            .expect("WS stream closed")
            .expect("WS error");
        if let Message::Text(txt) = msg {
            let v: Value = serde_json::from_str(&txt).unwrap();
            if v.get("type").and_then(|t| t.as_str()) == Some(target_type) {
                return v;
            }
        }
    }
}

#[tokio::test]
async fn test_http_503_when_dist_missing_and_200_with_assets() {
    let tmp = TempDir::new().unwrap();
    let cfg = Arc::new(ConfigStore::from_path(tmp.path().join("cfg.json")));
    let prof = ProfileStore::from_path(tmp.path().join("prof.json"));
    let logger = Arc::new(TelemetryLogger::with_log_dir(tmp.path().to_path_buf()));
    let tcu = Arc::new(TCULogic::new(
        Arc::new(DummyOut),
        prof,
        Arc::clone(&cfg),
        Arc::clone(&logger),
        None,
    ));
    let recv = Arc::new(TelemetryReceiver::new(
        Arc::clone(&logger),
        Arc::clone(&cfg),
        None,
    ));

    // 1. Missing dist -> 503
    let missing_dist = tmp.path().join("missing_dist");
    let srv_missing = WebServer::with_web_dist(
        Arc::clone(&recv),
        Arc::clone(&tcu),
        Arc::clone(&cfg),
        Arc::clone(&logger),
        "full",
        Some(missing_dist),
        None,
    );
    let (_, port1) = srv_missing.start_on("127.0.0.1", 0).await.unwrap();
    let (code1, body1) = http_get(port1, "/").await;
    assert_eq!(code1, 503);
    assert!(body1.contains("Web UI unavailable"));
    srv_missing.stop().await;

    // 2. Present dist -> 200 index.html and /assets/app.js
    let dist_dir = tmp.path().join("dist");
    fs::create_dir_all(dist_dir.join("assets")).unwrap();
    fs::write(dist_dir.join("index.html"), "<html><body>OK</body></html>").unwrap();
    fs::write(dist_dir.join("assets").join("app.js"), "console.log('tcu');").unwrap();

    let srv_ok = WebServer::with_web_dist(
        Arc::clone(&recv),
        Arc::clone(&tcu),
        Arc::clone(&cfg),
        Arc::clone(&logger),
        "view_only",
        Some(dist_dir),
        None,
    );
    let (_, port2) = srv_ok.start_on("127.0.0.1", 0).await.unwrap();
    let (code2, body2) = http_get(port2, "/").await;
    assert_eq!(code2, 200);
    assert!(body2.contains("OK"));
    let (code_asset, body_asset) = http_get(port2, "/assets/app.js").await;
    assert_eq!(code_asset, 200);
    assert!(body_asset.contains("console.log('tcu')"));
    srv_ok.stop().await;
}

#[tokio::test]
async fn test_websocket_protocol_commands_broadcast_and_rebind() {
    let tmp = TempDir::new().unwrap();
    let cfg = Arc::new(ConfigStore::from_path(tmp.path().join("cfg.json")));
    let p1 = free_tcp_port().max(1024);
    let _ = cfg.set_network("127.0.0.1", &json!(p1), &json!(5555));

    // Verify toggle_clutch_assist helper parity
    assert!(!clutch_assist_enabled(&cfg));
    assert!(toggle_clutch_assist(&cfg));
    assert!(cfg.get_bool("feat_clutch_assist", false));
    assert!(!toggle_clutch_assist(&cfg));

    let prof = ProfileStore::from_path(tmp.path().join("prof.json"));
    let logger = Arc::new(TelemetryLogger::with_log_dir(tmp.path().to_path_buf()));
    let tcu = Arc::new(TCULogic::new(
        Arc::new(DummyOut),
        prof,
        Arc::clone(&cfg),
        Arc::clone(&logger),
        None,
    ));
    let recv = Arc::new(TelemetryReceiver::new(
        Arc::clone(&logger),
        Arc::clone(&cfg),
        None,
    ));

    let dist_dir = tmp.path().join("dist");
    fs::create_dir_all(&dist_dir).unwrap();
    fs::write(dist_dir.join("index.html"), "<html>UI</html>").unwrap();

    let srv = WebServer::with_web_dist(
        Arc::clone(&recv),
        Arc::clone(&tcu),
        Arc::clone(&cfg),
        Arc::clone(&logger),
        "view_only",
        Some(dist_dir),
        None,
    );
    let (_, port) = srv.start_on("127.0.0.1", 0).await.unwrap();
    let _ = cfg.set_network("127.0.0.1", &json!(port), &json!(5555));

    let ws_url = format!("ws://127.0.0.1:{port}/ws");
    let tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let (ws_stream, _) = client_async(&ws_url, tcp).await.unwrap();
    let (mut ws_tx, mut ws_rx) = ws_stream.split();

    // 1. init frame
    let init = recv_until_type(&mut ws_rx, "init").await;
    assert_eq!(init["data"]["ui_mode"], json!("view_only"));
    assert_eq!(init["data"]["effective_output_mode"], json!("keyboard"));
    assert!(init["data"]["defaults"].is_object());
    assert!(init["data"]["config"].is_object());

    // 2. 30Hz telemetry + state broadcast arrives automatically
    let tel = recv_until_type(&mut ws_rx, "telemetry").await;
    assert_eq!(tel["data"]["tcu_state"], json!("OFFLINE"));
    let st = recv_until_type(&mut ws_rx, "state").await;
    assert_eq!(st["data"]["mode"], json!("COMFORT"));

    // 3. set_mode -> RACE
    ws_tx
        .send(Message::Text(json!({"type": "set_mode", "mode": "RACE"}).to_string().into()))
        .await
        .unwrap();
    let st2 = recv_until_type(&mut ws_rx, "state").await;
    assert_eq!(st2["data"]["mode"], json!("RACE"));

    // 4. set_config rejects web_port directly, allows hud_template & race_up_wot
    ws_tx
        .send(Message::Text(
            json!({"type": "set_config", "key": "web_port", "value": 9999})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let net_err = recv_until_type(&mut ws_rx, "network_changed").await;
    assert_eq!(net_err["ok"], json!(false));
    assert_eq!(net_err["error"], json!("use_set_network"));

    ws_tx
        .send(Message::Text(
            json!({"type": "set_config", "key": "hud_template", "value": "compact"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let cfg_upd = recv_until_type(&mut ws_rx, "config_update").await;
    assert_eq!(cfg_upd["data"]["hud_template"], json!("compact"));

    // 5. request_graph
    ws_tx
        .send(Message::Text(json!({"type": "request_graph"}).to_string().into()))
        .await
        .unwrap();
    let graph = recv_until_type(&mut ws_rx, "graph_data").await;
    assert!(graph["data"].is_array());

    // 6. export_profile -> import_profile
    ws_tx
        .send(Message::Text(json!({"type": "export_profile"}).to_string().into()))
        .await
        .unwrap();
    let exported = recv_until_type(&mut ws_rx, "profile_export").await;
    assert_eq!(exported["data"]["version"], json!("v12"));

    ws_tx
        .send(Message::Text(
            json!({"type": "import_profile", "data": exported["data"]})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let imported = recv_until_type(&mut ws_rx, "profile_imported").await;
    assert_eq!(imported["ok"], json!(true));

    // 7. log_start -> log_stop
    ws_tx
        .send(Message::Text(
            json!({"type": "log_start", "mode": "events", "format": "bin"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let lstart = recv_until_type(&mut ws_rx, "log_status").await;
    assert_eq!(lstart["data"]["recording"], json!(true));

    ws_tx
        .send(Message::Text(
            json!({"type": "log_stop", "save_as": "file"}).to_string().into(),
        ))
        .await
        .unwrap();
    let lstop = recv_until_type(&mut ws_rx, "log_status").await;
    assert_eq!(lstop["data"]["recording"], json!(false));

    // 8. reset_config
    ws_tx
        .send(Message::Text(json!({"type": "reset_config"}).to_string().into()))
        .await
        .unwrap();
    let reset = recv_until_type(&mut ws_rx, "config_reset").await;
    assert_eq!(reset["data"]["current_mode"], json!("COMFORT"));

    // 9. Dynamic set_web_bind rebinds listener to a new ephemeral port
    let new_port = free_tcp_port().max(1024);
    ws_tx
        .send(Message::Text(
            json!({"type": "set_web_bind", "host": "127.0.0.1", "port": new_port})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let net_ok = recv_until_type(&mut ws_rx, "network_changed").await;
    assert_eq!(net_ok["ok"], json!(true));

    tokio::time::sleep(Duration::from_millis(250)).await;
    let (code_new, body_new) = http_get(new_port, "/").await;
    assert_eq!(code_new, 200);
    assert!(body_new.contains("UI"));

    srv.stop().await;
}

#[test]
fn test_is_shutdown_command_handles_bom_crlf_and_whitespace() {
    assert!(is_shutdown_command(b"shutdown\n"));
    assert!(is_shutdown_command(b"shutdown\r\n"));
    assert!(is_shutdown_command(b"\xef\xbb\xbfshutdown\r\n"));
    assert!(is_shutdown_command(b"  SHUTDOWN \r\n"));
    assert!(is_shutdown_command(b"shutdown"));

    assert!(!is_shutdown_command(b""));
    assert!(!is_shutdown_command(b"\n"));
    assert!(!is_shutdown_command(b"ping\n"));
    assert!(!is_shutdown_command(b"\xff\xfeshutdown\n"));
}

#[cfg(windows)]
fn assert_backend_exits_on_stdin(payload: &[u8]) {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpStream as StdTcpStream, UdpSocket};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Instant;

    let tmp = TempDir::new().unwrap();
    let tcp_port = free_tcp_port().max(1024);
    let udp_port = {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.local_addr().unwrap().port()
    };

    fs::write(
        tmp.path().join("tcu_config.json"),
        serde_json::to_string_pretty(&json!({
            "web_enabled": true,
            "web_host": "127.0.0.1",
            "web_port": tcp_port,
            "udp_port": udp_port,
        }))
        .unwrap(),
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_VirtualTCU"))
        .arg("--backend-only")
        .arg("--data-dir")
        .arg(tmp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn VirtualTCU --backend-only");

    let mut child_stdin = child.stdin.take().expect("piped stdin");
    let child_stdout = child.stdout.take().expect("piped stdout");

    let (line_tx, line_rx) = mpsc::channel::<String>();
    thread::spawn(move || {
        let reader = BufReader::new(child_stdout);
        for line in reader.lines().map_while(Result::ok) {
            let _ = line_tx.send(line);
        }
    });

    let ready_deadline = Instant::now() + Duration::from_secs(5);
    let mut ready = false;
    while Instant::now() < ready_deadline {
        let remaining = ready_deadline.saturating_duration_since(Instant::now());
        match line_rx.recv_timeout(remaining) {
            Ok(line) if line.contains("[backend-ready]") => {
                ready = true;
                break;
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    if !ready {
        let _ = child.kill();
        let _ = child.wait();
        panic!("VirtualTCU did not emit [backend-ready] within 5s");
    }

    // Keep an HTTP Keep-Alive connection open across shutdown.
    let mut stream = StdTcpStream::connect(("127.0.0.1", tcp_port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let req = format!(
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{tcp_port}\r\nConnection: keep-alive\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut resp_buf = [0u8; 256];
    let n = stream.read(&mut resp_buf).unwrap();
    let resp_head = String::from_utf8_lossy(&resp_buf[..n]);
    assert!(
        resp_head.starts_with("HTTP/1.1"),
        "unexpected HTTP response: {resp_head}"
    );

    // Send shutdown command and flush WITHOUT closing stdin.
    child_stdin.write_all(payload).unwrap();
    child_stdin.flush().unwrap();

    let exit_deadline = Instant::now() + Duration::from_millis(2000);
    let mut exit_status = None;
    while Instant::now() < exit_deadline {
        match child.try_wait().unwrap() {
            Some(status) => {
                exit_status = Some(status);
                break;
            }
            None => thread::sleep(Duration::from_millis(20)),
        }
    }

    if exit_status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
        panic!(
            "VirtualTCU did not exit within 2s after stdin payload {:?} with open stdin",
            String::from_utf8_lossy(payload)
        );
    }

    let status = exit_status.unwrap();
    assert!(status.success(), "expected exit code 0, got {status}");

    drop(child_stdin);
    drop(stream);
}

#[cfg(windows)]
#[test]
fn test_backend_only_exits_on_stdin_shutdown_without_closing_pipe() {
    assert_backend_exits_on_stdin(b"\xef\xbb\xbfshutdown\r\n");
    assert_backend_exits_on_stdin(b"shutdown\n");
}

#[test]
fn test_web_server_runner_serves_embedded_assets_and_rebinds() {
    use std::io::{Read, Write};
    use std::net::{TcpStream as StdTcpStream, UdpSocket};
    use virtual_tcu::web::WebServerRunner;

    let tmp = TempDir::new().unwrap();
    let cfg = Arc::new(ConfigStore::from_path(tmp.path().join("cfg.json")));
    let p1 = free_tcp_port().max(1024);
    let p2 = free_tcp_port().max(1024);
    let udp_port = {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.local_addr().unwrap().port()
    };
    cfg.set_network("127.0.0.1", &json!(p1), &json!(udp_port))
        .unwrap();

    let prof = ProfileStore::from_path(tmp.path().join("prof.json"));
    let logger = Arc::new(TelemetryLogger::with_log_dir(tmp.path().to_path_buf()));
    let tcu = Arc::new(TCULogic::new(
        Arc::new(DummyOut),
        prof,
        Arc::clone(&cfg),
        Arc::clone(&logger),
        None,
    ));
    let recv = Arc::new(TelemetryReceiver::new(
        Arc::clone(&logger),
        Arc::clone(&cfg),
        None,
    ));

    let mut runner = WebServerRunner::start(recv, tcu, Arc::clone(&cfg), logger).unwrap();
    assert_eq!(runner.bound_addr(), ("127.0.0.1", p1));

    let mut s1 = StdTcpStream::connect(("127.0.0.1", p1)).unwrap();
    s1.write_all(format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{p1}\r\nConnection: close\r\n\r\n").as_bytes())
        .unwrap();
    let mut resp1 = String::new();
    s1.read_to_string(&mut resp1).unwrap();
    assert!(resp1.contains("200 OK"));
    assert!(resp1.contains("Virtual TCU"));
    let js_path = resp1
        .split('"')
        .find(|s| s.starts_with("/assets/") && s.ends_with(".js"))
        .expect("embedded index.html should reference /assets/*.js")
        .to_string();

    cfg.set_web_bind("127.0.0.1", &json!(p2)).unwrap();
    let (h, p) = runner.rebind().unwrap();
    assert_eq!((h.as_str(), p), ("127.0.0.1", p2));

    let mut s2 = StdTcpStream::connect(("127.0.0.1", p2)).unwrap();
    s2.write_all(
        format!("GET {js_path} HTTP/1.1\r\nHost: 127.0.0.1:{p2}\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    )
    .unwrap();
    let mut buf2 = [0u8; 128];
    let n2 = s2.read(&mut buf2).unwrap();
    let head2 = String::from_utf8_lossy(&buf2[..n2]);
    assert!(head2.contains("200 OK"));

    runner.stop();
}
