//! Pure-Rust, zero-allocation 1024-point radix-2 FFT and 64-band logarithmic stereo
//! spectrum extractor matching Wallpaper Engine's 128-element audio array layout.

use std::f32::consts::TAU;

/// FFT window length (2048 samples ~= 42.7 ms @ 48 kHz -> ~23.4 Hz bin resolution
/// for crisp low-frequency bass bar separation across 64 bands).
pub const FFT_SIZE: usize = 2048;
/// Number of spectrum bands per stereo channel (`64` Left + `64` Right = `128` total).
pub const BANDS_PER_CHANNEL: usize = 64;

/// Quietest spectrum peak the automatic gain still lifts to full scale. Low enough that a
/// wallpaper playing its own music at 20% volume drives its effects as it does at 100%.
const AGC_FLOOR: f32 = 0.03;

/// Thread-safe snapshot of the current stereo audio spectrum.
#[derive(Debug, Clone, Copy)]
pub struct AudioSpectrumSnapshot {
    /// Left channel 64 logarithmic frequency bands (`0.0..1.0+`, low -> high).
    pub left_64: [f32; BANDS_PER_CHANNEL],
    /// Right channel 64 logarithmic frequency bands (`0.0..1.0+`, low -> high).
    pub right_64: [f32; BANDS_PER_CHANNEL],
    /// Peak amplitude across all 128 bands (`0.0` during silence).
    pub peak: f32,
}

impl Default for AudioSpectrumSnapshot {
    fn default() -> Self {
        Self::SILENT
    }
}

impl AudioSpectrumSnapshot {
    /// All-zero silent spectrum snapshot.
    pub const SILENT: Self = Self {
        left_64: [0.0; BANDS_PER_CHANNEL],
        right_64: [0.0; BANDS_PER_CHANNEL],
        peak: 0.0,
    };

    /// Packs the spectrum into Wallpaper Engine's 128-element Web API array
    /// (`[0..64]` = Left low->high, `[64..128]` = Right low->high).
    #[must_use]
    pub fn to_we_web_128(&self) -> [f32; 128] {
        let mut out = [0.0f32; 128];
        out[..64].copy_from_slice(&self.left_64);
        out[64..].copy_from_slice(&self.right_64);
        out
    }

    /// Downsamples 64-band stereo data into 32-band stereo (`g_AudioSpectrum32Left/Right`).
    #[must_use]
    pub fn downsample_32(&self) -> ([f32; 32], [f32; 32]) {
        let mut l = [0.0f32; 32];
        let mut r = [0.0f32; 32];
        for i in 0..32 {
            l[i] = 0.5 * (self.left_64[i * 2] + self.left_64[i * 2 + 1]);
            r[i] = 0.5 * (self.right_64[i * 2] + self.right_64[i * 2 + 1]);
        }
        (l, r)
    }

    /// Downsamples 64-band stereo data into 16-band stereo (`g_AudioSpectrum16Left/Right`).
    #[must_use]
    pub fn downsample_16(&self) -> ([f32; 16], [f32; 16]) {
        let mut l = [0.0f32; 16];
        let mut r = [0.0f32; 16];
        for i in 0..16 {
            let base = i * 4;
            l[i] = 0.25
                * (self.left_64[base]
                    + self.left_64[base + 1]
                    + self.left_64[base + 2]
                    + self.left_64[base + 3]);
            r[i] = 0.25
                * (self.right_64[base]
                    + self.right_64[base + 1]
                    + self.right_64[base + 2]
                    + self.right_64[base + 3]);
        }
        (l, r)
    }

    /// Returns `true` when audio energy is effectively silent (`peak < 1e-4`).
    #[must_use]
    pub fn is_silent(&self) -> bool {
        self.peak < 1e-4
    }
}

/// Stateful stereo ring-buffer + radix-2 FFT + logarithmic band smoother.
pub struct SpectrumAnalyzer {
    sample_rate: u32,
    ring_l: [f32; FFT_SIZE],
    ring_r: [f32; FFT_SIZE],
    write_pos: usize,
    hann: [f32; FFT_SIZE],
    band_ranges: [(usize, usize); BANDS_PER_CHANNEL],
    scratch_re: [f32; FFT_SIZE],
    scratch_im: [f32; FFT_SIZE],
    smooth_l: [f32; BANDS_PER_CHANNEL],
    smooth_r: [f32; BANDS_PER_CHANNEL],
    /// Per-band gain applied after AGC, so mids and treble reach the levels wallpapers expect.
    tilt: [f32; BANDS_PER_CHANNEL],
    /// Running slow-decay peak for gentle automatic gain control (AGC), matching WE's
    /// loudness-adaptive audio spectrum feel at low/moderate Windows volume levels.
    agc_peak: f32,
}

