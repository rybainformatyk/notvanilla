# Wysyła obecny commit do publicznego repozytorium: bez prywatnej historii i bez folderu dist.
# Użycie: powershell -ExecutionPolicy Bypass -File scripts\publish.ps1 -Message "Co nowego" [-Tag v0.1.0]
param([Parameter(Mandatory)][string]$Message, [string]$Tag)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)

function Invoke-Git {
    $output = & git @args
    if ($LASTEXITCODE -ne 0) { throw "git $($args[0]) nie powiodło się" }
    $output
}

if (Invoke-Git status --porcelain) { throw 'Najpierw zapisz zmiany w commicie.' }
if ((Invoke-Git remote) -notcontains 'public') { throw 'Brak zdalnego repozytorium o nazwie public.' }
Invoke-Git fetch --quiet public

# Osobny indeks, żeby nie ruszać plików w folderze projektu.
$env:GIT_INDEX_FILE = Join-Path (Invoke-Git rev-parse --absolute-git-dir) 'index-public'
try {
    Invoke-Git read-tree HEAD
    Invoke-Git rm -r --cached --quiet --ignore-unmatch dist
    $tree = Invoke-Git write-tree
}
finally {
    Remove-Item -LiteralPath $env:GIT_INDEX_FILE -ErrorAction SilentlyContinue
    Remove-Item Env:GIT_INDEX_FILE
}

$parent = @(Invoke-Git for-each-ref '--format=%(objectname)' refs/remotes/public/main)
$parents = @($parent | Where-Object { $_ } | ForEach-Object { '-p'; $_ })
$commit = Invoke-Git commit-tree $tree @parents -m $Message
Invoke-Git update-ref refs/heads/publiczne $commit

& powershell -NoProfile -ExecutionPolicy Bypass -File scripts\check-public.ps1 -Ref publiczne
if ($LASTEXITCODE -ne 0) { throw 'Nic nie wysłano: kontrola znalazła prywatne dane.' }

Invoke-Git push public "${commit}:refs/heads/main"
if ($Tag) { Invoke-Git push public "${commit}:refs/tags/$Tag" }
