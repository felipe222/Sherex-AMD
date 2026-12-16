//! Samplers as the host describes them, from the console's sampler
//! description (`CreateSamplerX`), which names the hardware's sampler
//! fields. (Immediate samplers in shader code come decoded with the
//! translation.)

use windows::Win32::Graphics::Direct3D12::*;

/// The fields both forms share.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fields {
    /// Point 0, bilinear 1, anisotropic point 2, anisotropic bilinear 3.
    mag: u32,
    min: u32,
    /// None 0, point 1, linear 2.
    mip: u32,
    /// Plain 0, minimum 1, maximum 2.
    mode: u32,
    /// Host address modes.
    address: [u32; 3],
    anisotropy: u32,
    /// Host comparison function.
    compare: u32,
    min_lod: f32,
    max_lod: f32,
    bias: f32,
    border: [f32; 4],
}

impl Fields {
    fn host(&self, enhance: bool) -> D3D12_SAMPLER_DESC {
        let linear = |f: u32| u32::from(f == 1 || f == 3);
        let aniso = self.mag >= 2 || self.min >= 2;
        // The console compares when the instruction says so, with the
        // sampler's function; the host needs a comparison sampler for that.
        // A sampler given a real test (less ... greater-or-equal) is one;
        // never, always and none are plain samplers.
        const LESS: u32 = 2;
        const GREATER_EQUAL: u32 = 7;
        let compares = (LESS..=GREATER_EQUAL).contains(&self.compare);
        let reduction = match self.mode {
            1 => 2,
            2 => 3,
            _ => u32::from(compares),
        };
        // Restrict the 2x fallback to ordinary trilinear wrapping samplers.
        // Point, depth/shadow, clamped surfaces and reduction filters keep
        // the console sampler. An already anisotropic sampler keeps its level.
        let af2 = enhance
            && self.mag == 1 && self.min == 1 && self.mip == 2
            && reduction == 0 && self.max_lod > self.min_lod
            && self.address[0] == D3D12_TEXTURE_ADDRESS_MODE_WRAP.0 as u32
            && self.address[1] == D3D12_TEXTURE_ADDRESS_MODE_WRAP.0 as u32;
        let filter = if aniso || af2 {
            0x55
        } else {
            linear(self.min) << 4 | linear(self.mag) << 2 | u32::from(self.mip == 2)
        };
        D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER((reduction << 7 | filter) as i32),
            AddressU: D3D12_TEXTURE_ADDRESS_MODE(self.address[0] as i32),
            AddressV: D3D12_TEXTURE_ADDRESS_MODE(self.address[1] as i32),
            AddressW: D3D12_TEXTURE_ADDRESS_MODE(self.address[2] as i32),
            // Tequila 94e3ef8: leave LARP_MIP_BIAS to the shared host policy.
            MipLODBias: self.bias,
            MaxAnisotropy: if aniso {
                self.anisotropy.clamp(1, 16)
            } else if af2 {
                2
            } else {
                1
            },
            ComparisonFunc: D3D12_COMPARISON_FUNC(self.compare.max(1) as i32),
            BorderColor: self.border,
            MinLOD: self.min_lod,
            // Without a mip filter the console samples mip 0 only.
            MaxLOD: if self.mip == 0 {
                self.min_lod
            } else {
                self.max_lod
            },
        }
    }
}

/// The console's sampler description (27 words): flags, magnification,
/// minification, mip and depth filters, filter mode, three address modes,
/// minimum and maximum LOD, LOD bias, secondary bias, anisotropy, its bias
/// and threshold, comparison, border color, then tuning words.
pub(crate) fn console(words: &[u32; 27]) -> D3D12_SAMPLER_DESC {
    static AF2: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let enhance = *AF2.get_or_init(|| {
        let enabled = std::env::var("SHEREX_TEXTURE_AF").map_or(true, |v| v.trim() == "2");
        tracing::info!(extra_af2 = enabled, "samplers: optional anisotropic filtering (SHEREX_TEXTURE_AF=2)");
        enabled
    });
    console_with_af(words, enhance)
}

fn console_with_af(words: &[u32; 27], enhance: bool) -> D3D12_SAMPLER_DESC {
    let f = |i: usize| f32::from_bits(words[i]);
    Fields {
        mag: words[1],
        min: words[2],
        mip: words[3],
        mode: words[5],
        address: [words[6], words[7], words[8]],
        min_lod: f(9),
        max_lod: f(10),
        bias: f(11),
        anisotropy: words[13],
        compare: words[16],
        border: [f(17), f(18), f(19), f(20)],
    }
    .host(enhance)
}

#[cfg(test)]
mod tests {
    use super::{console, console_with_af};

    #[test]
    fn af2_only_upgrades_wrapping_trilinear_colour_samplers() {
        let mut w = [0u32; 27];
        w[1..=3].copy_from_slice(&[1, 1, 2]);
        w[6..=8].fill(1);
        w[10] = 8.0f32.to_bits();
        let native = console_with_af(&w, false);
        let enhanced = console_with_af(&w, true);
        assert_eq!(enhanced.MaxAnisotropy, 2);
        assert_eq!(enhanced.Filter.0, 0x55);
        assert_eq!(enhanced.MinLOD, native.MinLOD);
        assert_eq!(enhanced.MaxLOD, native.MaxLOD);
        for (word, other) in [(1, 0), (3, 0), (5, 1), (6, 3), (16, 2)] {
            let mut excluded = w;
            excluded[word] = other;
            assert_eq!(console_with_af(&excluded, true).Filter, console_with_af(&excluded, false).Filter);
        }
        w[1] = 3;
        w[13] = 8;
        assert_eq!(console_with_af(&w, true).MaxAnisotropy, 8);
    }

    #[test]
    fn console_passes_title_bias_to_the_shared_policy_unchanged() {
        let mut words = [0; 27];
        words[10] = 8.0f32.to_bits();
        for filters in [[1, 1, 2], [3, 3, 2], [0, 0, 1], [1, 1, 0]] {
            words[1..=3].copy_from_slice(&filters);
            for bias in [-1.5f32, -0.0, 0.5] {
                words[11] = bias.to_bits();
                assert_eq!(console(&words).MipLODBias.to_bits(), words[11]);
            }
        }
    }
}
