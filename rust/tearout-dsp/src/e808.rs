// 808 engine: sub (dive + drift) with FM and an optional noise click -> saturation -> tone -> OTT -> EQ -> clip.
// A port of dsp/e808.js; fit/parity_engines.js holds the two sample for sample.
use crate::chain::ott_core;
use crate::dsp::*;
use crate::id::*;
use crate::Params;

/// The full mix's gains, which stems and muted renders reuse so relative levels hold.
#[derive(Clone, Copy)]
pub struct Gains { pre: f64, g: f64 }

pub const SUB: u32 = 0;
pub const NOISE: u32 = 1;

fn sub_voice(p: &Params, n: usize, sr: f64) -> Buf {
    let base = p[NOTE] + 12.0 * js_round(p[E8_S_OCT]) + p[E8_S_TUNE];
    let (td, tr, tc, fd) = (p[E8_S_DIVE_MS] / 1000.0, p[E8_S_DRIFT_MS] / 1000.0, p[E8_N_CLICK_MS] / 1000.0, p[E8_F_DEC] / 1000.0);
    let (mut ph, mut pm, mut prev) = (0f64, 0f64, 0f64);
    let mut x = vec![0f32; n];
    for (i, v) in x.iter_mut().enumerate() {
        let t = i as f64 / sr;
        let st = base + p[E8_S_DIVE] * (-t / td).exp() + p[E8_S_DRIFT] * (-t / tr).exp() + p[E8_N_CLICK] * (-t / tc).exp();
        let f = midi_hz(st).min(sr * 0.45);
        ph += f / sr;
        if ph >= 1.0 { ph -= 1.0; }
        // phase modulation: the modulator runs on its own phase at ratio × the carrier's frequency, with self-feedback
        pm += f * p[E8_F_RATIO] / sr;
        if pm >= 1.0 { pm -= 1.0; }
        let idx = p[E8_F_AMT] * (p[E8_F_SUSTAIN] + (1.0 - p[E8_F_SUSTAIN]) * (-t / fd).exp());
        let mut m = 0.0;
        if idx > 1e-4 { prev = (TAU * pm + p[E8_F_FB] * 1.5 * prev).sin(); m = idx * prev; }
        let mut q = ph + m / TAU;
        q -= q.floor();
        let (sine, tri) = ((TAU * q).sin(), 1.0 - 4.0 * (((q + 0.25) % 1.0) - 0.5).abs());
        *v = ((1.0 - p[E8_S_SHAPE]) * sine + p[E8_S_SHAPE] * tri) as f32;
    }
    x
}

const MIN_ATTACK_MS: f64 = 6.0;

// raised-cosine attack, 6 ms at the least so the hit opens without a click -> hold -> exponential decay
// (dec = time to -60 dB) -> gate at `length` with a raised-cosine release
fn amp_env(p: &Params, n: usize, sr: f64) -> Buf {
    let h = (p[E8_S_ATT] * sr / 1000.0) + p[E8_S_HOLD] * sr / 1000.0;
    let d = (p[E8_S_DEC] * sr / 1000.0).max(1.0);
    let (g, rl) = (p[E8_S_GATE] * sr / 1000.0, (p[E8_S_REL] * sr / 1000.0).max(1.0));
    let s = p[E8_S_ATT].max(MIN_ATTACK_MS) * sr / 1000.0;
    (0..n)
        .map(|i| {
            let fi = i as f64;
            let mut v = if fi < h { 1.0 } else { (-6.9 * (fi - h) / d).exp() };
            if fi < s { v *= 0.5 - 0.5 * (PI * fi / s).cos(); }
            if fi > g { let r = (fi - g) / rl; v *= if r >= 1.0 { 0.0 } else { 0.5 + 0.5 * (PI * r).cos() }; }
            v as f32
        })
        .collect()
}

fn noise_voice(p: &Params, n: usize, sr: f64, r: &mut Rng) -> Buf {
    let mut x = vec![0f32; n];
    let d = (p[E8_N_DEC] * sr / 1000.0).max(1.0);
    let end = (n as f64).min(d * 8.0);
    let mut i = 0;
    while (i as f64) < end { x[i] = ((r.next() * 2.0 - 1.0) * (-(i as f64) / d).exp()) as f32; i += 1; }
    biquad(&mut x, Bq::Hp, p[E8_N_HP], 0.707, 0.0, sr);
    biquad(&mut x, Bq::Hp, p[E8_N_HP], 0.707, 0.0, sr);
    x
}

