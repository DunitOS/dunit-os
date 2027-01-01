//! Kernel ChaCha20 CSPRNG. Only complete trusted-source deliveries establish
//! crypto readiness or renew its output budget. Timing and other untrusted
//! data are supplemental, never credited. The existing x86 ELF AT_RANDOM
//! compatibility fallback has a separate, explicitly untrusted generator.
use crate::sync::SpinLock;
use core::sync::atomic::{compiler_fence, AtomicBool, Ordering};

const CHACHA_SIGMA: [u32; 4] = [0x6170_7865, 0x3320_646e, 0x7962_2d32, 0x6b20_6574];
pub(crate) const RESEED_BYTES: usize = 64 * 1024;
/// One complete 64-byte delivery from a trusted platform source. CPU feature
/// bits or partial/failed reads do not count as a seed.
pub(crate) const TRUSTED_SEED_BYTES: usize = 64;

#[inline]
fn rdtsc() -> u64 {
    let lo: u32;
    let hi: u32;
    unsafe {
        core::arch::asm!("rdtsc", out("eax") lo, out("edx") hi, options(nomem, nostack, preserves_flags));
    }
    (u64::from(hi) << 32) | u64::from(lo)
}

#[cfg(not(test))]
fn cpuid(leaf: u32, subleaf: u32) -> (u32, u32, u32, u32) {
    let eax: u32;
    let ebx: u32;
    let ecx: u32;
    let edx: u32;
    unsafe {
        core::arch::asm!(
            "xchg rbx, {tmp:r}",
            "cpuid",
            "xchg rbx, {tmp:r}",
            tmp = out(reg) ebx,
            inout("eax") leaf => eax,
            inout("ecx") subleaf => ecx,
            out("edx") edx,
            options(nomem, nostack, preserves_flags)
        );
    }
    (eax, ebx, ecx, edx)
}

#[cfg(test)]
fn cpuid(_leaf: u32, _subleaf: u32) -> (u32, u32, u32, u32) {
    (0, 0, 0, 0)
}

pub fn hardware_features() -> (bool, bool) {
    let (max_leaf, _, _, _) = cpuid(0, 0);
    let rdrand = if max_leaf >= 1 {
        let (_, _, ecx, _) = cpuid(1, 0);
        (ecx & (1 << 30)) != 0
    } else {
        false
    };
    let rdseed = if max_leaf >= 7 {
        let (_, ebx, _, _) = cpuid(7, 0);
        (ebx & (1 << 18)) != 0
    } else {
        false
    };
    (rdseed, rdrand)
}

#[cfg(not(test))]
fn hw_rand64(has_rdseed: bool, has_rdrand: bool) -> Option<u64> {
    if has_rdseed {
        for _ in 0..8 {
            let mut val: u64;
            let ok: u8;
            unsafe {
                core::arch::asm!(
                    "rdseed {v}",
                    "setc {ok}",
                    v = out(reg) val,
                    ok = out(reg_byte) ok,
                    options(nomem, nostack)
                );
            }
            if ok != 0 {
                return Some(val);
            }
        }
    }
    if has_rdrand {
        for _ in 0..10 {
            let mut val: u64;
            let ok: u8;
            unsafe {
                core::arch::asm!(
                    "rdrand {v}",
                    "setc {ok}",
                    v = out(reg) val,
                    ok = out(reg_byte) ok,
                    options(nomem, nostack)
                );
            }
            if ok != 0 {
                return Some(val);
            }
        }
    }
    None
}

#[cfg(test)]
fn hw_rand64(_has_rdseed: bool, _has_rdrand: bool) -> Option<u64> {
    None
}

