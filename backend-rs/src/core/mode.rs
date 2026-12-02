use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    Comfort,
    Race,
    Drift,
    Offroad,
    Manual,
}

pub const MODE_ORDER: [Mode; 5] = [
    Mode::Comfort,
    Mode::Race,
    Mode::Drift,
    Mode::Offroad,
    Mode::Manual,
];

impl Mode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::Comfort => "COMFORT",
            Mode::Race => "RACE",
            Mode::Drift => "DRIFT",
            Mode::Offroad => "OFFROAD",
            Mode::Manual => "MANUAL",
        }
    }

    pub fn from_str_exact(s: &str) -> Option<Self> {
        match s {
            "COMFORT" => Some(Mode::Comfort),
            "RACE" => Some(Mode::Race),
            "DRIFT" => Some(Mode::Drift),
            "OFFROAD" => Some(Mode::Offroad),
            "MANUAL" => Some(Mode::Manual),
            _ => None,
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
