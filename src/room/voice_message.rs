//! Native Matrix MSC3245 / MSC1767 voice message recording, WAV container encoding,
//! waveform sampling, and E2EE-safe sending.

use std::fmt;
use std::time::{Duration, Instant};

use makepad_widgets::Cx;
use matrix_sdk::{
    Room,
    attachment::{AttachmentConfig, AttachmentInfo, BaseAudioInfo},
    room::reply::Reply,
    ruma::{OwnedEventId, OwnedRoomId, UInt, events::room::message::TextMessageEventContent},
};
use serde_json::{Value, json};

use crate::sliding_sync::get_client;

/// Standard mono speech sample rate used for encoded WAV voice recordings.
pub const VOICE_SAMPLE_RATE_HZ: u32 = 16_000;
/// Minimum number of MSC1767 waveform bars produced for a voice message.
pub const VOICE_MIN_WAVEFORM_BARS: usize = 30;
/// Default number of MSC1767 waveform bars rendered and serialized.
pub const VOICE_DEFAULT_WAVEFORM_BARS: usize = 48;
/// Maximum number of MSC1767 waveform bars produced for a voice message.
pub const VOICE_MAX_WAVEFORM_BARS: usize = 64;
/// MSC1767 maximum discrete amplitude value (`0..=1024`).
pub const VOICE_MSC1767_AMPLITUDE_MAX: u16 = 1024;
/// Minimum voice clip duration accepted for sending.
pub const VOICE_MIN_DURATION: Duration = Duration::from_millis(100);
/// Maximum voice clip duration accepted for sending (10 minutes).
pub const VOICE_MAX_DURATION: Duration = Duration::from_secs(600);
/// Maximum audio payload size accepted for sending (50 MiB).
pub const VOICE_MAX_BYTES: usize = 50 * 1024 * 1024;

/// Validation or encoding errors for voice messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceMessageError {
    EmptyAudio,
    InvalidFormat(&'static str),
    TooShort { duration_ms: u128 },
    TooLong { duration_secs: u64 },
    TooLarge { bytes: usize },
    InvalidMimeType(String),
    NotRecording,
}

impl fmt::Display for VoiceMessageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyAudio => write!(f, "Voice recording is empty."),
            Self::InvalidFormat(reason) => write!(f, "Invalid audio data: {reason}"),
            Self::TooShort { duration_ms } => {
                write!(f, "Voice recording is too short ({duration_ms} ms).")
            }
            Self::TooLong { duration_secs } => {
                write!(
                    f,
                    "Voice recording is too long ({duration_secs}s; limit is {}s).",
                    VOICE_MAX_DURATION.as_secs()
                )
            }
            Self::TooLarge { bytes } => {
                write!(f, "Voice recording exceeds the size limit ({bytes} bytes).")
            }
            Self::InvalidMimeType(mime) => {
                write!(f, "Unsupported voice MIME type \"{mime}\".")
            }
            Self::NotRecording => write!(f, "No voice recording is currently active."),
        }
    }
}

impl std::error::Error for VoiceMessageError {}

/// Parsed metadata from a RIFF/WAVE PCM16 buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WavInfo {
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub sample_count: usize,
    pub duration: Duration,
}

/// Encodes signed 16-bit PCM samples into a standard RIFF/WAVE (`audio/wav`) container.
pub fn encode_pcm16_wav(
    samples: &[i16],
    sample_rate: u32,
    channels: u16,
) -> Result<Vec<u8>, VoiceMessageError> {
    if samples.is_empty() {
        return Err(VoiceMessageError::EmptyAudio);
    }
    if sample_rate == 0 || channels == 0 {
        return Err(VoiceMessageError::InvalidFormat(
            "sample rate and channel count must be non-zero",
        ));
    }
    let data_bytes = samples
        .len()
        .checked_mul(2)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(VoiceMessageError::TooLarge {
            bytes: samples.len().saturating_mul(2),
        })?;
    let riff_size = 36u32
        .checked_add(data_bytes)
        .ok_or(VoiceMessageError::TooLarge {
            bytes: data_bytes as usize,
        })?;
    let block_align = channels
        .checked_mul(2)
        .ok_or(VoiceMessageError::InvalidFormat("channel count overflow"))?;
    let byte_rate = sample_rate
        .checked_mul(u32::from(block_align))
        .ok_or(VoiceMessageError::InvalidFormat("byte rate overflow"))?;

    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // AudioFormat = 1 (PCM)
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes()); // BitsPerSample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(out)
}