fn zeroize(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        unsafe { core::ptr::write_volatile(b, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

#[inline]
fn qr(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}

pub(crate) fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let mut state = [0u32; 16];
    state[0..4].copy_from_slice(&CHACHA_SIGMA);
    for i in 0..8 {
        state[4 + i] = u32::from_le_bytes(key[4 * i..4 * (i + 1)].try_into().unwrap());
    }
    state[12] = counter;
    for i in 0..3 {
        state[13 + i] = u32::from_le_bytes(nonce[4 * i..4 * (i + 1)].try_into().unwrap());
    }
    let init = state;
    for _ in 0..10 {
        qr(&mut state, 0, 4, 8, 12);
        qr(&mut state, 1, 5, 9, 13);
        qr(&mut state, 2, 6, 10, 14);
        qr(&mut state, 3, 7, 11, 15);
        qr(&mut state, 0, 5, 10, 15);
        qr(&mut state, 1, 6, 11, 12);
        qr(&mut state, 2, 7, 8, 13);
        qr(&mut state, 3, 4, 9, 14);
    }
    let mut out = [0u8; 64];
    for i in 0..16 {
        let word = state[i].wrapping_add(init[i]).to_le_bytes();
        out[4 * i..4 * (i + 1)].copy_from_slice(&word);
    }
    out
}

pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let total = (data.len() + 9).div_ceil(64) * 64;
    let mut block_idx = 0usize;
    while block_idx < total {
        let mut blk = [0u8; 64];
        for i in 0..64 {
            let off = block_idx + i;
            if off < data.len() {
                blk[i] = data[off];
            } else if off == data.len() {
                blk[i] = 0x80;
            } else if off >= total - 8 {
                blk[i] = bit_len.to_be_bytes()[off - (total - 8)];
            }
        }
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(blk[4 * i..4 * (i + 1)].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        let vals = [a, b, c, d, e, f, g, hh];
        for i in 0..8 {
            h[i] = h[i].wrapping_add(vals[i]);
        }
        block_idx += 64;
    }
    let mut out = [0u8; 32];
    for i in 0..8 {
        out[4 * i..4 * (i + 1)].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

// A private output stream is not itself an entropy assurance. The crypto
// owner below admits output only after an actual trusted seed; the separate
// bootstrap owner preserves only the existing non-crypto launch compatibility.
struct Stream {
    key: [u8; 32],
    generation: u64,
}

impl Stream {
    const fn new() -> Self {
        Self { key: [0; 32], generation: 0 }
    }

    fn mix(&mut self, samples: &[u64]) {
        let mut msg = [0u8; 96];
        msg[..32].copy_from_slice(&self.key);
        msg[32..40].copy_from_slice(&self.generation.to_le_bytes());
        msg[40..48].copy_from_slice(&rdtsc().to_le_bytes());
        let mut off = 48;
        for &val in samples {
            if off + 8 > msg.len() { break; }
            msg[off..off + 8].copy_from_slice(&val.to_le_bytes());
            off += 8;
        }
        self.key = sha256(&msg[..off]);
        zeroize(&mut msg);
        self.generation = self.generation.wrapping_add(1);
    }

    fn mix_bytes(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(48) {
            let mut words = [0u64; 6];
            let mut count = 0usize;
            for slice in chunk.chunks(8) {
                let mut raw = [0u8; 8];
                raw[..slice.len()].copy_from_slice(slice);
                words[count] = u64::from_le_bytes(raw);
                zeroize(&mut raw);
                count += 1;
            }
            self.mix(&words[..count]);
            for word in &mut words {
                unsafe { core::ptr::write_volatile(word, 0) };
            }
            compiler_fence(Ordering::SeqCst);
        }
    }

    fn generate(&mut self, out: &mut [u8], supplemental: u64) {
        // Supplemental timing, never a trusted-source credit.
        self.mix(&[crate::clock::monotonic_ns(), supplemental, out.len() as u64]);
        let mut nonce = [0u8; 12];
        nonce[..8].copy_from_slice(&self.generation.to_le_bytes());
        nonce[8..].copy_from_slice(&(out.len() as u32).to_le_bytes());
        let mut pos = 0usize;
        let mut counter = 1u32;
        while pos < out.len() {
            let mut blk = chacha20_block(&self.key, counter, &nonce);
            let take = (out.len() - pos).min(64);
            out[pos..pos + take].copy_from_slice(&blk[..take]);
            zeroize(&mut blk);
            pos += take;
            counter = counter.wrapping_add(1);
        }
        let mut rekey = chacha20_block(&self.key, 0, &nonce);
        self.key.copy_from_slice(&rekey[..32]);
        zeroize(&mut rekey);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SeedSource { Cpu, Virtio }

impl SeedSource {
    fn name(self) -> &'static str {
        match self { Self::Cpu => "cpu", Self::Virtio => "virtio" }
    }
}

struct CryptoRng {
    stream: Stream,
    source: Option<SeedSource>,
    bytes_since_reseed: usize,
    jitter: u64,
}

impl CryptoRng {
    const fn new() -> Self {
        Self { stream: Stream::new(), source: None, bytes_since_reseed: 0, jitter: 0 }
    }

    fn install_seed(&mut self, seed: &[u8; TRUSTED_SEED_BYTES], source: SeedSource) {
        self.stream.mix_bytes(seed);
        self.source = Some(source);
        self.bytes_since_reseed = 0;
    }

    fn can_fill(&self, len: usize) -> bool {
        self.source.is_some() && len <= RESEED_BYTES.saturating_sub(self.bytes_since_reseed)
    }

    fn try_fill(&mut self, out: &mut [u8]) -> bool {
        if out.is_empty() { return true; }
        if !self.can_fill(out.len()) { return false; }
        self.stream.generate(out, self.jitter);
        self.bytes_since_reseed += out.len();
        true
    }

    fn mix_untrusted(&mut self, bytes: &[u8]) {
        // Never set source or reset the reseed/output budget.
        self.stream.mix_bytes(bytes);
    }
}

// The timer only tries the lock; it skips sampling during generation.
static RNG: SpinLock<CryptoRng> = SpinLock::new(CryptoRng::new());

fn collect_cpu_seed(seed: &mut [u8; TRUSTED_SEED_BYTES]) -> bool {
    let (rdseed, rdrand) = hardware_features();
    for slot in seed.chunks_exact_mut(8) {
        let Some(mut word) = hw_rand64(rdseed, rdrand) else {
            zeroize(seed);
            return false;
        };
        slot.copy_from_slice(&word.to_le_bytes());
        unsafe { core::ptr::write_volatile(&mut word, 0) };
    }
    compiler_fence(Ordering::SeqCst);
    true
}

fn refresh_seed() {
    // Never hold the RNG lock over a synchronous device request. Actual
    // device completions only; partial deliveries are wiped, not credited.
    let mut seed = [0u8; TRUSTED_SEED_BYTES];
    let source = if crate::drivers::virtio_rng::try_fill_bytes(&mut seed) == seed.len() {
        Some(SeedSource::Virtio)
    } else {
        zeroize(&mut seed);
        collect_cpu_seed(&mut seed).then_some(SeedSource::Cpu)
    };
    if let Some(source) = source {
        RNG.lock().install_seed(&seed, source);
    }
    zeroize(&mut seed);
}

/// The claimed VirtIO driver calls this only after a complete, validated
/// initial request. No user-accessible write or timing source uses this API.
pub(crate) fn accept_virtio_seed(seed: &[u8; TRUSTED_SEED_BYTES]) {
    RNG.lock().install_seed(seed, SeedSource::Virtio);
}

pub fn init() {
    let needs_seed = { !RNG.lock().can_fill(1) };
    if needs_seed { refresh_seed(); }
    let (rdseed, rdrand) = hardware_features();
    let source = {
        let rng = RNG.lock();
        if rng.can_fill(1) { rng.source } else { None }
    };
    let mut line = crate::FmtBuf::new();
    line.push_str("[ENTROPY] csprng=chacha20 rdseed=");
    line.push_u64(u64::from(rdseed));
    line.push_str(" rdrand=");
    line.push_u64(u64::from(rdrand));
    line.push_str(" trusted=");
    line.push_str(if source.is_some() { "ready source=" } else { "not-ready source=" });
    line.push_str(source.map_or("none", SeedSource::name));
    line.push_str("\r\n");
    crate::memory::serial_write(line.as_str());
}

#[inline]
pub fn mix_irq_jitter(source_tag: u64) {
    if let Some(mut rng) = RNG.try_lock() {
        rng.jitter = rng.jitter.rotate_left(19) ^ rdtsc() ^ source_tag;
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) struct EntropyUnavailable;

/// Bounded crypto request; failure is atomic (output remains untouched).
/// Callers return explicit unavailability rather than inventing bytes, including if
/// a complete fresh trusted seed cannot renew an exhausted output budget.
pub(crate) fn try_fill_bytes(out: &mut [u8]) -> Result<(), EntropyUnavailable> {
    if out.len() > RESEED_BYTES { return Err(EntropyUnavailable); }
    if RNG.lock().try_fill(out) { return Ok(()); }
    refresh_seed();
    if RNG.lock().try_fill(out) { Ok(()) } else { Err(EntropyUnavailable) }
}

/// Public random-device writes may supplement the stream, but never create
/// trusted readiness or renew its output budget.
pub(crate) fn mix_untrusted_bytes(bytes: &[u8]) {
    if !bytes.is_empty() { RNG.lock().mix_untrusted(bytes); }
}

struct BootstrapRng { stream: Stream, initialized: bool }

impl BootstrapRng {
    const fn new() -> Self { Self { stream: Stream::new(), initialized: false } }

    fn fill(&mut self, out: &mut [u8; 16]) {
        if !self.initialized {
            self.stream.mix_bytes(b"Dunit x86 legacy AT_RANDOM compatibility only");
            self.initialized = true;
        }
        // Preserve the existing launch fallback without presenting its output
        // as a trusted seed. In particular it must never feed CryptoRng.
        let stack_addr = &raw const out as u64;
        let epoch = crate::clock::realtime().map_or(0, |(s, n)| s ^ n);
        self.stream.mix(&[rdtsc(), crate::clock::monotonic_ns(), epoch, stack_addr]);
        self.stream.generate(out, 0);
    }
}

static BOOTSTRAP: SpinLock<BootstrapRng> = SpinLock::new(BootstrapRng::new());
static BOOTSTRAP_FALLBACK_REPORTED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BootstrapRandom { Trusted, CompatibilityOnly }

/// Existing ordinary x86 ELF startup ABI, not a public weak random service.
/// Strictly gating all normal process launches is a separate policy decision.
pub(crate) fn fill_bootstrap_bytes(out: &mut [u8; 16]) -> BootstrapRandom {
    if try_fill_bytes(out).is_ok() { return BootstrapRandom::Trusted; }
    BOOTSTRAP.lock().fill(out);
    if !BOOTSTRAP_FALLBACK_REPORTED.swap(true, Ordering::Relaxed) {
        crate::memory::serial_write("[ENTROPY] AT_RANDOM compatibility-only; no trusted stack entropy\r\n");
    }
    BootstrapRandom::CompatibilityOnly
}
