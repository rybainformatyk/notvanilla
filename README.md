<p align="center">
  <img src="docs/img/nv.svg" alt="Logo NotVanilla" width="140">
</p>

<h1 align="center">NotVanilla</h1>

<p align="center">
  <b>Znasz grę na pamięć? To ją zmień.</b><br>
  Nowe auta, misje, bronie i grafika w grach, które już masz. NotVanilla instaluje mody za Ciebie,<br>
  a gdy Ci się znudzą, przywraca oryginał. Za darmo, bez konta i bez reklam.<br><br>
  <a href="https://github.com/rybainformatyk/notvanilla/releases/latest"><b>Pobierz dla Windows i Linuksa</b></a>
  · <a href="https://rybainformatyk.github.io/notvanilla/">Strona programu</a>
  · <a href="#english">English</a>
</p>

![Ekran główny z grami](docs/img/start.png)

## Co potrafi

- **Instaluje jednym kliknięciem.** Rozpoznaje układ moda, wrzuca pliki na właściwe miejsca i dobiera brakujące
  loadery, np. SMAPI, BepInEx, RED4ext czy ASI Loader.
- **Cofa zmiany.** Trzyma kopie oryginalnych plików gry. Po usunięciu moda wracają na miejsce.
- **Szuka modów** w GameBanana i Nexus Mods oraz wśród modów udostępnionych przez innych graczy.
- **Pobiera prosto ze strony.** Przycisk „Mod Manager Download” na Nexus Mods przekazuje mod do programu.
- **Godzi mody ze sobą.** Łączy skrypty modów do Wiedźmina 3 i dopisuje nowe auta do listy w GTA V.
- **Pomaga, gdy gra nie działa.** Sprawdza pliki i logi oraz szuka moda, który psuje grę.
- **Włącza i wyłącza mody** jednym przyciskiem, np. przed grą online. Ma też zestawy modów i edycję ich ustawień.

![Wyszukiwarka modów](docs/img/szukaj.png)

## Instalacja

Pliki są w [najnowszym wydaniu](https://github.com/rybainformatyk/notvanilla/releases/latest).

| System | Plik | Co zrobić |
| --- | --- | --- |
| Windows 10 i 11 | `…-instalator-windows.exe` | uruchom; nie trzeba uprawnień administratora |
| Ubuntu 22.04+, Debian 12+, Mint | `…-linux-x64.deb` | otwórz albo `sudo apt install ./plik.deb` |
| inny Linux (64-bitowy) | `…-linux-x64.tar.gz` | rozpakuj i uruchom `./install.sh` |

Instalator nie ma płatnego podpisu, więc Windows może pokazać ostrzeżenie SmartScreen. Sumy kontrolne plików są
w `SHA256SUMS.txt` przy wydaniu.

## Obsługiwane gry

Half-Life, GTA III, Vice City, San Andreas, IV i V, Red Dead Redemption 2, Cyberpunk 2077, Wiedźmin 3, Skyrim SE,
Fallout 4, Fallout: New Vegas, Starfield, Stardew Valley, Valheim, Lethal Company, Palworld, Resident Evil 2 i 4,
Hogwarts Legacy, S.T.A.L.K.E.R. 2, Mafia: The Old Country, ASTRONEER, Schedule I, Gothic II,
Need for Speed Unbound oraz The Last of Us Part I.

To wczesna wersja. Najlepiej sprawdzony jest Half-Life, a dużą część gier testowano tylko na folderach udających grę.
Zrób kopię zapisów i [zgłoś](https://github.com/rybainformatyk/notvanilla/issues), jeśli coś nie działa.
Własną grę można dodać plikiem tekstowym, bez programowania ([opis techniczny](docs/TECHNICZNE.md)).

## Bezpieczeństwo i prywatność

- Mod może zawierać kod z pełnym dostępem do komputera. Instaluj tylko te, którym ufasz.
- Program nie ma konta ani telemetrii. Łączy się z GameBanana, Nexus Mods, GitHubem i Steamem, gdy czegoś od nich potrzebuje.
- Sieć graczy jest domyślnie wyłączona. Po jej włączeniu osoby wymieniające ten sam plik widzą nawzajem swój adres IP.
- Mody w grze online mogą skończyć się banem. Przed taką grą wyłącz je w programie.

## English

**Know the game by heart? Change it.** New cars, missions, weapons and graphics in games you already own.

NotVanilla is a game mod manager for Windows and Linux. It installs mods together with the loaders they need, keeps
copies of the original game files and puts them back when you remove a mod. It searches GameBanana, Nexus Mods and,
if you turn it on, a peer-to-peer network of other players. The app is in Polish and English: choose the language in
the settings. Get the installer from the [latest release](https://github.com/rybainformatyk/notvanilla/releases/latest).
This is an early version, and many games were only tested with mock folders, so back up your saves.

## Licencja

Kod jest na licencji [GPL-3.0](LICENSE) lub nowszej. Możesz go używać, zmieniać i rozdawać, ale jeśli
rozpowszechniasz zmienioną wersję, musisz udostępnić jej kod na tej samej licencji. Logo Pineapple nie jest nią objęte.
Licencje użytych bibliotek są w pliku `LICENCJE.txt` dołączonym do programu.

NotVanilla nie jest powiązana z wydawcami gier ani z serwisami z modami. Okładki gier i obrazki modów na zrzutach ekranu
należą do ich właścicieli.

<p align="center">
  Zrobione przez<br><br>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/img/pineapple-ciemne.svg">
    <img src="docs/img/pineapple-jasne.svg" alt="Pineapple" width="300">
  </picture>
</p>