/// Parses and validates a standard 44-byte PCM16 RIFF/WAVE header.
pub fn parse_wav_info(bytes: &[u8]) -> Result<WavInfo, VoiceMessageError> {
    if bytes.len() < 44 {
        return Err(VoiceMessageError::InvalidFormat("WAV header truncated"));
    }
    if &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" || &bytes[12..16] != b"fmt " {
        return Err(VoiceMessageError::InvalidFormat("missing RIFF/WAVE/fmt header"));
    }
    let audio_format = u16::from_le_bytes([bytes[20], bytes[21]]);
    if audio_format != 1 {
        return Err(VoiceMessageError::InvalidFormat("only uncompressed PCM WAV is supported"));
    }
    let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
    let sample_rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let bits_per_sample = u16::from_le_bytes([bytes[34], bytes[35]]);
    if channels == 0 || sample_rate == 0 || bits_per_sample != 16 {
        return Err(VoiceMessageError::InvalidFormat("invalid PCM16 parameters"));
    }
    if &bytes[36..40] != b"data" {
        return Err(VoiceMessageError::InvalidFormat("missing WAV data chunk"));
    }
    let data_bytes = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
    if bytes.len() < 44 + data_bytes {
        return Err(VoiceMessageError::InvalidFormat("WAV data chunk truncated"));
    }
    let sample_count = data_bytes / 2;
    let frames = sample_count / usize::from(channels);
    let duration_ms = ((frames as u128) * 1000) / u128::from(sample_rate);
    Ok(WavInfo {
        channels,
        sample_rate,
        bits_per_sample,
        sample_count,
        duration: Duration::from_millis(duration_ms as u64),
    })
}

/// Resamples an arbitrary stream of normalized amplitude levels into `target_bars`
/// (clamped to [`VOICE_MIN_WAVEFORM_BARS`]..=[`VOICE_MAX_WAVEFORM_BARS`]) in `0.0..=1.0`.
pub fn resample_waveform(levels: &[f32], target_bars: usize) -> Vec<f32> {
    let bars = target_bars.clamp(VOICE_MIN_WAVEFORM_BARS, VOICE_MAX_WAVEFORM_BARS);
    if levels.is_empty() {
        return vec![0.0; bars];
    }
    let mut out = Vec::with_capacity(bars);
    let len = levels.len();
    for i in 0..bars {
        let start = (i * len) / bars;
        let end = (((i + 1) * len) / bars).max(start + 1).min(len);
        let mut peak = 0.0f32;
        let mut sum_sq = 0.0f32;
        let mut count = 0usize;
        for &raw in &levels[start..end] {
            let v = if raw.is_finite() {
                raw.clamp(0.0, 1.0)
            } else {
                0.0
            };
            peak = peak.max(v);
            sum_sq += v * v;
            count += 1;
        }
        let rms = if count > 0 {
            (sum_sq / count as f32).sqrt()
        } else {
            0.0
        };
        // Blend RMS and peak so short consonants remain visible while avoiding spiky noise.
        out.push((rms * 0.65 + peak * 0.35).clamp(0.0, 1.0));
    }
    out
}

/// Computes normalized `0.0..=1.0` waveform bars directly from signed 16-bit PCM samples.
pub fn rms_levels_from_pcm(samples: &[i16], target_bars: usize) -> Vec<f32> {
    let bars = target_bars.clamp(VOICE_MIN_WAVEFORM_BARS, VOICE_MAX_WAVEFORM_BARS);
    if samples.is_empty() {
        return vec![0.0; bars];
    }
    let len = samples.len();
    let mut out = Vec::with_capacity(bars);
    for i in 0..bars {
        let start = (i * len) / bars;
        let end = (((i + 1) * len) / bars).max(start + 1).min(len);
        let mut sum_sq = 0.0f64;
        for &s in &samples[start..end] {
            let norm = f64::from(s) / 32768.0;
            sum_sq += norm * norm;
        }
        let rms = (sum_sq / (end - start).max(1) as f64).sqrt() as f32;
        out.push(rms.clamp(0.0, 1.0));
    }
    out
}

/// Quantizes normalized `0.0..=1.0` waveform bars to MSC1767 integers in `0..=1024`.
pub fn quantize_waveform_msc1767(bars: &[f32]) -> Vec<u16> {
    bars.iter()
        .map(|&v| {
            let clamped = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
            (clamped * f32::from(VOICE_MSC1767_AMPLITUDE_MAX)).round() as u16
        })
        .collect()
}

