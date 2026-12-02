pub const VERSION: &str = "13.10.2";

#[macro_export]
macro_rules! tcu_log {
    ($($arg:tt)*) => {
        $crate::telemetry::log_capture::log_capture().emit(&format!($($arg)*))
    };
}

pub mod app;
pub mod bootstrap;
pub mod clock;
pub mod config;
pub mod core;
pub mod detectors;
pub mod input;
pub mod integrations;
pub mod learning;
pub mod logic;
pub mod paths;
pub mod state;
pub mod storage;
pub mod telemetry;
pub mod web;
