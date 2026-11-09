// Snare engine: layers (hit, click, tone, noise, metal, clap) -> room -> width -> bus, with the hit landing on top of
// the bus clipper. A port of dsp/snare.js; fit/parity_engines.js holds the two sample for sample.
use crate::chain::{ott_core, snap};
use crate::dsp::*;
use crate::id::*;
use crate::layers::{blep, render_sample, Stereo};
use crate::{Params, SPEC};

/// The bus gains of the full mix, which stems and muted renders reuse so relative levels hold.
#[derive(Clone, Copy)]
pub struct Gains { pre: f64, g: f64, hp: f64 }

pub const HIT: u32 = 0;
pub const CLICK: u32 = 1;
pub const TONE: u32 = 2;
pub const NOISE: u32 = 3;
pub const METAL: u32 = 4;
pub const CLAP: u32 = 5;
/// Sample layers take bits SMP..SMP+2.
pub const SMP: u32 = 6;
pub const ROOM: u32 = 9;

const TIMED: [usize; 16] = [
    SN_T_ATT, SN_T_HOLD, SN_T_DEC, SN_T_PITCH_MS, SN_N_ATT, SN_N_HOLD, SN_N_DEC, SN_N_CLOSE_MS, SN_N_FLUTTER_MS, SN_C_LEN, SN_M_ATT, SN_M_DEC,
    SN_K_GAP, SN_K_DEC, SN_R_SIZE, SN_B_WHIP_MS,
];

// attack -> hold -> decay (dec = time to -60 dB). gate 0 = exponential, 1 = squared ramp that ends at dec.
fn aenv(n: usize, sr: f64, att: f64, hold: f64, dec: f64, gate: f64) -> Buf {
    let (a, h, d) = (att * sr / 1000.0, att * sr / 1000.0 + hold * sr / 1000.0, (dec * sr / 1000.0).max(1.0));
    (0..n)
        .map(|i| {
            let fi = i as f64;
            if fi < a { return (fi / a) as f32; }
            let t = if fi < h { 0.0 } else { (fi - h) / d };
            let ex = (-6.9 * t).exp();
            let lin = if t >= 1.0 { 0.0 } else { (1.0 - t) * (1.0 - t) };
            ((1.0 - gate) * ex + gate * lin) as f32
        })
        .collect()
}
fn active(att: f64, hold: f64, dec: f64, sr: f64) -> usize { (((att + hold + dec * 0.35) * sr) / 1000.0).ceil() as usize }

/// Shell register: octave k spans E(k)..D#(k+1), so octave 3 puts the body at 165–311 Hz.
pub fn shell_midi(note: f64, oct: f64) -> f64 { 12.0 * (oct + 1.0) + 4.0 + ((js_round(note) as i64 - 4).rem_euclid(12)) as f64 }
fn base_hz(note: f64, oct: f64, tune: f64) -> f64 { midi_hz(12.0 * (oct + 1.0) + (js_round(note) as i64 % 12) as f64 + tune) }

// time-varying SVF lowpass from f0 toward f1 with time constant ms
fn sweep_lp(x: &mut [f32], f0: f64, f1: f64, ms: f64, sr: f64) {
    let k = 1.3;
    let (l0, l1, ct) = (f0.ln(), f1.ln(), ms / 1000.0);
    let (mut ic1, mut ic2, mut a1, mut a2, mut a3) = (0f64, 0f64, 0f64, 0f64, 0f64);
    for (i, s) in x.iter_mut().enumerate() {
        if i & 15 == 0 {
            let f = (l1 + (l0 - l1) * (-(i as f64 / sr) / ct).exp()).exp();
            let g = (PI * f.min(sr * 0.45) / sr).tan();
            a1 = 1.0 / (1.0 + g * (g + k)); a2 = g * a1; a3 = g * a2;
        }
        let v3 = *s as f64 - ic2;
        let v1 = a1 * ic1 + a2 * v3;
        let v2 = ic2 + a2 * ic1 + a3 * v3;
        ic1 = 2.0 * v1 - ic1; ic2 = 2.0 * v2 - ic2;
        *s = v2 as f32;
    }
}
fn delayed(x: Buf, ms: f64, sr: f64) -> Buf {
    let d = (ms * sr / 1000.0).floor() as i64;
    if d <= 0 { return x; }
    let d = d as usize;
    let mut y = vec![0f32; x.len()];
    if d < x.len() { y[d..].copy_from_slice(&x[..x.len() - d]); }
    y
}
fn add(x: &mut f32, v: f64) { *x = (*x as f64 + v) as f32; }