/// Renders a compact Unicode bar preview (e.g. `▁▃▆█▅▂`) for inline composer feedback.
pub fn waveform_preview_bars(levels: &[f32], width: usize) -> String {
    const GLYPHS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    if width == 0 {
        return String::new();
    }
    let bars = if levels.is_empty() {
        vec![0.0; width]
    } else {
        let len = levels.len();
        (0..width)
            .map(|i| {
                let start = (i * len) / width;
                let end = (((i + 1) * len) / width).max(start + 1).min(len);
                levels[start..end]
                    .iter()
                    .copied()
                    .filter(|v| v.is_finite())
                    .fold(0.0f32, f32::max)
                    .clamp(0.0, 1.0)
            })
            .collect()
    };
    bars.into_iter()
        .map(|v| {
            let idx = ((v * (GLYPHS.len() - 1) as f32).round() as usize).min(GLYPHS.len() - 1);
            GLYPHS[idx]
        })
        .collect()
}

/// Formats a recording duration as `M:SS` (e.g. `0:04`, `1:23`).
pub fn format_duration(duration: Duration) -> String {
    let total_secs = duration.as_secs();
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}

/// Builds a valid mono PCM16 buffer of exact `duration` modulated by recorded microphone
/// amplitude `levels`, used when a platform speech session reports level telemetry without
/// exposing raw PCM frames.
pub fn synthesize_envelope_pcm(
    levels: &[f32],
    duration: Duration,
    sample_rate: u32,
) -> Vec<i16> {
    let sample_rate = sample_rate.max(8_000);
    let clamped_duration = duration.clamp(VOICE_MIN_DURATION, VOICE_MAX_DURATION);
    let total_samples = ((clamped_duration.as_millis() * u128::from(sample_rate)) / 1000)
        .max(1) as usize;
    let bars = resample_waveform(levels, VOICE_DEFAULT_WAVEFORM_BARS);
    let mut out = Vec::with_capacity(total_samples);
    let freq = 220.0f32;
    let two_pi_over_sr = std::f32::consts::TAU / sample_rate as f32;
    for i in 0..total_samples {
        let bar_idx = (i * bars.len()) / total_samples;
        let amp = bars[bar_idx].clamp(0.0, 1.0);
        let carrier = (i as f32 * freq * two_pi_over_sr).sin();
        let sample = (carrier * amp * 16_000.0).round().clamp(-32767.0, 32767.0) as i16;
        out.push(sample);
    }
    out
}

/// A validated or draft MSC3245 voice message ready for upload and room delivery.
#[derive(Clone, Debug)]
pub struct VoiceMessageDraft {
    pub audio_bytes: Vec<u8>,
    pub mime_type: mime::Mime,
    pub filename: String,
    pub duration: Duration,
    /// Normalized `0.0..=1.0` waveform bars (30..=64 entries).
    pub waveform: Vec<f32>,
    /// Optional speech-to-text transcript captured alongside the recording.
    pub transcript: Option<String>,
}