impl SpectrumAnalyzer {
    /// Creates a new analyzer configured for `sample_rate` Hz (e.g. `44100` or `48000`).
    #[must_use]
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8000);
        let mut hann = [0.0f32; FFT_SIZE];
        let denom = (FFT_SIZE - 1) as f32;
        for (i, slot) in hann.iter_mut().enumerate() {
            *slot = 0.5 * (1.0 - (TAU * i as f32 / denom).cos());
        }

        // Precompute 64 monotonically increasing logarithmic FFT bin ranges across [20 Hz, 16 kHz].
        let nyquist = (sr as f32 * 0.5).max(4000.0);
        let min_hz = 25.0f32;
        let max_hz = nyquist.min(16_000.0);
        let max_bin = FFT_SIZE / 2 - 1;
        let hz_per_bin = sr as f32 / FFT_SIZE as f32;

        let mut band_ranges = [(1usize, 1usize); BANDS_PER_CHANNEL];
        for (band, slot) in band_ranges.iter_mut().enumerate() {
            let t0 = band as f32 / BANDS_PER_CHANNEL as f32;
            let t1 = (band + 1) as f32 / BANDS_PER_CHANNEL as f32;
            let f0 = min_hz * (max_hz / min_hz).powf(t0);
            let f1 = min_hz * (max_hz / min_hz).powf(t1);
            let b0 = ((f0 / hz_per_bin).floor() as usize).clamp(1, max_bin);
            let b1 = ((f1 / hz_per_bin).ceil() as usize).clamp(b0, max_bin);
            *slot = (b0, b1);
        }

        // Music energy falls with frequency, so with bass bands calibrated, effects averaging the
        // whole spectrum (`frequencymax: 15`) stayed under their audio bounds. Bass is untouched.
        let tilt = std::array::from_fn(|band| {
            let t = band as f32 / (BANDS_PER_CHANNEL - 1) as f32;
            let s = ((t - 0.1) / 0.4).clamp(0.0, 1.0);
            1.0 + 1.6 * s * s * (3.0 - 2.0 * s)
        });

        Self {
            sample_rate: sr,
            ring_l: [0.0; FFT_SIZE],
            ring_r: [0.0; FFT_SIZE],
            write_pos: 0,
            hann,
            band_ranges,
            scratch_re: [0.0; FFT_SIZE],
            scratch_im: [0.0; FFT_SIZE],
            smooth_l: [0.0; BANDS_PER_CHANNEL],
            smooth_r: [0.0; BANDS_PER_CHANNEL],
            tilt,
            agc_peak: 0.12,
        }
    }

    /// Returns the configured sample rate in Hz.
    #[must_use]
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Appends interleaved stereo float samples (`[L0, R0, L1, R1, ...]`) into the ring buffer.
    pub fn push_stereo(&mut self, interleaved_lr: &[f32]) {
        for pair in interleaved_lr.as_chunks::<2>().0 {
            self.ring_l[self.write_pos] = pair[0];
            self.ring_r[self.write_pos] = pair[1];
            self.write_pos = (self.write_pos + 1) & (FFT_SIZE - 1);
        }
    }

    /// Pushes `frames` of silence (`0.0`) into both channels (e.g. `AUDCLNT_BUFFERFLAGS_SILENT`).
    pub fn push_silence(&mut self, frames: usize) {
        let count = frames.min(FFT_SIZE);
        for _ in 0..count {
            self.ring_l[self.write_pos] = 0.0;
            self.ring_r[self.write_pos] = 0.0;
            self.write_pos = (self.write_pos + 1) & (FFT_SIZE - 1);
        }
    }

    /// Runs stereo FFT + smoothing and returns the updated [`AudioSpectrumSnapshot`].
    pub fn compute_snapshot(&mut self) -> AudioSpectrumSnapshot {
        let mut raw_l = self.analyze_channel(true);
        let mut raw_r = self.analyze_channel(false);

        let mut frame_raw_peak = 0.0f32;
        for i in 0..BANDS_PER_CHANNEL {
            frame_raw_peak = frame_raw_peak.max(raw_l[i]).max(raw_r[i]);
        }

        // Gentle AGC: lift quiet system audio / soft classical tracks so narrow-range visualizers
        // (e.g. Simple_Audio_Bars with 0..0.07 bounds) stay clearly reactive at normal volume,
        // while keeping true silence at exact 0.0 and loud tracks bounded.
        if frame_raw_peak > 1e-4 {
            if frame_raw_peak > self.agc_peak {
                self.agc_peak += (frame_raw_peak - self.agc_peak) * 0.35;
            } else {
                self.agc_peak = (self.agc_peak * 0.992).max(AGC_FLOOR);
            }
            let agc_gain = (0.85 / self.agc_peak.max(AGC_FLOOR)).max(1.0);
            for i in 0..BANDS_PER_CHANNEL {
                raw_l[i] = ((raw_l[i] * agc_gain).powf(0.75) * self.tilt[i]).min(2.0);
                raw_r[i] = ((raw_r[i] * agc_gain).powf(0.75) * self.tilt[i]).min(2.0);
                if raw_l[i] < 1e-4 {
                    raw_l[i] = 0.0;
                }
                if raw_r[i] < 1e-4 {
                    raw_r[i] = 0.0;
                }
            }
        } else {
            self.agc_peak = (self.agc_peak * 0.99).max(0.08);
            raw_l = [0.0; BANDS_PER_CHANNEL];
            raw_r = [0.0; BANDS_PER_CHANNEL];
        }

        let mut peak = 0.0f32;
        for i in 0..BANDS_PER_CHANNEL {
            // Fast attack (0.72), smooth decay (0.22), snap tiny residuals to exact 0.0.
            self.smooth_l[i] = smooth_band(self.smooth_l[i], raw_l[i]);
            self.smooth_r[i] = smooth_band(self.smooth_r[i], raw_r[i]);
            peak = peak.max(self.smooth_l[i]).max(self.smooth_r[i]);
        }

        AudioSpectrumSnapshot {
            left_64: self.smooth_l,
            right_64: self.smooth_r,
            peak,
        }
    }

    /// Smoothly decays the stored spectrum toward `0.0` during idle silence without running FFT.
    pub fn decay_silence(&mut self) -> AudioSpectrumSnapshot {
        let mut peak = 0.0f32;
        for i in 0..BANDS_PER_CHANNEL {
            self.smooth_l[i] = smooth_band(self.smooth_l[i], 0.0);
            self.smooth_r[i] = smooth_band(self.smooth_r[i], 0.0);
            peak = peak.max(self.smooth_l[i]).max(self.smooth_r[i]);
        }
        AudioSpectrumSnapshot {
            left_64: self.smooth_l,
            right_64: self.smooth_r,
            peak,
        }
    }

    fn analyze_channel(&mut self, left: bool) -> [f32; BANDS_PER_CHANNEL] {
        let ring = if left { &self.ring_l } else { &self.ring_r };
        let start = self.write_pos;
        for i in 0..FFT_SIZE {
            let idx = (start + i) & (FFT_SIZE - 1);
            self.scratch_re[i] = ring[idx] * self.hann[i];
            self.scratch_im[i] = 0.0;
        }

        fft_radix2_in_place(&mut self.scratch_re, &mut self.scratch_im);

        let norm = 4.0 / FFT_SIZE as f32; // Compensate Hann window coherent gain (0.5) & real symmetry (2.0).
        let mut bands = [0.0f32; BANDS_PER_CHANNEL];
        for (band_idx, &(b0, b1)) in self.band_ranges.iter().enumerate() {
            let mut max_mag = 0.0f32;
            let mut sum_mag = 0.0f32;
            let count = (b1 - b0 + 1) as f32;
            for bin in b0..=b1 {
                let re = self.scratch_re[bin];
                let im = self.scratch_im[bin];
                let mag = (re * re + im * im).sqrt() * norm;
                max_mag = max_mag.max(mag);
                sum_mag += mag;
            }
            let avg_mag = sum_mag / count;
            // Blend RMS/peak with gentle high-frequency perceptual boost matching WE visualizer feel.
            let treble_boost = 1.0 + 1.5 * (band_idx as f32 / (BANDS_PER_CHANNEL - 1) as f32);
            let val = (0.6 * max_mag + 0.4 * avg_mag) * treble_boost;
            bands[band_idx] = if val < 1e-4 { 0.0 } else { val };
        }
        bands
    }
}

