pub mod interface;
pub mod keyboard_output;
pub mod win_keyboard;

pub use interface::OutputInterface;
pub use keyboard_output::KeyboardOutput;
pub use win_keyboard::{key_name_to_vk, GlobalKeyboardHook, KeyInjector, WinKeyInjector};