// ---------------------------------------------------------------- tone
const SHELL: [f64; 5] = [1.59, 2.14, 2.3, 2.65, 2.92];
fn render_tone(p: &Params, n: usize, sr: f64, r: &mut Rng) -> Buf {
    let f0 = midi_hz(shell_midi(p[NOTE], js_round(p[SN_T_OCT])) + p[SN_T_TUNE]);
    let (d, pt, c, ct) = (p[SN_T_PITCH] / 12.0, p[SN_T_PITCH_MS] / 1000.0, p[SN_T_CLICK] / 12.0, p[SN_T_CLICK_MS] / 1000.0);
    let (rd, rn) = (p[SN_T_ROUND], 1.0 / (1.0 + 0.45 * p[SN_T_ROUND]));
    let env = aenv(n, sr, p[SN_T_ATT], p[SN_T_HOLD], p[SN_T_DEC], p[SN_T_CURVE]);
    let (wave, pg, fm, ratio, even, grit) = (js_round(p[SN_T_WAVE]) as i64, db_to_lin(p[SN_T_PARTIALS]), p[SN_T_FM], p[SN_T_FM_RATIO], p[SN_T_EVEN], p[SN_T_GRIT]);
    let pc: Vec<f64> = SHELL.iter().map(|_| r.next() * TAU).collect();
    let pdk: Vec<f64> = SHELL.iter().map(|q| 6.9 / (p[SN_T_DEC] * 0.5 * sr / 1000.0) * q).collect();
    let (mut ph, mut pm) = (0.25f64, 0f64); // 90° start: the hit begins at full level
    let mut x = vec![0f32; n];
    for i in 0..n {
        let t = i as f64 / sr;
        let f = (f0 * 2f64.powf(d * (-t / pt).exp() + c * (-t / ct).exp())).min(sr * 0.45);
        let dt = f / sr;
        pm += TAU * f * ratio / sr;
        let md = if fm > 0.001 { fm * env[i] as f64 * pm.sin() / TAU } else { 0.0 };
        ph += dt;
        if ph >= 1.0 { ph -= 1.0; }
        let mut q = ph + md;
        q -= q.floor();
        let mut v = match wave {
            0 => (TAU * q).sin(),
            1 => 1.0 - 4.0 * (q - 0.5).abs(),
            2 => 2.0 * q - 1.0 - blep(q, dt),
            _ => (if q < 0.5 { 1.0 } else { -1.0 }) + blep(q, dt) - blep((q + 0.5) % 1.0, dt),
        };
        if rd > 0.001 { v = (v + rd * (0.35 * (3.0 * TAU * q).sin() + 0.1 * (5.0 * TAU * q).sin())) * rn; } // toward a rounded square
        if even > 0.001 { v += even * (0.3 * (2.0 * TAU * q).sin() + 0.08 * (4.0 * TAU * q).sin()); } // even harmonics
        if pg > 0.001 { for k in 0..SHELL.len() { v += (pg / (k + 1) as f64) * (TAU * f * SHELL[k] * t + pc[k]).sin() * (-(i as f64) * pdk[k]).exp(); } }
        if grit > 0.001 { v *= 1.0 + grit * 1.5 * (r.next() * 2.0 - 1.0); }
        x[i] = v as f32;
    }
    // clip the oscillator itself (flat-topped body), drive falling with the envelope; then the amp envelope,
    // so the clipper squares the wave without stretching the decay
    let de = p[SN_T_DRIVE_ENV];
    for i in 0..n { x[i] = (x[i] as f64 * (0.5 * db_to_lin(p[SN_T_DRIVE] * (1.0 - de + de * env[i] as f64)))) as f32; }
    shape(&mut x, 0.02, 0.4, p[SN_T_FOLD]);
    mul_env(&mut x, &env);
    norm_rms(&mut x, 0.25, active(p[SN_T_ATT], p[SN_T_HOLD], p[SN_T_DEC], sr));
    x
}

// ---------------------------------------------------------------- click
fn render_click(p: &Params, n: usize, sr: f64, r: &mut Rng) -> Buf {
    let mut x = vec![0f32; n];
    let (ty, f) = (js_round(p[SN_C_TYPE]) as i64, p[SN_C_F]);
    let l = ((p[SN_C_LEN] * sr / 1000.0).floor() as usize).max(8);
    let lf = l as f64;
    match ty {
        0 => { // pitch-swept sine click
            let mut ph = 0f64;
            for i in 0..n.min(l * 4) {
                let t = i as f64 / lf;
                let fr = 60.0 + (f - 60.0) * (-t * 3.0).exp();
                ph += TAU * fr.min(sr * 0.45) / sr;
                x[i] = (ph.sin() * (-t * 1.5).exp()) as f32;
            }
        }
        1 => { // random sine bleeps scattered across the window
            let nb = js_round(p[SN_C_N]) as usize;
            let w = lf * 3.0;
            for b in 0..nb {
                let st = if b == 0 { 0 } else { (r.next().powf(1.5) * w).floor() as usize };
                let bl = ((0.002 + 0.012 * r.next()) * sr * (p[SN_C_LEN] / 4.0).sqrt()).floor() as usize;
                let fr = (f * 2f64.powf((r.next() - 0.5) * p[SN_C_SPREAD])).min(sr * 0.45);
                let a = if b == 0 { 1.0 } else { 0.4 + 0.6 * r.next() };
                let mut i = 0;
                while i < bl && st + i < n {
                    add(&mut x[st + i], a * (TAU * fr * i as f64 / sr).sin() * (PI * i as f64 / bl as f64).sin());
                    i += 1;
                }
            }
        }
        2 => { // saw zap, f down three octaves
            let mut ph = 0f64;
            for i in 0..n.min(l * 3) {
                let t = i as f64 / lf;
                let fr = (f * 2f64.powf(-3.0 * t.min(1.0))).min(sr * 0.45);
                let dt = fr / sr;
                ph += dt;
                if ph >= 1.0 { ph -= 1.0; }
                x[i] = ((2.0 * ph - 1.0 - blep(ph, dt)) * (-t * 1.2).exp()) as f32;
            }
        }
        3 => { // noise burst
            for i in 0..n.min(l * 4) { x[i] = ((r.next() * 2.0 - 1.0) * (-(i as f64 / lf) * 2.0).exp()) as f32; }
            biquad(&mut x, Bq::Hp, f * 0.35, 0.707, 0.0, sr);
            biquad(&mut x, Bq::Peak, f, 1.0, 6.0, sr);
        }
        _ => { // snap: two short bandpassed bursts
            for o in [0usize, (lf * 1.6).floor() as usize] {
                let mut i = 0;
                while i < l * 3 && o + i < n {
                    add(&mut x[o + i], (r.next() * 2.0 - 1.0) * (-(i as f64 / lf) * 2.5).exp() * if o != 0 { 0.8 } else { 1.0 });
                    i += 1;
                }
            }
            biquad(&mut x, Bq::Bp, f, 1.4, 0.0, sr);
            biquad(&mut x, Bq::Bp, f, 1.4, 0.0, sr);
        }
    }
    shape(&mut x, p[SN_C_DRIVE], 0.5, 0.0);
    norm_rms(&mut x, 0.25, l * 2);
    x
}

