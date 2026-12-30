use std::f64::consts::PI;

pub const MAX_PAYLOAD: usize = 4096;
const HEADER_SIZE: usize = 8;
const TRAILER_SIZE: usize = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub command: u16,
    pub operation: u8,
    pub payload: Vec<u8>,
}

pub fn crc16_modbus(bytes: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &byte in bytes {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
        }
    }
    crc
}

pub fn encode_frame(command: u16, operation: u8, payload: &[u8]) -> Result<Vec<u8>, String> {
    if payload.len() > MAX_PAYLOAD {
        return Err("Payload exceeds safety limit.".into());
    }
    let mut frame = Vec::with_capacity(payload.len() + HEADER_SIZE + TRAILER_SIZE);
    frame.extend_from_slice(&[0x55, 0x60, 1]);
    frame.extend_from_slice(&command.to_le_bytes());
    frame.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    frame.push(operation);
    frame.extend_from_slice(payload);
    frame.extend_from_slice(&crc16_modbus(&frame).to_le_bytes());
    Ok(frame)
}

#[derive(Default)]
pub struct FrameParser {
    buffer: Vec<u8>,
    pub rejected_frames: u64,
}

impl FrameParser {
    pub fn feed(&mut self, data: &[u8]) -> Vec<Frame> {
        self.buffer.extend_from_slice(data);
        let mut frames = Vec::new();
        loop {
            if self.buffer.len() < HEADER_SIZE + TRAILER_SIZE {
                break;
            }
            let mut found = None;
            let mut incomplete = None;
            let scan_end = self.buffer.len().saturating_sub(HEADER_SIZE - 1);
            for offset in 0..=scan_end {
                if self.buffer[offset] != 0x55 {
                    continue;
                }
                let payload_len = usize::from(u16::from_le_bytes([
                    self.buffer[offset + 5],
                    self.buffer[offset + 6],
                ]));
                let frame_len = payload_len + HEADER_SIZE + TRAILER_SIZE;
                if frame_len > MAX_PAYLOAD + HEADER_SIZE + TRAILER_SIZE {
                    self.rejected_frames += 1;
                    continue;
                }
                if self.buffer.len() - offset < frame_len {
                    if incomplete.is_none() {
                        incomplete = Some(offset);
                    }
                    continue;
                }
                let frame_end = offset + frame_len;
                let segment = &self.buffer[offset..frame_end];
                let expected = u16::from_le_bytes([segment[frame_len - 2], segment[frame_len - 1]]);
                if crc16_modbus(&segment[..frame_len - 2]) != expected {
                    self.rejected_frames += 1;
                    continue;
                }
                found = Some((offset, frame_len));
                break;
            }

            if let Some((offset, frame_len)) = found {
                let start = offset + HEADER_SIZE;
                frames.push(Frame {
                    command: u16::from_le_bytes([self.buffer[offset + 3], self.buffer[offset + 4]]),
                    operation: self.buffer[offset + 7],
                    payload: self.buffer[start..offset + frame_len - TRAILER_SIZE].to_vec(),
                });
                self.buffer.drain(..offset + frame_len);
                continue;
            }

            if let Some(offset) = incomplete.filter(|offset| *offset > 0) {
                self.buffer.drain(..offset);
            } else if incomplete.is_none() && self.buffer.len() > HEADER_SIZE - 1 {
                let keep = HEADER_SIZE - 1;
                self.buffer.drain(..self.buffer.len() - keep);
            }
            break;
        }
        frames
    }
}

pub fn battery(payload: &[u8]) -> Result<(u8, bool), String> {
    let count = usize::from(*payload.first().ok_or("Incomplete battery response.")?);
    if payload.len() < 1 + count * 2 {
        return Err("Incomplete battery response.".into());
    }
    for pair in payload[1..1 + count * 2].chunks_exact(2) {
        if pair[0] != 6 {
            continue;
        }
        let value = pair[1];
        let percent = value & 0x7F;
        if percent > 100 {
            return Err("Invalid battery percentage.".into());
        }
        return Ok((percent, value & 0x80 != 0));
    }
    Err("No Headphone (1) battery field.".into())
}

