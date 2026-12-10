// Minimal WebGL2 helpers.

export function createContext(canvas) {
  // Everything we do not need is switched off: no MSAA, no depth or stencil
  // buffers, no alpha compositing with the page, and the integrated GPU is
  // preferred on dual-GPU laptops.
  return canvas.getContext('webgl2', {
    alpha: false,
    antialias: false,
    depth: false,
    stencil: false,
    powerPreference: 'low-power',
    preserveDrawingBuffer: false,
  });
}

function numbered(src) {
  return src
    .split('\n')
    .map((l, i) => String(i + 1).padStart(4) + '  ' + l)
    .join('\n');
}

export function makeProgram(gl, vsSrc, fsSrc) {
  const compile = (type, src) => {
    const s = gl.createShader(type);
    gl.shaderSource(s, src);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) {
      const log = gl.getShaderInfoLog(s);
      gl.deleteShader(s);
      console.error(numbered(src));
      throw new Error('Shader compile failed: ' + log);
    }
    return s;
  };
  const prog = gl.createProgram();
  const vs = compile(gl.VERTEX_SHADER, vsSrc);
  const fs = compile(gl.FRAGMENT_SHADER, fsSrc);
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    throw new Error('Program link failed: ' + gl.getProgramInfoLog(prog));
  }
  const cache = new Map();
  const u = (name) => {
    let loc = cache.get(name);
    if (loc === undefined) {
      loc = gl.getUniformLocation(prog, name);
      cache.set(name, loc);
    }
    return loc;
  };
  return { prog, u };
}

// GPU time per frame through timer queries, where the browser exposes them.
// `ms` stays null when it does not.
export class GpuTimer {
  constructor(gl) {
    this.gl = gl;
    this.ext = gl.getExtension('EXT_disjoint_timer_query_webgl2');
    this.pending = [];
    this.active = null;
    this.ms = null;
  }

  begin() {
    if (!this.ext || this.active || this.pending.length > 3) return;
    this.active = this.gl.createQuery();
    this.gl.beginQuery(this.ext.TIME_ELAPSED_EXT, this.active);
  }

  end() {
    if (!this.active) return;
    this.gl.endQuery(this.ext.TIME_ELAPSED_EXT);
    this.pending.push(this.active);
    this.active = null;
  }

  poll() {
    const gl = this.gl;
    while (this.pending.length) {
      const q = this.pending[0];
      if (!gl.getQueryParameter(q, gl.QUERY_RESULT_AVAILABLE)) break;
      if (!gl.getParameter(this.ext.GPU_DISJOINT_EXT)) {
        const ms = gl.getQueryParameter(q, gl.QUERY_RESULT) / 1e6;
        this.ms = this.ms == null ? ms : this.ms + (ms - this.ms) * 0.15;
      }
      gl.deleteQuery(q);
      this.pending.shift();
    }
  }
}