// ---------------------------------------------------------------- noise
fn noise_src(ty: i64, n: usize, sr: f64, r: &mut Rng, rate: f64, ring_f: f64) -> Buf {
    let mut x = vec![0f32; n];
    match ty {
        1 => { // pink (Kellet)
            let (mut b0, mut b1, mut b2, mut b3, mut b4, mut b5, mut b6) = (0f64, 0f64, 0f64, 0f64, 0f64, 0f64, 0f64);
            for v in x.iter_mut() {
                let w = r.next() * 2.0 - 1.0;
                b0 = 0.99886 * b0 + w * 0.0555179; b1 = 0.99332 * b1 + w * 0.0750759; b2 = 0.969 * b2 + w * 0.153852;
                b3 = 0.8665 * b3 + w * 0.3104856; b4 = 0.55 * b4 + w * 0.5329522; b5 = -0.7616 * b5 - w * 0.016898;
                *v = ((b0 + b1 + b2 + b3 + b4 + b5 + b6 + w * 0.5362) * 0.11) as f32;
                b6 = w * 0.115926;
            }
        }
        2 => { // geiger: Poisson clicks, each a tiny decaying impulse
            let pr = rate / sr;
            let tail = ((sr / 9000.0).floor() as i64).max(2);
            let (mut k, mut amp) = (0i64, 0f64);
            for v in x.iter_mut() {
                if r.next() < pr { amp = if r.next() < 0.5 { -1.0 } else { 1.0 }; k = tail; }
                *v = if k > 0 { (amp * (k as f64 / tail as f64)) as f32 } else { 0.0 };
                if k > 0 { k -= 1; }
            }
        }
        3 => { // crackle: sparse impulses of random size, resonant pops
            let pr = rate / sr;
            for v in x.iter_mut() {
                if r.next() < pr { let a = r.next() * 2.0 - 1.0; *v = (a * r.next().powf(0.5) * 3.0) as f32; }
            }
            biquad(&mut x, Bq::Bp, 2500.0, 0.7, 0.0, sr);
        }
        4 => { // crushed: sample-and-hold at rate, 4-bit
            let step = (sr / rate).max(1.0);
            let (mut h, mut c) = (0f64, 0f64);
            for v in x.iter_mut() {
                if c <= 0.0 { h = js_round((r.next() * 2.0 - 1.0) * 7.0) / 7.0; c += step; }
                c -= 1.0;
                *v = h as f32;
            }
        }
        5 => { // digital: short-period LFSR clocked at rate (metallic NES noise)
            let mut reg = 1 + (r.next() * 32766.0).floor() as u32;
            let mut c = 0f64;
            let step = (sr / rate).max(1.0);
            for v in x.iter_mut() {
                if c <= 0.0 { let bit = (reg ^ (reg >> 6)) & 1; reg = (reg >> 1) | (bit << 14); c += step; }
                c -= 1.0;
                *v = if reg & 1 != 0 { 1.0 } else { -1.0 };
            }
        }
        6 => { // ring: white noise ring-modulated by a sine at the peak freq
            for (i, v) in x.iter_mut().enumerate() { *v = ((r.next() * 2.0 - 1.0) * (TAU * ring_f * i as f64 / sr).sin() * 1.4) as f32; }
        }
        _ => { for v in x.iter_mut() { *v = (r.next() * 2.0 - 1.0) as f32; } }
    }
    x
}

