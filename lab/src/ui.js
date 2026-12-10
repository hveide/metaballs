// The control panel. Plain DOM, rebuilt only when the selection changes, and
// deliberately free of blur and animation so it adds nothing to the frame cost.

import { CATEGORIES, LOOKS } from './presets.js';

const TABS = [{ id: 'look', label: 'Looks' }, ...CATEGORIES.filter((c) => !c.appOnly).map((c) => ({ id: c.id, label: c.label }))];
const ASPECTS = [
  ['fill', 'Fill'],
  ['phone', 'Phone'],
  ['laptop', 'Laptop'],
];

const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text != null) e.textContent = text;
  return e;
};

const fmt = (v, step) => {
  if (typeof v !== 'number') return String(v);
  if (step >= 1) return String(Math.round(v));
  return v.toFixed(step >= 0.05 ? 2 : 3).replace(/\.?0+$/, '') || '0';
};

export function createUI(app) {
  const panel = document.getElementById('panel');
  const hud = document.getElementById('hud');
  const showBtn = document.getElementById('show-panel');
  const state = app.state;

  panel.textContent = '';
  const head = el('header', 'head');
  head.append(el('h1', null, 'Metaballs Lab'));
  const aspect = el('div', 'seg');
  for (const [id, label] of ASPECTS) {
    const b = el('button', null, label);
    b.type = 'button';
    b.dataset.id = id;
    b.onclick = () => app.setAspect(id);
    aspect.append(b);
  }
  head.append(aspect);

  const tabs = el('nav', 'tabs');
  for (const t of TABS) {
    const b = el('button', null, t.label);
    b.type = 'button';
    b.dataset.id = t.id;
    b.onclick = () => app.selectTab(t.id);
    tabs.append(b);
  }

  const body = el('div', 'body');
  const presetBox = el('div', 'presets');
  const note = el('p', 'note');
  const controlBox = el('div', 'controls');
  body.append(presetBox, note, controlBox);

  const foot = el('footer', 'foot');
  const action = (label, title, fn) => {
    const b = el('button', null, label);
    b.type = 'button';
    b.title = title;
    b.onclick = fn;
    foot.append(b);
    return b;
  };
  const pauseBtn = action('Pause', 'Space', () => app.togglePause());
  action('Shuffle', 'R: random preset in every category', () => app.shuffle());
  action('Reseed', 'New random layout', () => app.reseed());
  const copyBtn = action('Copy config', 'Copy the current settings as JSON', async () => {
    const ok = await app.copyConfig();
    copyBtn.textContent = ok ? 'Copied' : 'Copy failed';
    setTimeout(() => (copyBtn.textContent = 'Copy config'), 1200);
  });
  action('Hide', 'H', () => app.togglePanel());

  panel.append(head, tabs, body, foot);
  showBtn.onclick = () => app.togglePanel();

  function presetButton(name, noteText, active, onClick, swatches, disabled) {
    const b = el('button', 'preset' + (active ? ' on' : ''));
    b.type = 'button';
    if (swatches) {
      const sw = el('span', 'sw');
      for (const c of swatches) {
        const d = el('i');
        d.style.background = c;
        sw.append(d);
      }
      b.append(sw);
    }
    b.append(el('span', 'name', name));
    if (noteText) b.append(el('span', 'sub', noteText));
    if (disabled) {
      b.disabled = true;
      b.title = disabled;
    } else {
      b.onclick = onClick;
    }
    return b;
  }

  function renderPresets() {
    presetBox.textContent = '';
    note.textContent = '';
    const tab = state.tab;
    if (tab === 'look') {
      for (const l of LOOKS) {
        const colors = CATEGORIES.find((c) => c.id === 'colors').presets.find((p) => p.id === l.pick.colors).p;
        presetBox.append(
          presetButton(l.name, null, state.sel.look === l.id, () => app.applyLook(l.id), [colors.colB, colors.colA, colors.bgBot]),
        );
      }
      note.textContent = 'A look picks one preset in every category except Power. Change any category afterwards to make your own mix.';
      return;
    }
    const cat = CATEGORIES.find((c) => c.id === tab);
    const fluid = state.params.sim === 'fluid';
    for (const p of cat.presets) {
      const swatches = tab === 'colors' ? [p.p.colB, p.p.colA, p.p.bgBot] : null;
      const blocked = tab === 'engine' && fluid && p.p.engine !== 'splat' ? 'Particle fluid needs the splat renderer' : null;
      presetBox.append(presetButton(p.name, p.note, state.sel[tab] === p.id, () => app.applyPreset(tab, p.id), swatches, blocked));
    }
    if (tab === 'engine' && fluid) note.textContent = 'Particle fluid has hundreds of particles, which only the splat renderer can draw.';
    if (tab === 'power') note.textContent = 'Frame rate and render scale are the two big levers. Rendering also stops whenever the page is hidden.';
  }

  function renderControls() {
    controlBox.textContent = '';
    const cat = CATEGORIES.find((c) => c.id === state.tab);
    if (!cat) return;
    const p = state.params;
    for (const c of cat.controls) {
      if (c.when && !c.when(p)) continue;
      const row = el('label', 'row ' + c.type);
      row.append(el('span', 'lbl', c.label));
      if (c.type === 'range') {
        const val = el('span', 'val', fmt(p[c.key], c.step));
        const input = el('input');
        input.type = 'range';
        input.min = c.min;
        input.max = c.max;
        input.step = c.step;
        input.value = p[c.key];
        input.oninput = () => {
          const v = Number(input.value);
          val.textContent = fmt(v, c.step);
          app.setParam(c.key, v);
        };
        row.append(val, input);
      } else if (c.type === 'select') {
        const input = el('select');
        for (const o of c.options) {
          const opt = el('option', null, String(o));
          opt.value = String(o);
          input.append(opt);
        }
        input.value = String(p[c.key]);
        input.onchange = () => {
          const raw = input.value;
          app.setParam(c.key, typeof c.options[0] === 'number' ? Number(raw) : raw);
        };
        row.append(input);
      } else if (c.type === 'toggle') {
        const input = el('input');
        input.type = 'checkbox';
        input.checked = !!p[c.key];
        input.onchange = () => app.setParam(c.key, input.checked);
        row.append(input);
      } else if (c.type === 'color') {
        const input = el('input');
        input.type = 'color';
        input.value = p[c.key];
        input.oninput = () => app.setParam(c.key, input.value);
        row.append(input);
      }
      controlBox.append(row);
    }
  }

  // Cheap refresh for highlights only; safe to call while a slider is held.
  function marks() {
    for (const b of tabs.children) {
      const id = b.dataset.id;
      b.classList.toggle('on', id === state.tab);
      b.classList.toggle('custom', id !== 'look' && state.sel[id] == null);
    }
    for (const b of aspect.children) b.classList.toggle('on', b.dataset.id === state.aspect);
    pauseBtn.textContent = state.paused ? 'Resume' : 'Pause';
    document.body.classList.toggle('no-panel', !state.panel);
  }

  function render() {
    renderPresets();
    renderControls();
    marks();
  }

  // Clear the highlighted preset in the open tab without rebuilding the sliders.
  function clearActivePreset() {
    for (const b of presetBox.children) b.classList.remove('on');
    marks();
  }

  window.addEventListener('keydown', (e) => {
    const t = e.target;
    if (t && (t.tagName === 'SELECT' || (t.tagName === 'INPUT' && t.type !== 'range' && t.type !== 'checkbox'))) return;
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const k = e.key;
    if (k === 'h' || k === 'H') app.togglePanel();
    else if (k === ' ') app.togglePause();
    else if (k === 'r' || k === 'R') app.shuffle();
    else if (k === 'ArrowRight' || k === 'ArrowLeft') {
      if (t && t.tagName === 'INPUT' && t.type === 'range') return; // let sliders use the arrows
      app.cyclePreset(k === 'ArrowRight' ? 1 : -1);
    } else if (k === 'ArrowDown' || k === 'ArrowUp') {
      const i = TABS.findIndex((x) => x.id === state.tab);
      app.selectTab(TABS[(i + (k === 'ArrowDown' ? 1 : -1) + TABS.length) % TABS.length].id);
    } else if (k >= '1' && k <= String(TABS.length)) app.selectTab(TABS[Number(k) - 1].id);
    else return;
    e.preventDefault();
  });

  render();
  return {
    render,
    marks,
    clearActivePreset,
    setHud(text) {
      hud.textContent = text;
    },
  };
}
