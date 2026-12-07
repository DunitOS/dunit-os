//! Straight-alpha source-over works for both the opaque desktop and detached
//! transparent animation surfaces.
#[inline(always)]
pub fn blend(dst:u32,src:u32)->u32 {
    let sa=src>>24;
    if sa==0{return dst;}
    if sa==255{return src;}
    let da=dst>>24;
    if da==0{return src;}
    if da==255 {
        let inv = 255 - sa;
        let rounding = 128;
        let rb = (src & 0x00FF_00FF) * sa + (dst & 0x00FF_00FF) * inv + ((rounding << 16) | rounding);
        let g = ((src >> 8) & 255) * sa + ((dst >> 8) & 255) * inv + rounding;
        let rb = ((rb + ((rb >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF;
        let g = (g + (g >> 8)) >> 8;
        return 0xFF00_0000 | rb | (g << 8);
    }
    let weight=sa*255+da*(255-sa);
    let alpha=(weight+127)/255;
    let mut out=alpha<<24;
    for shift in [0,8,16] {
        let s=(src>>shift)&255;let d=(dst>>shift)&255;
        let value=(s*sa*255+d*da*(255-sa)+weight/2)/weight;
        out|=value.min(255)<<shift;
    }
    out
}

/// Blend a clipped row of straight-alpha pixels. The vector path handles
/// opaque destinations and the scalar path also handles detached surfaces.
pub fn blend_span(dst: &mut [u32], src: &[u32]) {
    assert_eq!(dst.len(), src.len());
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    {
        // SAFETY: the compilation target guarantees SSE2. Each call gets four
        // elements of both rows; unaligned loads and stores are intentional.
        let mut destinations = dst.chunks_exact_mut(4);
        let mut sources = src.chunks_exact(4);
        for (dst, src) in destinations.by_ref().zip(sources.by_ref()) {
            if !unsafe { sse2::blend_four(dst, src) } {
                blend_scalar(dst, src);
            }
        }
        return blend_scalar(destinations.into_remainder(), sources.remainder());
    }
    #[cfg(not(all(target_arch = "x86_64", target_feature = "sse2")))]
    blend_scalar(dst, src);
}

fn blend_scalar(dst: &mut [u32], src: &[u32]) {
    for (dst, &src) in dst.iter_mut().zip(src) {
        *dst = blend(*dst, src);
    }
}

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
mod sse2 {
    use core::arch::x86_64::*;

    #[inline]
    pub(super) unsafe fn blend_four(dst: &mut [u32], src: &[u32]) -> bool {
        let source = _mm_loadu_si128(src.as_ptr().cast());
        let zero = _mm_setzero_si128();
        let alpha = _mm_srli_epi32::<24>(source);
        let opaque = _mm_set1_epi32(255);
        if _mm_movemask_epi8(_mm_cmpeq_epi32(alpha, zero)) == 0xffff {
            return true;
        }
        if _mm_movemask_epi8(_mm_cmpeq_epi32(alpha, opaque)) == 0xffff {
            _mm_storeu_si128(dst.as_mut_ptr().cast(), source);
            return true;
        }
        let backdrop = _mm_loadu_si128(dst.as_ptr().cast());
        if _mm_movemask_epi8(_mm_cmpeq_epi32(_mm_srli_epi32::<24>(backdrop), opaque)) != 0xffff {
            return false;
        }
        let low = mix(_mm_unpacklo_epi8(source, zero), _mm_unpacklo_epi8(backdrop, zero));
        let high = mix(_mm_unpackhi_epi8(source, zero), _mm_unpackhi_epi8(backdrop, zero));
        let result = _mm_or_si128(_mm_packus_epi16(low, high), _mm_slli_epi32::<24>(opaque));
        _mm_storeu_si128(dst.as_mut_ptr().cast(), result);
        true
    }

    #[inline]
    unsafe fn mix(source: __m128i, backdrop: __m128i) -> __m128i {
        let alpha = _mm_shufflehi_epi16::<255>(_mm_shufflelo_epi16::<255>(source));
        let inverse = _mm_sub_epi16(_mm_set1_epi16(255), alpha);
        let sum = _mm_add_epi16(_mm_mullo_epi16(source, alpha), _mm_mullo_epi16(backdrop, inverse));
        // The largest weighted sum is 255². Both additions fit in 16 bits.
        let biased = _mm_add_epi16(sum, _mm_set1_epi16(128));
        _mm_srli_epi16::<8>(_mm_add_epi16(biased, _mm_srli_epi16::<8>(biased)))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blend_span_matches_scalar_for_all_alphas_and_preserves_surrounding_pixels() {
        let src: Vec<_> = (0u32..256)
            .map(|alpha| (alpha << 24) | (alpha.wrapping_mul(0x79a51) & 0xffffff))
            .collect();
        let start: Vec<_> = (0u32..259)
            .map(|n| 0xff000000 | (n.wrapping_mul(0x513e7) & 0xffffff))
            .collect();
        for len in 0..=src.len() {
            let mut result = start.clone();
            let mut expected = start.clone();
            if len % 2 == 0 {
                result[2] = 0x40345678;
                expected[2] = result[2];
            }
            blend_span(&mut result[1..1 + len], &src[..len]);
            blend_scalar(&mut expected[1..1 + len], &src[..len]);
            assert_eq!(result, expected, "row length {len}");
        }
        for alpha in [0, 255u32] {
            let src = [alpha << 24 | 0x123456; 9];
            let mut result = start[..9].to_vec();
            let mut expected = result.clone();
            blend_span(&mut result, &src);
            blend_scalar(&mut expected, &src);
            assert_eq!(result, expected);
        }
    }
    #[test]
    fn detached_surfaces_keep_straight_alpha_without_black_halo(){
        assert_eq!(blend(0,0x8040a0ff),0x8040a0ff);
        assert_eq!(blend(0x8040a0ff,0),0x8040a0ff);
        let layered=blend(0x800000ff,0x80ff0000);
        assert_eq!(layered>>24,192);
        assert_eq!((layered>>16)&255,170);
        assert_eq!(layered&255,85);
    }
    #[test]
    fn opaque_backdrop_keeps_old_fast_path_endpoints(){
        assert_eq!(blend(0xff203040,0),0xff203040);
        assert_eq!(blend(0xff203040,0xffabcdef),0xffabcdef);
        assert_eq!(blend(0xff000000,0x80ffffff),0xff808080);
    }
    #[test]
    fn opaque_backdrop_fast_path_matches_general_blend() {
        for sa in [1u32, 2, 127, 128, 210, 235, 254] {
            let inv = 255 - sa;
            let weight = sa * 255 + 255 * inv;
            for c in [0u32, 1, 77, 128, 200, 255] {
                for d in [0u32, 15, 128, 240, 255] {
                    let src = (sa << 24) | (c << 16) | ((c ^ 0x55) << 8) | (255 - c);
                    let dst = 0xFF00_0000 | (d << 16) | ((255 - d) << 8) | (d ^ 0x33);
                    let mut ref_px = 0xFF00_0000u32;
                    for shift in [0, 8, 16] {
                        let sc = (src >> shift) & 255;
                        let dc = (dst >> shift) & 255;
                        let v = (sc * sa * 255 + dc * 255 * inv + weight / 2) / weight;
                        ref_px |= v.min(255) << shift;
                    }
                    assert_eq!(blend(dst, src), ref_px);
                }
            }
        }
    }
}
