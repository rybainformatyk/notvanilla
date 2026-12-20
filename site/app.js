// Podmienia linki na pliki z najnowszego wydania i dobiera przycisk do systemu.
// Bez JavaScriptu albo bez odpowiedzi GitHuba linki prowadzą na stronę wydania.
const agent = navigator.userAgent;
const linux = /Linux|X11/.test(agent) && !/Android|CrOS/.test(agent);
const button = document.querySelector(".button");
if (linux) {
  button.textContent = button.dataset.linux;
  button.dataset.file = ".deb";
}

async function directLinks() {
  const response = await fetch("https://api.github.com/repos/rybainformatyk/notvanilla/releases/latest");
  if (!response.ok) return;
  const { assets } = await response.json();
  // Telefon dostaje stronę wydania, bo programu i tak na nim nie uruchomi.
  const links = document.querySelectorAll(linux || /Windows/.test(agent) ? "[data-file]" : ".files [data-file]");
  for (const link of links) {
    const asset = assets.find(({ name }) => name.endsWith(link.dataset.file));
    if (asset) link.href = asset.browser_download_url;
  }
}
directLinks().catch(() => {});

// ---- okno programu ----

const reduced = matchMedia("(prefers-reduced-motion: reduce)");
const app = document.getElementById("app");
const pick = document.getElementById("pick");
const english = document.documentElement.lang === "en";
const state = { game: "mafia", screen: "start" };
const source = ({ game, screen }) => `${app.dataset.dir}${game}-${screen}.webp`;
let request = 0;

async function show(change) {
  const next = { ...state, ...change };
  // Narzędzia pokazujemy tylko na przykładzie GTA IV.
  if (next.screen === "narzedzia" && next.game !== "gta4") next.screen = "start";
  const current = ++request;
  const image = new Image(1440, 900);
  image.src = source(next);
  image.className = next.screen === "start" ? "" : "left";
  try {
    await image.decode();
  } catch {
    return;
  }
  // W międzyczasie ktoś mógł kliknąć coś innego.
  if (current !== request) return;
  Object.assign(state, next);
  const old = app.querySelectorAll("img");
  image.alt = `NotVanilla: ${pick.querySelector(`[data-game="${state.game}"]`).textContent}`;
  old[old.length - 1].after(image);
  const clean = () => old.forEach((item) => item.remove());
  if (reduced.matches) clean();
  else image.addEventListener("animationend", clean, { once: true });
  document.documentElement.dataset.game = state.game;
  for (const button of pick.querySelectorAll("button")) {
    const active = button.dataset.game === state.game || button.dataset.screen === state.screen;
    button.setAttribute("aria-pressed", active);
  }
  placeSpots();
}

// Miejsca w pikselach zrzutu 1440 × 900: lewo, góra, szerokość, wysokość.
const covers = { mafia: 28, cyberpunk: 162, gta4: 296, rdr2: 430, "half-life": 698 };
const tabs = english
  ? { start: [194, 60], szukaj: [294, 106], narzedzia: [540, 64] }
  : { start: [194, 60], szukaj: [256, 118], narzedzia: [636, 88] };

function spot([left, top, width, height], change) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "spot";
  // Te same wybory są pod oknem jako zwykłe przyciski.
  button.tabIndex = -1;
  button.setAttribute("aria-hidden", "true");
  Object.assign(button.style, {
    left: `${left / 14.4}%`,
    top: `${top / 9}%`,
    width: `${width / 14.4}%`,
    height: `${height / 9}%`,
  });
  button.addEventListener("pointerenter", () => (new Image().src = source({ ...state, ...change })));
  button.addEventListener("click", () => show(change));
  app.append(button);
  return button;
}

function placeSpots() {
  app.querySelectorAll(".spot").forEach((item) => item.remove());
  for (const [screen, [left, width]] of Object.entries(tabs)) {
    if (screen !== state.screen && (screen !== "narzedzia" || state.game === "gta4")) {
      spot([left, 10, width, 46], { screen });
    }
  }
  if (state.screen !== "start") return;
  for (const [game, left] of Object.entries(covers)) {
    if (game !== state.game) spot([left, 642, 120, 180], { game });
  }
  if (state.game !== "gta4") spot([164, 414, 200, 56], { screen: "szukaj" });
}

pick.hidden = false;
pick.addEventListener("click", ({ target }) => {
  const { game, screen } = target.dataset;
  if (game) show({ game });
  if (screen) show({ screen });
});
placeSpots();
// Do pierwszego kliknięcia jedna okładka podpowiada, że okno działa.
app.querySelectorAll(".spot")[2].classList.add("hint");

// ---- pokaz instalacji ----

const steps = document.getElementById("steps");
const install = document.getElementById("install");
const wait = (time) => new Promise((resolve) => setTimeout(resolve, time));

async function play() {
  if (install.disabled) return;
  install.disabled = true;
  install.textContent = install.dataset.busy;
  const items = [...steps.children];
  items.forEach((item) => item.classList.remove("now", "done"));
  steps.classList.add("running");
  for (const item of items) {
    item.classList.add("now");
    await wait(reduced.matches ? 300 : 950);
    item.classList.replace("now", "done");
  }
  steps.classList.remove("running");
  install.disabled = false;
  install.textContent = install.dataset.again;
}

install.hidden = false;
install.addEventListener("click", play);
if (!reduced.matches) {
  const observer = new IntersectionObserver(
    ([entry]) => {
      if (!entry.isIntersecting) return;
      observer.disconnect();
      play();
    },
    { threshold: 0.6 },
  );
  observer.observe(steps);
}