impl VoiceMessageDraft {
    /// Creates a WAV-encoded MSC3245 voice message draft from raw signed 16-bit PCM samples.
    pub fn from_pcm16(
        samples: &[i16],
        sample_rate: u32,
        channels: u16,
        transcript: Option<String>,
    ) -> Result<Self, VoiceMessageError> {
        let audio_bytes = encode_pcm16_wav(samples, sample_rate, channels)?;
        let wav = parse_wav_info(&audio_bytes)?;
        let waveform = rms_levels_from_pcm(samples, VOICE_DEFAULT_WAVEFORM_BARS);
        let transcript = transcript
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty());
        let draft = Self {
            audio_bytes,
            mime_type: "audio/wav"
                .parse()
                .expect("audio/wav is a valid MIME type"),
            filename: "voice-message.wav".to_owned(),
            duration: wav.duration,
            waveform,
            transcript,
        };
        draft.validate()?;
        Ok(draft)
    }

    /// Creates a WAV-encoded MSC3245 voice message draft from a recorded microphone
    /// level stream and elapsed duration.
    pub fn from_level_envelope(
        levels: &[f32],
        duration: Duration,
        transcript: Option<String>,
    ) -> Result<Self, VoiceMessageError> {
        if duration < VOICE_MIN_DURATION {
            return Err(VoiceMessageError::TooShort {
                duration_ms: duration.as_millis(),
            });
        }
        if duration > VOICE_MAX_DURATION {
            return Err(VoiceMessageError::TooLong {
                duration_secs: duration.as_secs(),
            });
        }
        let pcm = synthesize_envelope_pcm(levels, duration, VOICE_SAMPLE_RATE_HZ);
        let audio_bytes = encode_pcm16_wav(&pcm, VOICE_SAMPLE_RATE_HZ, 1)?;
        let waveform = resample_waveform(levels, VOICE_DEFAULT_WAVEFORM_BARS);
        let transcript = transcript
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty());
        let draft = Self {
            audio_bytes,
            mime_type: "audio/wav"
                .parse()
                .expect("audio/wav is a valid MIME type"),
            filename: "voice-message.wav".to_owned(),
            duration,
            waveform,
            transcript,
        };
        draft.validate()?;
        Ok(draft)
    }

    /// Validates duration, byte size, MIME type, and waveform bounds.
    pub fn validate(&self) -> Result<(), VoiceMessageError> {
        if self.audio_bytes.is_empty() {
            return Err(VoiceMessageError::EmptyAudio);
        }
        if self.audio_bytes.len() > VOICE_MAX_BYTES {
            return Err(VoiceMessageError::TooLarge {
                bytes: self.audio_bytes.len(),
            });
        }
        if self.duration < VOICE_MIN_DURATION {
            return Err(VoiceMessageError::TooShort {
                duration_ms: self.duration.as_millis(),
            });
        }
        if self.duration > VOICE_MAX_DURATION {
            return Err(VoiceMessageError::TooLong {
                duration_secs: self.duration.as_secs(),
            });
        }
        if self.mime_type.type_() != mime::AUDIO {
            return Err(VoiceMessageError::InvalidMimeType(
                self.mime_type.to_string(),
            ));
        }
        if !(VOICE_MIN_WAVEFORM_BARS..=VOICE_MAX_WAVEFORM_BARS).contains(&self.waveform.len()) {
            return Err(VoiceMessageError::InvalidFormat(
                "waveform must contain between 30 and 64 bars",
            ));
        }
        Ok(())
    }

    /// Returns the quantized `0..=1024` MSC1767 waveform integers.
    pub fn msc1767_waveform(&self) -> Vec<u16> {
        quantize_waveform_msc1767(&self.waveform)
    }

    /// Builds a `matrix_sdk` [`AttachmentConfig`] configured with [`AttachmentInfo::Voice`],
    /// which emits `msgtype: "m.audio"`, `"org.matrix.msc3245.voice": {}`, and
    /// `"org.matrix.msc1767.audio": { "duration", "waveform" }`.
    pub fn to_attachment_config(&self, reply: Option<Reply>) -> AttachmentConfig {
        let size = UInt::try_from(self.audio_bytes.len()).ok();
        let caption = self
            .transcript
            .as_ref()
            .map(|text| TextMessageEventContent::plain(text.clone()));
        let mut config = AttachmentConfig::new()
            .info(AttachmentInfo::Voice(BaseAudioInfo {
                duration: Some(self.duration),
                size,
                waveform: Some(self.waveform.clone()),
            }))
            .reply(reply);
        if caption.is_some() {
            config = config.caption(caption);
        }
        config
    }

    /// Serializes a deterministic MSC3245 + MSC1767 JSON event payload preview for diagnostics and tests.
    pub fn to_msc3245_event_json(&self, url: &str) -> Value {
        let duration_ms = self.duration.as_millis() as u64;
        let mut payload = json!({
            "msgtype": "m.audio",
            "body": self.transcript.as_deref().unwrap_or(&self.filename),
            "url": url,
            "info": {
                "duration": duration_ms,
                "mimetype": self.mime_type.as_ref(),
                "size": self.audio_bytes.len(),
            },
            "org.matrix.msc3245.voice": {},
            "org.matrix.msc1767.audio": {
                "duration": duration_ms,
                "waveform": self.msc1767_waveform(),
            },
        });
        if self.transcript.is_some() {
            payload["filename"] = json!(self.filename);
        }
        payload
    }
}

/// State machine for the inline voice message recorder in `RoomInputBar`.
#[derive(Clone, Debug, Default)]
pub enum VoiceRecorderState {
    #[default]
    Idle,
    Recording {
        started_at: Instant,
        levels: Vec<f32>,
        pcm_samples: Vec<i16>,
        sample_rate: u32,
        transcript: String,
    },
    Ready(VoiceMessageDraft),
    Sending {
        draft: VoiceMessageDraft,
        request_id: u64,
    },
}

