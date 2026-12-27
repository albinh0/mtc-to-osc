#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LtcFrame {
    pub h: i64,
    pub m: i64,
    pub s: i64,
    pub f: i64,
    /// 0 = 24 fps, 1 = 25 fps, 2 = 29.97 fps, 3 = 30 fps
    pub rate: u8,
}

pub struct LtcDecoder {
    sample_rate: f64,
    dc: f64,
    peak: f64,
    prev_state: bool,
    samples_since_edge: f64,
    bit_period: f64,
    have_half: bool,
    first_half: f64,
    shift_reg: u128,
    bits_seen: u32,
}

impl LtcDecoder {
    pub fn new(sample_rate: u32) -> Self {
        let sr = (sample_rate as f64).max(8000.0);
        Self {
            sample_rate: sr,
            dc: 0.0,
            peak: 0.0,
            prev_state: false,
            samples_since_edge: 0.0,
            bit_period: sr / 2000.0,
            have_half: false,
            first_half: 0.0,
            shift_reg: 0,
            bits_seen: 0,
        }
    }

    pub fn push_sample(&mut self, sample: f32) -> Option<LtcFrame> {
        let s = sample as f64;
        self.dc += 0.001 * (s - self.dc);
        let x = s - self.dc;
        self.peak = (self.peak * 0.9995).max(x.abs());
        let thr = (self.peak * 0.08).max(0.002);

        self.samples_since_edge += 1.0;

        let edge = if !self.prev_state && x > thr {
            self.prev_state = true;
            true
        } else if self.prev_state && x < -thr {
            self.prev_state = false;
            true
        } else {
            false
        };

        if !edge {
            return None;
        }

        let dt = self.samples_since_edge;
        self.samples_since_edge = 0.0;

        // Ignore high-frequency noise glitches
        if dt < self.sample_rate / 12000.0 {
            return None;
        }
        // Reset half-bit state on long gaps
        if dt > self.sample_rate / 800.0 {
            self.have_half = false;
            return None;
        }

        let bit = if dt < self.bit_period * 0.75 {
            if self.have_half {
                self.have_half = false;
                let measured = self.first_half + dt;
                self.bit_period = self.bit_period * 0.9 + measured * 0.1;
                Some(1u128)
            } else {
                self.have_half = true;
                self.first_half = dt;
                None
            }
        } else {
            self.have_half = false;
            self.bit_period = self.bit_period * 0.9 + dt * 0.1;
            Some(0u128)
        };

        let b = bit?;
        self.shift_reg = (self.shift_reg >> 1) | (b << 79);
        self.bits_seen = self.bits_seen.saturating_add(1);

        if self.bits_seen >= 80 && ((self.shift_reg >> 64) as u16) == 0xBFFC {
            let r = self.shift_reg;
            let f = ((r & 0xF) + ((r >> 8) & 0x3) * 10) as i64;
            let drop_frame = ((r >> 10) & 1) != 0;
            let s = (((r >> 16) & 0xF) + ((r >> 24) & 0x7) * 10) as i64;
            let m = (((r >> 32) & 0xF) + ((r >> 40) & 0x7) * 10) as i64;
            let h = (((r >> 48) & 0xF) + ((r >> 56) & 0x3) * 10) as i64;

            if (0..=23).contains(&h)
                && (0..=59).contains(&m)
                && (0..=59).contains(&s)
                && (0..=29).contains(&f)
            {
                let est_fps = self.sample_rate / (self.bit_period * 80.0);
                let rate = if drop_frame {
                    2
                } else if est_fps < 24.5 && f < 24 {
                    0
                } else if est_fps < 27.5 && f < 25 {
                    1
                } else if est_fps < 29.985 {
                    2
                } else {
                    3
                };
                return Some(LtcFrame { h, m, s, f, rate });
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_ltc_frame(h: i64, m: i64, s: i64, f: i64, drop_frame: bool) -> u128 {
        let mut r: u128 = 0;
        r |= (f % 10) as u128;
        r |= ((f / 10) as u128) << 8;
        if drop_frame {
            r |= 1u128 << 10;
        }
        r |= ((s % 10) as u128) << 16;
        r |= ((s / 10) as u128) << 24;
        r |= ((m % 10) as u128) << 32;
        r |= ((m / 10) as u128) << 40;
        r |= ((h % 10) as u128) << 48;
        r |= ((h / 10) as u128) << 56;
        // Exact sync word 0xBFFC in bits 64..80
        r |= 0xBFFC_u128 << 64;
        r
    }

    fn render_ltc_wave(frames: &[(i64, i64, i64, i64, bool)], fps: f64, sr: u32) -> Vec<f32> {
        let samples_per_bit = (sr as f64) / (fps * 80.0);
        let mut out = Vec::new();
        let mut level = 0.6_f32;
        let mut pos = 0.0_f64;
        let mut sample_idx = 0usize;
        for &(h, m, s, f, df) in frames {
            let word = encode_ltc_frame(h, m, s, f, df);
            for bit_idx in 0..80 {
                let bit = ((word >> bit_idx) & 1) != 0;
                // Always transition at bit boundary
                level = -level;
                let half = pos + samples_per_bit * 0.5;
                let end = pos + samples_per_bit;
                while (sample_idx as f64) < half {
                    out.push(level);
                    sample_idx += 1;
                }
                if bit {
                    level = -level;
                }
                while (sample_idx as f64) < end {
                    out.push(level);
                    sample_idx += 1;
                }
                pos = end;
            }
        }
        // Trailing bit boundary edge so the very last bit of the final frame is flushed
        level = -level;
        for _ in 0..(samples_per_bit.ceil() as usize) {
            out.push(level);
        }
        out
    }

    #[test]
    fn test_ltc_decode_25fps() {
        let sr = 48_000;
        let frames_in = vec![
            (1, 2, 3, 22, false),
            (1, 2, 3, 23, false),
            (1, 2, 3, 24, false),
            (1, 2, 4, 0, false),
            (1, 2, 4, 1, false),
        ];
        let wave = render_ltc_wave(&frames_in, 25.0, sr);
        let mut dec = LtcDecoder::new(sr);
        let decoded: Vec<LtcFrame> = wave.into_iter().filter_map(|s| dec.push_sample(s)).collect();
        assert!(decoded.len() >= 3, "decoded only {} frames", decoded.len());
        let last = decoded.last().unwrap();
        assert_eq!(*last, LtcFrame { h: 1, m: 2, s: 4, f: 1, rate: 1 });
    }

    #[test]
    fn test_ltc_decode_2997_df() {
        let sr = 48_000;
        let frames_in = vec![
            (0, 10, 0, 27, true),
            (0, 10, 0, 28, true),
            (0, 10, 0, 29, true),
            (0, 10, 1, 0, true),
        ];
        let wave = render_ltc_wave(&frames_in, 29.97, sr);
        let mut dec = LtcDecoder::new(sr);
        let decoded: Vec<LtcFrame> = wave.into_iter().filter_map(|s| dec.push_sample(s)).collect();
        assert!(decoded.len() >= 2, "decoded only {} frames", decoded.len());
        let last = decoded.last().unwrap();
        assert_eq!(*last, LtcFrame { h: 0, m: 10, s: 1, f: 0, rate: 2 });
    }
}
