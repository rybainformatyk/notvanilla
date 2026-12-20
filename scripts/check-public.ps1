# Szuka w plikach i całej historii gita danych, których nie wolno upublicznić.
# Użycie: powershell -ExecutionPolicy Bypass -File scripts\check-public.ps1 [-Ref GAŁĄŹ]
param([string]$Ref = '--all')
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)

$user = [regex]::Escape($env:USERNAME)
$patterns = @(
    "[\\/]users[\\/]+$user[\\/]"
    "/home/$user/"
    'nsec1[02-9ac-hj-np-z]{58}'
    'gh[opsu]_[a-z0-9]{30}'
    'github_pat_[a-z0-9_]{30}'
    'BEGIN [A-Z ]*PRIVATE KEY-----[[:space:]]*$'
    '[a-z0-9._-]+@(gmail|outlook|hotmail|wp|o2|interia|onet)\.'
)
$names = '(^|/)(\.env[^/]*|nostr\.key|gui\.json|[^/]*\.(pem|pfx|key))$'

$found = @()
foreach ($commit in git rev-list $Ref) {
    $found += git grep -a -i -l -E ($patterns -join '|') $commit
    $found += git ls-tree -r --name-only $commit | Where-Object { $_ -match $names } |
        ForEach-Object { "${commit}:$_" }
}
$found += git log $Ref '--format=%ae%n%ce' | Sort-Object -Unique |
    Where-Object { $_ -notmatch '@users\.noreply\.github\.com$' } | ForEach-Object { "autor commita: $_" }

if ($found) {
    $found | Sort-Object -Unique | Select-Object -First 40 | Write-Host
    Write-Host "Nie publikuj tego repozytorium: znalezione miejsca: $(@($found).Count)"
    exit 1
}
Write-Host 'Nie znaleziono prywatnych danych.'