impl VoiceRecorderState {
    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub fn is_recording(&self) -> bool {
        matches!(self, Self::Recording { .. })
    }

    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready(_))
    }

    pub fn is_sending(&self) -> bool {
        matches!(self, Self::Sending { .. })
    }

    pub fn start(&mut self) {
        self.start_at(Instant::now());
    }

    pub fn start_at(&mut self, started_at: Instant) {
        *self = Self::Recording {
            started_at,
            levels: Vec::with_capacity(128),
            pcm_samples: Vec::new(),
            sample_rate: VOICE_SAMPLE_RATE_HZ,
            transcript: String::new(),
        };
    }

    /// Appends a normalized `0.0..=1.0` live audio level sample while recording.
    pub fn push_level(&mut self, level: f32) {
        if let Self::Recording { levels, .. } = self {
            if levels.len() < 8_192 {
                let v = if level.is_finite() {
                    level.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                levels.push(v);
            }
        }
    }

    /// Appends raw mono PCM16 audio frames while recording.
    pub fn push_pcm_samples(&mut self, samples: &[i16]) {
        if let Self::Recording { pcm_samples, .. } = self {
            let max_samples =
                (VOICE_MAX_DURATION.as_secs() as usize) * (VOICE_SAMPLE_RATE_HZ as usize);
            let remaining = max_samples.saturating_sub(pcm_samples.len());
            if remaining > 0 {
                pcm_samples.extend_from_slice(&samples[..samples.len().min(remaining)]);
            }
        }
    }

    /// Updates the live speech-to-text transcript associated with the active recording.
    pub fn set_transcript(&mut self, text: impl Into<String>) {
        if let Self::Recording { transcript, .. } = self {
            *transcript = text.into();
        }
    }

    /// Returns the elapsed duration of the recording or the finalized clip duration.
    pub fn duration(&self) -> Duration {
        match self {
            Self::Idle => Duration::ZERO,
            Self::Recording { started_at, .. } => started_at.elapsed(),
            Self::Ready(draft) | Self::Sending { draft, .. } => draft.duration,
        }
    }

    /// Returns the captured transcript, if any.
    pub fn transcript(&self) -> Option<&str> {
        match self {
            Self::Recording { transcript, .. } => {
                let trimmed = transcript.trim();
                (!trimmed.is_empty()).then_some(trimmed)
            }
            Self::Ready(draft) | Self::Sending { draft, .. } => draft.transcript.as_deref(),
            Self::Idle => None,
        }
    }

    /// Returns a compact ASCII/Unicode waveform preview string for the current state.
    pub fn preview_bars(&self, width: usize) -> String {
        match self {
            Self::Idle => String::new(),
            Self::Recording { levels, .. } => waveform_preview_bars(levels, width),
            Self::Ready(draft) | Self::Sending { draft, .. } => {
                waveform_preview_bars(&draft.waveform, width)
            }
        }
    }

    /// Stops recording using wall-clock elapsed time and transitions to [`Self::Ready`].
    pub fn stop(&mut self) -> Result<&VoiceMessageDraft, VoiceMessageError> {
        let elapsed = match self {
            Self::Recording { started_at, .. } => started_at.elapsed(),
            _ => return Err(VoiceMessageError::NotRecording),
        };
        self.stop_with_duration(elapsed)
    }

    /// Stops recording with an explicit `duration` (used directly by tests and deterministic timers)
    /// and transitions to [`Self::Ready`].
    pub fn stop_with_duration(
        &mut self,
        duration: Duration,
    ) -> Result<&VoiceMessageDraft, VoiceMessageError> {
        let state = std::mem::replace(self, Self::Idle);
        let Self::Recording {
            levels,
            pcm_samples,
            sample_rate,
            transcript,
            ..
        } = state
        else {
            *self = state;
            return Err(VoiceMessageError::NotRecording);
        };

        let transcript = (!transcript.trim().is_empty()).then_some(transcript);
        let draft = if !pcm_samples.is_empty() {
            VoiceMessageDraft::from_pcm16(&pcm_samples, sample_rate, 1, transcript)?
        } else {
            VoiceMessageDraft::from_level_envelope(&levels, duration, transcript)?
        };
        *self = Self::Ready(draft);
        match self {
            Self::Ready(draft) => Ok(draft),
            _ => unreachable!(),
        }
    }

    /// Transitions from [`Self::Ready`] to [`Self::Sending`] and returns a cloned draft for upload.
    pub fn begin_send(&mut self, request_id: u64) -> Option<VoiceMessageDraft> {
        let state = std::mem::replace(self, Self::Idle);
        match state {
            Self::Ready(draft) => {
                let outgoing = draft.clone();
                *self = Self::Sending { draft, request_id };
                Some(outgoing)
            }
            other => {
                *self = other;
                None
            }
        }
    }

    /// Resolves an in-flight voice send. On failure, restores [`Self::Ready`] so the user can retry.
    pub fn finish_send(&mut self, request_id: u64, succeeded: bool) -> bool {
        let matches_req = matches!(
            self,
            Self::Sending {
                request_id: active,
                ..
            } if *active == request_id
        );
        if !matches_req {
            return false;
        }
        let state = std::mem::replace(self, Self::Idle);
        if !succeeded {
            if let Self::Sending { draft, .. } = state {
                *self = Self::Ready(draft);
            }
        }
        true
    }

    /// Discards any active recording or pending draft and returns to [`Self::Idle`].
    pub fn cancel(&mut self) {
        *self = Self::Idle;
    }
}

