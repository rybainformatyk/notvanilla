// Litery NV w 3D: bryły opisane odległością od powierzchni, liczone w shaderze.

const VERTEX = `#version 300 es
void main() { gl_Position = vec4(vec2(gl_VertexID & 1, gl_VertexID >> 1) * 4. - 1., 0, 1); }`;

const FRAGMENT = `#version 300 es
precision highp float;
uniform vec2 uCenter;
uniform float uUnit, uGold, uPuff, uVanilla;
uniform mat3 uTurn[2];
uniform vec3 uPlace[2];
out vec4 color;

const float CAMERA = 7.;
// Punkty z ikony programu, przesunięte do środka każdej litery.
const vec2 N[10] = vec2[](vec2(-.694,-1), vec2(-.694,1), vec2(-.242,1), vec2(.274,-.097), vec2(.274,1),
  vec2(.694,1), vec2(.694,-1), vec2(.258,-1), vec2(-.274,.129), vec2(-.274,-1));
const vec2 V[7] = vec2[](vec2(-.79,1), vec2(-.323,1), vec2(0,-.323), vec2(.323,1), vec2(.79,1),
  vec2(.242,-1), vec2(-.242,-1));

#define OUTLINE(name, count, points) float name(vec2 p) { \
  float d = 1e9, s = 1.; \
  for (int i = 0, j = count - 1; i < count; j = i, i++) { \
    vec2 e = points[j] - points[i], w = p - points[i]; \
    vec2 b = w - e * clamp(dot(w, e) / dot(e, e), 0., 1.); \
    d = min(d, dot(b, b)); \
    bvec3 c = bvec3(p.y >= points[i].y, p.y < points[j].y, e.x * w.y > e.y * w.x); \
    if (all(c) || all(not(c))) s = -s; \
  } \
  return s * sqrt(d); }
OUTLINE(outlineN, 10, N)
OUTLINE(outlineV, 7, V)

float letter(vec3 p, int i) {
  vec3 q = transpose(uTurn[i]) * (p - uPlace[i]);
  vec3 box = abs(q) - vec3(.8, 1., .3);
  float far = length(max(box, 0.));
  if (far > .6) return far - .2;
  const float bevel = .045;
  float flat2 = i == 0 ? outlineN(q.xy) : outlineV(q.xy);
  vec2 w = vec2(flat2, abs(q.z) - .3) + bevel;
  return min(max(w.x, w.y), 0.) + length(max(w, 0.)) - bevel - uPuff * .15;
}

float scene(vec3 p) { return min(letter(p, 0), letter(p, 1)); }

vec3 normal(vec3 p) {
  vec2 e = vec2(.002, -.002);
  return normalize(e.xyy * scene(p + e.xyy) + e.yyx * scene(p + e.yyx)
    + e.yxy * scene(p + e.yxy) + e.xxx * scene(p + e.xxx));
}

// Studio: duże białe okno z góry, wąska lampa z boku i ciepłe odbicie z dołu.
vec3 studio(vec3 d) {
  vec3 light = mix(vec3(.015, .014, .018), vec3(.16, .17, .2), smoothstep(-.6, 1., d.y));
  light += 2.6 * smoothstep(.0, .12, .42 - abs(d.x + .35)) * smoothstep(0., .12, .24 - abs(d.y - .52));
  light += 1.8 * smoothstep(.0, .06, .09 - abs(d.x - .72)) * smoothstep(0., .3, .8 - abs(d.y));
  // Ukośne smugi na wprost, żeby płaskie przody liter też błyszczały.
  float slope = d.x + d.y * .55;
  light += 1.5 * smoothstep(.0, .05, .11 - abs(slope - .1)) + .9 * smoothstep(.0, .03, .035 - abs(slope - .31));
  light += vec3(1., .3, .08) * .9 * smoothstep(.1, .9, -d.y);
  return light;
}

vec3 shade(vec3 p, vec3 ray) {
  vec3 n = normal(p);
  // Dodanie położenia daje odbicia bliskich lamp, a nie nieskończenie dalekich.
  vec3 bounce = normalize(reflect(ray, n) * 2.2 + p * .5);
  bool first = letter(p, 0) < letter(p, 1);
  float open = clamp(scene(p + n * .25) / .25, 0., 1.);
  float key = max(dot(n, normalize(vec3(-.5, .8, .9))), 0.);
  float edge = pow(1. - max(dot(n, -ray), 0.), 5.);

  vec3 paint = first ? vec3(.8, .79, .78) : vec3(1., .17, .035);
  vec3 lacquer = paint * (.16 + .84 * key) * (.4 + .6 * open) + studio(bounce) * (.13 + .6 * edge);
  vec3 gold = studio(bounce) * vec3(1.25, .78, .22) + vec3(.62, .3, .035) * (.25 + key * open);
  vec3 plain = vec3(.83, .68, .45) * (.35 + .65 * key) * (.6 + .4 * open);
  vec3 light = mix(mix(lacquer, gold, uGold), plain, uVanilla);
  return pow(light / (1. + light * .18), vec3(1. / 2.2));
}

void main() {
  vec3 eye = vec3(0, 0, CAMERA);
  vec3 ray = normalize(vec3((gl_FragCoord.xy - uCenter) / uUnit, -CAMERA));
  // Promienie mijające całe logo kończą się od razu.
  float along = dot(-eye, ray);
  float side = length(eye + ray * along);
  color = vec4(0);
  if (side > 3.) return;

  float t = along - 3., nearest = 1e9, at = t;
  bool hit = false;
  for (int i = 0; i < 70 && t < along + 3.; i++) {
    float d = scene(eye + ray * t);
    if (d < .0015) { hit = true; at = t; break; }
    if (d / t < nearest) { nearest = d / t; at = t; }
    t += d;
  }
  // Wygładzenie brzegu: piksel obok bryły dostaje część jej koloru.
  float alpha = hit ? 1. : clamp(1. - nearest * CAMERA * uUnit, 0., 1.);
  if (alpha <= 0.) return;
  color = vec4(shade(eye + ray * at, ray) * alpha, alpha);
}`;

