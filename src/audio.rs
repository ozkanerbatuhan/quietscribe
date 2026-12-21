//! Records what you hear (WASAPI loopback) and your microphone into
//! 16 kHz mono WAV segments for Whisper. Two streams give a free speaker split:
//! the microphone is "Me", the loopback is "Others".

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};

pub const RATE: u32 = 16_000;

/// One finished stretch of audio, one file per stream that had sound.
pub struct Segment {
    pub start: String,
    pub files: Vec<(String, PathBuf)>, // (speaker, wav)
}

struct Stream {
    speaker: &'static str,
    client: IAudioClient,
    capture: IAudioCaptureClient,
    channels: usize,
    rate: u32,
    float: bool,
    bits: u16,
    buf: Vec<f32>,
    // resampler position in source frames
    pos: f64,
    last: f32,
}

impl Stream {
    unsafe fn open(
        enumerator: &IMMDeviceEnumerator,
        flow: EDataFlow,
        speaker: &'static str,
    ) -> windows::core::Result<Self> {
        let device = enumerator.GetDefaultAudioEndpoint(flow, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let fmt = client.GetMixFormat()?;
        let f = &*fmt;
        let tag = f.wFormatTag as u32;
        let float = if tag == WAVE_FORMAT_EXTENSIBLE {
            let sub = std::ptr::addr_of!((*(fmt as *const WAVEFORMATEXTENSIBLE)).SubFormat)
                .read_unaligned();
            sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        } else {
            tag == WAVE_FORMAT_IEEE_FLOAT
        };
        let (channels, rate, bits) = (f.nChannels as usize, f.nSamplesPerSec, f.wBitsPerSample);
        let flags = if flow == eRender {
            AUDCLNT_STREAMFLAGS_LOOPBACK
        } else {
            0
        };
        let init = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 10_000_000, 0, fmt, None);
        CoTaskMemFree(Some(fmt as *const _));
        init?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        Ok(Self {
            speaker,
            client,
            capture,
            channels,
            rate,
            float,
            bits,
            buf: vec![],
            pos: 0.0,
            last: 0.0,
        })
    }

    /// Pulls all pending packets, downmixes and resamples to 16 kHz.
    unsafe fn pull(&mut self) {
        loop {
            let Ok(n) = self.capture.GetNextPacketSize() else {
                return;
            };
            if n == 0 {
                return;
            }
            let mut data = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            if self
                .capture
                .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                .is_err()
            {
                return;
            }
            let silent = flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
            let mut mono = Vec::with_capacity(frames as usize);
            for i in 0..frames as usize {
                let mut acc = 0.0f32;
                if !silent {
                    for c in 0..self.channels {
                        let k = i * self.channels + c;
                        acc += if self.float && self.bits == 32 {
                            *(data as *const f32).add(k)
                        } else if self.bits == 16 {
                            *(data as *const i16).add(k) as f32 / 32768.0
                        } else if self.bits == 32 {
                            *(data as *const i32).add(k) as f32 / 2147483648.0
                        } else {
                            0.0
                        };
                    }
                }
                mono.push(acc / self.channels.max(1) as f32);
            }
            let _ = self.capture.ReleaseBuffer(frames);
            self.resample(&mono);
        }
    }

    fn resample(&mut self, src: &[f32]) {
        resample(src, self.rate, &mut self.pos, &mut self.last, &mut self.buf);
    }

