use super::*;
use crate::wav_stream::{AudioDither, WavBitDepth, WavStreamWriter};
use std::{
    io,
    sync::mpsc::{Sender, channel},
    thread::JoinHandle,
};

#[derive(Debug)]
pub(super) struct RecordingWriter {
    sender: Option<Sender<Vec<f32>>>,
    handle: Option<JoinHandle<io::Result<()>>>,
}

impl RecordingWriter {
    fn start(path: PathBuf, channels: usize, sample_rate: u32) -> io::Result<Self> {
        let (sender, receiver) = channel::<Vec<f32>>();
        let handle = std::thread::Builder::new()
            .name(format!("maolan-record-{}", path.display()))
            .spawn(move || {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut writer = WavStreamWriter::create(
                    &path,
                    channels,
                    sample_rate,
                    WavBitDepth::Float32,
                    AudioDither::None,
                )?;
                while let Ok(samples) = receiver.recv() {
                    writer.write_interleaved_f32(&samples)?;
                }
                writer.finalize()
            })?;
        Ok(Self {
            sender: Some(sender),
            handle: Some(handle),
        })
    }

    fn append(&self, samples: Vec<f32>) -> io::Result<()> {
        self.sender
            .as_ref()
            .expect("recording writer closed")
            .send(samples)
            .map_err(|_| io::Error::other("recording writer stopped"))
    }

    fn finish(&mut self) -> io::Result<()> {
        self.sender.take();
        let Some(handle) = self.handle.take() else {
            return Ok(());
        };
        match handle.join() {
            Ok(result) => result,
            Err(_) => Err(io::Error::other("recording writer panicked")),
        }
    }
}

#[derive(Debug)]
enum RecordingStorage {
    Writer(RecordingWriter),
    Failed(String),
    #[cfg(test)]
    Samples(Vec<f32>),
}

#[derive(Debug)]
pub struct RecordingSession {
    pub(crate) start_sample: usize,
    pub(crate) channels: usize,
    pub(crate) file_name: String,
    pub(crate) stripe_peaks: Vec<Vec<[f32; 2]>>,
    pub(crate) current_stripe_frames: usize,
    storage: RecordingStorage,
    append_error: Option<String>,
}

impl RecordingSession {
    pub(crate) fn new(
        start_sample: usize,
        channels: usize,
        file_name: String,
        path: Option<PathBuf>,
        sample_rate: u32,
    ) -> Self {
        let storage = match path {
            Some(path) => match RecordingWriter::start(path, channels, sample_rate) {
                Ok(writer) => RecordingStorage::Writer(writer),
                Err(error) => RecordingStorage::Failed(error.to_string()),
            },
            None => RecordingStorage::Failed("Recording session path is not set".to_string()),
        };
        Self {
            start_sample,
            channels,
            file_name,
            stripe_peaks: vec![Vec::new(); channels],
            current_stripe_frames: 0,
            storage,
            append_error: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn from_samples(
        start_sample: usize,
        samples: Vec<f32>,
        channels: usize,
        file_name: String,
        stripe_peaks: Vec<Vec<[f32; 2]>>,
        current_stripe_frames: usize,
    ) -> Self {
        Self {
            start_sample,
            channels,
            file_name,
            stripe_peaks,
            current_stripe_frames,
            storage: RecordingStorage::Samples(samples),
            append_error: None,
        }
    }

    pub(crate) fn append(&mut self, samples: Vec<f32>) {
        let result = match &mut self.storage {
            RecordingStorage::Writer(writer) => writer.append(samples),
            RecordingStorage::Failed(error) => Err(io::Error::other(error.clone())),
            #[cfg(test)]
            RecordingStorage::Samples(destination) => {
                destination.extend_from_slice(&samples);
                Ok(())
            }
        };
        if let Err(error) = result
            && self.append_error.is_none()
        {
            self.append_error = Some(error.to_string());
        }
    }

    pub(super) fn finish(&mut self, audio_dir: &Path, sample_rate: u32) -> io::Result<()> {
        let _ = (audio_dir, sample_rate);
        let storage = std::mem::replace(
            &mut self.storage,
            RecordingStorage::Failed("Recording already finalized".to_string()),
        );
        let write_result = match storage {
            RecordingStorage::Writer(mut writer) => writer.finish(),
            RecordingStorage::Failed(error) => Err(io::Error::other(error)),
            #[cfg(test)]
            RecordingStorage::Samples(samples) => {
                std::fs::create_dir_all(audio_dir)?;
                let mut writer = WavStreamWriter::create(
                    &audio_dir.join(&self.file_name),
                    self.channels,
                    sample_rate,
                    WavBitDepth::Float32,
                    AudioDither::None,
                )?;
                writer.write_interleaved_f32(&samples)?;
                writer.finalize()
            }
        };
        write_result?;
        if let Some(error) = self.append_error.take() {
            return Err(io::Error::other(error));
        }
        Ok(())
    }
}
