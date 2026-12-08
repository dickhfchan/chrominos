//! The default sound output device, through cpal (whose platform calls
//! are its own: this crate stays free of `unsafe` here).

use crate::audio::Queue;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// An open output stream playing from a [`Queue`]. Not `Send` (cpal's
/// streams stay on the thread that made them): the player's audio thread
/// owns it.
pub(crate) struct Output {
    /// `None` for a test's output, which the test drains itself.
    _stream: Option<cpal::Stream>,
    pub queue: Arc<Mutex<Queue>>,
    pub rate: u32,
    pub channels: usize,
}

impl Output {
    /// Opens the default output device at its own rate and channel count.
    pub fn open() -> Result<Self, String> {
        let device = cpal::default_host().default_output_device().ok_or("no sound output device")?;
        let config = device.default_output_config().map_err(|e| format!("sound output: {e}"))?;
        if config.sample_format() != cpal::SampleFormat::F32 {
            return Err(format!("sound output: unsupported sample format {}", config.sample_format()));
        }
        let config: cpal::StreamConfig = config.into();
        let (rate, channels) = (config.sample_rate.0, usize::from(config.channels));
        let queue = Arc::new(Mutex::new(Queue::new(rate, channels)));
        let shared = Arc::clone(&queue);
        let stream = device
            .build_output_stream(
                &config,
                move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
                    // When this buffer will be heard.
                    let ts = info.timestamp();
                    let at = Instant::now() + ts.playback.duration_since(&ts.callback).unwrap_or_default();
                    match shared.lock() {
                        Ok(mut q) => q.fill(data, at),
                        Err(_) => data.fill(0.0),
                    }
                },
                |e| eprintln!("[media] sound output: {e}"),
                None,
            )
            .map_err(|e| format!("sound output: {e}"))?;
        stream.play().map_err(|e| format!("sound output: {e}"))?;
        Ok(Self { _stream: Some(stream), queue, rate, channels })
    }

    /// An output without a device: whoever holds the queue plays it.
    #[cfg(test)]
    pub fn detached(rate: u32, channels: usize) -> Self {
        Self { _stream: None, queue: Arc::new(Mutex::new(Queue::new(rate, channels))), rate, channels }
    }
}
