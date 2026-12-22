//! The microphone: opening it, and cutting its sound into slices on a thread of its own.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::error::AppError;

use super::audio::{self, ChunkPlan, Chunker, Resampler};
use super::permission;

/// A microphone that has given only exact zeros for this long is not shared with the app.
const SILENT_DEVICE: Duration = Duration::from_millis(1500);

fn silent_device_message() -> String {
    if cfg!(target_os = "macos") {
        permission::denied_message(permission::status().borrowed)
    } else {
        "The microphone gives no sound. Check that it is connected and not muted.".into()
    }
}

/// A recording stops by itself after this long.
const MAX_SECONDS: u64 = 30 * 60;

/// Names of the microphones the system offers.
pub fn input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    let mut names: Vec<String> = devices.filter_map(|device| device.name().ok()).collect();
    names.sort();
    names.dedup();
    names
}

fn pick_device(name: &str) -> Result<cpal::Device, AppError> {
    let host = cpal::default_host();
    if !name.is_empty() {
        if let Ok(mut devices) = host.input_devices() {
            if let Some(found) = devices.find(|device| device.name().is_ok_and(|n| n == name)) {
                return Ok(found);
            }
        }
    }
    host.default_input_device()
        .ok_or_else(|| AppError::Message("no microphone was found".into()))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LevelEvent {
    session_id: String,
    level: f32,
}

pub(super) enum Work {
    /// A piece of speech, its number, and the silence before it in ms.
    Slice(u32, Vec<f32>, u32),
    /// Capture ended. Holds the whole recording when it is to be kept, and a capture error if any.
    End(Vec<i16>, Option<String>),
}

/// Runs on its own thread: owns the microphone until the stop flag is set.
#[allow(clippy::too_many_arguments)]
pub(super) fn capture(
    app: &AppHandle,
    id: &str,
    device: &str,
    plan: ChunkPlan,
    keep: bool,
    slices: bool,
    stop: &AtomicBool,
    work: &tokio::sync::mpsc::UnboundedSender<Work>,
    ready: &std::sync::mpsc::Sender<Result<(), String>>,
) {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<f32>>();
    let failed = Arc::new(Mutex::new(None::<String>));
    let opened = (|| -> Result<(cpal::Stream, u32, u16), AppError> {
        let device = pick_device(device)?;
        let config = device
            .default_input_config()
            .map_err(|err| AppError::Message(format!("the microphone cannot be used: {err}")))?;
        let rate = config.sample_rate().0;
        let channels = config.channels();
        let on_error = {
            let failed = failed.clone();
            move |err: cpal::StreamError| {
                *failed
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some(format!("the microphone stopped: {err}"));
            }
        };
        let stream_config: cpal::StreamConfig = config.clone().into();
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &stream_config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    let _ = tx.send(data.to_vec());
                },
                on_error,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_input_stream(
                &stream_config,
                move |data: &[i16], _: &cpal::InputCallbackInfo| {
                    let _ = tx.send(data.iter().map(|s| f32::from(*s) / 32768.0).collect());
                },
                on_error,
                None,
            ),
            cpal::SampleFormat::U16 => device.build_input_stream(
                &stream_config,
                move |data: &[u16], _: &cpal::InputCallbackInfo| {
                    let _ = tx.send(
                        data.iter()
                            .map(|s| (f32::from(*s) - 32768.0) / 32768.0)
                            .collect(),
                    );
                },
                on_error,
                None,
            ),
            other => {
                return Err(AppError::Message(format!(
                    "the microphone format {other:?} is not supported"
                )))
            }
        }
        .map_err(|err| AppError::Message(format!("the microphone cannot be opened: {err}")))?;
        stream
            .play()
            .map_err(|err| AppError::Message(format!("the microphone cannot be started: {err}")))?;
        Ok((stream, rate, channels))
    })();
    let (stream, rate, channels) = match opened {
        Ok(opened) => {
            let _ = ready.send(Ok(()));
            opened
        }
        Err(err) => {
            let _ = ready.send(Err(err.to_string()));
            return;
        }
    };

    let mut resampler = Resampler::new(rate, channels);
    let mut chunker = Chunker::new(plan);
    let mut mono = Vec::new();
    let mut all: Vec<i16> = Vec::new();
    let keep_cap = crate::media::MAX_MEDIA_BYTES / 2 - 64;
    let mut seq = 0_u32;
    let started = Instant::now();
    let mut last_level = Instant::now();
    let mut error = None;
    // A microphone the system will not share delivers exact zeros instead of failing.
    let mut any_sound = false;
    loop {
        if stop.load(Ordering::SeqCst) || started.elapsed().as_secs() >= MAX_SECONDS {
            break;
        }
        if !any_sound && started.elapsed() >= SILENT_DEVICE {
            error = Some(silent_device_message());
            // Silence is not worth keeping as a recording.
            all.clear();
            break;
        }
        if let Some(message) = failed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            error = Some(message);
            break;
        }
        let Ok(data) = rx.recv_timeout(Duration::from_millis(60)) else {
            continue;
        };
        any_sound = any_sound || data.iter().any(|sample| *sample != 0.0);
        mono.clear();
        resampler.push(&data, &mut mono);
        if keep && all.len() < keep_cap {
            all.extend(audio::to_pcm(&mono));
        }
        for slice in chunker.push(&mono) {
            let pause = chunker.take_pause();
            if slices {
                let _ = work.send(Work::Slice(seq, slice, pause));
                seq += 1;
            }
        }
        if last_level.elapsed() >= Duration::from_millis(120) {
            last_level = Instant::now();
            let _ = app.emit(
                "speech-level",
                LevelEvent {
                    session_id: id.to_string(),
                    level: (chunker.take_level() * 6.0).min(1.0),
                },
            );
        }
    }
    drop(stream);
    if slices {
        if let Some(slice) = chunker.finish() {
            let pause = chunker.take_pause();
            let _ = work.send(Work::Slice(seq, slice, pause));
        }
    }
    let _ = work.send(Work::End(all, error));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opens the real default microphone for two seconds and prints what arrives.
    /// `cargo test mic_probe -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn mic_probe() {
        let device = pick_device("").expect("a microphone");
        let config = device.default_input_config().expect("a format");
        println!("device {:?} {:?}", device.name(), config);
        let (tx, rx) = std::sync::mpsc::channel::<Vec<f32>>();
        let stream = device
            .build_input_stream(
                &config.clone().into(),
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    let _ = tx.send(data.to_vec());
                },
                |err| println!("stream error {err}"),
                None,
            )
            .expect("stream");
        stream.play().expect("play");
        let started = Instant::now();
        let (mut count, mut peak, mut nonzero) = (0_usize, 0_f32, 0_usize);
        while started.elapsed() < Duration::from_secs(2) {
            if let Ok(data) = rx.recv_timeout(Duration::from_millis(100)) {
                count += data.len();
                nonzero += data.iter().filter(|s| **s != 0.0).count();
                peak = data.iter().fold(peak, |p, s| p.max(s.abs()));
            }
        }
        println!("samples {count} nonzero {nonzero} peak {peak}");
    }
}
