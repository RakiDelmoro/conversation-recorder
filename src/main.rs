//! Conversation recorder firmware entry point and status loop.

mod audio;
mod config;
mod protocol;
mod queue;
mod recorder;
mod usb;
mod vadnet;
mod xvf3800;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use esp_idf_hal::delay::FreeRtos;
use esp_idf_hal::gpio::PinDriver;
use esp_idf_hal::peripherals::Peripherals;
use esp_idf_svc::log::EspLogger;
use log::{error, info};

use crate::queue::SharedQueue;

const LED_BACKLOG_BYTES: usize = 262_144;
/// Status LED sample period. Kept at or below every pattern's on-time so a
/// pulse can never fall between two samples of the loop.
const LED_TICK_MS: u64 = 10;

fn main() -> Result<()> {
    esp_idf_svc::sys::link_patches();
    EspLogger::initialize_default();

    let Peripherals {
        i2s0,
        i2c0,
        pins,
        usb_serial,
        ..
    } = Peripherals::take()?;

    let shared = Arc::new(SharedQueue::new(config::QUEUE_BYTES)?);
    let recording = Arc::new(AtomicBool::new(false));
    let audio_ok = Arc::new(AtomicBool::new(false));
    let usb_link = Arc::new(AtomicBool::new(false));
    let host_ready = Arc::new(AtomicBool::new(false));
    let ring_speech = Arc::new(AtomicBool::new(false));

    let mut led = PinDriver::output(pins.gpio21)?;
    led.set_high()?;

    {
        let shared = shared.clone();
        let link = usb_link.clone();
        let host_ready = host_ready.clone();
        std::thread::Builder::new()
            .name("usb".into())
            .stack_size(16 * 1024)
            .spawn(move || {
                if let Err(e) = usb::task(
                    usb_serial,
                    pins.gpio19,
                    pins.gpio20,
                    shared,
                    link,
                    host_ready,
                ) {
                    error!("USB task ended: {e}");
                }
            })?;
    }

    {
        let recording = recording.clone();
        let ring_speech = ring_speech.clone();
        std::thread::Builder::new()
            .name("xvf".into())
            .stack_size(6 * 1024)
            .spawn(move || {
                if let Err(e) = xvf3800::task(
                    i2c0,
                    pins.gpio5,
                    pins.gpio6,
                    recording,
                    ring_speech,
                ) {
                    error!("XVF3800 task ended: {e}");
                }
            })?;
    }

    {
        let shared = shared.clone();
        let recording = recording.clone();
        let audio_ok = audio_ok.clone();
        let host_ready = host_ready.clone();
        let ring_speech = ring_speech.clone();
        std::thread::Builder::new()
            .name("audio".into())
            .stack_size(64 * 1024)
            .spawn(move || {
                if let Err(e) = audio::task(
                    i2s0,
                    pins.gpio8,
                    pins.gpio7,
                    pins.gpio43,
                    shared,
                    recording,
                    audio_ok,
                    host_ready,
                    ring_speech,
                ) {
                    error!("audio task ended: {e}");
                }
            })?;
    }

    let mut last_stats = Instant::now();

    loop {
        let connected = usb_link.load(Ordering::Relaxed);
        let ready = host_ready.load(Ordering::Relaxed);
        let backlog = shared.bytes();
        let is_recording = recording.load(Ordering::Relaxed);
        // Every pattern has on_ms >= LED_TICK_MS, so no pulse can fall between
        // two samples of the loop.
        let (on_ms, period_ms) = if !audio_ok.load(Ordering::Relaxed) || !connected {
            (100u64, 200u64)
        } else if backlog > LED_BACKLOG_BYTES {
            (500, 1_000)
        } else if is_recording {
            (LED_TICK_MS, LED_TICK_MS)
        } else if !ready {
            (100, 1_000)
        } else {
            (50, 2_000)
        };
        let t_ms = (unsafe { esp_idf_svc::sys::esp_timer_get_time() } / 1000) as u64;
        if t_ms % period_ms < on_ms {
            led.set_low()?;
        } else {
            led.set_high()?;
        }

        if last_stats.elapsed() >= Duration::from_secs(30) {
            let psram_free = unsafe {
                esp_idf_svc::sys::heap_caps_get_free_size(esp_idf_svc::sys::MALLOC_CAP_SPIRAM)
            };
            info!(
                "app: queue={} B, psram_free={} B, recording={}",
                backlog, psram_free, is_recording
            );
            last_stats = Instant::now();
        }

        FreeRtos::delay_ms(LED_TICK_MS as u32);
    }
}
