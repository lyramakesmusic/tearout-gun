// Snare and 808 rolls and presets: every roll stays inside its engine, keeps the note and any locks, and renders
// finite audio; every factory preset sounds; a retuned snare keeps its pitches.
use tearout_dsp::id::*;
use tearout_dsp::{Engine, Params, N, SPEC};
use tearout_plug::presets::{engine_of, in_engine, list};
use tearout_plug::roll::{hold_stems, keep, roll, Mode};

fn audio_ok(e: &mut Engine, p: &Params) -> (bool, f32) {
    let o = e.render(p);
    let pk = o.l.iter().chain(&o.r).fold(0f32, |a, v| a.max(v.abs()));
    (o.l.iter().chain(&o.r).all(|v| v.is_finite()) && !o.l.is_empty(), pk)
}

fn main() {
    let mut e = Engine::new();
    let all = list();
    for eng in [1usize, 2] {
        let ps: Vec<_> = all.iter().filter(|x| x.engine == eng).collect();
        let (mut quiet, mut bad, mut names) = (0, 0, std::collections::HashSet::new());
        for x in &ps {
            let (ok, pk) = audio_ok(&mut e, &x.p);
            if !ok { bad += 1; }
            if pk < 0.5 { quiet += 1; }
            names.insert(x.name.clone());
        }
        println!("engine {eng}: {} presets, {} distinct names, {bad} bad, {quiet} under half scale", ps.len(), names.len());
        assert!(bad == 0 && names.len() == ps.len());
        let base = ps[0].p.clone();
        for mode in [Mode::Randomize, Mode::Mutate] {
            let t = std::time::Instant::now();
            let (mut outside, mut note, mut bad, mut moved, mut flips, n) = (0, 0, 0, 0, 0, 24);
            for s in 0..n {
                let q = roll(mode, &base, 1000.0 + s as f64, 2, 2, &[]);
                assert_eq!(engine_of(&q), eng);
                for i in 0..N {
                    if !in_engine(i, eng) && i != ENGINE && i != SILENT && (q.0[i] - base.0[i]).abs() > 1e-9 { outside += 1; eprintln!("moved outside: {}", SPEC[i].id); }
                }
                if q.0[NOTE] != base.0[NOTE] { note += 1; }
                if !audio_ok(&mut e, &q).0 { bad += 1; }
                if (0..N).any(|i| SPEC[i].eng as usize == eng && (q.0[i] - base.0[i]).abs() > 1e-9) { moved += 1; }
                let mut h = q.clone();
                hold_stems(&base, &mut h);
                let lv: Vec<usize> = tearout_plug::worker::engine_lanes(eng).iter().map(|l| l.1).collect();
                if lv.iter().any(|&l| (h.0[l] > -59.0) != (base.0[l] > -59.0)) { flips += 1; }
            }
            println!("  {} x{n}: {:.0} ms each, moved {moved}, outside the engine {outside}, note changed {note}, bad audio {bad}, stems flipped after hold {flips}", if mode == Mode::Randomize { "randomize" } else { "mutate" }, t.elapsed().as_secs_f64() * 1000.0 / n as f64);
            assert!(outside == 0 && note == 0 && bad == 0 && moved == n && flips == 0);
        }
        // a locked group holds
        let g = if eng == 1 { "sn_noise" } else { "e8_sub" };
        for s in 0..8 {
            let q = keep(&base, roll(Mode::Randomize, &base, 77.0 + s as f64, 2, 2, &[g]), &[g]);
            for i in 0..N { if SPEC[i].group == g { assert!((q.0[i] - base.0[i]).abs() < 1e-9, "locked {} moved", SPEC[i].id); } }
        }
        println!("  lock on {g}: holds");
    }
    // the fade-in of an 808: no first-sample jump
    let p = all.iter().find(|x| x.engine == 2).unwrap().p.clone();
    let o = e.render(&p);
    let step = (1..288).map(|i| (o.l[i] - o.l[i - 1]).abs()).fold(0f32, f32::max);
    println!("808 largest step in the first 6 ms: {step:.4}");
    // a snare moved to another note keeps tone, metal and ring pitches
    use tearout_dsp::snare::shell_midi;
    let mut wrong = 0;
    for x in all.iter().filter(|x| x.engine == 1) {
        for c in [24.0, 27.0, 31.0, 36.0, 47.0] {
            let a = &x.p;
            let mut b = a.clone();
            tearout_plug::presets::retune(&mut b, c);
            let tone = |p: &Params| shell_midi(p.0[NOTE], p.0[SN_T_OCT].round()) + p.0[SN_T_TUNE];
            if (tone(a) - tone(&b)).abs() > 1e-6 && b.0[SN_T_TUNE].abs() < 12.0 { wrong += 1; eprintln!("{}: tone {} -> {}", x.name, tone(a), tone(&b)); }
        }
    }
    println!("snare retune: {wrong} pitch changes");
}
