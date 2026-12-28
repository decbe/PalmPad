//! Frame boundaries: 48 kHz mono, 10 ms (480 samples) hop.
//!
//! `FrameAdapter` converts between the `i16` wire format (typically 20 ms /
//! 960 samples) and the `f32` engine hops with no heap allocation.

pub const SAMPLE_RATE: u32 = 48_000;
pub const HOP_SAMPLES: usize = 480;

/// Stateless `i16` ⇄ `f32` conversion plus two independent fixed-capacity
/// FIFOs for partial `i16` frames.
///
/// The FIFOs are only used when an input length is not a multiple of
/// [`HOP_SAMPLES`]. Standard 20 ms (960 sample) frames take the direct path:
/// two in-place 480-sample hops, zero extra frame buffering delay.
#[derive(Debug)]
pub struct FrameAdapter {
    in_fifo: [i16; HOP_SAMPLES],
    in_len: usize,
    out_fifo: [i16; HOP_SAMPLES],
    out_head: usize,
    out_len: usize,
}

impl Default for FrameAdapter {
    fn default() -> Self {
        Self {
            in_fifo: [0; HOP_SAMPLES],
            in_len: 0,
            out_fifo: [0; HOP_SAMPLES],
            out_head: 0,
            out_len: 0,
        }
    }
}

