<#
.SYNOPSIS
  Eve Run (legacy) : executeur visible de commandes dans un terminal.
.DESCRIPTION
  Surveille commands.jsonl dans -BaseDir (defaut EVE_CHAT_DIR,
  sinon C:\Users\Public\eve-chat), execute chaque commande recue
  en l'affichant, ecrit results\<id>.txt et results\<id>.exit.
  Claim atomique partage avec Eve Console (anti-doublon) et
  battement eve-run.alive. Ctrl+C pour arreter.
  L'executeur principal actuel est l'app Eve Console ; ce script
  reste le repli manuel lance par la fonction de profil eve-run.
  Jonction/symlink sur le dossier, results ou commands.jsonl
  refuse avant creation et avant toute execution.
#>
param(
    [string]$BaseDir = ''
)
$ErrorActionPreference = 'Continue'
# Chemin absolu : %VAR% expanses (variable inconnue = refus, pas
# un dossier litteral %VAR%), ~ depuis le profil. Seules les
# formes lecteur absolu (C:\ ou C:/) et UNC (\\ ou //) sont
# absolues telles quelles ; la forme drive-relative C:relatif
# (relative au dossier courant du lecteur C:, que .NET dit
# "rooted") est refusee explicitement plutot que resolue en
# silence ; tout le reste est resolu depuis le dossier courant
# PowerShell (pas le cwd .NET, qui peut diverger). Tout ce qui
# est pose (ACL, environnement, config de service, profil) doit
# etre absolu, sinon le consommateur (service, app relancee
# depuis un autre dossier) resoudrait autrement.
function Resolve-EvePath([string]$Path) {
    if ([string]::IsNullOrWhiteSpace($Path)) { throw 'Chemin vide refuse.' }
    $expanded = [Environment]::ExpandEnvironmentVariables($Path.Trim())
    if ($expanded -match '%[^%]+%') {
        throw "Variable d'environnement inconnue dans le chemin : $Path"
    }
    if ($expanded -eq '~') { $expanded = $HOME }
    elseif ($expanded.StartsWith('~\') -or $expanded.StartsWith('~/')) {
        $expanded = Join-Path $HOME $expanded.Substring(2)
    }
    if ($expanded -match '^[A-Za-z]:(?![\\/])') {
        throw "Chemin drive-relatif refuse : $Path (forme C:relatif ambigue ; donner C:\... ou un relatif sans lecteur)."
    }
    if ($expanded -match '^[A-Za-z]:[\\/]' -or
            $expanded.StartsWith('\\') -or $expanded.StartsWith('//')) {
        return [IO.Path]::GetFullPath($expanded)
    }
    return [IO.Path]::GetFullPath((Join-Path (Get-Location).Path $expanded))
}
# Point de reparse (jonction/symlink) : jamais suivi, sinon les
# commandes executees viendraient d'un autre arbre.
function Assert-EveNoReparsePoint([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if ($item -and ($item.Attributes -band
            [IO.FileAttributes]::ReparsePoint)) {
        throw "Point de reparse refuse (jonction/symlink) : $Path -- supprimer le lien et relancer, aucun suivi vers la cible."
    }
}
if ([string]::IsNullOrWhiteSpace($BaseDir)) {
    $BaseDir = if (-not [string]::IsNullOrWhiteSpace($env:EVE_CHAT_DIR)) {
        $env:EVE_CHAT_DIR } else { 'C:\Users\Public\eve-chat' }
}
# Absolu : la boucle fait Set-Location sur le cwd des commandes,
# un BaseDir relatif pointerait ensuite ailleurs.
$BaseDir = Resolve-EvePath $BaseDir
$cmdFile = Join-Path $BaseDir 'commands.jsonl'
$resDir = Join-Path $BaseDir 'results'
Assert-EveNoReparsePoint $BaseDir
Assert-EveNoReparsePoint $resDir
Assert-EveNoReparsePoint $cmdFile
New-Item -ItemType Directory -Force -Path $resDir | Out-Null
if (-not (Test-Path $cmdFile)) { New-Item -ItemType File -Path $cmdFile | Out-Null }

$Host.UI.RawUI.WindowTitle = 'Eve Run - commandes Eve'
Write-Host ''
Write-Host '  Eve Run est actif.' -ForegroundColor Green
Write-Host "  Dossier surveille : $BaseDir"
Write-Host '  Laisse ce terminal ouvert. Ctrl+C pour arreter.'
Write-Host ''

# Ne pas rejouer les anciennes commandes au demarrage.
$seen = @(Get-Content $cmdFile -Encoding UTF8 -ErrorAction SilentlyContinue).Count
while ($true) {
    try {
        [IO.File]::WriteAllText((Join-Path $BaseDir 'eve-run.alive'), "$PID")
    } catch { }
    Start-Sleep -Milliseconds 700
    $lines = @(Get-Content $cmdFile -Encoding UTF8 -ErrorAction SilentlyContinue)
    if ($lines.Count -le $seen) { continue }
    for ($i = $seen; $i -lt $lines.Count; $i++) {
        $raw = $lines[$i]
        if ([string]::IsNullOrWhiteSpace($raw)) { continue }
        try { $obj = $raw | ConvertFrom-Json } catch { continue }
        $id = $obj.id
        $cmd = $obj.cmd
        if (-not $id -or -not $cmd) { continue }
        $outFile = Join-Path $resDir "$id.txt"
        $exitFile = Join-Path $resDir "$id.exit"
        $claimFile = Join-Path $resDir "$id.claim"
        if (Test-Path $exitFile) { continue }
        try {
            $fs = [IO.File]::Open($claimFile, [IO.FileMode]::CreateNew)
            $bytes = [Text.Encoding]::UTF8.GetBytes("$PID")
            $fs.Write($bytes, 0, $bytes.Length)
            $fs.Close()
        } catch { continue }
        $stamp = Get-Date -Format 'HH:mm:ss'
        Write-Host ''
        Write-Host "[$stamp] Eve > $cmd" -ForegroundColor Cyan
        Write-Host '------------------------------------------------'
        $sw = [Diagnostics.Stopwatch]::StartNew()
        try {
            if ($obj.cwd) { Set-Location $obj.cwd }
            Invoke-Expression $cmd 2>&1 | Tee-Object -FilePath $outFile
            $code = $LASTEXITCODE
            if ($null -eq $code) { $code = 0 }
        } catch {
            $_ | Out-String | Tee-Object -FilePath $outFile -Append
            $code = 1
        }
        $sw.Stop()
        [IO.File]::WriteAllText($exitFile, "$code", (New-Object Text.UTF8Encoding $false))
        Write-Host '------------------------------------------------'
        Write-Host ("[exit $code en {0:n1}s]" -f $sw.Elapsed.TotalSeconds) -ForegroundColor DarkGray
    }
    $seen = $lines.Count
}
