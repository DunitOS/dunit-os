//! Encoder for a single fixed VirGL 1 material. IDs are kernel-owned within a
//! dedicated context; never expose or accept Gallium commands from clients.
use super::DisplayError;

// VirGL capset 1 wire IDs (virgl_protocol.h).
mod cmd {
    pub(super) const CREATE: u32 = 1;
    pub(super) const BIND: u32 = 2;
    pub(super) const DESTROY: u32 = 3;
    pub(super) const VIEWPORT: u32 = 4;
    pub(super) const FRAMEBUFFER: u32 = 5;
    pub(super) const DRAW: u32 = 8;
    pub(super) const SAMPLERS: u32 = 10;
    pub(super) const CONSTANTS: u32 = 12;
    pub(super) const SAMPLER_STATES: u32 = 18;
    pub(super) const SHADER: u32 = 31;
}
mod object {
    pub(super) const BLEND: u32 = 1;
    pub(super) const RASTERIZER: u32 = 2;
    pub(super) const DEPTH_STENCIL: u32 = 3;
    pub(super) const PROGRAM: u32 = 4;
    pub(super) const VERTEX_ELEMENTS: u32 = 5;
    pub(super) const SAMPLER_VIEW: u32 = 6;
    pub(super) const SAMPLER_STATE: u32 = 7;
    pub(super) const SURFACE: u32 = 8;
}

// Full-screen triangle, no vertex buffer. Texture coordinates are interpolated,
// not derived from a driver-dependent fragment-coordinate origin.
const VS: &str = "VERT
DCL SV[0], VERTEXID
DCL OUT[0], POSITION
DCL OUT[1], GENERIC[0]
DCL TEMP[0]
IMM[0] FLT32 {0.0,1.0,2.0,4.0}
U2F TEMP[0].z, SV[0].xxxx
SEQ TEMP[0].xy, TEMP[0].zzzz, IMM[0].yzyz
MUL OUT[1].xy, TEMP[0], IMM[0].zzzz
MAD OUT[0].xy, TEMP[0], IMM[0].wwww, -IMM[0].yyyy
MOV OUT[0].zw, IMM[0].xxxy
END
";

// CONST[0] = size/radius/displacement; CONST[1] = tint in byte units;
// CONST[2].x = blur in pixels. Rounded-box distance, antialiased edge,
// radial bevel displacement, five bilinear taps, tint and grazing reflection.
// This intentionally bounded material is a screen-space approximation.
const FS: &str = "FRAG
DCL IN[0], GENERIC[0], LINEAR
DCL OUT[0], COLOR
DCL SAMP[0]
DCL CONST[0..2]
DCL TEMP[0..8]
IMM[0] FLT32 {0.0,0.5,1.0,0.00392156863}
IMM[1] FLT32 {0.125,0.20,0.25,0.0625}
RCP TEMP[0].x, CONST[0].xxxx
RCP TEMP[0].y, CONST[0].yyyy
MUL TEMP[1].xy, CONST[0], IMM[0].yyyy
MAD TEMP[2].xy, IN[0], CONST[0], -TEMP[1]
ADD TEMP[3].xy, |TEMP[2]|, -TEMP[1]
ADD TEMP[3].xy, TEMP[3], CONST[0].zzzz
MAX TEMP[4].xy, TEMP[3], IMM[0].xxxx
DP2 TEMP[4].z, TEMP[4], TEMP[4]
SQRT TEMP[4].z, TEMP[4].zzzz
MAX TEMP[3].x, TEMP[3].xxxx, TEMP[3].yyyy
MIN TEMP[3].x, TEMP[3].xxxx, IMM[0].xxxx
ADD TEMP[3].x, TEMP[3].xxxx, TEMP[4].zzzz
ADD TEMP[3].x, TEMP[3].xxxx, -CONST[0].zzzz
ADD_SAT TEMP[3].y, IMM[0].yyyy, -TEMP[3].xxxx
MAD_SAT TEMP[3].z, TEMP[3].xxxx, IMM[1].xxxx, IMM[0].zzzz
MUL TEMP[3].w, TEMP[3].zzzz, CONST[0].wwww
MUL TEMP[4].xy, TEMP[2], TEMP[0]
MUL TEMP[4].xy, TEMP[4], TEMP[0]
MAD TEMP[4].xy, TEMP[4], TEMP[3].wwww, IN[0]
TEX TEMP[5], TEMP[4], SAMP[0], 2D
MUL TEMP[5], TEMP[5], IMM[0].yyyy
MUL TEMP[6].xy, TEMP[0], CONST[2].xxxx
MOV TEMP[6].z, IMM[0].xxxx
ADD TEMP[7].xy, TEMP[4], TEMP[6].xzxz
TEX TEMP[8], TEMP[7], SAMP[0], 2D
MAD TEMP[5], TEMP[8], IMM[1].xxxx, TEMP[5]
ADD TEMP[7].xy, TEMP[4], -TEMP[6].xzxz
TEX TEMP[8], TEMP[7], SAMP[0], 2D
MAD TEMP[5], TEMP[8], IMM[1].xxxx, TEMP[5]
ADD TEMP[7].xy, TEMP[4], TEMP[6].zyzy
TEX TEMP[8], TEMP[7], SAMP[0], 2D
MAD TEMP[5], TEMP[8], IMM[1].xxxx, TEMP[5]
ADD TEMP[7].xy, TEMP[4], -TEMP[6].zyzy
TEX TEMP[8], TEMP[7], SAMP[0], 2D
MAD TEMP[5], TEMP[8], IMM[1].xxxx, TEMP[5]
MUL TEMP[6], CONST[1], IMM[0].wwww
LRP TEMP[5], TEMP[6].wwww, TEMP[6], TEMP[5]
MUL TEMP[7].x, TEMP[3].zzzz, TEMP[3].zzzz
MAD TEMP[5], TEMP[7].xxxx, IMM[1].wwww, TEMP[5]
TEX TEMP[8], IN[0], SAMP[0], 2D
LRP OUT[0].xyz, TEMP[3].yyyy, TEMP[5], TEMP[8]
MOV OUT[0].w, IMM[0].zzzz
END
";

