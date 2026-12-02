use crate::telemetry::model::Telemetry;

pub const FH6_PACKET_SIZE: usize = 324;

#[inline]
fn read_i32_le(data: &[u8], offset: usize) -> i32 {
    i32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

#[inline]
fn read_u32_le(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

#[inline]
fn read_f32_le(data: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

/// Parse a 324-byte FH6 "Car Dash" little-endian UDP telemetry packet.
pub fn parse_fh6_packet(data: &[u8]) -> Option<Telemetry> {
    if data.len() < FH6_PACKET_SIZE {
        return None;
    }
    let gear = data[319];
    Some(Telemetry {
        is_race_on: read_i32_le(data, 0),
        session_timestamp: read_u32_le(data, 4),
        engine_max_rpm: read_f32_le(data, 8),
        idle_rpm: read_f32_le(data, 12),
        current_rpm: read_f32_le(data, 16),
        accel_x: read_f32_le(data, 20),
        accel_y: read_f32_le(data, 24),
        accel_z: read_f32_le(data, 28),
        vel_x: read_f32_le(data, 32),
        vel_y: read_f32_le(data, 36),
        vel_z: read_f32_le(data, 40),
        ang_vel_x: read_f32_le(data, 44),
        ang_vel_y: read_f32_le(data, 48),
        ang_vel_z: read_f32_le(data, 52),
        slip_fl: read_f32_le(data, 136),
        slip_fr: read_f32_le(data, 140),
        slip_rl: read_f32_le(data, 144),
        slip_rr: read_f32_le(data, 148),
        car_ordinal: read_i32_le(data, 212),
        car_class: read_i32_le(data, 216),
        pi: read_i32_le(data, 220),
        drivetrain: read_i32_le(data, 224),
        num_cylinders: read_i32_le(data, 228),
        speed_ms: read_f32_le(data, 256),
        power_w: read_f32_le(data, 260),
        torque_nm: read_f32_le(data, 264),
        boost_raw: read_f32_le(data, 284),
        accel_raw: data[315],
        brake_raw: data[316],
        clutch_raw: data[317],
        gear,
        is_shifting: gear > 10,
        profile_tune_id: 0,
    })
}
