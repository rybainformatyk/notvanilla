# NotVanilla: opis techniczny

Krótki opis i instalatory są w [README](../README.md).

Projekt nazywał się wcześniej modnet. Starą nazwę mają nadal biblioteki w `crates`, foldery z danymi
(`.modnet` w grze, `%APPDATA%\modnet`, `~/.config/modnet`) i znaczniki wpisów w sieci, żeby nie zepsuć
już zainstalowanych modów.

## Budowanie

Windows: `powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1` kopiuje gotowe programy do `dist`.
Linux: `packaging/install.sh` buduje program i dodaje go do menu (`--uninstall` usuwa).

Instalatory buduje GitHub Actions (`.github/workflows/wydanie.yml`). Wersję zmienia się w `Cargo.toml`,
a wydanie powstaje po wysłaniu tagu `vX.Y.Z`.

## Co robi program

Program sam znajduje:

- **mody w internecie** (zakładka „Szukaj modów”). Kliknięcie karty pokazuje opis, obrazy i pliki.
  „Zainstaluj” pobiera mod z GameBanana lub Nexus Mods, dodaje brakujące dodatki i od razu go instaluje.
  Przy plikach z GameBanana sprawdza też sumę kontrolną. Program pyta tylko o wybór pliku lub wariantu,
  o zgodę na kod i o konflikt z innym modem. Wyszukiwane słowa trafiają do wybranego serwisu.
  Treści oznaczone jako dla dorosłych są ukryte, dopóki nie włączysz ich w ustawieniach.
- **gry** w Steam oraz w typowych folderach na dyskach (m.in. `~/Games`, Wine, Bottles, `/mnt`, `/media`,
  a w Windows Program Files, Epic, GOG i Rockstar),
- **mody już pobrane** do folderu pobranych (lista w zakładce „Moje mody”, 40 najnowszych archiwów).

W zakładce „Moje mody” można wyłączyć pojedynczy mod, dać mu pierwszeństwo przed innymi i sprawdzić
aktualizacje. Po otwarciu gry program sprawdza je też sam (można to wyłączyć w ustawieniach). Przy starcie pyta
też GitHuba o nowe wydanie NotVanilla i pokazuje wtedy na górze przycisk do strony pobierania; sam się nie podmienia. Wersje porównuje się tylko, gdy autor podał numer w rodzaju 1.2.3. Kolejne mody wybrane
do instalacji czekają w kolejce. „Graj” uruchamia grę przez Steam albo bezpośrednio.

Własny mod dodaje się przyciskiem albo przez przeciągnięcie na okno folderu lub pliku ZIP, 7z albo RAR.
Na Waylandzie okno działa przez XWayland, bo biblioteka winit nie obsługuje tam upuszczania
plików. `MODNET_WAYLAND=1` wymusza czysty Wayland (bez przeciągania).

### Start i Narzędzia

Strona „Start” pokazuje wybraną grę, stan modów i półkę z grami. Obsługiwane gry, których nie ma na
komputerze, są szare; kliknięcie pozwala zainstalować je przez Steam albo wskazać ich folder. Okładki, których
Steam nie ma na dysku, program pobiera z publicznego serwera Steama i zapamiętuje. W „Narzędziach” są:

- **Gra nie działa**: sprawdza pliki modów, logi w folderze gry i awarie zapisane przez Windows, a do znanych
  problemów daje przycisk z naprawą. Po aktualizacji gry ostrzega o modach z własnym kodem.
- **Znajdź winny mod**: włącza połowę modów, pyta, czy gra działa, i po kilku próbach wskazuje sprawcę.
- **Cofnij zmiany**: 12 ostatnich zmian. Po każdej zmianie „Cofnij” jest też w komunikacie.
- **Zapisy gry**: kopia przed każdą instalacją moda (15 najnowszych, do 2 GB na jedną). Wyłącza się ją w ustawieniach.
- **Ustawienia modów**: wybierasz mod, a potem zmieniasz jego klawisze i opcje (pliki `.ini`, `.cfg` i `.conf`).
  To samo otwiera przycisk „Edytuj” w „Moich modach”.