// drive falls over the hit (gritty attack, cleaner tail): input gain follows exp(-t/250 ms) by `drive falls`
fn saturate(x: &mut [f32], p: &Params, sr: f64) {
    let (t, d, f) = (js_round(p[E8_P_TYPE]) as i64, p[E8_P_DRIVE], p[E8_P_DRIVE_FALL]);
    if f > 0.001 { for (i, v) in x.iter_mut().enumerate() { *v = (*v as f64 * db_to_lin(-d * f * (1.0 - (-(i as f64) / (0.25 * sr)).exp()))) as f32; } }
    if t == 3 { // tube: asymmetric, adds even harmonics
        let (g, b) = (db_to_lin(d), 0.3f64);
        let o = b.tanh();
        for v in x.iter_mut() { *v = ((g * *v as f64 + b).tanh() - o) as f32; }
        return;
    }
    shape(x, d, if t == 1 { 1.0 } else { 0.0 }, if t == 2 { 0.6 } else { 0.0 });
}

/// Renders the 808. Lanes whose bit is set in `silent` stay out of the mix; `fixed` holds the full mix's gains.
pub fn render(p: &Params, silent: u32, fixed: Option<Gains>) -> (Buf, Buf, Gains) {
    let sr = crate::SR;
    let n = ((p[E8_S_GATE] + p[E8_S_REL] + 30.0) * sr / 1000.0).floor() as usize;
    let env = amp_env(p, n, sr);
    let sub = sub_voice(p, n, sr);
    let nz = noise_voice(p, n, sr, &mut Rng::new(to_i32(p[SEED]) as f64 * 29.0 + 5.0));
    let gs = if silent & (1 << SUB) != 0 { 0.0 } else { db_to_lin(p[E8_S_LVL]) };
    let gn = if silent & (1 << NOISE) != 0 || p[E8_N_LVL] <= -59.0 { 0.0 } else { db_to_lin(p[E8_N_LVL]) };
    let dry: Buf = (0..n).map(|i| ((gs * sub[i] as f64 + gn * 0.5 * nz[i] as f64) * env[i] as f64) as f32).collect();
    // saturation on a peak-normalized copy, so drive means the same thing at any level
    let pk = dry.iter().fold(0f64, |a, &v| a.max((v as f64).abs()));
    let pre = fixed.map_or(if pk > 0.0 { 1.0 / pk } else { 1.0 }, |f| f.pre);
    let x: Buf = dry.iter().map(|&v| (v as f64 * pre) as f32).collect();
    let mut wet = x.clone();
    saturate(&mut wet, p, sr);
    biquad(&mut wet, Bq::Hp, 12.0, 0.707, 0.0, sr); // asymmetric (tube) saturation leaves DC; remove it so the cutoff doesn't thump
    if p[E8_P_TONE] < 19900.0 { lr4(&mut wet, Bq::Lp, p[E8_P_TONE], sr); }
    // clean sub: below the crossover, blend back the undistorted sine at the same level
    if p[E8_P_CLEAN] > 0.001 {
        let (mut low_w, mut low_d) = (wet.clone(), x.clone());
        lr4(&mut low_w, Bq::Lp, p[E8_P_XOVER], sr);
        lr4(&mut low_d, Bq::Lp, p[E8_P_XOVER], sr);
        lr4(&mut wet, Bq::Hp, p[E8_P_XOVER], sr);
        let rd = rms(&low_d);
        let m = rms(&low_w) / if rd == 0.0 || rd.is_nan() { 1.0 } else { rd };
        let c = p[E8_P_CLEAN];
        for i in 0..n { wet[i] = (wet[i] as f64 + (1.0 - c) * low_w[i] as f64 + c * m * low_d[i] as f64) as f32; }
    }
    let mut other = wet.clone();
    ott_core(&mut wet, &mut other, p[E8_P_OTT], 0.6, 1.0, sr);
    if p[E8_P_LOW].abs() > 0.05 { biquad(&mut wet, Bq::Ls, 80.0, 0.7, p[E8_P_LOW], sr); }
    if p[E8_P_MID].abs() > 0.05 { biquad(&mut wet, Bq::Peak, p[E8_P_MID_F], 0.9, p[E8_P_MID], sr); }
    // final soft clip, then -0.3 dBFS
    shape(&mut wet, p[E8_P_CLIP], 0.2, 0.0);
    let pk2 = wet.iter().fold(0f64, |a, &v| a.max((v as f64).abs()));
    let g = fixed.map_or(if pk2 > 0.0 { 0.966 / pk2 } else { 1.0 }, |f| f.g);
    let fade = (0.004 * sr).floor() as usize;
    for (i, v) in wet.iter_mut().enumerate() { *v = (*v as f64 * (g * if i + fade > n { (n - i) as f64 / fade as f64 } else { 1.0 })) as f32; }
    let r = wet.clone();
    (wet, r, Gains { pre, g })
}
