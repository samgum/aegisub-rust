//! Fast Fourier Transform processor wrapping `rustfft`.
//!
//! Provides radix-2 real/complex forward & inverse transforms and power spectrum
//! derivation matching upstream `src/fft.cpp`.

use rustfft::num_complex::Complex;
use rustfft::FftPlanner;

use crate::error::{AudioError, Result};

/// Reusable FFT processor backed by `rustfft::FftPlanner<f32>`.
pub struct FftProcessor {
    planner: FftPlanner<f32>,
    scratch: Vec<Complex<f32>>,
}

impl Default for FftProcessor {
    fn default() -> Self {
        Self::new()
    }
}

impl FftProcessor {
    /// Create a new `FftProcessor`.
    pub fn new() -> Self {
        Self {
            planner: FftPlanner::new(),
            scratch: Vec::new(),
        }
    }

    /// Check whether `x` is a power of two (`>= 2`), matching `FFT::IsPowerOfTwo`.
    #[inline]
    pub const fn is_power_of_two(x: usize) -> bool {
        x >= 2 && (x & (x - 1)) == 0
    }

    /// Number of bits needed to represent indices `0..n_samples`, matching `FFT::NumberOfBitsNeeded`.
    #[inline]
    pub const fn number_of_bits_needed(n_samples: usize) -> u32 {
        if n_samples < 2 {
            0
        } else {
            n_samples.trailing_zeros()
        }
    }

    /// Bit-reverse the lowest `bits` of `index`, matching `FFT::ReverseBits`.
    #[inline]
    pub const fn reverse_bits(mut index: u32, bits: u32) -> u32 {
        let mut rev = 0u32;
        let mut i = 0u32;
        while i < bits {
            rev = (rev << 1) | (index & 1);
            index >>= 1;
            i += 1;
        }
        rev
    }

    /// Frequency (in Hz) corresponding to FFT bin `index`, matching `FFT::FrequencyAtIndex`.
    #[inline]
    pub fn frequency_at_index(base_freq: u32, n_samples: usize, index: usize) -> f32 {
        if n_samples == 0 || index >= n_samples {
            0.0
        } else if index <= n_samples / 2 {
            (index as f32 / n_samples as f32) * (base_freq as f32)
        } else {
            -((n_samples - index) as f32 / n_samples as f32) * (base_freq as f32)
        }
    }

    /// Perform an in-place forward complex FFT.
    pub fn transform_complex(&mut self, buf: &mut [Complex<f32>]) {
        if buf.len() < 2 {
            return;
        }
        let fft = self.planner.plan_fft_forward(buf.len());
        fft.process(buf);
    }

    /// Perform an in-place inverse complex FFT normalized by `1 / N`.
    pub fn inverse_transform_complex(&mut self, buf: &mut [Complex<f32>]) {
        if buf.len() < 2 {
            return;
        }
        let n = buf.len();
        let ifft = self.planner.plan_fft_inverse(n);
        ifft.process(buf);
        let denom = 1.0_f32 / (n as f32);
        for c in buf.iter_mut() {
            c.re *= denom;
            c.im *= denom;
        }
    }

    /// Forward radix-2 real-to-complex FFT matching `FFT::Transform`.
    ///
    /// `input`, `output_r`, and `output_i` must all have identical power-of-two length `>= 2`.
    pub fn transform(
        &mut self,
        input: &[f32],
        output_r: &mut [f32],
        output_i: &mut [f32],
    ) -> Result<()> {
        let n = input.len();
        if !Self::is_power_of_two(n) {
            return Err(AudioError::InvalidParameter(
                "FFT requires power of two input".into(),
            ));
        }
        if output_r.len() < n || output_i.len() < n {
            return Err(AudioError::InvalidParameter(
                "FFT output buffers too small".into(),
            ));
        }

        self.scratch.clear();
        self.scratch.reserve(n);
        for &x in input {
            self.scratch.push(Complex::new(x, 0.0));
        }

        let fft = self.planner.plan_fft_forward(n);
        fft.process(&mut self.scratch);

        for i in 0..n {
            output_r[i] = self.scratch[i].re;
            output_i[i] = self.scratch[i].im;
        }
        Ok(())
    }

    /// Inverse radix-2 complex FFT (normalized by `1 / N`).
    pub fn inverse_transform(
        &mut self,
        input_r: &[f32],
        input_i: &[f32],
        output_r: &mut [f32],
        output_i: &mut [f32],
    ) -> Result<()> {
        let n = input_r.len();
        if !Self::is_power_of_two(n) {
            return Err(AudioError::InvalidParameter(
                "FFT requires power of two input".into(),
            ));
        }
        if input_i.len() < n || output_r.len() < n || output_i.len() < n {
            return Err(AudioError::InvalidParameter(
                "FFT inverse buffers too small".into(),
            ));
        }

        self.scratch.clear();
        self.scratch.reserve(n);
        for i in 0..n {
            self.scratch.push(Complex::new(input_r[i], input_i[i]));
        }

        let ifft = self.planner.plan_fft_inverse(n);
        ifft.process(&mut self.scratch);

        let denom = 1.0_f32 / (n as f32);
        for i in 0..n {
            output_r[i] = self.scratch[i].re * denom;
            output_i[i] = self.scratch[i].im * denom;
        }
        Ok(())
    }

    /// Inverse radix-2 real-input FFT (normalized by `1 / N`), matching `FFT::InverseTransform`.
    pub fn inverse_transform_real(
        &mut self,
        input: &[f32],
        output_r: &mut [f32],
        output_i: &mut [f32],
    ) -> Result<()> {
        let n = input.len();
        if !Self::is_power_of_two(n) {
            return Err(AudioError::InvalidParameter(
                "FFT requires power of two input".into(),
            ));
        }
        if output_r.len() < n || output_i.len() < n {
            return Err(AudioError::InvalidParameter(
                "FFT output buffers too small".into(),
            ));
        }

        self.scratch.clear();
        self.scratch.reserve(n);
        for &x in input {
            self.scratch.push(Complex::new(x, 0.0));
        }

        let ifft = self.planner.plan_fft_inverse(n);
        ifft.process(&mut self.scratch);

        let denom = 1.0_f32 / (n as f32);
        for i in 0..n {
            output_r[i] = self.scratch[i].re * denom;
            output_i[i] = self.scratch[i].im * denom;
        }
        Ok(())
    }

    /// Compute the positive-frequency magnitude spectrum `sqrt(re^2 + im^2)` for bins `0..N/2`.
    pub fn power_spectrum(&mut self, input: &[f32], output_mag: &mut [f32]) -> Result<()> {
        let n = input.len();
        if !Self::is_power_of_two(n) {
            return Err(AudioError::InvalidParameter(
                "FFT requires power of two input".into(),
            ));
        }
        let half = n / 2;
        if output_mag.len() < half {
            return Err(AudioError::InvalidParameter(
                "Power spectrum output buffer too small".into(),
            ));
        }

        self.scratch.clear();
        self.scratch.reserve(n);
        for &x in input {
            self.scratch.push(Complex::new(x, 0.0));
        }

        let fft = self.planner.plan_fft_forward(n);
        fft.process(&mut self.scratch);

        for i in 0..half {
            let c = self.scratch[i];
            output_mag[i] = (c.re * c.re + c.im * c.im).sqrt();
        }
        Ok(())
    }
}
