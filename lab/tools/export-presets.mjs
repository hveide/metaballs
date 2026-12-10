// Writes every default, preset, control and look from the lab as JSON, for the
// native engine to embed. The lab stays the single place they are defined.
//
//   node lab/tools/export-presets.mjs

import { writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { DEFAULTS, CATEGORIES, LOOKS, RESET_KEYS } from '../src/presets.js';

const out = {
  defaults: DEFAULTS,
  resetKeys: RESET_KEYS,
  categories: CATEGORIES.map((c) => ({
    id: c.id,
    label: c.label,
    appOnly: !!c.appOnly,
    presets: c.presets.map((p) => ({ id: p.id, name: p.name, note: p.note || '', p: p.p })),
    controls: c.controls.map((ctl) => {
      const { when, ...rest } = ctl;
      return when ? { ...rest, when: when.spec } : rest;
    }),
  })),
  looks: LOOKS,
};

const path = fileURLToPath(new URL('../../engine/core/assets/presets.json', import.meta.url));
writeFileSync(path, JSON.stringify(out, null, 1) + '\n');
console.log(`wrote ${path}: ${out.categories.length} categories, ${out.categories.reduce((n, c) => n + c.presets.length, 0)} presets, ${out.looks.length} looks`);