- **Zestaw linkiem**: link `notvanilla://zestaw/...` z listą włączonych modów. Odbiorca wkleja go w tym samym miejscu
  albo klika, jeśli program otwiera takie linki (patrz niżej).
- **Skróty na pulpicie**: „Graj z modami” i „Graj bez modów”.
- **Miejsce na dysku**: co ile zajmuje i czyszczenie zbędnych kopii.

W wyszukiwarce można zaznaczyć kilka modów do wspólnej instalacji albo zapisać mod na później.
Motyw (ciemny lub jasny) i język (polski lub angielski) zmienia się w ustawieniach. Polecenia w terminalu są po polsku.
Angielskie teksty są w `crates/gui/assets/en.txt`; brak tłumaczenia wykrywa test.

Testy okna zapisują zrzuty ekranu po ustawieniu `MODNET_SCREENSHOTS=folder`.

### Linki z przeglądarki

Program może otwierać linki `notvanilla://` (zestawy modów) i `nxm://` (przycisk „Mod Manager Download” na Nexus Mods).
Instalator Windows włącza to sam, ale linków `nxm://` nie odbiera innemu menedżerowi. W wersji bez instalatora
i przy innym menedżerze służą do tego przełączniki w ustawieniach; po wyłączeniu wraca poprzedni program.
W Linuksie decyduje o tym pulpit, a program zgłasza się przez plik `.desktop`.

- Jeśli okno jest już otwarte, link trafia do niego przez folder `linki` w danych programu.
- Link może otworzyć każda strona, więc mod z linku instaluje się dopiero po potwierdzeniu.
- Pobieranie z `nxm://` wymaga klucza API, ale wystarczy darmowe konto. Bez klucza program o niego prosi.

### Dodatki

Wiele modów wymaga programów takich jak RED4ext, Cyber Engine Tweaks, CLEO czy ASI Loader. Program rozpoznaje
to po plikach moda (w Nexus Mods także po wymaganiach z opisu) i przed modem instaluje najnowsze wydanie
z GitHuba autora. Suma SHA-256 jest sprawdzana, jeśli GitHub ją podaje. Dodatek widać na liście modów i nie da
się go usunąć, dopóki jakiś mod go potrzebuje.

W GTA IV program zagląda też do wtyczek ASI. Gdy któraś korzysta ze Script Hook, pobiera go razem z poprawką
dla Complete Edition. Jeśli dodatku brakuje modom, które już są w grze, w „Moich modach” pojawia się przycisk
„Pobierz brakujące”.

Script Hook V, Script Hook RDR2 i Lenny's Mod Loader można pobrać tylko ze stron autorów. Program otwiera wtedy
stronę, pilnuje folderu pobranych i po pobraniu pliku sam kończy instalację. Plik można też upuścić na okno.

GitHub pozwala na 60 zapytań na godzinę z jednego adresu IP. Po przekroczeniu limitu program pobiera
sprawdzone wcześniej wydanie, którego adres i sumę kontrolną ma zapisane.

### Nexus Mods

Przeglądanie działa bez konta. Z samego programu serwis pozwala pobierać tylko kontom Premium:

- **konto darmowe**: program otwiera stronę pliku, klikasz „Slow download”, a resztę zrobi sam,
- **konto Premium**: wpisz w ustawieniach osobisty klucz API, a mody będą pobierać się bez przeglądarki.

Uszkodzony plik ustawień program odkłada obok jako `gui.uszkodzony.json` i zaczyna od domyślnych.
Klucz jest zapisany zwykłym tekstem w `%APPDATA%\modnet\gui.json` (Linux: `~/.config/modnet/gui.json`)
i trafia tylko do `api.nexusmods.com`. Innych modów wymaganych przez autora program nie pobiera, tylko je wypisuje.

### Zestawy

„Nowy zestaw” w zakładce „Moje mody” zapamiętuje włączone mody, np. „Do grania online” i „Pełny”. Kliknięcie
zestawu włącza jego mody, a resztę wyłącza. Nowo zainstalowany mod dołącza do używanego zestawu.
Po ręcznym włączeniu lub wyłączeniu moda pojawia się „Zapisz zmiany”; bez tego zestaw zostaje, jaki był.

## Sieć NotVanilla

