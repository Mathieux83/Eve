<#
.SYNOPSIS
  Met a jour les binaires des services Eve deja installes.
.DESCRIPTION
  Arrete les services, sauvegarde chaque exe remplace avec un
  suffixe date + SHA256 affiche, copie les nouveaux binaires,
  verifie les SHA256 source/destination, redemarre et controle
  l'ecoute des ports. Chemins relatifs absolutises. Si le
  deploiement echoue apres l'arret ou la copie, les backups des
  deux binaires sont restaures avant redemarrage des services
  qui tournaient (etat initial, meme avec -NoStart), sans
  annoncer de succes. Jonction/symlink sur le dossier
  d'installation, un exe installe ou un backup refuse avant
  copie. Ports 1-65535 et distincts.
  -WhatIf affiche le plan sans rien toucher.
.EXAMPLE
  .\deploy-services.ps1 -SourceDir .\release
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [Parameter(Mandatory = $true)][string]$SourceDir,
    [string]$InstallDir = 'C:\Program Files\Eve',
    [ValidateRange(1, 65535)][int]$ChatPort = 8765,
    [ValidateRange(1, 65535)][int]$WebPort = 8766,
    [switch]$NoStart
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
# Point de reparse (jonction/symlink) : jamais suivi avant une
# ecriture ou une suppression recursive -- icacls /T et les
# copies le traversent vers un autre arbre.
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
$SourceDir = Resolve-EvePath $SourceDir
$InstallDir = Resolve-EvePath $InstallDir
if ($ChatPort -eq $WebPort) {
    throw "Ports chat et web identiques : $ChatPort"
}
$services = @('EveChatServer', 'EveConsoleWeb')
$exes = @('eve-chat-server.exe', 'eve-console.exe')
# Preflight lecture seule : jamais copier a travers une jonction.
Assert-EveDirTreeSafe $InstallDir -AllowUnreadable:$WhatIfPreference
foreach ($exe in $exes) {
    Assert-EveNoReparsePoint (Join-Path $InstallDir $exe)
    if (-not (Test-Path (Join-Path $SourceDir $exe))) {
        throw "Binaire source introuvable : $(Join-Path $SourceDir $exe)"
    }
    if (-not (Test-Path (Join-Path $InstallDir $exe))) {
        throw "Binaire installe introuvable : $(Join-Path $InstallDir $exe) (installer d'abord)"
    }
}
function Invoke-Step([string]$Label, [scriptblock]$Action) {
    if ($PSCmdlet.ShouldProcess($Label, 'executer')) {
        Write-Host "[deploy] $Label"; & $Action
    } else { Write-Host "[plan] $Label" }
}
$script:stoppedServices = @()
$script:backups = @()

# Sauvegarde d'un binaire avant ecrasement, inscrite pour rollback.
# Bak=$null : le fichier n'existait pas, le rollback le supprimera.
function Backup-EveFile([string]$Dst, [string]$Stamp) {
    if (Test-Path $Dst) {
        $bak = "$Dst.bak-$Stamp"
        Copy-Item $Dst $bak -Force
        $script:backups += @{ Dst = $Dst; Bak = $bak }
        return $bak
    }
    $script:backups += @{ Dst = $Dst; Bak = $null }
    return $null
}

# Restauration des deux binaires sauvegardes, avant tout
# redemarrage. Ne throw jamais : l'erreur d'origine reste
# l'erreur rapportee, chaque echec de restauration est un
# warning explicite.
function Restore-EveBackups {
    $list = @($script:backups)
    [array]::Reverse($list)
    foreach ($backup in $list) {
        try {
            if ($backup.Bak) {
                Write-Host "[deploy] echec : restauration de $($backup.Dst) depuis $($backup.Bak)"
                Copy-Item $backup.Bak $backup.Dst -Force
            } elseif (Test-Path $backup.Dst) {
                Write-Host "[deploy] echec : suppression du nouveau fichier $($backup.Dst) (absent avant deploiement)"
                Remove-Item $backup.Dst -Force
            }
        } catch {
            Write-Warning "restauration de $($backup.Dst) impossible : $($_.Exception.Message)"
        }
    }
    $script:backups = @()
}

function Restart-StoppedServices {
    foreach ($name in $script:stoppedServices) {
        try {
            Write-Host "[deploy] echec : redemarrage de $name (etat initial)"
            if ((Get-Service $name).Status -ne 'Running') {
                Start-Service $name
            }
            (Get-Service $name).WaitForStatus('Running', '00:00:30')
        } catch {
            Write-Warning "redemarrage de $name impossible : $($_.Exception.Message)"
        }
    }
    $script:stoppedServices = @()
}
try {
    foreach ($svc in $services) {
        $existing = Get-Service $svc -ErrorAction SilentlyContinue
        if ($existing) {
            $wasRunning = $existing.Status -eq 'Running'
            Invoke-Step "arreter $svc" {
                # Inscrit AVANT l'attente : si l'arret expire, le
                # catch sait quand meme restaurer l'etat initial.
                if ($wasRunning) { $script:stoppedServices += $svc }
                Stop-Service $svc -Force
                (Get-Service $svc).WaitForStatus('Stopped', '00:00:30')
            }
        }
    }
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
    foreach ($exe in $exes) {
        Invoke-Step "sauvegarder puis deployer $exe" {
            $dst = Join-Path $InstallDir $exe
            Assert-EveNoReparsePoint $dst
            Assert-EveNoReparsePoint "$dst.bak-$stamp"
            $bak = Backup-EveFile $dst $stamp
            Write-Host "  backup $bak sha256=$((Get-FileHash $bak -Algorithm SHA256).Hash.ToLower())"
            Copy-Item (Join-Path $SourceDir $exe) $dst -Force
            $srcHash = (Get-FileHash (Join-Path $SourceDir $exe) -Algorithm SHA256).Hash
            $dstHash = (Get-FileHash $dst -Algorithm SHA256).Hash
            if ($srcHash -ne $dstHash) { throw "SHA256 divergent pour $exe" }
            Write-Host "  deploy $exe sha256=$($dstHash.ToLower())"
        }
    }
    if (-not $NoStart) {
        foreach ($svc in $services) {
            if (Get-Service $svc -ErrorAction SilentlyContinue) {
                Invoke-Step "demarrer $svc" {
                    Start-Service $svc
                    (Get-Service $svc).WaitForStatus('Running', '00:00:30')
                }
            }
        }
        if (-not $WhatIfPreference) {
            Start-Sleep -Seconds 2
            Get-NetTCPConnection -State Listen -LocalPort $ChatPort, $WebPort `
                -ErrorAction SilentlyContinue |
                Select-Object LocalAddress, LocalPort, OwningProcess |
                Format-Table -AutoSize | Out-String | Write-Host
        }
    }
} catch {
    if (-not $WhatIfPreference) {
        if ($script:backups.Count -gt 0) {
            # Un service deja redemarre avec les nouveaux binaires
            # verrouille son exe : l'arreter avant restauration.
            foreach ($svc in $services) {
                try {
                    $existing = Get-Service $svc -ErrorAction SilentlyContinue
                    if ($existing -and $existing.Status -ne 'Stopped') {
                        Stop-Service $svc -Force
                        (Get-Service $svc).WaitForStatus('Stopped', '00:00:30')
                    }
                } catch {
                    Write-Warning "arret de $svc avant restauration impossible : $($_.Exception.Message)"
                }
            }
        }
        Restore-EveBackups
        Restart-StoppedServices
    }
    throw
}