    fn stop(&self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// Linear-interpolation resampler to 16 kHz that keeps its phase across packets.
/// `pos` is the next output position in source frames, relative to `src[0]`;
/// -1 means the last sample of the previous packet (`last`).
pub fn resample(src: &[f32], rate: u32, pos: &mut f64, last: &mut f32, out: &mut Vec<f32>) {
    if src.is_empty() {
        return;
    }
    let step = rate as f64 / RATE as f64;
    loop {
        let i = pos.floor();
        let bi = i + 1.0;
        if bi as usize >= src.len() {
            break;
        }
        let a = if i < 0.0 { *last } else { src[i as usize] };
        out.push(a + (src[bi as usize] - a) * (*pos - i) as f32);
        *pos += step;
    }
    *last = src[src.len() - 1];
    *pos -= src.len() as f64;
}

pub fn write_wav(path: &Path, samples: &[f32]) -> std::io::Result<()> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    std::fs::write(path, out)
}

/// Root mean square level, to skip silent segments.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

pub struct Recorder {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Recorder {
    /// Starts recording; finished segments go to `tx`.
    pub fn start(
        dir: PathBuf,
        segment_secs: u64,
        tx: Sender<Segment>,
        log: impl Fn(String) + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let enumerator: IMMDeviceEnumerator =
                match CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                    Ok(e) => e,
                    Err(e) => return log(format!("Audio: no device enumerator ({e})")),
                };
            let mut streams = vec![];
            for (flow, who) in [(eRender, "Others"), (eCapture, "Me")] {
                match Stream::open(&enumerator, flow, who) {
                    Ok(s) => streams.push(s),
                    Err(e) => log(format!("Audio: {who} stream not opened ({e})")),
                }
            }
            if streams.is_empty() {
                return;
            }
            let _ = std::fs::create_dir_all(&dir);
            let mut seg_start = Instant::now();
            let mut seg_clock = chrono::Local::now();
            let mut n = 0u32;
            loop {
                let stopping = flag.load(Ordering::Relaxed);
                for s in streams.iter_mut() {
                    s.pull();
                }
                if stopping || seg_start.elapsed() >= Duration::from_secs(segment_secs) {
                    let mut files = vec![];
                    for s in streams.iter_mut() {
                        let samples = std::mem::take(&mut s.buf);
                        // ~ -46 dBFS: below this the segment is silence or hiss
                        if samples.len() > RATE as usize && rms(&samples) > 0.005 {
                            let p = dir.join(format!("seg{n:04}_{}.wav", s.speaker.to_lowercase()));
                            if write_wav(&p, &samples).is_ok() {
                                files.push((s.speaker.to_string(), p));
                            }
                        }
                    }
                    if !files.is_empty() {
                        let _ = tx.send(Segment {
                            start: seg_clock.format("%H:%M:%S").to_string(),
                            files,
                        });
                    }
                    n += 1;
                    seg_start = Instant::now();
                    seg_clock = chrono::Local::now();
                }
                if stopping {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            for s in &streams {
                s.stop();
            }
        });
        Self {
            stop,
            handle: Some(handle),
        }
    }

    /// Flushes the last segment and stops.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_is_valid() {
        let dir = std::env::temp_dir().join("quietscribe-test");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.wav");
        write_wav(&p, &[0.0, 0.5, -0.5, 1.0]).unwrap();
        let b = std::fs::read(&p).unwrap();
        assert_eq!(&b[0..4], b"RIFF");
        assert_eq!(b.len(), 44 + 8);
        assert_eq!(u32::from_le_bytes(b[24..28].try_into().unwrap()), RATE);
    }

    #[test]
    fn resample_48k_to_16k_keeps_duration() {
        let mut buf = vec![];
        let (mut pos, mut last) = (0.0f64, 0.0f32);
        // 1 s of 48 kHz in packets of odd sizes
        let mut t = 0usize;
        for size in [480usize, 441, 1000, 7, 4800, 2000, 33119] {
            let src: Vec<f32> = (t..t + size).map(|i| (i as f32 / 48.0).sin()).collect();
            t += size;
            resample(&src, 48_000, &mut pos, &mut last, &mut buf);
        }
        assert_eq!(t, 41_847);
        let want = (t as f64 / 3.0) as i64;
        assert!(
            (buf.len() as i64 - want).abs() <= 2,
            "{} vs {want}",
            buf.len()
        );
        // continuity across packet edges: a smooth sine never jumps far
        for w in buf.windows(2) {
            assert!((w[1] - w[0]).abs() < 0.1);
        }
    }
}