fn smooth_band(prev: f32, target: f32) -> f32 {
    let coeff = if target > prev { 0.72 } else { 0.22 };
    let next = prev + (target - prev) * coeff;
    if next < 1e-4 { 0.0 } else { next }
}

/// Standard iterative Cooley-Tukey radix-2 DIT FFT (in-place, power-of-two length).
fn fft_radix2_in_place(re: &mut [f32; FFT_SIZE], im: &mut [f32; FFT_SIZE]) {
    // 1. Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..FFT_SIZE {
        let mut bit = FFT_SIZE >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    // 2. Butterfly stages.
    let mut len = 2usize;
    while len <= FFT_SIZE {
        let half = len >> 1;
        let angle = -TAU / len as f32;
        let wlen_re = angle.cos();
        let wlen_im = angle.sin();
        for start in (0..FFT_SIZE).step_by(len) {
            let mut w_re = 1.0f32;
            let mut w_im = 0.0f32;
            for k in 0..half {
                let u_idx = start + k;
                let v_idx = u_idx + half;
                let u_re = re[u_idx];
                let u_im = im[u_idx];
                let v_re = re[v_idx] * w_re - im[v_idx] * w_im;
                let v_im = re[v_idx] * w_im + im[v_idx] * w_re;
                re[u_idx] = u_re + v_re;
                im[u_idx] = u_im + v_im;
                re[v_idx] = u_re - v_re;
                im[v_idx] = u_im - v_im;

                let next_re = w_re * wlen_re - w_im * wlen_im;
                let next_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_re;
                w_im = next_im;
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_stereo_sine_frequencies_and_decays_to_silence() {
        let sr = 48_000u32;
        let mut analyzer = SpectrumAnalyzer::new(sr);

        // Left: 300 Hz sine wave, Right: 4000 Hz sine wave.
        let mut lr = Vec::with_capacity(FFT_SIZE * 2);
        for n in 0..FFT_SIZE {
            let t = n as f32 / sr as f32;
            lr.push((TAU * 300.0 * t).sin() * 0.8);
            lr.push((TAU * 4000.0 * t).sin() * 0.8);
        }
        analyzer.push_stereo(&lr);
        let snap = analyzer.compute_snapshot();
        assert!(!snap.is_silent());

        let (l_peak_idx, l_peak_val) = snap
            .left_64
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        let (r_peak_idx, r_peak_val) = snap
            .right_64
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();

        assert!(*l_peak_val > 0.3, "expected strong 300 Hz peak on left");
        assert!(*r_peak_val > 0.3, "expected strong 4 kHz peak on right");
        assert!(
            l_peak_idx < 32 && r_peak_idx > 40,
            "expected low-mid peak on left ({l_peak_idx}) and high peak on right ({r_peak_idx})"
        );

        let web128 = snap.to_we_web_128();
        assert_eq!(web128[l_peak_idx], *l_peak_val);
        assert_eq!(web128[64 + r_peak_idx], *r_peak_val);

        let (l16, r16) = snap.downsample_16();
        assert!(l16[l_peak_idx / 4] > 0.05);
        assert!(r16[r_peak_idx / 4] > 0.05);

        // Verify clean decay to zero during silence.
        analyzer.push_silence(FFT_SIZE);
        let mut decayed = snap;
        for _ in 0..45 {
            decayed = analyzer.decay_silence();
        }
        assert!(decayed.is_silent(), "expected decay to silence");
    }

    #[test]
    fn soft_agc_lifts_quiet_audio_while_preserving_silence() {
        let sr = 48_000u32;
        let mut analyzer = SpectrumAnalyzer::new(sr);
        // Simulate soft music (~3% amplitude, e.g. low Windows volume or celesta).
        let mut lr = Vec::with_capacity(FFT_SIZE * 2);
        for n in 0..FFT_SIZE {
            let t = n as f32 / sr as f32;
            let s = (TAU * 523.25 * t).sin() * 0.03;
            lr.push(s);
            lr.push(s);
        }
        analyzer.push_stereo(&lr);
        let snap = analyzer.compute_snapshot();
        assert!(
            snap.peak > 0.25,
            "soft audio should be lifted by AGC to drive visualizers, got peak={}",
            snap.peak
        );
    }

    /// One tone per octave falling 3 dB each, roughly how music spreads its energy.
    fn music_like(amplitude: f32) -> AudioSpectrumSnapshot {
        let sr = 48_000u32;
        let mut analyzer = SpectrumAnalyzer::new(sr);
        let mut lr = Vec::with_capacity(FFT_SIZE * 2);
        for n in 0..FFT_SIZE {
            let t = n as f32 / sr as f32;
            let s: f32 = (0..9)
                .map(|o| (TAU * 60.0 * 2f32.powi(o) * t).sin() * 0.707f32.powi(o))
                .sum();
            lr.extend([s * amplitude, s * amplitude]);
        }
        let mut snap = AudioSpectrumSnapshot::SILENT;
        for _ in 0..240 {
            analyzer.push_stereo(&lr);
            snap = analyzer.compute_snapshot();
        }
        snap
    }

    #[test]
    fn treble_is_lifted_without_changing_bass() {
        let analyzer = SpectrumAnalyzer::new(48_000);
        assert!(analyzer.tilt[..7].iter().all(|g| (*g - 1.0).abs() < 1e-3));
        assert!(analyzer.tilt.windows(2).all(|w| w[1] >= w[0]));
        assert!((analyzer.tilt[63] - 2.6).abs() < 1e-3);
    }

    #[test]
    fn low_volume_drives_effects_like_full_volume() {
        let (loud, quiet) = (music_like(0.3), music_like(0.06));
        for (l, q) in loud.left_64.iter().zip(&quiet.left_64) {
            assert!((l - q).abs() < 0.02, "{l} vs {q}");
        }
    }
}
