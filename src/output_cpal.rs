//! Sound output through cpal (Linux, macOS, Windows).

use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};

use super::{Engine, Msg, Scope};
use crate::model::Project;

pub type Stream = cpal::Stream;

pub fn open(
    project: Arc<Project>,
    rx: Receiver<Msg>,
    playhead: Arc<AtomicUsize>,
    scope: Arc<Scope>,
    error: Arc<Mutex<Option<String>>>,
) -> Result<Stream, String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no output device")?;
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let engine = Engine::new(project, config.sample_rate, playhead, scope);
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, config, engine, rx, error),
        SampleFormat::F64 => build::<f64>(&device, config, engine, rx, error),
        SampleFormat::I16 => build::<i16>(&device, config, engine, rx, error),
        SampleFormat::I24 => build::<cpal::I24>(&device, config, engine, rx, error),
        SampleFormat::I32 => build::<i32>(&device, config, engine, rx, error),
        SampleFormat::U8 => build::<u8>(&device, config, engine, rx, error),
        SampleFormat::U16 => build::<u16>(&device, config, engine, rx, error),
        other => return Err(format!("unsupported sample format {other}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: StreamConfig,
    mut engine: Engine,
    rx: Receiver<Msg>,
    error: Arc<Mutex<Option<String>>>,
) -> Result<cpal::Stream, String> {
    let channels = usize::from(config.channels).max(1);
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                while let Ok(msg) = rx.try_recv() {
                    engine.handle(msg);
                }
                for frame in data.chunks_mut(channels) {
                    frame.fill(T::from_sample(engine.next_frame()));
                }
            },
            // Printing here would corrupt the screen, so hand it to the UI.
            move |e| {
                if let Ok(mut slot) = error.lock() {
                    *slot = Some(format!("audio: {e}"));
                }
            },
            None,
        )
        .map_err(|e| e.to_string())
}