fn render_noise(p: &Params, n: usize, sr: f64, seed: f64) -> Stereo {
    let ty = js_round(p[SN_N_TYPE]) as i64;
    let mut env = aenv(n, sr, p[SN_N_ATT], p[SN_N_HOLD], p[SN_N_DEC], p[SN_N_CURVE]);
    if p[SN_N_FLUTTER] > 0.001 { // a second peak a little later (two-burst wash)
        let g = (p[SN_N_FLUTTER_MS] * sr / 1000.0).floor() as usize;
        let e0 = env.clone();
        let f = p[SN_N_FLUTTER];
        for i in 0..n { env[i] = ((e0[i] as f64 * (1.0 - 0.5 * f) + f * if i >= g { e0[i - g] as f64 } else { 0.0 }) / (1.0 + 0.5 * f)) as f32; }
    }
    // tuned ring: the note's pitch class (plus interval) placed at 600–1200 Hz, and its octave
    let mut ring_f = midi_hz(24.0 + ((js_round(p[NOTE]) + js_round(p[SN_N_RING_ST])) as i64 % 12) as f64);
    while ring_f < 600.0 { ring_f *= 2.0; }
    let mid = noise_src(ty, n, sr, &mut Rng::new(seed * 31.0 + 1.0), p[SN_N_RATE], p[SN_N_PK_F]);
    let side = noise_src(ty, n, sr, &mut Rng::new(seed * 31.0 + 2.0), p[SN_N_RATE], p[SN_N_PK_F] * 1.01);
    // rattle: slow random amplitude grain (snare wires buzzing)
    let rat: Option<Buf> = (p[SN_N_RATTLE] > 0.001).then(|| {
        let mut rr = Rng::new(seed * 31.0 + 3.0);
        let (mut v, mut tgt, mut c) = (0f64, 0f64, 0f64);
        let per = sr / p[SN_N_RATTLE_F];
        (0..n)
            .map(|_| {
                if c <= 0.0 { tgt = rr.next(); c += per * (0.5 + rr.next()); }
                c -= 1.0;
                v += (tgt - v) * 0.02;
                (1.0 - p[SN_N_RATTLE] + p[SN_N_RATTLE] * 2.0 * v) as f32
            })
            .collect()
    });
    let act = active(p[SN_N_ATT], p[SN_N_HOLD], p[SN_N_DEC], sr);
    let process = |mut x: Buf| -> Buf {
        lr4(&mut x, Bq::Hp, p[SN_N_HP], sr);
        biquad(&mut x, Bq::Lp, p[SN_N_LP], 0.707, 0.0, sr);
        if p[SN_N_CLOSE] > 0.01 { sweep_lp(&mut x, p[SN_N_LP], (p[SN_N_LP] * 0.08f64.powf(p[SN_N_CLOSE])).max(400.0), p[SN_N_CLOSE_MS], sr); }
        if p[SN_N_PK_G] > 0.05 { biquad(&mut x, Bq::Peak, p[SN_N_PK_F], 1.2, p[SN_N_PK_G], sr); }
        if p[SN_N_RING] > 0.05 {
            biquad(&mut x, Bq::Peak, ring_f, p[SN_N_RING_Q], p[SN_N_RING], sr);
            biquad(&mut x, Bq::Peak, ring_f * 2.0, p[SN_N_RING_Q], p[SN_N_RING] - 6.0, sr);
        }
        for i in 0..n { x[i] = (x[i] as f64 * (env[i] as f64 * rat.as_ref().map_or(1.0, |a| a[i] as f64))) as f32; }
        norm_rms(&mut x, 0.25, act);
        shape(&mut x, p[SN_N_DRIVE], p[SN_N_HARD], p[SN_N_FOLD]);
        lr4(&mut x, Bq::Hp, p[SN_N_HP] * 0.6, sr); // drive regrows lows; keep the wash above the shell
        x
    };
    let (m, s) = (process(mid), process(side));
    let w = p[SN_N_WIDTH];
    let (mut l, mut r) = (vec![0f32; n], vec![0f32; n]);
    for i in 0..n {
        let (a, d) = (m[i] as f64, s[i] as f64 - m[i] as f64);
        l[i] = (a + 0.5 * w * d) as f32;
        r[i] = (a - 0.5 * w * d) as f32;
    }
    let (ra, rb) = (rms_of(&l, act), rms_of(&r, act));
    let e = ((ra * ra + rb * rb) / 2.0).sqrt();
    let g = 0.25 / if e == 0.0 || e.is_nan() { 1.0 } else { e };
    scale(&mut l, g);
    scale(&mut r, g);
    (l, r)
}

// ---------------------------------------------------------------- metal
const BELL: [f64; 5] = [1.0, 2.756, 5.404, 8.933, 13.34];
const MEAS: [f64; 6] = [1.0, 1.49, 2.28, 3.65, 6.77, 10.6]; // measured snare shell, wires off

fn metal_bank(x: &mut [f32], r: &mut Rng, f0: f64, ratios: &[f64], dec_k: f64, d: f64, br: f64, sr: f64) {
    for (k, q) in ratios.iter().enumerate() {
        let f = f0 * q;
        let amp = (1.0 / (k + 1) as f64).powf(1.5 - 1.3 * br);
        if f > sr * 0.45 { continue; }
        let rr = (-6.9 / (d * (1.0 / (1.0 + dec_k * k as f64)))).exp();
        let (c1, c2) = (2.0 * rr * (TAU * f / sr).cos(), -rr * rr);
        let (mut y1, mut y2) = (0f64, 0f64);
        for (i, v) in x.iter_mut().enumerate() {
            let ex = if i < 64 { r.next() * 2.0 - 1.0 } else { 0.0 };
            let y = (1.0 - rr) * ex * 8.0 + c1 * y1 + c2 * y2;
            y2 = y1;
            y1 = y;
            add(v, amp * y);
        }
    }
}

