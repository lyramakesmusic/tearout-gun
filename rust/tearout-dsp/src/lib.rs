//! Tearout engines: deterministic offline renderers of one-shot gun, snare and 808 hits.
//! `Engine::render(&Params)` returns stereo f32 at 48 kHz.

pub mod dsp;
pub mod spec;
mod layers;
mod chain;
mod engine;
pub mod snare;
pub mod e808;

pub use engine::{Engine, Out};
pub use spec::{id, Scale, Spec, N, SHARED, SPEC};

pub const SR: f64 = 48000.0;

/// One value per entry of `SPEC`, indexed by the constants in `id`.
#[derive(Clone, Debug)]
pub struct Params(pub [f64; N]);

impl Default for Params {
    fn default() -> Self {
        let mut v = [0f64; N];
        for (i, s) in SPEC.iter().enumerate() { v[i] = s.def; }
        Params(v)
    }
}
impl std::ops::Index<usize> for Params {
    type Output = f64;
    fn index(&self, i: usize) -> &f64 { &self.0[i] }
}
impl std::ops::IndexMut<usize> for Params {
    fn index_mut(&mut self, i: usize) -> &mut f64 { &mut self.0[i] }
}
impl Params {
    pub fn index_of(name: &str) -> Option<usize> { SPEC.iter().position(|s| s.id == name) }
    /// Sets a param by its id; unknown ids are ignored and reported as false.
    pub fn set(&mut self, name: &str, v: f64) -> bool {
        match Self::index_of(name) { Some(i) => { self.0[i] = v; true } None => false }
    }
    pub fn get(&self, name: &str) -> Option<f64> { Self::index_of(name).map(|i| self.0[i]) }
}

/// [0,1] <-> value, per the param's scale
pub fn to_norm(s: &Spec, v: f64) -> f64 {
    match s.scale {
        Scale::Log => (v / s.min).ln() / (s.max / s.min).ln(),
        _ => (v - s.min) / (s.max - s.min),
    }
}
pub fn from_norm(s: &Spec, u: f64) -> f64 {
    let u = u.max(0.0).min(1.0);
    match s.scale {
        Scale::Log => s.min * (s.max / s.min).powf(u),
        Scale::Int => dsp::js_round(s.min + u * (s.max - s.min)),
        Scale::Lin => s.min + u * (s.max - s.min),
    }
}

/// Per-stage wall-clock totals (feature `timing`).
pub mod timing {
    use std::sync::atomic::{AtomicU64, Ordering};
    pub const STAGES: [&str; 11] = ["layers", "mix", "crunch", "reverb", "bus", "cr.eq+drive", "cr.disperse", "cr.conv", "cr.drive2+rack", "cr.pp", "cr.shift+out"];
    #[allow(clippy::declare_interior_mutable_const)]
    const Z: AtomicU64 = AtomicU64::new(0);
    static NS: [AtomicU64; 11] = [Z; 11];
    #[inline] pub fn add(stage: usize, t: std::time::Instant) { if cfg!(feature = "timing") { NS[stage].fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed); } }
    pub fn report(renders: usize) -> String {
        STAGES.iter().enumerate().map(|(i, s)| format!("{s} {:.2}", NS[i].load(Ordering::Relaxed) as f64 / 1e6 / renders as f64)).collect::<Vec<_>>().join("  ")
    }
}
