# Larsen : publier une version depuis ce PC.
#   .\scripts\release.ps1 0.3.2
# 1. met la version dans tauri.conf.json et Cargo.toml, commite et pousse main ;
# 2. compile et signe l'installateur Windows ici (bien plus rapide que GitHub) ;
# 3. crée la release GitHub publique avec l'installateur, sa signature et latest.json ;
#    créer la release crée le tag, qui lance la CI : elle compile Linux et l'ajoute à la même release
#    (AppImage, .deb et leur entrée dans latest.json).
# Clé de signature : %USERPROFILE%\.larsen\updater.key (+ updater-key-password.txt). Jamais dans le dépôt.
param([Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version, [switch]$DryRun) # -DryRun : compile et prépare, sans rien changer ni publier
$ErrorActionPreference = 'Stop'
$repo = 'jussetain/larsen'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
$utf8 = New-Object Text.UTF8Encoding $false

if (-not $DryRun -and (git status --porcelain)) { throw 'Des modifications ne sont pas commitées : commite-les avant de publier.' }
if (-not $DryRun -and (git tag -l "v$Version")) { throw "Le tag v$Version existe déjà." }

# 1. Version
if (-not $DryRun) {
$conf = Join-Path $root 'tauri.conf.json'
$j = [IO.File]::ReadAllText($conf) | ConvertFrom-Json; $j.version = $Version
[IO.File]::WriteAllText($conf, ($j | ConvertTo-Json -Depth 20), $utf8)
$cargo = Join-Path $root 'Cargo.toml'
$t = [IO.File]::ReadAllText($cargo)
$t = [regex]::Replace($t, '(?m)^version = "[^"]+"', "version = `"$Version`"", 1)
[IO.File]::WriteAllText($cargo, $t, $utf8)
}

# 2. Build Windows signé
$keyDir = Join-Path $env:USERPROFILE '.larsen'
$env:TAURI_SIGNING_PRIVATE_KEY = [IO.File]::ReadAllText((Join-Path $keyDir 'updater.key')).Trim()
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = [IO.File]::ReadAllText((Join-Path $keyDir 'updater-key-password.txt')).Trim()
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $root 'target' }
npx --yes @tauri-apps/cli@2.13.1 build --bundles nsis
if ($LASTEXITCODE) { throw 'Le build Windows a échoué.' }
Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY, Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD

$nsis = Join-Path $env:CARGO_TARGET_DIR 'release\bundle\nsis'
$exe = Join-Path $nsis "Larsen_${Version}_x64-setup.exe"
$sig = "$exe.sig"
if (-not (Test-Path $exe) -or -not (Test-Path $sig)) { throw "Installateur ou signature introuvable dans $nsis" }

# latest.json (Windows ; la CI y ajoute Linux)
$name = Split-Path $exe -Leaf
$latest = [ordered]@{
  version  = $Version
  notes    = "Larsen v$Version"
  pub_date = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
  platforms = [ordered]@{
    'windows-x86_64' = [ordered]@{ signature = [IO.File]::ReadAllText($sig).Trim(); url = "https://github.com/$repo/releases/download/v$Version/$name" }
  }
}
$latestPath = Join-Path $nsis 'latest.json'
[IO.File]::WriteAllText($latestPath, ($latest | ConvertTo-Json -Depth 5), $utf8)

if ($DryRun) { Write-Host "Prêt (rien publié) : $exe"; return }

# 3. Commit, push, release (crée le tag → la CI compile Linux)
git add tauri.conf.json Cargo.toml Cargo.lock
git -c user.name=Claude -c user.email=noreply@anthropic.com commit -q -m "Larsen $Version`n`nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
git push -q origin main
$sha = git rev-parse HEAD
$body = @"
**Windows** : ``Larsen_${Version}_x64-setup.exe`` (installateur, sans droits administrateur).
Windows SmartScreen peut afficher un avertissement : l'installateur n'est pas signé (« Informations complémentaires » › « Exécuter quand même »).

**Linux** : ``.AppImage`` (à rendre exécutable puis lancer) ou ``.deb`` (Debian, Ubuntu…). Ajoutés automatiquement une dizaine de minutes après la publication.
"@
gh release create "v$Version" $exe $sig $latestPath -R $repo --target $sha --title "Larsen v$Version" --notes $body
if ($LASTEXITCODE) { throw 'La création de la release a échoué.' }
git fetch -q --tags origin
Write-Host "Publié : https://github.com/$repo/releases/tag/v$Version (Windows en ligne, Linux en cours sur GitHub)"