fn metal_channel(p: &Params, n: usize, sr: f64, r: &mut Rng, side: bool) -> Buf {
    let ty = js_round(p[SN_M_TYPE]) as i64;
    let f0 = base_hz(p[NOTE], js_round(p[SN_M_OCT]), p[SN_M_TUNE]) * if side { 1.0 + 0.004 * p[SN_M_WIDTH] } else { 1.0 };
    let mut x = vec![0f32; n];
    let (d, inh, br) = ((p[SN_M_DEC] * sr / 1000.0).max(1.0), p[SN_M_SPREAD], p[SN_M_BRIGHT]);
    match ty {
        0 => { // modal: blend harmonic -> measured-shell ratios
            let ratios: Vec<f64> = MEAS.iter().enumerate().map(|(k, q)| ((k + 1) as f64).powf(1.0 - inh) * q.powf(inh) * (1.0 + (r.next() - 0.5) * 0.01)).collect();
            metal_bank(&mut x, r, f0, &ratios, 0.25, d, br, sr);
        }
        4 => { // bell / free bar
            let ratios: Vec<f64> = BELL.iter().map(|q| 1.0 + (q - 1.0) * (0.6 + 0.8 * inh)).collect();
            metal_bank(&mut x, r, f0, &ratios, 0.4, d, br, sr);
        }
        1 => { // comb: noise burst into a feedback comb at f0
            let dl = sr / f0;
            let fb = 0.001f64.powf(dl / d);
            const NB: usize = 1 << 14;
            let mut buf = vec![0f32; NB];
            let (mut w, mut lp) = (0usize, 0f64);
            let damp = 0.15 + 0.8 * (1.0 - br);
            for (i, v) in x.iter_mut().enumerate() {
                let rp = w as f64 - dl + (NB * 2) as f64;
                let i0 = rp.floor();
                let fr = rp - i0;
                let i0 = i0 as usize;
                let del = buf[i0 & (NB - 1)] as f64 * (1.0 - fr) + buf[(i0 + 1) & (NB - 1)] as f64 * fr;
                lp += (del - lp) * (1.0 - damp * 0.7);
                let y = (if i < 96 { r.next() * 2.0 - 1.0 } else { 0.0 }) + fb * (inh * del + (1.0 - inh) * lp);
                buf[w & (NB - 1)] = y as f32;
                w += 1;
                *v = y as f32;
            }
        }
        2 => { // unison saws + octave
            const V: usize = 7;
            let c = (V - 1) as f64 / 2.0;
            for v in 0..V {
                let det = 2f64.powf(((v as f64 - c) / c) * (0.15 + inh * 0.6) / 12.0) * if v == V - 1 { 2.0 } else { 1.0 };
                let mut ph = r.next();
                let f = (f0 * det).min(sr * 0.45);
                let dt = f / sr;
                for s in x.iter_mut() {
                    ph += dt;
                    if ph >= 1.0 { ph -= 1.0; }
                    add(s, (2.0 * ph - 1.0 - blep(ph, dt)) / V as f64);
                }
            }
            biquad(&mut x, Bq::Hp, f0 * 0.9, 0.707, 0.0, sr);
            biquad(&mut x, Bq::Lp, (f0 * (3.0 + 20.0 * br)).min(18000.0), 0.707, 0.0, sr);
            for (i, s) in x.iter_mut().enumerate() { *s = (*s as f64 * (-6.9 * i as f64 / d).exp()) as f32; }
        }
        _ => { // 808 metal: six squares, two bandpasses
            let sc = f0 / 540.0;
            let fr: Vec<f64> = [205.3, 304.4, 369.6, 522.7, 540.0, 800.0].iter().map(|f| f * sc * (1.0 + (inh - 0.5) * 0.2)).collect();
            for (i, s) in x.iter_mut().enumerate() {
                let mut v = 0f64;
                for f in &fr { v += if ((i as f64 * f) / sr) % 1.0 < 0.5 { 1.0 } else { -1.0 }; }
                *s = ((v / 6.0) * (-6.9 * i as f64 / d).exp()) as f32;
            }
            let mut a = x.clone();
            biquad(&mut x, Bq::Bp, 3440.0 * sc * 4.0, 3.0, 0.0, sr);
            biquad(&mut a, Bq::Bp, 7100.0 * sc * 4.0 * (0.5 + br), 3.0, 0.0, sr);
            for (s, b) in x.iter_mut().zip(&a) { add(s, 0.7 * *b as f64); }
        }
    }
    let sw = (p[SN_M_ATT] * sr / 1000.0).floor() as usize;
    for i in 0..sw.min(n) { x[i] = (x[i] as f64 * (0.5 - 0.5 * (PI * i as f64 / sw as f64).cos())) as f32; }
    shape(&mut x, p[SN_M_DRIVE], 0.3, 0.0);
    biquad(&mut x, Bq::Hp, 200.0, 0.707, 0.0, sr);
    norm_rms(&mut x, 0.25, n.min((d * 0.35).ceil() as usize + sw));
    x
}

fn render_metal(p: &Params, n: usize, sr: f64) -> Stereo {
    // fixed excitation and detune: the ring is the same on every hit
    let a = metal_channel(p, n, sr, &mut Rng::new(4101.0), false);
    if p[SN_M_WIDTH] < 0.01 { return (a.clone(), a); }
    let b = metal_channel(p, n, sr, &mut Rng::new(4102.0), true);
    (a, b)
}

