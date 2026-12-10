import { RaymarchEngine } from './raymarch.js';
import { SlabEngine } from './slab.js';
import { SplatEngine } from './splat.js';

export { MAXB } from './glsl.js';

const ENGINES = {
  raymarch: RaymarchEngine,
  slab: SlabEngine,
  splat: SplatEngine,
};

export function createEngine(gl, name) {
  const Engine = ENGINES[name] || RaymarchEngine;
  return new Engine(gl);
}