pub fn anc(payload: &[u8]) -> Result<u8, String> {
    if payload.len() < 3 || payload[0] != 1 || !matches!(payload[1], 1 | 2 | 3 | 4 | 5 | 7) {
        return Err("Unsupported noise control response.".into());
    }
    Ok(payload[1])
}

#[derive(Clone, Debug, PartialEq)]
pub struct EqualizerBand {
    pub kind: u8,
    pub gain: f32,
    pub frequency: f32,
    pub q: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EqualizerProfile {
    pub preamp: f32,
    pub bands: Vec<EqualizerBand>,
}

impl EqualizerProfile {
    pub fn flat() -> Self {
        let frequencies = [55.0, 110.0, 220.0, 440.0, 1320.0, 3300.0, 6600.0, 13200.0];
        Self {
            preamp: 0.0,
            bands: frequencies
                .into_iter()
                .enumerate()
                .map(|(index, frequency)| EqualizerBand {
                    kind: if index == 0 { 0 } else if index == 7 { 2 } else { 1 },
                    gain: 0.0,
                    frequency,
                    q: 1.0,
                })
                .collect(),
        }
    }

    fn validate(&self) -> Result<(), String> {
        if self.bands.len() != 8 || !self.preamp.is_finite() || !(-24.0..=12.0).contains(&self.preamp) {
            return Err("Invalid eight-band profile.".into());
        }
        for band in &self.bands {
            if band.kind > 2
                || !band.gain.is_finite()
                || !(-12.0..=12.0).contains(&band.gain)
                || !band.frequency.is_finite()
                || !(20.0..=24000.0).contains(&band.frequency)
                || !band.q.is_finite()
                || band.q <= 0.0
                || band.q > 30.0
            {
                return Err("Unsafe equalizer value.".into());
            }
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let mut data = vec![0; 110];
        data[0] = 0;
        data[1] = 8;
        data[2..6].copy_from_slice(&self.preamp.to_le_bytes());
        for (index, band) in self.bands.iter().enumerate() {
            let offset = 6 + index * 13;
            data[offset] = band.kind;
            data[offset + 1..offset + 5].copy_from_slice(&band.gain.to_le_bytes());
            data[offset + 5..offset + 9].copy_from_slice(&band.frequency.to_le_bytes());
            data[offset + 9..offset + 13].copy_from_slice(&band.q.to_le_bytes());
        }
        Ok(data)
    }

    pub fn decode(data: &[u8]) -> Result<Self, String> {
        if data.len() != 110 || data[0] != 0 || data[1] != 8 {
            return Err("Unsupported custom EQ layout.".into());
        }
        let mut bands = Vec::with_capacity(8);
        for index in 0..8 {
            let offset = 6 + index * 13;
            bands.push(EqualizerBand {
                kind: data[offset],
                gain: f32::from_le_bytes(data[offset + 1..offset + 5].try_into().unwrap()),
                frequency: f32::from_le_bytes(data[offset + 5..offset + 9].try_into().unwrap()),
                q: f32::from_le_bytes(data[offset + 9..offset + 13].try_into().unwrap()),
            });
        }
        let profile = Self {
            preamp: f32::from_le_bytes(data[2..6].try_into().unwrap()),
            bands,
        };
        profile.validate()?;
        Ok(profile)
    }

    pub fn equivalent_to(&self, other: &Self) -> bool {
        (self.preamp - other.preamp).abs() < 0.001
            && self.bands.len() == other.bands.len()
            && self.bands.iter().zip(&other.bands).all(|(left, right)| {
                left.kind == right.kind
                    && (left.gain - right.gain).abs() < 0.01
                    && (left.frequency - right.frequency).abs() < 0.1
                    && (left.q - right.q).abs() < 0.001
            })
    }

    pub fn with_gains(&self, gains: &[f32]) -> Result<Self, String> {
        if gains.len() != 8 {
            return Err("An eight-band draft is required.".into());
        }
        let mut profile = self.clone();
        for (band, gain) in profile.bands.iter_mut().zip(gains) {
            band.gain = *gain;
        }
        profile.validate()?;
        Ok(profile)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatteryReading {
    pub percent: Option<u8>,
    pub charging: bool,
    pub source: &'static str,
    pub protocol_percent: Option<u8>,
    pub windows_percent: Option<u8>,
}

impl BatteryReading {
    pub fn resolve(protocol_percent: Option<u8>, charging: bool, windows_percent: Option<u8>) -> Self {
        Self {
            percent: windows_percent.or(protocol_percent),
            charging,
            source: if windows_percent.is_some() {
                "Windows"
            } else if protocol_percent.is_some() {
                "Headphone"
            } else {
                "Unavailable"
            },
            protocol_percent,
            windows_percent,
        }
    }

    pub fn disagrees(&self) -> bool {
        self.protocol_percent.is_some()
            && self.windows_percent.is_some()
            && self.protocol_percent != self.windows_percent
    }
}

pub struct EqualizerResponse;

impl EqualizerResponse {
    pub const SAMPLE_RATE: f64 = 48_000.0;

    pub fn frequency_at(position: f64) -> f64 {
        20.0 * 1000_f64.powf(position.clamp(0.0, 1.0))
    }

    pub fn position_at(frequency: f64) -> f64 {
        (frequency / 20.0).ln() / 1000_f64.ln()
    }

    pub fn decibels(profile: &EqualizerProfile, frequency: f64) -> Result<f64, String> {
        if !frequency.is_finite() || frequency <= 0.0 || frequency >= Self::SAMPLE_RATE / 2.0 {
            return Err("Frequency is outside the modeled range.".into());
        }
        let omega_z = 2.0 * PI * frequency / Self::SAMPLE_RATE;
        let (cos_z, sin_z) = (omega_z.cos(), omega_z.sin());
        let (cos_z2, sin_z2) = ((2.0 * omega_z).cos(), (2.0 * omega_z).sin());
        let mut db = f64::from(profile.preamp);
        for band in &profile.bands {
            if band.gain.abs() < 0.00001 {
                continue;
            }
            let a = 10_f64.powf(f64::from(band.gain) / 40.0);
            let omega = 2.0 * PI * f64::from(band.frequency).min(Self::SAMPLE_RATE / 2.0 - 1.0)
                / Self::SAMPLE_RATE;
            let cosine = omega.cos();
            let alpha = omega.sin() / (2.0 * f64::from(band.q));
            let shelf = 2.0 * a.sqrt() * alpha;
            let (b0, b1, b2, a0, a1, a2) = match band.kind {
                0 => (
                    a * ((a + 1.0) - (a - 1.0) * cosine + shelf),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cosine),
                    a * ((a + 1.0) - (a - 1.0) * cosine - shelf),
                    (a + 1.0) + (a - 1.0) * cosine + shelf,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cosine),
                    (a + 1.0) + (a - 1.0) * cosine - shelf,
                ),
                1 => (
                    1.0 + alpha * a,
                    -2.0 * cosine,
                    1.0 - alpha * a,
                    1.0 + alpha / a,
                    -2.0 * cosine,
                    1.0 - alpha / a,
                ),
                2 => (
                    a * ((a + 1.0) + (a - 1.0) * cosine + shelf),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cosine),
                    a * ((a + 1.0) + (a - 1.0) * cosine - shelf),
                    (a + 1.0) - (a - 1.0) * cosine + shelf,
                    2.0 * ((a - 1.0) - (a + 1.0) * cosine),
                    (a + 1.0) - (a - 1.0) * cosine - shelf,
                ),
                _ => return Err("Unknown equalizer filter type.".into()),
            };
            let numerator_re = b0 + b1 * cos_z + b2 * cos_z2;
            let numerator_im = -(b1 * sin_z + b2 * sin_z2);
            let denominator_re = a0 + a1 * cos_z + a2 * cos_z2;
            let denominator_im = -(a1 * sin_z + a2 * sin_z2);
            let numerator = numerator_re.hypot(numerator_im);
            let denominator = denominator_re.hypot(denominator_im).max(1e-12);
            db += 20.0 * (numerator / denominator).max(1e-12).log10();
        }
        Ok(db)
    }
}
