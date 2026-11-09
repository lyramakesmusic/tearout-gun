// Writes the plugin's snare and 808 data from the web app's recipes: rust/tearout-plug/assets/recipes.json (the
// randomize flavors) and engine_presets.json (factory presets: fitted snares, the best roll of each flavor, 808s).
import { readFileSync, writeFileSync } from 'fs';
import { SPEC, defaults, render, rng } from '../dsp/engine.js';
import { SNARE_FLAVORS, FLUTE, COMMON, EXTRAS, rollSnareFlavor } from '../dsp/snare_roll.js';
import { E808_FLAVORS, roll808 } from '../dsp/flavors.js';
import { features, gunScore } from '../dsp/gunness.js';

const clean = (F) => ({ base: F.base || {}, vary: F.vary });
writeFileSync('rust/tearout-plug/assets/recipes.json', JSON.stringify({
  snare: { flavors: Object.fromEntries(Object.entries(SNARE_FLAVORS).map(([k, F]) => [k, clean(F)])), flute: clean(FLUTE), common: COMMON, extras: EXTRAS },
  e808: { flavors: Object.fromEntries(Object.entries(E808_FLAVORS).map(([k, F]) => [k, clean(F)])) },
}));

const ref = JSON.parse(readFileSync('web/family_refs.json', 'utf8')).snare;
const score = (P) => { const o = render(P); return gunScore(features(Float32Array.from(o.L, (v, j) => 0.5 * (v + o.R[j]))), ref); };
const keep = (P, eng) => Object.fromEntries(SPEC.filter((s) => s.eng === eng || s.g === 'global').filter((s) => P[s.id] !== undefined).map((s) => [s.id, P[s.id]]));
const r = rng(20261108), base = defaults(), out = [];

// fitted snares, closest to the reference first, under names of their own
const WORDS = ['crack', 'slap', 'whack', 'smack', 'thwack', 'lash', 'rimshot', 'knuckle', 'backhand', 'gavel', 'ricochet', 'clatter', 'flog', 'skid', 'tamp', 'jolt'];
const fits = JSON.parse(readFileSync('web/family_fits.json', 'utf8')).snare_eng.map((P) => ({ ...base, ...P, engine: 1 })).map((P) => ({ P, s: score(P) })).sort((a, b) => a.s - b.s);
WORDS.forEach((name, k) => out.push({ name, params: { ...keep(fits[k].P, 'snare'), engine: 1 } }));
// each flavor's two best rolls of twelve
for (const f of [...Object.keys(SNARE_FLAVORS), 'flute']) {
  const c = Array.from({ length: 12 }, () => rollSnareFlavor(base, r, new Set(), f)).map((P) => ({ P, s: score(P) })).sort((a, b) => a.s - b.s);
  c.slice(0, 2).forEach((x, k) => out.push({ name: `${f} ${k + 1}`, params: { ...keep(x.P, 'snare'), engine: 1 } }));
}
for (const f of Object.keys(E808_FLAVORS)) for (let k = 0; k < 3; k++) out.push({ name: `${f} ${k + 1}`, params: { ...keep(roll808(base, r, new Set(), f), '808'), engine: 2 } });
writeFileSync('rust/tearout-plug/assets/engine_presets.json', JSON.stringify(out));
console.log(out.length, 'presets;', 'fit scores', fits[0].s.toFixed(2), 'to', fits[15].s.toFixed(2), 'of', fits.length);