// ---------------------------------------------------------------- clap
// fixed, slightly irregular burst spacing: every hit identical (the noise texture still varies with the seed)
const CLAP_JIT: [f64; 6] = [0.0, 1.07, 0.95, 1.03, 0.98, 1.05];
fn render_clap(p: &Params, n: usize, sr: f64, r: &mut Rng) -> Buf {
    let mut x = vec![0f32; n];
    let (nb, gap, tail) = (js_round(p[SN_K_N]) as usize, p[SN_K_GAP] * sr / 1000.0, p[SN_K_DEC] * sr / 1000.0);
    for b in 0..nb {
        let o = (b as f64 * gap * CLAP_JIT[b]).floor() as usize;
        let last = b == nb - 1;
        let len = (if last { tail * 1.2 } else { gap * 1.2 }).floor() as usize;
        let mut i = 0;
        while i < len && o + i < n {
            let fi = i as f64;
            add(&mut x[o + i], (r.next() * 2.0 - 1.0) * if last { (-6.9 * fi / tail).exp() } else { (-fi / (gap * 0.3)).exp() });
            i += 1;
        }
    }
    biquad(&mut x, Bq::Bp, p[SN_K_F], p[SN_K_Q], 0.0, sr);
    biquad(&mut x, Bq::Hp, p[SN_K_F] * 0.4, 0.707, 0.0, sr);
    shape(&mut x, p[SN_K_DRIVE], 0.4, 0.0);
    norm_rms(&mut x, 0.25, n.min((nb as f64 * gap + tail * 0.35).floor() as usize));
    x
}

// ---------------------------------------------------------------- width
// symmetric stereo: a decorrelated copy (allpass cascade) of everything above the width highpass becomes the side
// signal, faded in after the hit, so the transient and the lows stay mono and the tail opens up
fn widen(l: &mut [f32], rt: &mut [f32], p: &Params, sr: f64, r: &mut Rng) {
    if p[SN_W_AMT] < 0.005 { return; }
    let n = l.len();
    let mut hi: Buf = (0..n).map(|i| (0.5 * (l[i] as f64 + rt[i] as f64)) as f32).collect();
    lr4(&mut hi, Bq::Hp, p[SN_W_HP], sr);
    let mut s = hi.clone();
    for _ in 0..10 {
        let f = 300.0 * 40f64.powf(r.next());
        let q = 0.4 + 1.6 * r.next();
        biquad(&mut s, Bq::Ap, f, q, 0.0, sr);
    }
    let rs = rms(&s);
    let g = rms(&hi) / if rs == 0.0 || rs.is_nan() { 1.0 } else { rs };
    let (f, a) = ((p[SN_W_FADE] * sr / 1000.0).max(1.0), p[SN_W_AMT] * g);
    for i in 0..n {
        let fi = i as f64;
        let w = a * if fi < f { 0.5 - 0.5 * (PI * fi / f).cos() } else { 1.0 };
        add(&mut l[i], w * s[i] as f64);
        add(&mut rt[i], -(w * s[i] as f64));
    }
}

// ---------------------------------------------------------------- hit
// a full-scale noise burst: flat for its length, then a fast fall; tilted dark (lowpass) or bright (highpass); peak 1
fn render_hit(p: &Params, n: usize, sr: f64, r: &mut Rng) -> Buf {
    let hold = (p[SN_H_LEN] * sr / 1000.0).ceil();
    let tau = hold / 2.0;
    let m = n.min((hold + (5.0 * tau).ceil()) as usize);
    let s0 = (0.00025 * sr).floor() as usize;
    let mut x = vec![0f32; n];
    for i in 0..m {
        let at = if i + s0 < n { i + s0 } else { n - 1 };
        let fi = i as f64;
        x[at] = ((if i == 0 { 1.0 } else { r.next() * 2.0 - 1.0 }) * if fi < hold { 1.0 } else { (-(fi - hold) / tau).exp() }) as f32;
    }
    let c = p[SN_H_COLOR];
    if c < 0.0 { biquad(&mut x, Bq::Lp, 16000.0 * 2f64.powf(c * 4.0), 0.707, 0.0, sr); } else if c > 0.02 { biquad(&mut x, Bq::Hp, 100.0 * 2f64.powf(c * 5.0), 0.707, 0.0, sr); }
    let end = n.min(m + s0);
    if p[SN_H_DRIVE] > 0.05 { let g = db_to_lin(p[SN_H_DRIVE]); for v in x[..end].iter_mut() { *v = (*v as f64 * g).tanh() as f32; } }
    let mut pk = 1e-9f64;
    for v in &x[..end] { pk = pk.max((*v as f64).abs()); }
    for v in x.iter_mut() { *v = (*v as f64 / pk) as f32; }
    x
}

// ---------------------------------------------------------------- bus
// peaking EQ whose centre glides from f0 to f1 (time constant ms)
fn tv_peak(x: &mut [f32], f0: f64, f1: f64, ms: f64, gain_db: f64, q: f64, sr: f64) {
    let a = 10f64.powf(gain_db / 40.0);
    let (l0, l1) = (f0.ln(), f1.ln());
    let (mut b0, mut b1, mut b2, mut a1, mut a2) = (1f64, 0f64, 0f64, 0f64, 0f64);
    let (mut x1, mut x2, mut y1, mut y2) = (0f64, 0f64, 0f64, 0f64);
    for (i, s) in x.iter_mut().enumerate() {
        if i & 31 == 0 {
            let t = i as f64 / sr;
            let f = (l1 + (l0 - l1) * (-t / (ms / 1000.0)).exp()).exp();
            let w = TAU * f.min(sr * 0.45) / sr;
            let (cw, al) = (w.cos(), w.sin() / (2.0 * q));
            let a0 = 1.0 + al / a;
            b0 = (1.0 + al * a) / a0; b1 = (-2.0 * cw) / a0; b2 = (1.0 - al * a) / a0; a1 = (-2.0 * cw) / a0; a2 = (1.0 - al / a) / a0;
        }
        let xi = *s as f64;
        let y = b0 * xi + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
        x2 = x1; x1 = xi; y2 = y1; y1 = y;
        *s = y as f32;
    }
}

