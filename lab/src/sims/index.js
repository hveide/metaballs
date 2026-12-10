import { LavaSim } from './lava.js';
import { DriftSim } from './drift.js';
import { FlowSim } from './flow.js';
import { ClusterSim } from './cluster.js';
import { FluidSim } from './fluid.js';

export { MAX_BALLS } from './util.js';
export { MAX_PARTICLES } from './fluid.js';

const SIMS = {
  lava: LavaSim,
  drift: DriftSim,
  flow: FlowSim,
  cluster: ClusterSim,
  fluid: FluidSim,
};

export function createSim(type) {
  const Sim = SIMS[type] || LavaSim;
  return new Sim();
}