struct Stream<'a> {
    out: &'a mut [u32],
    pos: usize,
}

impl Stream<'_> {
    fn append(&mut self, data: &[u32]) -> Result<(), DisplayError> {
        let end = self
            .pos
            .checked_add(data.len())
            .ok_or(DisplayError::InvalidMode)?;
        self.out
            .get_mut(self.pos..end)
            .ok_or(DisplayError::InvalidMode)?
            .copy_from_slice(data);
        self.pos = end;
        Ok(())
    }
    fn header(&mut self, command: u32, kind: u32, n: usize) -> Result<(), DisplayError> {
        self.append(&[command | kind << 8 | (n as u32) << 16])
    }
    fn cmd(&mut self, command: u32, kind: u32, data: &[u32]) -> Result<(), DisplayError> {
        self.header(command, kind, data.len())?;
        self.append(data)
    }
    fn shader(&mut self, handle: u32, stage: u32, code: &'static str) -> Result<(), DisplayError> {
        let size = code.len() + 1;
        self.header(cmd::CREATE, object::PROGRAM, 5 + size.div_ceil(4))?;
        self.append(&[handle, stage, size as u32, 512, 0])?;
        // The size includes a NUL; its word and all alignment bytes are initialized.
        for base in (0..size).step_by(4) {
            let mut word = [0; 4];
            let n = (code.len() - base).min(4);
            word[..n].copy_from_slice(&code.as_bytes()[base..base + n]);
            self.append(&[u32::from_le_bytes(word)])?;
        }
        self.cmd(cmd::SHADER, 0, &[handle, stage])
    }
}

// Encode n or n/2 for bounded unsigned integers. The kernel does not need
// floating-point instructions or an FPU context switch for command generation.
fn scalar(n: u32, half: bool) -> u32 {
    if n == 0 {
        return 0;
    }
    let log = 31 - n.leading_zeros();
    ((127 + log - half as u32) << 23) | ((n << (23 - log)) & 0x7f_ffff)
}

