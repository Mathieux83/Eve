<#
.SYNOPSIS
  Desinstalle les services Windows Eve et leurs regles de pare-feu.
.DESCRIPTION
  Les donnees (ProgramData\Eve), le canal executeur
  (C:\Users\Public\eve-chat par defaut) et les binaires sont
  conserves par defaut ; -RemoveData / -RemoveBinaries pour les
  supprimer aussi. Toutes les regles Eve* (Tailscale) sont
  supprimees, quels que soient les ports d'installation.
  Jonction/symlink sur les dossiers a supprimer (ou un enfant)
  refuse avant toute suppression recursive, et dossier
  d'installation jonction refuse avant tout usage de nssm.exe.
  Des qu'une suppression recursive est demandee (-RemoveData
  ou -RemoveBinaries), -InstallDir et -DataRoot identiques ou
  imbriques sont refuses en preflight, aussi en -WhatIf :
  supprimer l'un ne doit pas emporter l'autre.
  Lancer en administrateur. -WhatIf affiche le plan.
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [string]$InstallDir = 'C:\Program Files\Eve',
    [string]$DataRoot = 'C:\ProgramData\Eve',
    [ValidateRange(1, 65535)][int]$ChatPort = 8765,
    [ValidateRange(1, 65535)][int]$WebPort = 8766,
    [switch]$RemoveData,
    [switch]$RemoveBinaries
)
$ErrorActionPreference = 'Stop'
# Chemin absolu : %VAR% expanses (variable inconnue = refus, pas
# un dossier litteral %VAR%), ~ depuis le profil. Seules les
# formes lecteur absolu (C:\ ou C:/) et UNC (\\ ou //) sont
# absolues telles quelles ; la forme drive-relative C:relatif
# (relative au dossier courant du lecteur C:, que .NET dit
# "rooted") est refusee explicitement plutot que resolue en
# silence ; tout le reste est resolu depuis le dossier courant
# PowerShell (pas le cwd .NET, qui peut diverger). Tout ce qui
# est supprime recursivement doit etre absolu, sinon un relatif
# resoudrait depuis le dossier courant et la suppression
# emporterait le mauvais arbre.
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
# Dossiers a supprimer disjoints : aucun ne doit etre identique
# a un autre ni le contenir / etre contenu par lui, sinon la
# suppression recursive (-RemoveData / -RemoveBinaries) de l'un
# emporterait l'autre arbre au passage, sans retour. Preflight
# lecture seule, valide aussi en -WhatIf, sur les chemins deja
# absolutises par Resolve-EvePath : comparaison insensible a la
# casse, separateurs normalises, frontiere de segment exigee
# (C:\Eve et C:\EveData sont freres, pas imbriques). $Dirs :
# paires @('libelle parametre', chemin).
function Assert-EveDirsDisjoint([array]$Dirs) {
    $normalized = @()
    foreach ($dir in $Dirs) {
        $path = $dir[1].Replace('/', '\').TrimEnd('\')
        if ($path -match '^[A-Za-z]:$') { $path += '\' }
        $normalized += , @($dir[0], $path)
    }
    for ($i = 0; $i -lt $normalized.Count; $i++) {
        for ($j = $i + 1; $j -lt $normalized.Count; $j++) {
            $a = $normalized[$i]; $b = $normalized[$j]
            if ($a[1] -ieq $b[1]) {
                throw "Dossiers geres identiques refuses : $($a[0]) et $($b[0]) designent le meme dossier ($($a[1])) ; choisir des dossiers distincts et freres, aucun dans l'autre."
            }
            $aPrefix = if ($a[1].EndsWith('\')) { $a[1] } else { "$($a[1])\" }
            $bPrefix = if ($b[1].EndsWith('\')) { $b[1] } else { "$($b[1])\" }
            if ($b[1].StartsWith($aPrefix,
                    [StringComparison]::OrdinalIgnoreCase)) {
                throw "Dossiers geres imbriques refuses : $($b[0]) ($($b[1])) est dans $($a[0]) ($($a[1])) ; choisir des dossiers distincts et freres, aucun dans l'autre."
            }
            if ($a[1].StartsWith($bPrefix,
                    [StringComparison]::OrdinalIgnoreCase)) {
                throw "Dossiers geres imbriques refuses : $($a[0]) ($($a[1])) est dans $($b[0]) ($($b[1])) ; choisir des dossiers distincts et freres, aucun dans l'autre."
            }
        }
    }
}

# Point de reparse (jonction/symlink) : jamais suivi avant une
# suppression recursive -- Remove-Item -Recurse le traverserait
# et supprimerait l'arbre cible, hors des dossiers demandes.
function Assert-EveNoReparsePoint([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if ($item -and ($item.Attributes -band
            [IO.FileAttributes]::ReparsePoint)) {
        throw "Point de reparse refuse (jonction/symlink) : $Path -- supprimer le lien et relancer, aucun suivi vers la cible."
    }
}

# Descendants sans jamais descendre dans un reparse point.
function Get-EveDescendants([string]$Dir) {
    $result = @()
    $stack = @($Dir)
    while ($stack.Count -gt 0) {
        $current = $stack[$stack.Count - 1]
        if ($stack.Count -eq 1) { $stack = @() }
        else { $stack = @($stack[0..($stack.Count - 2)]) }
        try {
            $children = @(Get-ChildItem -LiteralPath $current -Force -ErrorAction Stop)
        } catch {
            throw "Arbre illisible, refus avant ecriture : $current ($($_.Exception.Message))"
        }
        foreach ($child in $children) {
            if ($child.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw "Point de reparse refuse dans l'arbre (jonction/symlink) : $($child.FullName) -- supprimer le lien et relancer."
            }
            $result += $child
            if ($child.PSIsContainer) { $stack += $child.FullName }
        }
    }
    return $result
}

# Preflight lecture seule : cible absente = rien a verifier ;
# presente = dossier reel et aucun reparse point descendant.
# -AllowUnreadable : plan -WhatIf sans droits de lecture,
# controle strict a l'execution reelle.
function Assert-EveDirTreeSafe([string]$Dir, [switch]$AllowUnreadable) {
    $item = Get-Item -LiteralPath $Dir -Force -ErrorAction SilentlyContinue
    if (-not $item) { return }
    Assert-EveNoReparsePoint $Dir
    if (-not $item.PSIsContainer) {
        throw "Existe deja et n'est pas un dossier : $Dir"
    }
    try {
        [void](Get-EveDescendants $Dir)
    } catch {
        if ($AllowUnreadable -and
                $_.Exception.Message -match '^Arbre illisible') {
            Write-Warning "arbre non verifiable en lecture ($Dir) : controle strict a l'execution reelle."
            return
        }
        throw
    }
}
# Absolutises avant tout usage, surtout avant les Remove-Item.
$InstallDir = Resolve-EvePath $InstallDir
$DataRoot = Resolve-EvePath $DataRoot
# Overlap refuse des qu'une suppression recursive est demandee :
# -DataRoot identique/ancetre/descendant de -InstallDir ferait
# supprimer l'autre arbre au passage. Sans -RemoveData ni
# -RemoveBinaries, aucun des deux n'est touche : pas de refus.
if ($RemoveData -or $RemoveBinaries) {
    Assert-EveDirsDisjoint @(
        @('-InstallDir', $InstallDir),
        @('-DataRoot', $DataRoot))
}
# Preflight lecture seule avant toute suppression (services
# compris, valide aussi en -WhatIf) : un arbre a supprimer
# contenant une jonction ne doit jamais etre suivi.
Assert-EveNoReparsePoint $InstallDir
if ($RemoveData) { Assert-EveDirTreeSafe $DataRoot -AllowUnreadable:$WhatIfPreference }
if ($RemoveBinaries) { Assert-EveDirTreeSafe $InstallDir -AllowUnreadable:$WhatIfPreference }
$services = @('EveChatServer', 'EveConsoleWeb')
function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    ([Security.Principal.WindowsPrincipal]$id).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
}
if (-not $WhatIfPreference -and -not (Test-Admin)) {
    throw 'Lancer ce script en administrateur.'
}
function Invoke-Native([string]$Label, [string]$FilePath, [string[]]$Arguments) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $output = & $FilePath @Arguments 2>&1 | Out-String
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previous
    }
    if ($code -ne 0) {
        throw "$Label a echoue (exit $code) : $($output.Trim())"
    }
}
function Invoke-Step([string]$Label, [scriptblock]$Action) {
    if ($PSCmdlet.ShouldProcess($Label, 'executer')) {
        Write-Host "[uninstall] $Label"; & $Action
    } else { Write-Host "[plan] $Label" }
}
$nssm = Join-Path $InstallDir 'nssm.exe'
foreach ($name in $services) {
    if (Get-Service $name -ErrorAction SilentlyContinue) {
        Invoke-Step "arreter et supprimer le service $name" {
            Stop-Service $name -Force -ErrorAction SilentlyContinue
            if (Test-Path $nssm) {
                Invoke-Native "nssm remove $name" $nssm @('remove', $name, 'confirm')
            } else {
                Invoke-Native "sc delete $name" 'sc.exe' @('delete', $name)
            }
        }
    } else {
        Write-Host "[uninstall] service $name absent, rien a faire"
    }
}
Invoke-Step 'supprimer les regles de pare-feu Eve* (Tailscale)' {
    Get-NetFirewallRule -ErrorAction SilentlyContinue |
        Where-Object { $_.DisplayName -like 'Eve* (Tailscale)' } |
        Remove-NetFirewallRule
}
if ($RemoveData) {
    Invoke-Step "supprimer les donnees $DataRoot" {
        Assert-EveDirTreeSafe $DataRoot
        Remove-Item $DataRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
} else {
    Write-Host "[uninstall] donnees conservees : $DataRoot"
}
if ($RemoveBinaries) {
    Invoke-Step "supprimer les binaires $InstallDir" {
        Assert-EveDirTreeSafe $InstallDir
        Remove-Item $InstallDir -Recurse -Force -ErrorAction SilentlyContinue
    }
} else {
    Write-Host "[uninstall] binaires conserves : $InstallDir"
}