fn bus(l: &mut [f32], r: &mut [f32], p: &Params, sr: f64, fixed: Option<Gains>, hit: Option<&Buf>) -> Gains {
    if p[SN_B_DIP] > 0.001 { // short notch right after the click: snappier
        let (a, w) = ((0.003 * sr).floor() as usize, (0.009 * sr).floor() as usize);
        let mut i = 0;
        while i < w && a + i < l.len() {
            let g = 1.0 - 0.6 * p[SN_B_DIP] * (PI * i as f64 / w as f64).sin();
            l[a + i] = (l[a + i] as f64 * g) as f32;
            r[a + i] = (r[a + i] as f64 * g) as f32;
            i += 1;
        }
    }
    for x in [&mut *l, &mut *r] {
        if p[SN_B_WHIP] > 0.05 { tv_peak(x, p[SN_B_WHIP_F0], p[SN_B_WHIP_F1], p[SN_B_WHIP_MS], p[SN_B_WHIP], 1.4, sr); }
        lr4(x, Bq::Hp, p[SN_B_HP], sr);
        if p[SN_B_LOW].abs() > 0.05 { biquad(x, Bq::Peak, 220.0, 0.8, p[SN_B_LOW], sr); }
        if p[SN_B_MID].abs() > 0.05 { biquad(x, Bq::Peak, p[SN_B_MID_F], 1.0, p[SN_B_MID], sr); }
        if p[SN_B_HIGH].abs() > 0.05 { biquad(x, Bq::Hs, 5000.0, 0.7, p[SN_B_HIGH], sr); }
    }
    ott_core(l, r, p[SN_B_OTT], 0.6, 0.6, sr);
    snap(l, r, p[SN_B_SNAP], sr);
    let pk = peak2(l, r);
    let pre = fixed.map_or(if pk > 0.0 { 0.7 / pk } else { 1.0 }, |f| f.pre);
    scale(l, pre);
    scale(r, pre);
    shape(l, p[SN_B_DRIVE], p[SN_B_HARD], 0.0);
    shape(r, p[SN_B_DRIVE], p[SN_B_HARD], 0.0);
    shape(l, 3.0, 0.2, 0.0);
    shape(r, 3.0, 0.2, 0.0);
    // hit: on top of the clipped body, level re the body's clipped peak
    let hp = fixed.map_or(peak2(l, r), |f| f.hp);
    if let Some(h) = hit { add_scaled(l, h, hp); add_scaled(r, h, hp); }
    let pk = peak2(l, r);
    let g = fixed.map_or(if pk > 0.0 { 0.966 / pk } else { 1.0 }, |f| f.g);
    scale(l, g);
    scale(r, g);
    // fade the last 5 ms
    let f = (0.005 * sr).floor() as usize;
    for i in 0..f.min(l.len()) {
        let k = l.len() - 1 - i;
        let v = i as f64 / f as f64;
        l[k] = (l[k] as f64 * v) as f32;
        r[k] = (r[k] as f64 * v) as f32;
    }
    Gains { pre, g, hp }
}

// ---------------------------------------------------------------- render
const GROUPS: [&str; 6] = ["sn_hit", "sn_click", "sn_tone", "sn_noise", "sn_metal", "sn_clap"];

/// The last render's layers, each with the hash of what it was computed from.
#[derive(Default)]
pub struct Memo { layers: [Option<(u64, Stereo)>; 6] }

fn layer_key(p: &Params, group: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (i, s) in SPEC.iter().enumerate() { if s.group == group || s.group == "global" { p[i].to_bits().hash(&mut h); } }
    h.finish()
}

fn scaled(mut x: Stereo, lvl: f64) -> Stereo {
    let g = db_to_lin(lvl);
    scale(&mut x.0, g);
    scale(&mut x.1, g);
    x
}

