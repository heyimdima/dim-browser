// The ink from Dim, for the web: the same liquid as in the app (src/ink.metal).
// It only runs while something is wet. Dry ink is a still picture.
export const DYES = [['Milk', '#f2ece2'], ['Coral', '#f2777a'], ['Orange', '#f99157'], ['Yellow', '#ffcc66'], ['Leaf', '#99cc99'], ['Teal', '#4fc3b8'], ['Sky', '#74a7ff'], ['Violet', '#8d7bea'], ['Pink', '#d982b5'], ['Midnight', '#14162e']];
const clamp = (v, a = 0, b = 1) => Math.min(b, Math.max(a, v)), mix = (a, b, t) => a + (b - a) * t, rnd = (a, b) => a + Math.random() * (b - a);

// Colors live in OKLab, so two inks mix cleanly instead of going grey.
const lin = c => c <= .04045 ? c / 12.92 : ((c + .055) / 1.055) ** 2.4;
const lab = hex => {
  const [r, g, b] = [1, 3, 5].map(i => lin(parseInt(hex.slice(i, i + 2), 16) / 255));
  const l = Math.cbrt(.4122 * r + .5363 * g + .0515 * b), m = Math.cbrt(.2119 * r + .6807 * g + .1074 * b), s = Math.cbrt(.0883 * r + .2817 * g + .63 * b);
  return [.2105 * l + .7936 * m - .0041 * s, 1.978 * l - 2.4286 * m + .4506 * s, .0259 * l + .7828 * m - .8087 * s];
};
const INK = DYES.map(d => lab(d[1])), A = 1.6, VW = 256, VH = 160, SETS = 5.5;

