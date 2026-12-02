use std::io::ErrorKind;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::config::constants::Cfg;
use crate::config::store::ConfigStore;
use crate::telemetry::logger::TelemetryLogger;
use crate::telemetry::model::Telemetry;
use crate::telemetry::parser::parse_fh6_packet;
use crate::telemetry::udp_hub::UdpTelemetryHub;

pub type PacketCallback = Arc<dyn Fn(Telemetry, &[u8]) + Send + Sync>;

fn now_epoch_s() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

struct LatestState {
    packets_total: u64,
    last_recv_time: f64,
    latest: Option<Telemetry>,
    latest_raw: Option<Vec<u8>>,
}

pub struct TelemetryReceiver {
    logger: Arc<TelemetryLogger>,
    config: Arc<ConfigStore>,
    on_packet: Mutex<Option<PacketCallback>>,
    udp_hub: Arc<UdpTelemetryHub>,
    running: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    bound_port: AtomicU16,
    error_msg: Mutex<String>,
    state: Arc<Mutex<LatestState>>,
    thread_handle: Mutex<Option<JoinHandle<()>>>,
}

impl TelemetryReceiver {
    pub fn new(
        logger: Arc<TelemetryLogger>,
        config: Arc<ConfigStore>,
        on_packet: Option<PacketCallback>,
    ) -> Self {
        let udp_hub = Arc::new(UdpTelemetryHub::new(Arc::clone(&config)));
        Self {
            logger,
            config,
            on_packet: Mutex::new(on_packet),
            udp_hub,
            running: Arc::new(AtomicBool::new(false)),
            generation: Arc::new(AtomicU64::new(0)),
            bound_port: AtomicU16::new(0),
            error_msg: Mutex::new(String::new()),
            state: Arc::new(Mutex::new(LatestState {
                packets_total: 0,
                last_recv_time: 0.0,
                latest: None,
                latest_raw: None,
            })),
            thread_handle: Mutex::new(None),
        }
    }

    pub fn set_on_packet(&self, cb: Option<PacketCallback>) {
        *self.on_packet.lock().expect("on_packet lock poisoned") = cb;
    }

    pub fn start(&self) -> bool {
        let port = self
            .config
            .get_i64("udp_port", Cfg::UDP_PORT as i64)
            .clamp(1, 65535) as u16;
        self.start_on_port(port)
    }

    pub fn start_on_port(&self, port: u16) -> bool {
        if self.running.load(Ordering::Acquire) {
            self.stop();
        }

        // Standard UdpSocket::bind on Windows omits SO_REUSEADDR, failing hard if port is occupied.
        let sock = match UdpSocket::bind(("0.0.0.0", port)) {
            Ok(s) => s,
            Err(e) => {
                *self.error_msg.lock().expect("error_msg lock poisoned") = e.to_string();
                self.bound_port.store(0, Ordering::Release);
                return false;
            }
        };
        let actual_port = sock.local_addr().map(|a| a.port()).unwrap_or(port);
        let _ = sock.set_read_timeout(Some(Duration::from_millis(500)));

        *self.error_msg.lock().expect("error_msg lock poisoned") = String::new();
        self.bound_port.store(actual_port, Ordering::Release);
        let gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;

        {
            let mut s = self.state.lock().expect("TelemetryReceiver state poisoned");
            s.last_recv_time = 0.0;
            s.latest = None;
            s.latest_raw = None;
        }

        self.running.store(true, Ordering::Release);

        let running = Arc::clone(&self.running);
        let gen_ref = Arc::clone(&self.generation);
        let state = Arc::clone(&self.state);
        let logger = Arc::clone(&self.logger);
        let udp_hub = Arc::clone(&self.udp_hub);
        let on_packet = self.on_packet.lock().expect("on_packet lock poisoned").clone();

        let handle = thread::Builder::new()
            .name("UDP_Receiver".to_string())
            .spawn(move || {
                let mut buf = [0u8; 1024];
                while running.load(Ordering::Acquire) && gen_ref.load(Ordering::Acquire) == gen {
                    match sock.recv_from(&mut buf) {
                        Ok((n, _addr)) => {
                            let raw = &buf[..n];
                            let Some(td) = parse_fh6_packet(raw) else {
                                continue;
                            };
                            {
                                let mut s = state.lock().expect("TelemetryReceiver state poisoned");
                                s.packets_total += 1;
                                s.last_recv_time = now_epoch_s();
                                s.latest = Some(td.clone());
                                s.latest_raw = Some(raw.to_vec());
                            }
                            logger.write_packet(raw);
                            udp_hub.forward(raw, actual_port);
                            if let Some(cb) = on_packet.as_ref() {
                                cb(td, raw);
                            }
                        }
                        Err(e)
                            if matches!(
                                e.kind(),
                                ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                            ) =>
                        {
                            continue;
                        }
                        Err(_) => {
                            if !running.load(Ordering::Acquire) {
                                break;
                            }
                            thread::sleep(Duration::from_millis(10));
                        }
                    }
                }
            })
            .ok();

        *self
            .thread_handle
            .lock()
            .expect("thread_handle lock poisoned") = handle;
        println!("  [OK] UDP telemetry on :{actual_port}");
        true
    }

    pub fn restart(&self) -> bool {
        self.stop();
        self.start()
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Some(handle) = self
            .thread_handle
            .lock()
            .expect("thread_handle lock poisoned")
            .take()
        {
            let _ = handle.join();
        }
        self.bound_port.store(0, Ordering::Release);
        self.udp_hub.close();
    }

    pub fn is_live(&self) -> bool {
        let last = self
            .state
            .lock()
            .expect("TelemetryReceiver state poisoned")
            .last_recv_time;
        last > 0.0 && (now_epoch_s() - last) < 2.5
    }

    pub fn packets_total(&self) -> u64 {
        self.state
            .lock()
            .expect("TelemetryReceiver state poisoned")
            .packets_total
    }

    pub fn latest(&self) -> Option<Telemetry> {
        self.state
            .lock()
            .expect("TelemetryReceiver state poisoned")
            .latest
            .clone()
    }

    pub fn latest_raw(&self) -> Option<Vec<u8>> {
        self.state
            .lock()
            .expect("TelemetryReceiver state poisoned")
            .latest_raw
            .clone()
    }

    pub fn bound_port(&self) -> u16 {
        self.bound_port.load(Ordering::Acquire)
    }

    pub fn error_msg(&self) -> String {
        self.error_msg
            .lock()
            .expect("error_msg lock poisoned")
            .clone()
    }

    pub fn udp_hub(&self) -> &Arc<UdpTelemetryHub> {
        &self.udp_hub
    }
}

impl Drop for TelemetryReceiver {
    fn drop(&mut self) {
        self.stop();
    }
}
