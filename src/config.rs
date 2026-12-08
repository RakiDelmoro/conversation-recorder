// User-tunable values. Keep hardware-variant knobs together at the bottom.

pub const I2S_RATE: u32 = 48_000;
pub const I2S_SLAVE: bool = true; // XVF3800 drives BCLK/WS
pub const I2S_BITS: u32 = 32; // v1.0.9 I2S image uses 32-bit slots
pub const I2S_CHANNEL: usize = 0; // 0 = ASR lane routed at boot, 1 = default R ASR lane

/// Continuous non-speech that closes an open session. A session never drops
/// audio while it is open, so the closing tail is recorded in full.
pub const SILENCE_TIMEOUT_MS: u64 = 60_000;
/// Speech VADNet must report before the gate opens. The pre-roll keeps the
/// audio before the gate, so the first word is not lost.
pub const MIN_SPEECH_MS: u32 = 300;
/// Audio retained before the gate opens and flushed as the first records.
pub const PRE_ROLL_MS: u32 = 5_000;
/// A receiver must have announced itself this recently for the gate to open.
pub const HOST_READY_TIMEOUT_MS: u64 = 2_000;
/// Keep the ring blue this long after the last speech block inside an open
/// session, then turn it off.
pub const RING_SPEECH_HOLD_MS: u32 = 400;
/// Unacknowledged audio held in PSRAM. At 32 KB/s this is about 128 s.
pub const QUEUE_BYTES: usize = 4 * 1024 * 1024;

pub const XVF3800_ADDR: u8 = 0x2C;
