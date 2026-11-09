// JS vs Rust parity for the snare and 808 engines: fitted recipes, every flavor, wild random knobs, and stems.
// node fit/parity_engines.js → out/parity_eng/{jobs.jsonl, js/<i>.f32}; then run tg-cli on jobs.jsonl and `node fit/parity_engines.js cmp`.
import { readFileSync, writeFileSync, mkdirSync } from 'fs';
import { SPEC, defaults, fromNorm, render, setSample, rng } from '../dsp/engine.js';
import { rollSnareFlavor, SNARE_FLAVORS } from '../dsp/snare_roll.js';
import { roll808, E808_FLAVORS } from '../dsp/flavors.js';
const D = 'out/parity_eng';
const f32 = (p) => { const b = readFileSync(p); return new Float32Array(b.buffer, b.byteOffset, b.length / 4); };
if (process.argv[2] === 'cmp') {
  const jobs = readFileSync(`${D}/jobs.jsonl`, 'utf8').trim().split('\n').map(JSON.parse), rows = [];
  jobs.forEach((j, i) => {
    const a = f32(`${D}/js/${i}.f32`), b = f32(`${D}/rs/${i}.f32`);
    if (a.length !== b.length) { rows.push({ i, name: j.name, len: `${a.length} vs ${b.length}`, errDb: 99 }); return; }
    let mx = 0, se = 0, ss = 0, exact = 0;
    for (let k = 0; k < a.length; k++) { const d = Math.abs(a[k] - b[k]); mx = Math.max(mx, d); se += d * d; ss += a[k] * a[k]; if (d === 0) exact++; }
    rows.push({ i, name: j.name, max: mx, errDb: se ? 10 * Math.log10(se / (ss || 1e-30)) : -Infinity, exact: exact / a.length, silent: ss === 0 });
  });
  const bad = rows.filter((r) => r.len || r.errDb > -100);
  rows.sort((x, y) => y.errDb - x.errDb);
  console.log('worst 15:'); for (const r of rows.slice(0, 15)) console.log(r.i, r.name.padEnd(30), r.len || `max ${r.max.toExponential(2)}  err ${r.errDb.toFixed(1)} dB  bit-exact ${(100 * r.exact).toFixed(1)}%${r.silent ? ' (silent)' : ''}`);
  console.log(`\n${rows.length} jobs, ${rows.filter((r) => r.exact === 1).length} bit-identical, ${bad.length} above -100 dB error, ${rows.filter((r) => r.silent).length} silent`);
  process.exit(0);
}
mkdirSync(`${D}/js`, { recursive: true });
const SOLO = { 1: [['hit', 0], ['click', 1], ['tone', 2], ['noise', 3], ['metal', 4], ['clap', 5], ['room', 9]], 2: [['sub', 0], ['noise', 1]] };
const jobs = [], r = rng(90210);
const fits = JSON.parse(readFileSync('web/family_fits.json', 'utf8')).snare_eng;
const L = JSON.parse(readFileSync('web/snare_lib.json', 'utf8'));
fits.slice(0, 40).forEach((P, k) => jobs.push({ name: `snare fit ${k}`, params: { ...P, engine: 1 } }));
for (let k = 0; k < 40; k++) { const row = L.rows[Math.floor(r() * L.rows.length)]; jobs.push({ name: `snare lib ${k}`, params: { ...Object.fromEntries(L.keys.map((id, i) => [id, row[i]])), engine: 1 } }); }
const base = defaults();
for (const f of [...Object.keys(SNARE_FLAVORS), 'flute']) for (let k = 0; k < 3; k++) jobs.push({ name: `snare ${f} ${k}`, params: rollSnareFlavor(base, r, new Set(), f) });
for (const f of Object.keys(E808_FLAVORS)) for (let k = 0; k < 5; k++) jobs.push({ name: `808 ${f} ${k}`, params: roll808(base, r, new Set(), f) });
const wild = (eng, g) => { const P = { engine: eng, note: 21 + Math.floor(r() * 27), seed: 1 + Math.floor(r() * 9999), len: eng === 1 ? 200 + r() * 800 : 500 }; for (const s of SPEC) if (s.eng === g) P[s.id] = fromNorm(s, r()); return P; };
for (let k = 0; k < 60; k++) { const P = wild(1, 'snare'); for (const id of ['sn_h_lvl', 'sn_c_lvl', 'sn_n_lvl', 'sn_m_lvl', 'sn_k_lvl', 'sn_r_lvl']) if (r() < 0.25) P[id] = -60; jobs.push({ name: `snare random ${k}`, params: P }); }
for (let k = 0; k < 30; k++) { const P = wild(2, '808'); P.e8_s_gate = Math.min(P.e8_s_gate, 800); jobs.push({ name: `808 random ${k}`, params: P }); }
const n0 = jobs.length;
for (let k = 0; k < 12; k++) for (const [solo, bit] of SOLO[1]) jobs.push({ name: `snare stem ${solo} of ${k}`, solo, of: k, params: { ...jobs[k].params, silent: 65535 & ~(1 << bit) } });
for (let k = 0; k < 6; k++) for (const [solo, bit] of SOLO[2]) jobs.push({ name: `808 stem ${solo}`, solo, of: n0 - 1 - k, params: { ...jobs[n0 - 1 - k].params, silent: 65535 & ~(1 << bit) } });
// feedback FM is chaotic at high feedback, so sin() differing in the last bit between V8 and libm grows: the same patches without it
for (let k = 0; k < 30; k++) jobs.push({ name: `808 random ${k} no feedback`, params: { ...jobs[n0 - 30 + k].params, e8_f_fb: 0 } });
// dropped samples on a snare: a synthetic stereo 44.1k hit, keyed and fixed
const sn = 22050, sL = new Float32Array(sn), sR = new Float32Array(sn), sr0 = rng(7);
for (let i = 0; i < sn; i++) { const e = Math.exp(-i / 4000); sL[i] = e * (Math.sin(i * 0.05) + 0.3 * (sr0() * 2 - 1)); sR[i] = e * (Math.sin(i * 0.051) + 0.3 * (sr0() * 2 - 1)); }
writeFileSync(`${D}/smpL.f32`, Buffer.from(sL.buffer)); writeFileSync(`${D}/smpR.f32`, Buffer.from(sR.buffer));
const smp = { l: `${D}/smpL.f32`, r: `${D}/smpR.f32`, rate: 44100 };
for (let k = 0; k < 8; k++) { const s = 1 + (k % 3); jobs.push({ name: `snare sample s${s} ${k}`, samples: { [s]: smp }, params: { ...jobs[k].params, [`s${s}_lvl`]: -6, [`s${s}_pitch`]: k - 4, [`s${s}_key`]: k % 2, [`s${s}_start`]: 10 * k, [`s${s}_len`]: 300, [`s${s}_rel`]: 20, [`s${s}_hp`]: k % 2 ? 150 : 20, [`s${s}_lp`]: k % 3 ? 20000 : 5000 } }); }
writeFileSync(`${D}/jobs.jsonl`, jobs.map((j) => JSON.stringify(j)).join('\n') + '\n');
jobs.forEach((j, i) => {
  for (const k of [1, 2, 3]) setSample(k, null);
  if (j.samples) for (const [k, s] of Object.entries(j.samples)) setSample(+k, f32(s.l), f32(s.r), s.rate);
  const o = j.solo ? render(jobs[j.of].params, { fixed: render(jobs[j.of].params).gains, solo: j.solo }) : render(j.params);
  const out = new Float32Array(o.L.length * 2); out.set(o.L); out.set(o.R, o.L.length);
  writeFileSync(`${D}/js/${i}.f32`, Buffer.from(out.buffer));
});
console.log(jobs.length, 'jobs rendered in JS');