pub(super) fn encode(
    out: &mut [u32],
    source: u32,
    target: u32,
    width: u32,
    height: u32,
    params: [u32; 4],
) -> Result<usize, DisplayError> {
    let [radius, blur, displacement, tint] = params;
    if width == 0
        || height == 0
        || width > 128
        || height > 128
        || radius > 64
        || blur > 8
        || displacement > 16
        || source == 0
        || target == 0
        || source == target
    {
        return Err(DisplayError::InvalidMode);
    }
    let mut s = Stream { out, pos: 0 };
    // Surface, framebuffer, empty vertex-elements object.
    s.cmd(cmd::CREATE, object::SURFACE, &[1, target, 1, 0, 0])?;
    s.cmd(cmd::FRAMEBUFFER, 0, &[1, 0, 1])?;
    s.cmd(cmd::CREATE, object::VERTEX_ELEMENTS, &[2])?;
    s.cmd(cmd::BIND, object::VERTEX_ELEMENTS, &[2])?;
    s.shader(3, 0, VS)?;
    s.shader(4, 1, FS)?;
    // Blend disabled, all four channels writable. Depth/stencil disabled.
    s.cmd(
        cmd::CREATE,
        object::BLEND,
        &[5, 0, 0, 15 << 27, 0, 0, 0, 0, 0, 0, 0],
    )?;
    s.cmd(cmd::BIND, object::BLEND, &[5])?;
    s.cmd(cmd::CREATE, object::DEPTH_STENCIL, &[6, 0, 0, 0, 0])?;
    s.cmd(cmd::BIND, object::DEPTH_STENCIL, &[6])?;
    s.cmd(
        cmd::CREATE,
        object::RASTERIZER,
        &[7, 2 | 1 << 29 | 1 << 30, 0, 0, 0, 0, 0, 0, 0],
    )?;
    s.cmd(cmd::BIND, object::RASTERIZER, &[7])?;
    let (w, h, d) = (scalar(width, true), scalar(height, true), scalar(1, true));
    s.cmd(cmd::VIEWPORT, 0, &[0, w, h, d, w, h, d])?;
    // BGRA8 view, identity component mapping. Bilinear, clamp-to-edge, no mipmap.
    s.cmd(
        cmd::CREATE,
        object::SAMPLER_VIEW,
        &[8, source, 1, 0, 0, 1 << 3 | 2 << 6 | 3 << 9],
    )?;
    s.cmd(cmd::SAMPLERS, 0, &[1, 0, 8])?;
    s.cmd(
        cmd::CREATE,
        object::SAMPLER_STATE,
        &[
            9,
            2 | 2 << 3 | 2 << 6 | 1 << 9 | 2 << 11 | 1 << 13,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ],
    )?;
    s.cmd(cmd::SAMPLER_STATES, 0, &[1, 0, 9])?;
    s.cmd(
        cmd::CONSTANTS,
        0,
        &[
            1,
            0,
            scalar(width, false),
            scalar(height, false),
            scalar(radius.min(width.min(height) / 2), false),
            scalar(displacement, false),
            scalar(tint >> 16 & 255, false),
            scalar(tint >> 8 & 255, false),
            scalar(tint & 255, false),
            scalar(tint >> 24, false),
            scalar(blur, false),
            0,
            0,
            0,
        ],
    )?;
    s.cmd(cmd::DRAW, 0, &[0, 3, 4, 0, 1, 0, 0, 0, 0, 0, 2, 0])?;
    // Drop references before resource detach. Object handles are re-usable
    // on subsequent submissions in this dedicated context.
    s.cmd(cmd::SAMPLERS, 0, &[1, 0, 0])?;
    s.cmd(cmd::SAMPLER_STATES, 0, &[1, 0, 0])?;
    s.cmd(cmd::FRAMEBUFFER, 0, &[0, 0])?;
    s.cmd(cmd::SHADER, 0, &[0, 0])?;
    s.cmd(cmd::SHADER, 0, &[0, 1])?;
    for (kind, handle) in [
        (object::SURFACE, 1),
        (object::VERTEX_ELEMENTS, 2),
        (object::PROGRAM, 3),
        (object::PROGRAM, 4),
        (object::BLEND, 5),
        (object::DEPTH_STENCIL, 6),
        (object::RASTERIZER, 7),
        (object::SAMPLER_VIEW, 8),
        (object::SAMPLER_STATE, 9),
    ] {
        s.cmd(cmd::DESTROY, kind, &[handle])?;
    }
    Ok(s.pos)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_fixed_stream_rejects_bad_geometry_and_aliases() {
        let mut out = [0; 995];
        for (src, dst, w, h, p) in [
            (0, 3, 32, 32, [0; 4]),
            (2, 0, 32, 32, [0; 4]),
            (3, 3, 32, 32, [0; 4]),
            (2, 3, 0, 32, [0; 4]),
            (2, 3, 32, 129, [0; 4]),
            (2, 3, 129, 32, [0; 4]),
            (2, 3, 32, 32, [65, 0, 0, 0]),
            (2, 3, 32, 32, [0, 9, 0, 0]),
            (2, 3, 32, 32, [0, 0, 17, 0]),
        ] {
            assert!(encode(&mut out, src, dst, w, h, p).is_err());
        }
    }
    #[test]
    fn stream_is_bounded_and_each_packet_is_complete() {
        let mut out = [0xdead_beef; 996];
        let n = encode(&mut out[..995], 2, 3, 128, 128, [64, 8, 16, u32::MAX]).unwrap();
        assert!(n <= 995 && n > 0);
        let mut i = 0;
        while i < n {
            let payload = (out[i] >> 16) as usize;
            assert!(payload > 0 && payload + 1 <= n - i);
            i += payload + 1;
        }
        assert_eq!(i, n);
        assert!(out[n..].iter().all(|&x| x == 0xdead_beef));
        assert!(encode(&mut out[..n - 1], 2, 3, 1, 1, [0; 4]).is_err());
    }
    #[test]
    fn scalars_need_no_kernel_fpu() {
        for n in 0..=255 {
            assert_eq!(scalar(n, false), (n as f32).to_bits());
            assert_eq!(scalar(n, true), (n as f32 * 0.5).to_bits());
        }
    }
}
