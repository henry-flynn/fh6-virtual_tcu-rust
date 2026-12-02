/// Contract for injecting shift commands into the game.
pub trait OutputInterface: Send + Sync {
    /// Human-readable label for the upshift action (e.g. "e" or "B13").
    fn key_up(&self) -> String;

    /// Human-readable label for the downshift action (e.g. "q" or "B14").
    fn key_down(&self) -> String;

    /// Return true if `key` was injected by this output within the self-press window.
    fn is_self_press(&self, key: &str) -> bool;

    /// Trigger a shift to the specified gear (non-blocking).
    fn shift_to(&self, from_gear: u8, target_gear: u8);

    /// Trigger a shift while bypassing clutch assistance.
    fn shift_no_clutch(&self, from_gear: u8, target_gear: u8) {
        self.shift_to(from_gear, target_gear);
    }

    /// Release any OS resources (thread pools, device handles, hooks).
    fn shutdown(&self);

    fn relearn_blip_supported(&self) -> bool {
        false
    }

    fn begin_relearn_blip(&self, _throttle_key: &str, _clutch_key: &str) {}

    fn end_relearn_blip(&self) {}

    /// Backend name reported in WebSocket `init.effective_output_mode` ("keyboard" or "vjoy").
    fn effective_mode_name(&self) -> &'static str {
        "keyboard"
    }
}