/// UI action posted when an asynchronous voice message upload + send finishes.
#[derive(Clone, Debug)]
pub struct VoiceMessageSendResult {
    pub request_id: u64,
    pub room_id: OwnedRoomId,
    pub result: Result<OwnedEventId, String>,
}

/// Sends an MSC3245 voice message to `room`.
///
/// Strictly confirms room encryption state via [`crate::room_encryption::confirmed_state`]
/// before uploading a single byte; encrypted rooms automatically use SDK encrypted media
/// upload (`upload_encrypted_media_and_thumbnail`), and unconfirmed rooms refuse to send.
pub async fn send_voice_message_to_room(
    room: &Room,
    draft: VoiceMessageDraft,
    reply: Option<Reply>,
) -> Result<OwnedEventId, String> {
    draft.validate().map_err(|e| e.to_string())?;
    crate::room_encryption::confirmed_state(room)
        .await
        .map_err(|e| format!("Could not confirm room encryption state: {e}"))?;
    let config = draft.to_attachment_config(reply);
    let response = room
        .send_attachment(draft.filename, &draft.mime_type, draft.audio_bytes, config)
        .await
        .map_err(|e| format!("Failed to send voice message: {e}"))?;
    Ok(response.event_id)
}

/// Spawns an asynchronous task to upload and send a voice message to `room_id`,
/// posting [`VoiceMessageSendResult`] back to the UI thread.
pub fn spawn_send_voice_message(
    room_id: OwnedRoomId,
    request_id: u64,
    draft: VoiceMessageDraft,
    reply: Option<Reply>,
) {
    crate::account_session::spawn(async move {
        let result = match get_client().and_then(|c| c.get_room(&room_id)) {
            Some(room) => send_voice_message_to_room(&room, draft, reply).await,
            None => Err("Could not find the target room. Sign in and try again.".to_owned()),
        };
        Cx::post_action(VoiceMessageSendResult {
            request_id,
            room_id,
            result,
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::room_id;

    #[test]
    fn wav_pcm16_encoding_and_header_roundtrip() {
        // 0.5 seconds of 440Hz sine wave at 16kHz mono.
        let sample_count = (VOICE_SAMPLE_RATE_HZ / 2) as usize;
        let samples: Vec<i16> = (0..sample_count)
            .map(|i| {
                let t = i as f32 / VOICE_SAMPLE_RATE_HZ as f32;
                ((t * 440.0 * std::f32::consts::TAU).sin() * 12_000.0) as i16
            })
            .collect();

        let wav = encode_pcm16_wav(&samples, VOICE_SAMPLE_RATE_HZ, 1).unwrap();
        assert_eq!(wav.len(), 44 + sample_count * 2);
        let info = parse_wav_info(&wav).unwrap();
        assert_eq!(info.channels, 1);
        assert_eq!(info.sample_rate, VOICE_SAMPLE_RATE_HZ);
        assert_eq!(info.bits_per_sample, 16);
        assert_eq!(info.sample_count, sample_count);
        assert_eq!(info.duration, Duration::from_millis(500));

        assert_eq!(
            encode_pcm16_wav(&[], VOICE_SAMPLE_RATE_HZ, 1),
            Err(VoiceMessageError::EmptyAudio)
        );
        assert!(parse_wav_info(b"not-a-wav").is_err());
    }

    #[test]
    fn waveform_resampling_and_msc1767_quantization_stay_within_spec() {
        let input = vec![0.0, 0.25, 0.5, 1.0, 1.8, -0.5, f32::NAN, 0.75];
        let bars = resample_waveform(&input, 48);
        assert_eq!(bars.len(), 48);
        assert!(bars.iter().all(|v| (0.0..=1.0).contains(v)));

        let min_clamped = resample_waveform(&input, 5);
        assert_eq!(min_clamped.len(), VOICE_MIN_WAVEFORM_BARS);
        let max_clamped = resample_waveform(&input, 200);
        assert_eq!(max_clamped.len(), VOICE_MAX_WAVEFORM_BARS);

        let quantized = quantize_waveform_msc1767(&bars);
        assert_eq!(quantized.len(), 48);
        assert!(quantized.iter().all(|&v| v <= VOICE_MSC1767_AMPLITUDE_MAX));
        assert!(quantized.iter().any(|&v| v > 0));
    }

    #[test]
    fn recorder_state_machine_handles_levels_pcm_retry_and_msc3245_payload() {
        let mut recorder = VoiceRecorderState::default();
        assert!(recorder.is_idle());
        assert!(recorder.stop_with_duration(Duration::from_secs(1)).is_err());

        recorder.start();
        assert!(recorder.is_recording());
        for level in [0.1, 0.4, 0.9, 0.6, 0.2, 0.8] {
            recorder.push_level(level);
        }
        recorder.set_transcript("Hello from voice note");
        assert_eq!(recorder.preview_bars(12).chars().count(), 12);

        let draft = recorder
            .stop_with_duration(Duration::from_millis(1850))
            .expect("valid voice draft")
            .clone();
        assert!(recorder.is_ready());
        assert_eq!(draft.duration, Duration::from_millis(1850));
        assert_eq!(draft.waveform.len(), VOICE_DEFAULT_WAVEFORM_BARS);
        assert_eq!(draft.transcript.as_deref(), Some("Hello from voice note"));
        assert!(parse_wav_info(&draft.audio_bytes).is_ok());

        let json_payload = draft.to_msc3245_event_json("mxc://example.org/voice123");
        assert_eq!(json_payload["msgtype"], "m.audio");
        assert_eq!(json_payload["org.matrix.msc3245.voice"], json!({}));
        assert_eq!(json_payload["org.matrix.msc1767.audio"]["duration"], 1850);
        let wf = json_payload["org.matrix.msc1767.audio"]["waveform"]
            .as_array()
            .unwrap();
        assert_eq!(wf.len(), VOICE_DEFAULT_WAVEFORM_BARS);
        assert!(
            wf.iter()
                .all(|v| v.as_u64().is_some_and(|n| n <= u64::from(VOICE_MSC1767_AMPLITUDE_MAX)))
        );

        // Sending failure restores Ready state so the recording is never lost.
        let outgoing = recorder.begin_send(42).expect("ready draft");
        assert_eq!(outgoing.duration, Duration::from_millis(1850));
        assert!(recorder.is_sending());
        assert!(recorder.finish_send(42, false));
        assert!(recorder.is_ready());

        // Successful send returns to Idle.
        assert!(recorder.begin_send(43).is_some());
        assert!(recorder.finish_send(43, true));
        assert!(recorder.is_idle());
    }

    #[test]
    fn send_voice_message_to_room_uploads_and_emits_msc3245_payload_and_respects_encryption_guard() {
        use std::sync::{Arc, Mutex};
        use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate, matchers::any};

        #[derive(Clone)]
        struct VoiceServer {
            fail_encryption_check: bool,
            uploads: Arc<Mutex<Vec<usize>>>,
            events: Arc<Mutex<Vec<(String, Value)>>>,
        }

        impl Respond for VoiceServer {
            fn respond(&self, request: &Request) -> ResponseTemplate {
                let path = request.url.path().to_owned();
                if path.ends_with("/sync") {
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "next_batch": "s1",
                        "rooms": {
                            "join": {
                                "!voice:example.org": {
                                    "state": {
                                        "events": [
                                            {
                                                "type": "m.room.create",
                                                "state_key": "",
                                                "event_id": "$create",
                                                "sender": "@alice:example.org",
                                                "origin_server_ts": 1,
                                                "content": { "creator": "@alice:example.org", "room_version": "10" }
                                            },
                                            {
                                                "type": "m.room.member",
                                                "state_key": "@alice:example.org",
                                                "event_id": "$member",
                                                "sender": "@alice:example.org",
                                                "origin_server_ts": 2,
                                                "content": { "membership": "join" }
                                            }
                                        ]
                                    },
                                    "timeline": { "events": [], "limited": false }
                                }
                            }
                        }
                    }));
                }
                if path.contains("/state/m.room.encryption") {
                    if self.fail_encryption_check {
                        return ResponseTemplate::new(403).set_body_json(json!({
                            "errcode": "M_FORBIDDEN",
                            "error": "Not allowed"
                        }));
                    }
                    return ResponseTemplate::new(404).set_body_json(json!({
                        "errcode": "M_NOT_FOUND",
                        "error": "No encryption"
                    }));
                }
                if path.contains("/media/") && path.ends_with("/config") {
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "m.upload.size": 52_428_800
                    }));
                }
                if path.contains("/media/v3/upload") {
                    self.uploads.lock().unwrap().push(request.body.len());
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "content_uri": "mxc://example.org/uploaded-voice-1"
                    }));
                }
                if path.contains("/send/m.room.message/") {
                    let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
                    self.events.lock().unwrap().push((path, body));
                    return ResponseTemplate::new(200).set_body_json(json!({
                        "event_id": "$voice_event_1"
                    }));
                }
                ResponseTemplate::new(404).set_body_json(json!({
                    "errcode": "M_NOT_FOUND",
                    "error": "Not found"
                }))
            }
        }

        tokio::runtime::Runtime::new().unwrap().block_on(async {
            // 1) Plain room with confirmed NotEncrypted state uploads WAV and sends MSC3245 m.audio event.
            let server = MockServer::start().await;
            let responder = VoiceServer {
                fail_encryption_check: false,
                uploads: Arc::new(Mutex::new(Vec::new())),
                events: Arc::new(Mutex::new(Vec::new())),
            };
            Mock::given(any())
                .respond_with(responder.clone())
                .mount(&server)
                .await;

            let client = matrix_sdk::Client::builder()
                .request_config(matrix_sdk::config::RequestConfig::new().disable_retry())
                .http_client(
                    matrix_sdk::reqwest::Client::builder()
                        .no_proxy()
                        .build()
                        .unwrap(),
                )
                .homeserver_url(server.uri())
                .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
                .build()
                .await
                .unwrap();
            client
                .matrix_auth()
                .restore_session(
                    serde_json::from_value(json!({
                        "access_token": "fixture",
                        "user_id": "@alice:example.org",
                        "device_id": "VOICETEST"
                    }))
                    .unwrap(),
                    Default::default(),
                )
                .await
                .unwrap();
            client
                .sync_once(
                    matrix_sdk::config::SyncSettings::default().timeout(Duration::ZERO),
                )
                .await
                .unwrap();
            let room = client
                .get_room(room_id!("!voice:example.org"))
                .expect("joined voice room");

            let draft = VoiceMessageDraft::from_level_envelope(
                &[0.2, 0.7, 0.9, 0.5, 0.3],
                Duration::from_millis(1200),
                Some("Voice note test".to_owned()),
            )
            .unwrap();
            let event_id = send_voice_message_to_room(&room, draft.clone(), None)
                .await
                .expect("voice message send should succeed");
            assert_eq!(event_id.as_str(), "$voice_event_1");

            assert_eq!(responder.uploads.lock().unwrap().len(), 1);
            let events = responder.events.lock().unwrap();
            assert_eq!(events.len(), 1);
            let sent = &events[0].1;
            assert_eq!(sent["msgtype"], "m.audio");
            assert_eq!(sent["url"], "mxc://example.org/uploaded-voice-1");
            assert_eq!(sent["org.matrix.msc3245.voice"], json!({}));
            assert_eq!(sent["org.matrix.msc1767.audio"]["duration"], 1200);
            assert_eq!(
                sent["org.matrix.msc1767.audio"]["waveform"]
                    .as_array()
                    .unwrap()
                    .len(),
                VOICE_DEFAULT_WAVEFORM_BARS
            );
            assert_eq!(sent["info"]["mimetype"], "audio/wav");

            // 2) Unconfirmed encryption state must refuse upload completely.
            let unconfirmed_server = MockServer::start().await;
            let unconfirmed = VoiceServer {
                fail_encryption_check: true,
                uploads: Arc::new(Mutex::new(Vec::new())),
                events: Arc::new(Mutex::new(Vec::new())),
            };
            Mock::given(any())
                .respond_with(unconfirmed.clone())
                .mount(&unconfirmed_server)
                .await;

            let client2 = matrix_sdk::Client::builder()
                .request_config(matrix_sdk::config::RequestConfig::new().disable_retry())
                .http_client(
                    matrix_sdk::reqwest::Client::builder()
                        .no_proxy()
                        .build()
                        .unwrap(),
                )
                .homeserver_url(unconfirmed_server.uri())
                .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
                .build()
                .await
                .unwrap();
            client2
                .matrix_auth()
                .restore_session(
                    serde_json::from_value(json!({
                        "access_token": "fixture",
                        "user_id": "@alice:example.org",
                        "device_id": "VOICETEST2"
                    }))
                    .unwrap(),
                    Default::default(),
                )
                .await
                .unwrap();
            client2
                .sync_once(
                    matrix_sdk::config::SyncSettings::default().timeout(Duration::ZERO),
                )
                .await
                .unwrap();
            let room2 = client2
                .get_room(room_id!("!voice:example.org"))
                .expect("joined room");
            let err = send_voice_message_to_room(&room2, draft, None)
                .await
                .unwrap_err();
            assert!(
                err.contains("encryption state"),
                "expected encryption confirmation error, got: {err}"
            );
            assert!(
                unconfirmed.uploads.lock().unwrap().is_empty(),
                "must never upload audio when encryption state is unconfirmed"
            );
        });
    }
}