function program(gl) {
  const result = gl.createProgram();
  for (const [type, source] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, FRAGMENT]]) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    gl.attachShader(result, shader);
  }
  gl.linkProgram(result);
  if (gl.getProgramParameter(result, gl.LINK_STATUS)) return result;
  console.warn("Logo 3D:", gl.getShaderInfoLog(gl.getAttachedShaders(result)[1]));
  return null;
}

/** Macierz obrotu zapisana kolumnami: najpierw Z, potem X, na końcu Y. */
function turn(x, y, z) {
  const [a, b, c, d, e, f] = [Math.cos(x), Math.sin(x), Math.cos(y), Math.sin(y), Math.cos(z), Math.sin(z)];
  return [
    c * e + d * b * f, a * f, -d * e + c * b * f,
    -c * f + d * b * e, a * e, d * f + c * b * e,
    d * a, -b, c * a,
  ];
}

const apply = (m, [x, y, z]) => [0, 1, 2].map((i) => m[i] * x + m[i + 3] * y + m[i + 6] * z);

/** Zwraca `null`, gdy przeglądarka nie ma sprzętowego WebGL 2; zostaje wtedy zwykły obrazek. */
export function createLogo(canvas, calm) {
  const gl = canvas.getContext("webgl2", {
    antialias: false,
    powerPreference: "low-power",
    // Bez karty graficznej liczenie logo na procesorze zacinałoby całą stronę.
    failIfMajorPerformanceCaveat: true,
  });
  const shader = gl && program(gl);
  if (!shader) return null;
  gl.useProgram(shader);
  const at = Object.fromEntries(["uCenter", "uUnit", "uGold", "uPuff", "uVanilla", "uTurn", "uPlace"]
    .map((name) => [name, gl.getUniformLocation(shader, name)]));

  const goal = { vanilla: 0, gold: 0, float: 0, puff: 0 };
  const now = { ...goal };
  const aim = { x: 0, y: 0 };
  const tilt = { x: 0, y: 0 };
  let [pixels, quality, spin, extra, time, last, frame, visible, slow, frozen] = [false, 1, 0, 0, 0, 0, 0, true, 0, false];

  function resize() {
    const scale = pixels ? 1 / 11 : Math.min(Math.max(devicePixelRatio, 1.5), 2) * quality;
    const [width, height] = [canvas.clientWidth, canvas.clientHeight].map((v) => Math.max(1, Math.round(v * scale)));
    if (canvas.width !== width || canvas.height !== height) Object.assign(canvas, { width, height });
  }

  function draw() {
    resize();
    const { width, height } = canvas;
    const tall = width < height;
    gl.viewport(0, 0, width, height);
    gl.uniform2f(at.uCenter, width * (tall ? 0.5 : 0.655), height * (tall ? 0.73 : 0.61));
    gl.uniform1f(at.uUnit, tall ? Math.min(width / 4.1, height / 4.6) : Math.min(height / 4.2, width / 6));
    gl.uniform1f(at.uGold, now.gold);
    gl.uniform1f(at.uPuff, now.puff);
    gl.uniform1f(at.uVanilla, now.vanilla);

    const whole = turn(tilt.y * 0.35 - 0.06, tilt.x * 0.6 - 0.32 + Math.sin(time * 0.5) * 0.1 + extra, 0);
    const turns = [];
    const places = [];
    for (const side of [0, 1]) {
      const f = now.float;
      const beat = time * (side ? 0.7 : 0.55) + side * 2;
      const own = turn(Math.sin(beat) * 0.5 * f, Math.sin(beat * 0.8 + 1) * 0.6 * f, (side ? -0.25 : 0.2) * f);
      const gap = now.puff * 0.13 + f * 0.28;
      const place = [side ? 0.79 + gap : -0.79 - gap, Math.sin(beat * 1.3) * 0.16 * f - 0.1 * f, Math.cos(beat) * 0.3 * f];
      places.push(...apply(whole, place));
      for (const column of [0, 3, 6]) turns.push(...apply(whole, own.slice(column, column + 3)));
    }
    gl.uniformMatrix3fv(at.uTurn, false, turns);
    gl.uniform3fv(at.uPlace, places);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }

  function step(stamp) {
    frame = 0;
    const gone = Math.min((stamp - last) / 1000, 0.1);
    // Na słabszej karcie graficznej logo ma mniej pikseli zamiast się zacinać.
    slow = last && gone > 0.026 ? slow + 1 : Math.max(0, slow - 1);
    if (slow > 12) {
      if (quality > 0.4) quality *= 0.75;
      else frozen = true;
      slow = 0;
    }
    last = stamp;
    time += gone;
    const ease = 1 - Math.exp(-gone * 7);
    for (const key in goal) now[key] += (goal[key] - now[key]) * ease;
    for (const key in aim) tilt[key] += (aim[key] - tilt[key]) * ease * 0.6;
    // Obrót po kliknięciu wraca do zera, czyli do pełnego okrążenia.
    spin += (-extra * 30 - spin * 9) * gone;
    extra += spin * gone;
    draw();
    wake();
  }

  function wake() {
    if (!frame && visible && !frozen && !calm.matches) frame = requestAnimationFrame(step);
  }

  function still() {
    Object.assign(now, goal);
    extra = 0;
    draw();
  }

  addEventListener("pointermove", (event) => {
    aim.x = (event.clientX / innerWidth) * 2 - 1;
    aim.y = (event.clientY / innerHeight) * 2 - 1;
  }, { passive: true });
  new IntersectionObserver(([entry]) => {
    visible = entry.isIntersecting;
    last = 0;
    wake();
  }).observe(canvas);
  new ResizeObserver(draw).observe(canvas);
  calm.addEventListener("change", wake);

  return {
    set(mods, kick) {
      pixels = mods.pixels;
      canvas.classList.toggle("pixels", pixels);
      for (const key in goal) goal[key] = Number(mods[key]);
      // Wersja vanilla przychodzi z przejściem całej strony, więc od razu jest gotowa.
      now.vanilla = goal.vanilla;
      if (kick && !frozen && !calm.matches) {
        extra -= Math.PI * 2 * Math.sign(1 - extra);
        spin = 0;
        wake();
      } else {
        still();
      }
    },
  };
}
