# Buduje NotVanilla i kopiuje gotowe programy do folderu dist w projekcie.
# Użycie: powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
$ErrorActionPreference = 'Stop'

$project = Split-Path -Parent $PSScriptRoot
$userHome = [Environment]::GetFolderPath('UserProfile')
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $userHome '.cargo' }
$shortHome = (New-Object -ComObject Scripting.FileSystemObject).GetFolder($cargoHome).ShortPath

# Kompilatory zapisują w programie ścieżki z tego komputera, razem z nazwą użytkownika.
$oldRust, $oldC = $env:CARGO_ENCODED_RUSTFLAGS, $env:CFLAGS
$env:CARGO_ENCODED_RUSTFLAGS = @(
    "--remap-path-prefix=$userHome=home"
    "--remap-path-prefix=$cargoHome=cargo"
    "--remap-path-prefix=$project=modnet"
) -join [char]0x1f
$env:CFLAGS = (@($cargoHome, $shortHome) | Where-Object { $_ -notmatch ' ' } |
    ForEach-Object { "/d1trimfile:$_\" }) -join ' '

# Szuka ścieżek w zwykłym zapisie i w UTF-16.
function Test-PrivatePath([string]$File) {
    $latin = [Text.Encoding]::GetEncoding(28591)
    $text = $latin.GetString([IO.File]::ReadAllBytes($File)).Replace('/', '\')
    foreach ($path in "$userHome\", $project) {
        $wide = $latin.GetString([Text.Encoding]::Unicode.GetBytes($path))
        foreach ($form in $path, $wide) {
            if ($text.IndexOf($form, [StringComparison]::OrdinalIgnoreCase) -ge 0) { return $true }
        }
    }
    return $false
}

Push-Location $project
try {
    cargo build --release --locked -p modnet -p modnet-gui
    if ($LASTEXITCODE -ne 0) { throw 'Kompilacja nie powiodła się.' }
    $metadata = cargo metadata --format-version 1 --no-deps --locked
    if ($LASTEXITCODE -ne 0) { throw 'Nie udało się odczytać ustawień projektu.' }
    $release = Join-Path ($metadata | ConvertFrom-Json).target_directory 'release'
}
finally {
    Pop-Location
    $env:CARGO_ENCODED_RUSTFLAGS, $env:CFLAGS = $oldRust, $oldC
}

foreach ($name in 'nv.exe', 'notvanilla.exe') {
    if (Test-PrivatePath (Join-Path $release $name)) {
        throw "$name zawiera ścieżki z tego komputera, więc nie trafi do dist."
    }
}

$dist = Join-Path $project 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null
foreach ($name in 'nv.exe', 'notvanilla.exe') {
    Copy-Item -LiteralPath (Join-Path $release $name) -Destination $dist -Force
}
Write-Host "Gotowe programy: $dist"