/// Renders the kit. Lanes whose bit is set in `silent` stay out of the mix; `fixed` holds the full mix's bus gains.
pub fn render(
    p0: &Params,
    samples: &[Option<Stereo>; 3],
    memo: &mut Memo,
    silent: u32,
    fixed: Option<Gains>,
    conv: &mut dyn FnMut(&IrSpec, &[f32], usize) -> (Buf, Buf),
) -> (Buf, Buf, Gains) {
    let sr = crate::SR;
    let mut p = p0.clone();
    let seed = to_i32(p0[SEED]) as f64;
    let n = (p0[LEN] * sr / 1000.0).floor() as usize;
    let tm = if p0[SN_B_TIME] == 0.0 { 1.0 } else { p0[SN_B_TIME] };
    if (tm - 1.0).abs() > 1e-3 { for &k in &TIMED { p[k] *= tm; } }
    let p = &p;
    let keys: [u64; 6] = std::array::from_fn(|k| layer_key(p, GROUPS[k]));
    let on: [bool; 6] = [p[SN_H_LVL], p[SN_C_LVL], p[SN_T_LVL], p[SN_N_LVL], p[SN_M_LVL], p[SN_K_LVL]].map(|l| l > -59.0);
    let need: [bool; 6] = std::array::from_fn(|k| on[k] && memo.layers[k].as_ref().map_or(true, |m| m.0 != keys[k]));
    let mono = |x: Buf| (x.clone(), x);
    // layers are independent: each renders on its own thread with its own RNG
    let fresh: [Option<Stereo>; 6] = std::thread::scope(|sc| {
        let hit = need[0].then(|| sc.spawn(|| mono(render_hit(p, n, sr, &mut Rng::new(seed * 7.0 + 1.0)))));
        let click = need[1].then(|| sc.spawn(|| { let x = delayed(render_click(p, n, sr, &mut Rng::new(seed * 13.0 + 3.0)), p[SN_C_DELAY], sr); mono(x) }));
        let tone = need[2].then(|| sc.spawn(|| { let x = delayed(render_tone(p, n, sr, &mut Rng::new(seed * 19.0 + 11.0)), p[SN_T_DELAY], sr); mono(x) }));
        let metal = need[4].then(|| sc.spawn(|| { let (a, b) = render_metal(p, n, sr); (delayed(a, p[SN_M_DELAY], sr), delayed(b, p[SN_M_DELAY], sr)) }));
        let clap = need[5].then(|| sc.spawn(|| { let x = delayed(render_clap(p, n, sr, &mut Rng::new(seed * 43.0 + 5.0)), p[SN_K_DELAY], sr); mono(x) }));
        let noise = need[3].then(|| { let (a, b) = render_noise(p, n, sr, seed); (delayed(a, p[SN_N_DELAY], sr), delayed(b, p[SN_N_DELAY], sr)) });
        [hit.map(|h| h.join().unwrap()), click.map(|h| h.join().unwrap()), tone.map(|h| h.join().unwrap()), noise, metal.map(|h| h.join().unwrap()), clap.map(|h| h.join().unwrap())]
    });
    let levels = [p[SN_H_LVL], p[SN_C_LVL], p[SN_T_LVL], p[SN_N_LVL], p[SN_M_LVL], p[SN_K_LVL]];
    for (k, f) in fresh.into_iter().enumerate() { if let Some(x) = f { memo.layers[k] = Some((keys[k], scaled(x, levels[k]))); } }
    let lay = |k: usize| on[k].then(|| &memo.layers[k].as_ref().unwrap().1);
    let smp: Vec<Option<Stereo>> = (0..3).map(|k| match &samples[k] { Some(s) if p[S1_LVL + 10 * k] > -59.0 => Some(render_sample(p, s, k + 1, n, sr)), _ => None }).collect();
    let others = (0..=SMP + 2).fold(0u32, |a, b| a | (1 << b));
    let room_alone = silent & others & !(1 << HIT) == others & !(1 << HIT); // the room stem hears the whole kit
    let heard = |bit: u32| silent & (1 << bit) == 0;
    let (mut l, mut r) = (vec![0f32; n], vec![0f32; n]);
    let mut send = vec![0f32; n];
    let bits = [CLICK, TONE, NOISE, METAL, CLAP];
    for (i, &bit) in bits.iter().enumerate() {
        if let Some(v) = lay(i + 1) { if heard(bit) { add_scaled(&mut l, &v.0, 1.0); add_scaled(&mut r, &v.1, 1.0); } }
    }
    for (k, s) in smp.iter().enumerate() {
        if let Some(v) = s { if heard(SMP + k as u32) { add_scaled(&mut l, &v.0, 1.0); add_scaled(&mut r, &v.1, 1.0); } }
    }
    if p[SN_R_LVL] > -59.0 && heard(ROOM) {
        for i in 0..n { send[i] = (0.5 * (l[i] as f64 + r[i] as f64)) as f32; }
        if room_alone {
            for (i, _) in bits.iter().enumerate() { if let Some(v) = lay(i + 1) { for j in 0..n { add(&mut send[j], 0.5 * (v.0[j] as f64 + v.1[j] as f64)); } } }
            for s in smp.iter().flatten() { for j in 0..n { add(&mut send[j], 0.5 * (s.0[j] as f64 + s.1[j] as f64)); } }
        }
        let (mut cl, mut cr) = conv(&IrSpec { ty: p[SN_R_TYPE], size: p[SN_R_SIZE], ch: p[SN_R_CHAR], tone: p[SN_R_TONE], pre: 2.0, seed: p[SEED] }, &send, n);
        for x in [&mut cl, &mut cr] { biquad(x, Bq::Hp, p[SN_R_HP], 0.707, 0.0, sr); biquad(x, Bq::Hp, p[SN_R_HP], 0.707, 0.0, sr); }
        let (rs, rr) = (rms(&send), rms2(&cl, &cr));
        let g = if rr > 1e-9 { (rs / rr) * db_to_lin(p[SN_R_LVL]) } else { 0.0 };
        add_scaled(&mut l, &cl, g);
        add_scaled(&mut r, &cr, g);
    }
    widen(&mut l, &mut r, p, sr, &mut Rng::new(seed * 53.0 + 9.0));
    let hit = if heard(HIT) { lay(0).map(|h| &h.0) } else { None };
    let gains = bus(&mut l, &mut r, p, sr, fixed, hit);
    (l, r, gains)
}