/// `paint(show)` is called for every new frame; `show(light, day)` draws the
/// ink into `view`. Returns null where the liquid cannot run.
export function studio(view, DW, picture, calm, paint) {
  const gl = view.getContext('webgl2', { alpha: false, antialias: false, preserveDrawingBuffer: true, powerPreference: 'high-performance' });
  if (!gl || !(gl.getExtension('EXT_color_buffer_float') || gl.getExtension('EXT_color_buffer_half_float'))) return null;
  const DH = DW / A; view.width = DW; view.height = DH;
  const VERT = `#version 300 es
in vec2 p; out vec2 uv; void main(){ uv = p * .5 + .5; gl_Position = vec4(p, 0., 1.); }`;
  const HEAD = `#version 300 es
precision highp float; precision highp sampler2D; in vec2 uv; out vec4 o; const vec2 asp = vec2(${A}, 1.);
`;
  const make = body => {
    const pr = gl.createProgram();
    for (const [t, src] of [[gl.VERTEX_SHADER, VERT], [gl.FRAGMENT_SHADER, HEAD + body]]) { const s = gl.createShader(t); gl.shaderSource(s, src); gl.compileShader(s); if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(s)); gl.attachShader(pr, s); }
    gl.bindAttribLocation(pr, 0, 'p'); gl.linkProgram(pr);
    const at = {}; for (let i = 0, n = gl.getProgramParameter(pr, gl.ACTIVE_UNIFORMS); i < n; i++) { const u = gl.getActiveUniform(pr, i); at[u.name.replace('[0]', '')] = [gl.getUniformLocation(pr, u.name), u.type]; }
    return { pr, at };
  };
  const surface = (w, h) => {
    const tex = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, tex); gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA16F, w, h);
    for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
    const fbo = gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER, fbo); gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0); gl.clear(gl.COLOR_BUFFER_BIT);
    return { tex, fbo, w, h };
  };
  const pair = (w, h) => { const q = { a: surface(w, h), b: surface(w, h), swap() { [q.a, q.b] = [q.b, q.a]; } }; return q; };
  const run = (prog, to, vals) => {
    gl.useProgram(prog.pr); let unit = 0;
    for (const [k, v] of Object.entries(vals)) {
      const u = prog.at[k]; if (!u) continue; const [loc, type] = u;
      if (type === gl.SAMPLER_2D) { gl.activeTexture(gl.TEXTURE0 + unit); gl.bindTexture(gl.TEXTURE_2D, v.tex); gl.uniform1i(loc, unit++); }
      else if (type === gl.FLOAT) gl.uniform1f(loc, v); else if (type === gl.FLOAT_VEC2) gl.uniform2fv(loc, v); else if (type === gl.FLOAT_VEC3) gl.uniform3fv(loc, v); else if (type === gl.FLOAT_VEC4) gl.uniform4fv(loc, v);
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, to ? to.fbo : null); gl.viewport(0, 0, to ? to.w : DW, to ? to.h : DH); gl.drawArrays(gl.TRIANGLES, 0, 3);
  };

  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer()); gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW); gl.enableVertexAttribArray(0); gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
  const t = `const vec2 e = 1. / vec2(${VW}., ${VH}.);`;
  const P = {
    copy: make(`uniform sampler2D s; void main(){ o = texture(s, uv); }`),
    // A kept picture of ink, back to ink.
    load: make(`uniform sampler2D s; void main(){ vec4 q = texture(s, uv); o = vec4(q.x, (q.yz - .5) / 1.5, 0.); }`),
    level: make(`uniform sampler2D s; uniform float k; void main(){ o = vec4(texture(s, uv).rgb, k); }`),
    // The flow carries itself along, slows down, and drifts a little on its own.
    flow: make(`uniform sampler2D v, ink; uniform float dt, drag, drift, t;
      float hill(vec2 p){ return sin(p.x * 1.7 + t * .5 + sin(p.y * 2.3 - t * .3) * 1.4) * cos(p.y * 1.9 - t * .4 + sin(p.x * 1.3) * 1.2) + .5 * sin(p.x * 4.1 - t * .6 + p.y * 1.7) * sin(p.y * 4.7 + t * .5); }
      void main(){ vec2 w = texture(v, uv - texture(v, uv).xy * dt / asp).xy * exp(-drag * dt); vec2 p = uv * asp * 3.2; const float h = .02;
        vec2 curl = vec2(hill(p + vec2(0., h)) - hill(p - vec2(0., h)), hill(p - vec2(h, 0.)) - hill(p + vec2(h, 0.))) / (2. * h);
        o = vec4((w + curl * drift * dt) * smoothstep(0., .3, texture(ink, uv).a), 0., 1.); }`),
    push: make(`uniform sampler2D v; uniform vec2 at, f; uniform float r; void main(){ vec2 d = (uv - at) * asp; o = vec4(texture(v, uv).xy + f * exp(-dot(d, d) / (r * r)), 0., 1.); }`),
    spin: make(t + `uniform sampler2D v; void main(){ o = vec4(.5 * (texture(v, uv + vec2(e.x, 0.)).y - texture(v, uv - vec2(e.x, 0.)).y - texture(v, uv + vec2(0., e.y)).x + texture(v, uv - vec2(0., e.y)).x)); }`),
    // Feeds small eddies that the coarse grid would otherwise lose.
    eddy: make(t + `uniform sampler2D v, s; uniform float k; void main(){ vec2 g = vec2(abs(texture(s, uv + vec2(e.x, 0.)).x) - abs(texture(s, uv - vec2(e.x, 0.)).x), abs(texture(s, uv + vec2(0., e.y)).x) - abs(texture(s, uv - vec2(0., e.y)).x)); g /= length(g) + 1e-4; o = vec4(texture(v, uv).xy + vec2(g.y, -g.x) * texture(s, uv).x * k, 0., 1.); }`),
    gap: make(t + `uniform sampler2D v; void main(){ o = vec4(.5 * (texture(v, uv + vec2(e.x, 0.)).x - texture(v, uv - vec2(e.x, 0.)).x + texture(v, uv + vec2(0., e.y)).y - texture(v, uv - vec2(0., e.y)).y)); }`),
    press: make(t + `uniform sampler2D p, d; void main(){ o = vec4((texture(p, uv + vec2(e.x, 0.)).x + texture(p, uv - vec2(e.x, 0.)).x + texture(p, uv + vec2(0., e.y)).x + texture(p, uv - vec2(0., e.y)).x - texture(d, uv).x) * .25); }`),
    // Takes out what would squeeze the liquid, and ripples as fine as the grid.
    even: make(t + `uniform sampler2D v, p; uniform float dt; void main(){ vec2 X = vec2(e.x, 0.), Y = vec2(0., e.y), here = texture(v, uv).xy, near = .25 * (texture(v, uv + X) + texture(v, uv - X) + texture(v, uv + Y) + texture(v, uv - Y)).xy;
      o = vec4(mix(here, near, min(.5, dt * 9.)) - .5 * vec2(texture(p, uv + X).x - texture(p, uv - X).x, texture(p, uv + Y).x - texture(p, uv - Y).x), 0., 1.); }`),
    // New ink wells up at a point and pushes everything around it outwards, by
    // exactly the room it needs.
    well: make(`uniform sampler2D ink; uniform vec2 at; uniform vec3 c; uniform float add, r; void main(){ vec2 p = (uv - at) * asp; float d2 = dot(p, p), f = sqrt(max(0., 1. - add / max(d2, 1e-7))); vec4 q = texture(ink, at + p * f / asp);
        q.rgb = mix(q.rgb, c, 1. - smoothstep(add * .8, add * 1.25 + 1e-7, d2)); q.a = max(q.a, 1. - smoothstep(r, r * 1.7 + .05, sqrt(d2))); o = q; }`),
    wet: make(`uniform sampler2D ink; uniform vec2 at; uniform float r; void main(){ vec2 d = (uv - at) * asp; vec4 q = texture(ink, uv); q.a = max(q.a, exp(-dot(d, d) / (r * r)) * 1.1); q.a = min(q.a, 1.); o = q; }`),
    carry: make(`uniform sampler2D ink, v; uniform float dt, dry;
      vec4 crisp(vec2 u){ vec2 n = vec2(textureSize(ink, 0)), p = u * n, c = floor(p - .5) + .5, f = p - c, a = f * (-.5 + f * (1. - .5 * f)), b = 1. + f * f * (-2.5 + 1.5 * f), d = f * (.5 + f * (2. - 1.5 * f)), e = f * f * (-.5 + .5 * f), m = b + d;
        vec2 p0 = (c - 1.) / n, p1 = (c + d / m) / n, p2 = (c + 2.) / n; vec4 mid = texture(ink, p1);
        vec4 q = texture(ink, vec2(p1.x, p0.y)) * m.x * a.y + texture(ink, vec2(p0.x, p1.y)) * a.x * m.y + mid * m.x * m.y + texture(ink, vec2(p2.x, p1.y)) * e.x * m.y + texture(ink, vec2(p1.x, p2.y)) * m.x * e.y;
        q /= m.x * a.y + a.x * m.y + m.x * m.y + e.x * m.y + m.x * e.y;
        vec4 A = texture(ink, c / n), B = texture(ink, (c + vec2(1., 0.)) / n), C = texture(ink, (c + vec2(0., 1.)) / n), D = texture(ink, (c + 1.) / n); return clamp(q, min(min(A, B), min(C, D)), max(max(A, B), max(C, D))); }
      void main(){ float w = texture(ink, uv).a; vec2 go = texture(v, uv).xy * dt * smoothstep(0., .35, w); if (dot(go, go) < 1e-12) { o = vec4(texture(ink, uv).rgb, max(0., w - dry * dt)); return; } vec4 q = crisp(uv - go / asp); o = vec4(q.rgb, max(0., mix(w, q.a, .5) - dry * dt)); }`),
    // Wet ink stands proud and catches the light, and colors are held to a
    // range where text on top stays readable.
    show: make(`uniform sampler2D ink; uniform float day, light; uniform vec4 ring[6];
      vec3 rgb(vec3 c){ float l = c.x + .3963 * c.y + .2158 * c.z, m = c.x - .1056 * c.y - .0639 * c.z, s = c.x - .0895 * c.y - 1.2915 * c.z; l *= l * l; m *= m * m; s *= s * s;
        vec3 q = clamp(vec3(4.0767 * l - 3.3077 * m + .231 * s, -1.2685 * l + 2.6098 * m - .3413 * s, -.0042 * l - .7034 * m + 1.7076 * s), 0., 1.); return mix(q * 12.92, 1.055 * pow(q, vec3(1. / 2.4)) - .055, step(.0031308, q)); }
      void main(){ vec2 bend = vec2(0.); float lift = 0.;
        for (int i = 0; i < 6; i++) { float age = ring[i].z; if (age > 2.2) continue; vec2 d = (uv - ring[i].xy) * asp; float l = length(d), x = l - age * .34, w = sin(x * 90.) * exp(-x * x * 420.) * exp(-age * 2.1) * ring[i].w; bend += d / max(l, .001) * w * .009; lift += w * .055; }
        vec2 q = uv + bend / asp, e = 1.5 / vec2(textureSize(ink, 0)); vec4 c = texture(ink, q);
        vec4 R = texture(ink, q + vec2(e.x, 0.)), L = texture(ink, q - vec2(e.x, 0.)), U = texture(ink, q + vec2(0., e.y)), D = texture(ink, q - vec2(0., e.y));
        float wet = smoothstep(0., .5, c.a); vec2 n = vec2(R.x - L.x, U.x - D.x) * 7.; float shine = clamp(dot(n, vec2(-.55, .83)), -1., 1.) * wet;
        vec3 k = c.rgb; k.yz *= 1. + .12 * wet; k.x += shine * .1 + lift - .015 * wet;
        float down = clamp(1. - light * 2., 0., 1.), up = clamp(light * 2. - 1., 0., 1.);
        k.x = mix(k.x * (1. - .68 * down), .98, up * .78); k.yz *= (1. - .45 * down) * (1. - .3 * up);
        float gold = max(0., k.z - .06) * smoothstep(.45, .85, k.x) * (1. - day); k.y += gold * .75; k.z -= gold * .15;
        float dark = k.x > .42 ? .42 + tanh((k.x - .42) * 2.4) * .13 : k.x, pale = max(k.x, .8 + (k.x - .8) * .15);
        k.x = mix(dark + gold * .3, pale, day); o = vec4(rgb(k), 1.); }`),
    peek: make(`uniform sampler2D ink; void main(){ vec4 q = vec4(0.); for (int j = 0; j < 4; j++) for (int i = 0; i < 4; i++) q += texture(ink, uv + (vec2(i, j) - 1.5) / vec2(64., 40.)); q /= 16.; o = vec4(q.x, q.y + .5, q.z + .5, q.a); }`),
  };
  const vel = pair(VW, VH), prs = pair(VW, VH), tmp = surface(VW, VH), ink = pair(DW, DH), first = surface(DW, DH), px = new Uint8Array(640);
  const tiny = { fbo: gl.createFramebuffer(), w: 16, h: 10, tex: gl.createTexture() }; gl.bindTexture(gl.TEXTURE_2D, tiny.tex); gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, 16, 10); gl.bindFramebuffer(gl.FRAMEBUFFER, tiny.fbo); gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tiny.tex, 0);
  {
    const pic = { tex: gl.createTexture() }; gl.activeTexture(gl.TEXTURE0); gl.bindTexture(gl.TEXTURE_2D, pic.tex);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, true); gl.pixelStorei(gl.UNPACK_COLORSPACE_CONVERSION_WEBGL, gl.NONE);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, gl.RGBA, gl.UNSIGNED_BYTE, picture);
    for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, v);
    run(P.load, first, { s: pic }); run(P.copy, ink.a, { s: first });
  }

  const me = { flow: .45, size: .5, dye: 8, bright: .5, wet: 0 };
  let drops = [], rings = [], clock = 0, going = false, last = 0, count = 0;
  const push = (x, y, fx, fy, r) => { run(P.push, vel.b, { v: vel.a, at: [x, y], f: [fx, fy], r }); vel.swap(); };
  const level = k => { run(P.level, ink.b, { s: ink.a, k }); ink.swap(); };
  const step = dt => {
    clock += dt; const swirl = 1.8 * me.flow ** 1.6;
    for (const d of drops) {
      if (d.held) d.goal += dt * .012 * (1 + me.size);
      const add = (d.goal - d.area) * (1 - Math.exp(-dt * (.7 + me.flow))); if (add <= 0) continue;
      d.area += add; const r = Math.sqrt(d.area); run(P.well, ink.b, { ink: ink.a, at: [d.x, d.y], c: d.c, add, r }); ink.swap();
      // The rim breaks into tendrils while the drop is still opening.
      if (Math.random() < dt * 13) { const a = rnd(0, 6.283), f = rnd(.05, .2) * swirl * Math.min(1, add * 900); push(d.x + Math.cos(a) * r / A, d.y + Math.sin(a) * r, Math.cos(a + rnd(-1, 1)) * f, Math.sin(a + rnd(-1, 1)) * f, rnd(.05, .11)); }
    }
    drops = drops.filter(d => d.held || d.goal - d.area > d.goal * .015);
    run(P.flow, vel.b, { v: vel.a, ink: ink.a, dt, drag: 5 * .1 ** me.flow, drift: .05 * swirl, t: clock }); vel.swap();
    run(P.spin, tmp, { v: vel.a }); run(P.eddy, vel.b, { v: vel.a, s: tmp, k: .05 * swirl }); vel.swap();
    run(P.gap, tmp, { v: vel.a }); for (let i = 0; i < 18; i++) { run(P.press, prs.b, { p: prs.a, d: tmp }); prs.swap(); }
    run(P.even, vel.b, { v: vel.a, p: prs.a, dt }); vel.swap();
    run(P.carry, ink.b, { ink: ink.a, v: vel.a, dt, dry: 1 / SETS }); ink.swap();
  };
  const look = () => {
    run(P.peek, tiny, { ink: ink.a }); gl.readPixels(0, 0, 16, 10, gl.RGBA, gl.UNSIGNED_BYTE, px);
    // What counts is where text sits: the left side and the top row.
    let side = 0, n = 0; me.wet = 0;
    for (let i = 0; i < 160; i++) { me.wet = Math.max(me.wet, px[i * 4 + 3] / 255); if (i % 16 < 3 || i > 143) { side += px[i * 4] / 255; n++; } }
    me.bright = side / n;
  };
  const show = (light, day) => { const ring = new Float32Array(24).fill(9); rings.forEach((r, i) => ring.set([r.x, r.y, r.age, r.k], i * 4)); run(P.show, null, { ink: ink.a, day, light, ring }); };
  me.draw = () => { look(); paint(show); };
  const tick = now => {
    const dt = clamp((now - last) / 1000, .001, .033); last = now;
    if (!me.away) {
      if (me.wet > 0 || drops.length) step(dt);
      rings.forEach(r => r.age += dt); rings = rings.filter(r => r.age < 2.2);
      if (count++ % 10 === 0) look(); paint(show);
    }
    if (!me.away && (me.wet > .004 || drops.length || rings.length)) requestAnimationFrame(tick);
    else { going = false; if (!me.away) { gl.bindFramebuffer(gl.FRAMEBUFFER, vel.a.fbo); gl.clear(gl.COLOR_BUFFER_BIT); } }
  };
  me.wake = () => { if (!going) { going = true; last = performance.now(); requestAnimationFrame(tick); } };
  // With reduced motion the ink moves out of sight and is shown once it is dry.
  const settle = n => { for (let i = 0; i < n; i++) step(1 / 60); drops = []; rings = []; level(0); me.wet = 0; me.draw(); };
  const wake = n => { me.wet = 1; if (calm) settle(n); else me.wake(); };
  me.drop = (x, y, dye = me.dye, size = me.size, held = false) => {
    const d = { x, y, c: INK[dye], area: 0, goal: mix(.004, .075, size ** 1.4) * rnd(.85, 1.15), held: held && !calm }; drops.push(d);
    rings.push({ x, y, age: 0, k: mix(.7, 1.3, size) }); if (rings.length > 6) rings.shift();
    wake(140); return d;
  };
  me.stir = (x0, y0, x1, y1) => {
    const dx = (x1 - x0) * A, dy = y1 - y0, far = Math.max(Math.hypot(dx, dy), 1e-4), k = Math.min(20 - 8 * me.flow, 1.6 / far), n = Math.min(6, 1 + far / .03 | 0);
    for (let i = 1; i <= n; i++) { const x = mix(x0, x1, i / n), y = mix(y0, y1, i / n); run(P.wet, ink.b, { ink: ink.a, at: [x, y], r: .13 }); ink.swap(); push(x, y, dx * k / n, dy * k / n, .055); }
    if (!calm) wake();
  };
  me.done = () => { if (calm) settle(60); };
  me.pour = dyes => { const n = dyes.length; dyes.forEach((d, i) => setTimeout(() => me.drop((i % 3 + rnd(.2, .8)) / 3, ((i * 2 / 3 | 0) % 2 + rnd(.15, .85)) / 2, d, rnd(.6, 1)), calm ? 0 : i * 210)); };
  me.reset = () => { drops = []; rings = []; run(P.copy, ink.a, { s: first }); gl.bindFramebuffer(gl.FRAMEBUFFER, vel.a.fbo); gl.clear(gl.COLOR_BUFFER_BIT); me.wet = 0; me.draw(); };
  me.draw(); return me;
}
/// How bright ink of brightness `l` looks with the light knob at `light`.
export const lit = (l, light) => { l *= 1 - .68 * clamp(1 - light * 2); return l + (.98 - l) * clamp(light * 2 - 1) * .78; };

/// A fine speckle, as a tile.
export function grain() {
  const N = 256, c = document.createElement('canvas'); c.width = c.height = N; const x = c.getContext('2d'), img = x.createImageData(N, N);
  for (let i = 0; i < N * N; i++) { const v = Math.random() * 2 - 1, s = v > 0 ? 255 : 0; img.data.set([s, s, s, Math.abs(v) * 150], i * 4); }
  x.putImageData(img, 0, 0); return `url(${c.toDataURL()})`;
}
