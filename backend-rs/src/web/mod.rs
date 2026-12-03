pub mod server;

use std::sync::Arc;
use std::time::Duration;

use tokio::runtime::Runtime;

use crate::config::ConfigStore;
use crate::logic::TCULogic;
use crate::telemetry::{TelemetryLogger, TelemetryReceiver};

pub use server::WebServer;

/// Owns a dedicated single-worker Tokio runtime hosting [`WebServer`] for synchronous callers.
pub struct WebServerRunner {
    rt: Runtime,
    server: Arc<WebServer>,
    bound_host: String,
    bound_port: u16,
}

impl WebServerRunner {
    pub fn start(
        recv: Arc<TelemetryReceiver>,
        tcu: Arc<TCULogic>,
        config: Arc<ConfigStore>,
        logger: Arc<TelemetryLogger>,
    ) -> Result<Self, String> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("VirtualTCU-Web")
            .enable_all()
            .build()
            .map_err(|e| format!("初始化 WEB 运行时失败：{e}"))?;

        let server = WebServer::new(recv, tcu, config, logger, "full", None);
        let (bound_host, bound_port) = rt.block_on(server.start())?;

        Ok(Self {
            rt,
            server,
            bound_host,
            bound_port,
        })
    }

    pub fn bound_addr(&self) -> (&str, u16) {
        (&self.bound_host, self.bound_port)
    }

    pub fn rebind(&mut self) -> Result<(String, u16), String> {
        let ok = self.rt.block_on(self.server.restart_listener());
        let (host, port) = self.rt.block_on(self.server.bound_addr());
        self.bound_host = host.clone();
        self.bound_port = port;
        if ok {
            Ok((host, port))
        } else {
            Err(format!("WEB 端口 {port} 绑定失败，已回退至 {host}:{port}"))
        }
    }

    pub fn stop(self) {
        self.rt.block_on(self.server.stop());
        self.rt.shutdown_timeout(Duration::from_millis(500));
    }
}
