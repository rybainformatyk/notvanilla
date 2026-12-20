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