Jest **domyślnie wyłączona**. Po włączeniu w zakładce „Szukaj modów” pojawiają się mody opublikowane
przez użytkowników, a w zakładce „Udostępnianie” można opublikować własny.

- **Prywatność.** Osoby pobierające i wysyłające ten sam plik widzą nawzajem swój adres IP, a przekaźniki
  widzą IP i wybraną grę. Wyszukiwane słowa nie opuszczają komputera.
- **Bezpieczeństwo.** Nikt nie sprawdza modów przed publikacją. Podpis potwierdza tylko, że wpis pochodzi od
  właściciela danego klucza, a nie że mod jest bezpieczny. Program zawsze pyta przed instalacją, a aktualizację
  przyjmuje tylko od tego samego wydawcy. Niechcianego wydawcę można ukryć.
- **Dostępność.** Plik da się pobrać, gdy ktoś, kto go ma, jest akurat w sieci. Autor powinien więc zostawić
  NotVanilla włączony.
- **Najpierw od graczy.** Loadery z GitHuba i mody z GameBanany program pobiera najpierw od osób, które już je
  mają, a ze strony dopiero wtedy, gdy nikogo nie znajdzie (do kilkunastu sekund na próbę). Suma kontrolna pochodzi
  zawsze od źródła, więc podmieniony plik zostanie odrzucony. Po pobraniu plik jest wysyłany dalej, jeśli
  udostępnianie jest włączone (włącza się razem z siecią). Ogłoszenie pliku jest podpisane jednorazowym kluczem.
  Wyjątki: Nexus Mods nie podaje sumy kontrolnej, a Script Hook V, Script Hook RDR2 i LML pobiera się ręcznie
  ze stron autorów. Sam spis modów i sumy nadal pochodzą z serwisów.
- **Popularne loadery.** Przełącznik w zakładce „Udostępnianie” pobiera od autorów loadery z wolną licencją (m.in.
  Ultimate ASI Loader, CLEO 5, Mod Loader, ScriptHookVDotNet, RED4ext, Cyber Engine Tweaks) i wysyła je innym,
  nawet jeśli sam ich nie używasz. Nie obejmuje programów, których autorzy nie pozwalają rozdawać kopii.
- **Za routerem.** Gdy obie osoby mają zamknięte porty, połączenie może się nie udać. Pomaga UPnP w ustawieniach.
- **Klucz wydawcy** leży w `%APPDATA%\modnet\nostr.key` (Linux: `~/.config/modnet/nostr.key`).
  Zrób kopię: bez niego nie wydasz aktualizacji. Kto go zdobędzie, może publikować jako Ty.
- **Wycofanie publikacji** to prośba, którą przekaźnik może zignorować. Kto ma plik, może go nadal udostępniać.

- **Zestawy i oceny graczy.** Zestaw modów można opublikować, a zainstalowany mod ocenić („Działa” lub „Nie działa”).
  Jedno i drugie jest publiczne i podpisane kluczem wydawcy. Przy ocenie zapisuje się skrót programu gry,
  żeby było widać, czy mod działa z tą samą wersją. Oceny nie są zabezpieczone przed zakładaniem wielu kluczy.

Wpisy to torrenty według NIP-35 (rodzaj 2003) z dodatkowym znacznikiem `modnet`, a ogłoszenia kopii plików
to opisy według NIP-94 (rodzaj 1063). Zestawy i oceny mają rodzaj 30078 (NIP-78). Listę przekaźników zmienia się
w ustawieniach. Publikować można tylko własne mody albo takie, na które autor się zgodził.

## Uruchomienie w terminalu

```sh
cargo build --release
target/release/nv games
```

Inny folder na wyniki kompilacji można ustawić w `.cargo/config.toml` (`[build] target-dir`).
Ten plik jest tylko na Twoim komputerze i nie trafia do repozytorium.

### Przed upublicznieniem

