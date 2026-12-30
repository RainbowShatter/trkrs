//! Sound output through Android's native AAudio, for Termux. It needs no app
//! context, unlike cpal's Android backend.

use std::ffi::c_void;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use ndk::audio::{
    AudioCallbackResult, AudioDirection, AudioFormat, AudioPerformanceMode, AudioStream,
    AudioStreamBuilder,
};

use super::{Engine, Msg, Scope};
use crate::model::Project;

/// AAudio resamples to the hardware rate if it has to.
const RATE: u32 = 48_000;
const STEREO: usize = 2;

pub type Stream = AudioStream;

pub fn open(
    project: Arc<Project>,
    rx: Receiver<Msg>,
    playhead: Arc<AtomicUsize>,
    scope: Arc<Scope>,
    error: Arc<Mutex<Option<String>>>,
) -> Result<Stream, String> {
    let mut engine = Engine::new(project, RATE, playhead, scope);
    let stream = AudioStreamBuilder::new()
        .map_err(|e| e.to_string())?
        .direction(AudioDirection::Output)
        .format(AudioFormat::PCM_Float)
        .channel_count(STEREO as i32)
        .sample_rate(RATE as i32)
        .performance_mode(AudioPerformanceMode::LowLatency)
        .data_callback(Box::new(move |_, data: *mut c_void, frames: i32| {
            while let Ok(msg) = rx.try_recv() {
                engine.handle(msg);
            }
            let length = usize::try_from(frames).unwrap_or(0) * STEREO;
            // SAFETY: AAudio passes a buffer of `frames` frames in the format
            // and channel count requested above, both checked after opening,
            // and nothing else touches it during the callback.
            let data = unsafe { std::slice::from_raw_parts_mut(data.cast::<f32>(), length) };
            for frame in data.chunks_mut(STEREO) {
                frame.fill(engine.next_frame());
            }
            AudioCallbackResult::Continue
        }))
        // Printing here would corrupt the screen, so hand it to the UI.
        .error_callback(Box::new(move |_, e| {
            if let Ok(mut slot) = error.lock() {
                *slot = Some(format!("audio: {e} (restart trkrs)"));
            }
        }))
        .open_stream()
        .map_err(|e| e.to_string())?;
    // The stream has not started, so a mismatch never reaches the callback.
    if stream.format() != AudioFormat::PCM_Float
        || stream.channel_count() != STEREO as i32
        || stream.sample_rate() != RATE as i32
    {
        return Err("device refused the audio format".into());
    }
    stream.request_start().map_err(|e| e.to_string())?;
    Ok(stream)
}