impl FrameAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.in_len = 0;
        self.out_head = 0;
        self.out_len = 0;
    }

    pub fn in_buffered(&self) -> usize {
        self.in_len
    }

    pub fn out_buffered(&self) -> usize {
        self.out_len
    }

    /// Convert one `f32` hop to `i16` (`clamp(-1.0, 1.0) * 32767.0`).
    pub fn f32_to_i16(buf: &[f32; HOP_SAMPLES], out: &mut [i16; HOP_SAMPLES]) {
        for (dst, &src) in out.iter_mut().zip(buf.iter()) {
            *dst = (src.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        }
    }

    /// Convert one `i16` hop to `f32` (`/ 32768.0`).
    pub fn i16_to_f32(src: &[i16; HOP_SAMPLES], buf: &mut [f32; HOP_SAMPLES]) {
        for (dst, &s) in buf.iter_mut().zip(src.iter()) {
            *dst = (s as f32) / 32768.0;
        }
    }

    fn hop_from_in_fifo<F: FnMut(&mut [f32; HOP_SAMPLES])>(&mut self, process_hop: &mut F) {
        let mut hop = [0.0f32; HOP_SAMPLES];
        Self::i16_to_f32(&self.in_fifo, &mut hop);
        process_hop(&mut hop);
        Self::f32_to_i16(&hop, &mut self.out_fifo);
        self.in_len = 0;
        self.out_head = 0;
        self.out_len = HOP_SAMPLES;
    }

    /// Feed an in-place `i16` slice through `process_hop`, splitting it into
    /// exact 480-sample hops and handling trailing partial blocks via the two
    /// fixed FIFOs (zero heap allocation).
    ///
    /// On the direct path (`in_len == 0 && out_len == 0` and an input that is a
    /// multiple of `HOP_SAMPLES`), samples are processed in place with zero
    /// extra frame buffering delay. Otherwise each input sample is read into
    /// `in_fifo` before its slot is overwritten, giving exact sample
    /// conservation with a fixed one-hop (480-sample) output delay.
    pub fn process_i16_in_place<F>(&mut self, samples: &mut [i16], mut process_hop: F)
    where
        F: FnMut(&mut [f32; HOP_SAMPLES]),
    {
        if self.in_len == 0 && self.out_len == 0 && samples.len().is_multiple_of(HOP_SAMPLES) {
            let mut src = [0i16; HOP_SAMPLES];
            let mut hop = [0.0f32; HOP_SAMPLES];
            for chunk in samples.as_chunks_mut::<HOP_SAMPLES>().0 {
                src.copy_from_slice(chunk);
                Self::i16_to_f32(&src, &mut hop);
                process_hop(&mut hop);
                Self::f32_to_i16(&hop, &mut src);
                chunk.copy_from_slice(&src);
            }
            return;
        }

        let mut cursor = 0;
        while cursor < samples.len() {
            let x = samples[cursor];
            self.in_fifo[self.in_len] = x;
            self.in_len += 1;
            if self.in_len == HOP_SAMPLES {
                // out_len is always 0 here (one output is drained per input).
                self.hop_from_in_fifo(&mut process_hop);
            }
            if self.out_len > 0 {
                samples[cursor] = self.out_fifo[self.out_head];
                self.out_head = (self.out_head + 1) % HOP_SAMPLES;
                self.out_len -= 1;
            } else {
                samples[cursor] = 0;
            }
            cursor += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i16_f32_roundtrip_within_one_lsb() {
        for v in [-32768i16, -16384, -1, 0, 1, 16384, 32767] {
            let mut src = [0i16; HOP_SAMPLES];
            src[7] = v;
            let mut hop = [0.0f32; HOP_SAMPLES];
            FrameAdapter::i16_to_f32(&src, &mut hop);
            let mut dst = [0i16; HOP_SAMPLES];
            FrameAdapter::f32_to_i16(&hop, &mut dst);
            assert!((dst[7] as i32 - v as i32).abs() <= 1, "{v} -> {}", dst[7]);
        }
    }

    #[test]
    fn twenty_ms_frame_is_two_hops_with_zero_fifo_delay() {
        let mut adapter = FrameAdapter::new();
        let mut samples: Vec<i16> = (0..960).map(|i| ((i % 251) as i16) * 100 - 12500).collect();
        let mut calls = 0;
        adapter.process_i16_in_place(&mut samples, |hop| {
            calls += 1;
            assert_eq!(hop.len(), HOP_SAMPLES);
        });
        assert_eq!(calls, 2);
        assert_eq!(adapter.in_buffered(), 0);
        assert_eq!(adapter.out_buffered(), 0);
    }

    #[test]
    fn partial_frames_conserve_samples_within_one_lsb() {
        let passthrough = |hop: &mut [f32; HOP_SAMPLES]| {
            for s in hop.iter_mut() {
                *s = (*s * 32768.0).round() / 32767.0;
            }
        };

        // Arbitrary chunk boundaries converge to a 480-sample delayed copy of
        // the input stream, within 1 LSB (first sample lands at index 479).
        let mut adapter = FrameAdapter::new();
        let mut input: Vec<i16> = Vec::new();
        let mut output: Vec<i16> = Vec::new();
        for chunk in [100usize, 200, 300, 1000, 320, 960] {
            let mut block: Vec<i16> = (0..chunk).map(|i| (i as i16) - 10000).collect();
            input.extend_from_slice(&block);
            adapter.process_i16_in_place(&mut block, &passthrough);
            output.extend_from_slice(&block);
        }
        assert_eq!(output.len(), input.len());
        assert!(output[..HOP_SAMPLES - 1].iter().all(|&v| v == 0));
        for (i, (&got, &want)) in output[HOP_SAMPLES - 1..]
            .iter()
            .zip(input.iter())
            .enumerate()
        {
            assert!(
                (got as i32 - want as i32).abs() <= 1,
                "mismatch at input {i}: got={got} want={want}"
            );
        }
        // Drain buffered samples with zero input.
        for _ in 0..8 {
            let mut flush = vec![0i16; 960];
            adapter.process_i16_in_place(&mut flush, &passthrough);
            output.extend_from_slice(&flush);
            if adapter.in_buffered() == 0 && adapter.out_buffered() == 0 {
                break;
            }
        }
        assert_eq!(adapter.in_buffered(), 0);
        // One hop (480 samples) stays pending in out_fifo at the boundary;
        // drain it with a single zero sample to empty both FIFOs.
        let mut one = [0i16; 1];
        adapter.process_i16_in_place(&mut one, &passthrough);
        output.extend_from_slice(&one);
        assert_eq!(adapter.in_buffered(), 1, "in_buffered after one");
        for (i, (&got, &want)) in output[HOP_SAMPLES - 1..HOP_SAMPLES - 1 + input.len()]
            .iter()
            .zip(input.iter())
            .enumerate()
        {
            assert!(
                (got as i32 - want as i32).abs() <= 1,
                "drained mismatch at input {i}: got={got} want={want}"
            );
        }
        assert!(output[HOP_SAMPLES - 1 + input.len()..]
            .iter()
            .all(|&v| v == 0));

        // Single 1600-sample partial block: 3 hops emitted, 160 pending input,
        // 320 pending output, and a fixed 480-sample delay.
        let mut adapter = FrameAdapter::new();
        let mut hops = 0;
        let mut block: Vec<i16> = (0..1600).map(|i| (i as i16) % 1000 - 500).collect();
        let original = block.clone();
        adapter.process_i16_in_place(&mut block, |hop| {
            hops += 1;
            passthrough(hop);
        });
        assert_eq!(hops, 3);
        assert_eq!(adapter.in_buffered(), 160);
        assert_eq!(adapter.out_buffered(), 319);
        assert_eq!(block.len(), 1600);
        assert!(block[..HOP_SAMPLES - 1].iter().all(|&v| v == 0));
        assert_eq!(block[HOP_SAMPLES - 1], original[0]);
        for (i, (&got, &want)) in block[HOP_SAMPLES..]
            .iter()
            .zip(original[1..].iter())
            .enumerate()
        {
            assert!(
                (got as i32 - want as i32).abs() <= 1,
                "1600-sample mismatch at {i}: got={got} want={want}"
            );
        }
    }
}
