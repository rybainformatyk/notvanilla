import { createLogo } from "./logo.js";

const $ = (selector) => document.querySelector(selector);
const calm = matchMedia("(prefers-reduced-motion: reduce)");

// ---- mody na stronie: wygląd zmienia CSS, tutaj jest tylko logo i przejście ----

const master = $("#m-all");
const mods = [...document.querySelectorAll(".mods li input")];
const logo = createLogo($("#logo"), calm);
if (logo) document.documentElement.classList.add("gl");

function sync(kick = 0) {
  for (const mod of mods) mod.disabled = !master.checked;
  const on = (id) => master.checked && $(id).checked;
  logo?.set({
    vanilla: !master.checked,
    gold: on("#m-gold"),
    float: on("#m-float"),
    puff: on("#m-heads"),
    pixels: on("#m-pixels"),
  }, kick);
}

for (const mod of mods) mod.addEventListener("change", () => sync(1));

// Zmiana całej strony rozlewa się od przełącznika.
master.addEventListener("click", (event) => {
  if (!document.startViewTransition || calm.matches) return;
  event.preventDefault();
  const checked = master.checked;
  const box = master.getBoundingClientRect();
  const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
  const radius = Math.hypot(Math.max(x, innerWidth - x), Math.max(y, innerHeight - y));
  // Po preventDefault przeglądarka najpierw przywraca stan przełącznika.
  setTimeout(() => {
    const transition = document.startViewTransition(() => {
      master.checked = checked;
      sync(1);
    });
    transition.ready.then(() => {
      document.documentElement.animate(
        { clipPath: [`circle(0 at ${x}px ${y}px)`, `circle(${radius}px at ${x}px ${y}px)`] },
        { duration: 750, easing: "cubic-bezier(.7,0,.2,1)", pseudoElement: "::view-transition-new(root)" },
      );
    }).catch(() => {});
  });
});
master.addEventListener("change", () => sync(1));
sync();

// ---- kroki instalacji ----

const stage = $(".stage");
const steps = [...document.querySelectorAll(".steps li")];
const watcher = new IntersectionObserver((entries) => {
  for (const { isIntersecting, target } of entries) {
    if (isIntersecting) stage.dataset.step = steps.indexOf(target) + 1;
    target.classList.toggle("now", isIntersecting);
  }
}, { rootMargin: "-55% 0px -44% 0px" });
steps.forEach((step) => watcher.observe(step));

// ---- gry ----

const answer = $("#loader");
for (const game of document.querySelectorAll(".games button")) {
  const show = () => {
    $(".games button[aria-pressed=true]")?.setAttribute("aria-pressed", "false");
    game.setAttribute("aria-pressed", "true");
    answer.textContent = game.dataset.loader || answer.dataset.none;
  };
  game.addEventListener("pointerenter", show);
  game.addEventListener("focus", show);
  game.addEventListener("click", show);
}

// ---- pobieranie: linki do plików z najnowszego wydania ----

const agent = navigator.userAgent;
const linux = /Linux|X11/.test(agent) && !/Android|CrOS/.test(agent);
const button = $(".button");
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
// Bez odpowiedzi GitHuba linki prowadzą na stronę wydania.
directLinks().catch(() => {});