`scripts\build-windows.ps1` usuwa z programów ścieżki i nazwę użytkownika tego komputera, a gdy jakieś zostaną,
nie kopiuje programu do `dist`. Pliki i całą historię gita pod kątem kluczy, maili i ścieżek sprawdza:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\check-public.ps1
```

## Polecenia

| Polecenie | Działanie |
|---|---|
| `nv games` | obsługiwane gry i te wykryte w Steam |
| `nv create MOD` | robi paczkę ze zwykłego moda |
| `nv check PACZKA` | sprawdza paczkę |
| `nv install PACZKA` | instaluje lub aktualizuje mod (`--dry-run`, `--overwrite`, `--yes`, `--no-addons`) |
| `nv remove ID` | usuwa mod i przywraca pliki |
| `nv list` / `status` / `repair` | lista modów, kontrola plików, naprawa |
| `nv off` / `on` | wyłącza mody przed grą online i włącza z powrotem |
| `nv off ID` / `on ID` | wyłącza lub włącza jeden mod |
| `nv addon` | lista dodatków do gry |
| `nv addon ID` | instaluje lub aktualizuje dodatek (`--file PLIK` dla pobranego ręcznie) |
| `nv sets` | lista zestawów; `new`, `use`, `save`, `rename` i `delete` nimi zarządzają |
| `nv raise ID` | daje modowi pierwszeństwo, gdy kilka zmienia te same pliki |

Grę wybiera się opcją `--game gta4` albo `--path "folder gry"`. Gry spoza Steama wymagają `--path`.

## Obsługiwane gry

- Half-Life, GTA III, Vice City, San Andreas, IV, V Legacy, V Enhanced, RDR 2 i Cyberpunk 2077,
- Skyrim Special Edition (SKSE), Fallout 4 (F4SE), Fallout: New Vegas (xNVSE) i Starfield (SFSE),
- Stardew Valley (SMAPI), Valheim i Lethal Company (BepInEx), Palworld (UE4SS),
- ASTRONEER (UE4SS i AutoIntegrator), Schedule I (MelonLoader), Gothic II, Need for Speed Unbound (Frosty Mod Manager),
- Resident Evil 2 i 4 (REFramework),
- The Last of Us Part I (Endure and Survive),
- Wiedźmin 3, Hogwarts Legacy, S.T.A.L.K.E.R. 2 i Mafia: The Old Country.

Wszystkie gry poza pierwszym punktem sprawdzono tylko na sztucznych folderach, a nie na prawdziwej grze.

Część gier pomija mody bez zmiany w ich plikach. Program robi to sam przy instalacji:

| Gra | Co zmienia |
| --- | --- |
| Skyrim, Fallout 4, New Vegas, Starfield | wpisuje wtyczki na listę `plugins.txt` |
| Fallout 4, New Vegas, Starfield | włącza w INI wczytywanie luźnych plików |
| Wiedźmin 3 (wersja 4.x) | dopisuje menu modów do `dx11filelist.txt` i `dx12filelist.txt` |
| Resident Evil 2 i 4 | włącza w REFramework podmianę plików z folderu `natives` |
| Stardew Valley | kopiuje `Stardew Valley.deps.json` dla SMAPI, jak jego instalator |
| Wiedźmin 3 | dopisuje klawisze modów do `input.settings` i łączy skrypty zmieniane przez kilka modów |
| GTA V Legacy i Enhanced | zapisuje listę dodatków `newmods/common/data/dlclist.xml` |
| ASTRONEER | usuwa plik `999-AstroModIntegrator_P.pak`, gdy nie działa żaden mod |
| Need for Speed Unbound | wpisuje mody do zestawu `NotVanilla` w ustawieniach Frosty (`%LOCALAPPDATA%\Frosty`) |

Wpisy na listach i kopie znikają razem z modami. Ustawienia INI zostają, bo bez plików modów nic nie zmieniają.
Wiedźmin 3: mody sprzed wersji Remastered (5.x, wrzesień 2026) mogą w niej nie działać.
Schedule I: program wybiera z archiwum pliki dla zainstalowanej odmiany gry (IL2CPP albo Mono), jeśli autor podał ją w nazwie.
ASTRONEER: AutoIntegrator sam aktualizuje swój program łączący mody z GitHuba autora.
Gothic II: poprawkę Union trzeba włączyć w Warsztacie Steam, a duże modyfikacje (`.mod`) uruchamia się przez `GothicStarter.exe`.
Need for Speed Unbound: mody działają tylko w Windows. Klucz do gry pobiera się ze strony Nexus Mods, a grę wybiera w oknie Frosty przy każdym starcie. Folder `ModData` z połączonymi modami zostaje w grze, dopóki się go nie usunie; bez Frosty gra go nie czyta.
Resident Evil: mody w postaci plików `.pak` trzeba na razie wgrać ręcznie.
The Last of Us Part I: szczegóły niżej.

Profile są w `crates/core/profiles`. Własny profil (plik `.toml` w tym samym formacie)
wczytuje opcja `--profiles FOLDER`.

### Skrypty Wiedźmina 3

Gdy kilka modów zmienia ten sam plik `.ws`, gra wczytuje tylko jeden z nich. Program porównuje każdy z oryginałem
z `content/content0/scripts` i składa zmiany w `mods/mod0000_NotVanilla`, który gra wczytuje przed innymi modami.
Bierze pod uwagę też mody dodane ręcznie i kolejność z `mods.settings`.

- Zmiany w tym samym miejscu albo w sąsiednich liniach to konflikt. Działa wtedy wersja ważniejszego moda,
  a „Gra nie działa” wymienia pliki i mody. Program nie zgaduje, bo zły skrypt zatrzymuje całą grę.
- Skrypty połączone już programem Script Merger zostawia w spokoju.
- Po aktualizacji gry, zmianie modów albo ich wyłączeniu pliki powstają od nowa lub znikają. Ręczne poprawki
  trafiają wtedy do `.modnet/saved`.
- Mod napisany do starszej wersji gry może cofać jej nowsze zmiany, tak samo jak bez łączenia.
- Plików w archiwach (`.bundle`), np. XML, program nie łączy.

Łączenie sprawdzono na prawdziwych skryptach gry, ale nie w uruchomionej grze.

### The Last of Us Part I

Opisy modów każą usuwać `bin.psarc` albo rozpakowywać kilkanaście gigabajtów archiwów. Program tego nie robi.
Instaluje loader [Endure and Survive](https://github.com/mwith77/Endure-and-Survive), a podmiany (`bin/dc1`, `actor97`,
`pak68.txt` itd.) układa w `Mods/Loose Files/<mod>`. Loader nakłada je przy starcie, a archiwa gry zostają nietknięte.

- Archiwa `.psarc` i wtyczki `.asi` trafiają do `Mods`. Filmy (`.bk2`) i nagrania z `speech1` i `tts1` gra czyta prosto
  z dysku, więc te pliki program podmienia i zachowuje oryginał.
- Autor loadera sprawdzał go z wersją gry 1.1.5.0 ze Steama. W 1.0.1.0 nie ma funkcji, której loader używa do podmian
  i archiwów, więc przy starszej grze program ostrzega, że mod może się nie wczytać.
- Mody z całym folderem `bin` pochodzą z konkretnej wersji gry i po jej aktualizacji mogą psuć grę. Gdy ten sam plik
  zmienia kilka modów, wygrywa późniejszy na liście `Mods/Endure and Survive - Universal Mod Loader/loadorder.txt`.
- Mody w postaci zmienionego `tlou-i.exe`, instalatora, zapisów albo `screeninfo.cfg` program pomija.

Rozkładanie plików sprawdzono na spisach zawartości 192 modów z Nexus Mods, ale nie w uruchomionej grze.

### Archiwa IMG

Luźne modele i tekstury (np. `infernus.wft`) trafiają do wnętrza archiwum IMG, w którym gra ma plik o tej nazwie.
Obsługiwane są archiwa GTA III, Vice City, San Andreas i IV. Program dopisuje pliki na końcu archiwum i zmienia
tylko jego spis, a po usunięciu moda przywraca archiwum co do bajtu. Klucz do spisu GTA IV odczytuje z `GTAIV.exe`
w Twojej grze.

Na prawdziwych plikach sprawdzono GTA IV; formaty starszych części tylko na archiwach zbudowanych w testach.
Nowe auto, które nie podmienia istniejącego, wymaga jeszcze ręcznych wpisów w plikach gry.

### Nowe auta w GTA V

Auto dodawane jako osobny dodatek (`dlc.rpf`) trafia do `update/x64/dlcpacks`. Gra wczyta je dopiero, gdy jest
na liście `dlclist.xml`, a ta leży w zaszyfrowanym `update.rpf`. Program nie zmienia archiwów RPF. Zapisuje pełną
listę obok, a podaje ją grze wtyczka [RageOpenV](https://github.com/Chiheb-Bacha/RageOpenV), instalowana z ASI Loaderem.

- Lista powstaje z folderów dodatków gry i modów. Po aktualizacji gry otwórz NotVanilla przed graniem, bo nowe
  dodatki Rockstar też muszą się na niej znaleźć.
- Listę przygotowaną samodzielnie program tylko uzupełnia, a po usunięciu moda zabiera swoje wpisy.
- RageOpenV zastępuje OpenIV.asi i OpenRPF.asi; nie mogą działać razem.
- W launcherze Rockstar trzeba wyłączyć BattlEye. Przy wielu dodatkach gra może potrzebować większych limitów (`gameconfig`).
- Podmiany plików wewnątrz RPF (np. `.yft` zamiast auta z gry) nadal trzeba robić w OpenIV.

Kolejność wpisów porównano z prawdziwymi listami obu wersji gry, ale samej gry nie uruchamiano.

## Mody z internetu

Kreator obsługuje wszystkie powyższe gry. Najlepiej sprawdzony jest Half-Life; w pozostałych rozpoznaje
typowe układy (np. `scripts`, `modloader`, `lml`, `archive/pc/mod`) i dodatki, których mod wymaga.

```sh
nv --game half-life create pobrany-mod.zip
nv --game half-life install ID-WERSJA.zip
```

Kreator sam rozkłada mapy, modele, dźwięki, skórki graczy, niebo i samodzielne mody
(foldery z `liblist.gam`). Pliki, których nie rozpozna, wypisuje i pomija. Nie dołącza
programów `.exe`, ustawień gracza ani plików innych gier.

- Działają foldery oraz archiwa ZIP, 7z i RAR (bez hasła).
- Gdy archiwum ma warianty, pomiń zbędny: `--exclude "FOLDER"`, albo wybierz jeden: `--from "FOLDER"`.
- Kreator dla własnego profilu gry wymaga sekcji `[layout]` w jej profilu (wzór: `half-life.toml`),
  a wyszukiwarka dodatkowo `gamebanana_id` lub `nexus`. Dodatki opisuje sekcja `[[addons]]` (wzór: `cyberpunk2077.toml`).
  Gry, w których loader nakłada pliki z osobnego folderu moda, opisuje `[layout.overrides]` (wzór: `tlou1.toml`).

## Paczka moda

Folder lub ZIP z plikiem `mod.toml`. Opisany przykład: `examples/przykladowy-mod`.
Paczka nie może uruchamiać skryptów instalacyjnych.

## Jak działa cofanie

Program trzyma swoje dane w folderze `.modnet` w grze: oryginały, treści modów i `state.json`.
**Nie usuwaj go, dopóki mody są zainstalowane**, bo zawiera kopie oryginalnych plików.
Przerwana operacja jest wycofywana przy następnym uruchomieniu. Pliki zmienione przez gracza
trafiają przy odinstalowaniu do `.modnet/saved`.

## Bezpieczeństwo

Paczka nie zapisze niczego poza folderem gry ani nie podmieni jej plików EXE. Nie chroni to jednak
przed samym modem: pliki ASI, DLL i skrypty mają po uruchomieniu gry pełny dostęp do komputera.

Dane z sieci NotVanilla są sprawdzane przed użyciem: podpis wpisu, nazwa, rozmiar i liczba plików. Torrent musi
zawierać dokładnie jeden plik o zapowiedzianym rozmiarze, a paczka ten sam identyfikator i wersję co wpis.

## Testy

```sh
cargo test
cargo clippy --all-targets
cargo clippy --all-targets --target x86_64-pc-windows-gnu
```

Testy sieci działają w całości na jednym komputerze i niczego nie publikują. Czy domyślne przekaźniki
odpowiadają, sprawdza `cargo test -p modnet-net -- --ignored --nocapture` (tylko odczyt).

Test na prawdziwych modach z internetu uruchamia się ręcznie i **tylko na kopii gry**:

```sh
MODNET_LIVE_GAME=/kopia/Half-Life cargo test -p modnet-catalog --test live -- --ignored --nocapture
```
