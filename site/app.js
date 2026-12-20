// Podmienia linki na pliki z najnowszego wydania i dobiera przyciski do systemu.
// Bez JavaScriptu albo bez odpowiedzi GitHuba linki prowadzą na stronę wydania.
const agent = navigator.userAgent;
const linux = /Linux|X11/.test(agent) && !/Android|CrOS/.test(agent);
if (linux) {
  for (const button of document.querySelectorAll("[data-linux]")) button.textContent = button.dataset.linux;
  document.getElementById("main-download").dataset.file = ".deb";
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

// Ruch w tle można zatrzymać; staje też sam, gdy ekranów nie widać.
const wall = document.getElementById("wall");
const motion = document.getElementById("motion");
let stopped = false;
let visible = true;
const update = () => wall.classList.toggle("paused", stopped || !visible);
motion.hidden = false;
motion.addEventListener("click", () => {
  stopped = !stopped;
  [motion.textContent, motion.dataset.other] = [motion.dataset.other, motion.textContent];
  update();
});
new IntersectionObserver(([entry]) => {
  visible = entry.isIntersecting;
  update();
}).observe(wall.parentElement);
