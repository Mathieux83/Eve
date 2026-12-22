<#
.SYNOPSIS
  Installe les services Windows Eve (chat WebSocket + console web)
  via NSSM, sous comptes virtuels NT SERVICE\<service>.
.DESCRIPTION
  Generique et idempotent : aucun nom d'utilisateur, aucune IP et
  aucun chemin personnel en dur. Sans -TailnetIp, les services
  n'ecoutent que sur 127.0.0.1 ; avec -TailnetIp (IPv4 uniquement,
  jamais 0.0.0.0 ni IPv6), ils ecoutent sur cette IP (typiquement
  l'IP Tailscale du PC) et une regle de pare-feu
  programme+port+interface Tailscale est creee, apres suppression
  des anciennes regles Eve* (Tailscale). Ports 1-65535 et distincts.
  Le canal executeur (-ExecutorDir, defaut C:\Users\Public\eve-chat,
  pose aux services via EVE_CHAT_DIR) est cree avec une ACL exacte
  reconstruite (heritage coupe, tout grant preexistant inconnu
  supprime) et owner Administrateurs pose : SYSTEM,
  Administrateurs (SID, independant de la langue), compte de
  l'app, lecture pour les comptes virtuels des services. Meme
  traitement pour data/logs, leur parent Eve (lecture/traversee
  pour l'app et les services) et le dossier d'installation
  (lecture seule pour l'app et les services). Jonction/symlink
  preexistant (dossiers cibles, results, parent Eve, enfants)
  refuse avant toute ecriture ; owner etranger corrige vers
  Administrateurs, enfants compris. Dossiers geres
  (-InstallDir/-DataDir/-LogDir/-ExecutorDir, results compris)
  distincts et freres : identiques ou imbriques refuses en
  preflight avant toute ecriture, aussi en -WhatIf (le parent
  Eve de data/logs reste l'ancetre voulu, gere par exclusions
  ACL). Chemins absolutises
  (%VAR% expanses, C:relatif refuse), IP rendue normalisee, noms
  -UserName/-AgentName valides selon le contrat Rust sur la
  paire effective (parametres, variables Machine existantes
  conservees, defauts), le tout avant toute modification. Avant
  tout demarrage, le compte du service (StartName) et les ACL
  owner compris sont relus en allowlist exacte : un ecart fait
  echouer l'installation sans demarrage mensonger.
  Si l'installation echoue apres copie, les binaires sauvegardes
  sont restaures avant redemarrage des services qui tournaient
  (restauration de l'etat initial).
  Jamais LocalSystem, jamais de tache planifiee, aucune exclusion
  Defender. Lancer en administrateur. -WhatIf affiche le plan.
.EXAMPLE
  .\install-services.ps1 -SourceDir .\release -NssmPath .\nssm.exe -TailnetIp 100.64.0.10
.EXAMPLE
  .\install-services.ps1 -SourceDir .\release -NssmPath .\nssm.exe -WhatIf
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [Parameter(Mandatory = $true)][string]$SourceDir,
    [Parameter(Mandatory = $true)][string]$NssmPath,
    [string]$TailnetIp = '',
    [string]$InstallDir = 'C:\Program Files\Eve',
    [string]$DataDir = 'C:\ProgramData\Eve\data',
    [string]$LogDir = 'C:\ProgramData\Eve\logs',
    [string]$ExecutorDir = 'C:\Users\Public\eve-chat',
    [ValidateRange(1, 65535)][int]$ChatPort = 8765,
    [ValidateRange(1, 65535)][int]$WebPort = 8766,
    [string]$TailscaleInterface = 'Tailscale',
    [string]$AppUser = '',
    [string]$UserName = '',
    [string]$AgentName = '',
    [switch]$SkipFirewall,
    [switch]$NoStart
)
$ErrorActionPreference = 'Stop'

# Validation pure (testable par AST) : ports distincts, IP de bind
# IPv4 explicite. Retourne l'IP de bind effective NORMALISEE :
# .NET accepte des formes que Rust rejette (010.0.0.1 lu en octal,
# 100.64.10 forme courte) ; seule la forme parsee est posee dans
# l'environnement, annoncee et utilisee ensuite.
function Assert-ServiceConfig([int]$ChatPort, [int]$WebPort, [string]$TailnetIp) {
    if ($ChatPort -eq $WebPort) {
        throw "Ports chat et web identiques : $ChatPort"
    }
    $bindIp = if ($TailnetIp) { $TailnetIp } else { '127.0.0.1' }
    $parsedIp = $null
    if (-not [Net.IPAddress]::TryParse($bindIp, [ref]$parsedIp)) {
        throw "IP de bind invalide : $bindIp"
    }
    if ($parsedIp.AddressFamily -ne [Net.Sockets.AddressFamily]::InterNetwork) {
        throw "IP de bind IPv6 refusee (IPv4 uniquement) : $bindIp"
    }
    if ($parsedIp.Equals([Net.IPAddress]::Any)) {
        throw "IP de bind 0.0.0.0 refusee : poser l'IP tailnet du PC ou rien (local)."
    }
    return $parsedIp.ToString()
}

# Appel natif verifie : tout code de sortie non nul est une erreur
# terminante, avec la sortie du programme. Sans cela, un icacls ou
# un sc.exe en echec laisserait l'installation continuer en mentant.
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
        Write-Host "[install] $Label"
        & $Action
    } else {
        Write-Host "[plan] $Label"
    }
}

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

# Dossiers geres disjoints : aucun ne doit etre identique a un
# autre ni le contenir / etre contenu par lui, sinon leurs ACL
# exactes se realignent mutuellement et l'echec n'arrive qu'apres
# copie, config et arret des services. Preflight lecture seule,
# valide aussi en -WhatIf, sur les chemins deja absolutises par
# Resolve-EvePath : comparaison insensible a la casse,
# separateurs normalises, frontiere de segment exigee (C:\Eve
# et C:\EveData sont freres, pas imbriques). $Dirs : paires
# @('libelle parametre', chemin). Le parent Eve de data/logs
# n'est pas passe ici : ancetre voulu, gere par exclusions ACL.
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

# Noms d'expediteur : meme contrat que le code Rust
# (parse_sender_name / sender_names) : apres trim, 1-32 caracteres
# ASCII [A-Za-z0-9._-], 'system' exact reserve au protocole, noms
# effectifs distincts. La paire effective validee = parametres
# fournis, sinon valeur persistee qui survivra a la reinstallation
# (variable existante lue par l'appelant : portee User cote app,
# portee Machine cote services), sinon defauts user/agent : un
# nom omis ne doit pas valider contre le defaut alors que
# l'ancienne variable reste posee (repli silencieux cote Rust).
# Refus clair avant toute modification. Retourne les noms
# FOURNIS normalises (trim), '' si absent : une valeur persistee
# validee n'est pas reecrite.
function Assert-SenderNames([string]$UserName, [string]$AgentName,
        [string]$PersistedUserName = '', [string]$PersistedAgentName = '') {
    $effective = @{ User = 'user'; Agent = 'agent' }
    $normalized = @{ User = ''; Agent = '' }
    foreach ($pair in @(@('User', '-UserName', $UserName, $PersistedUserName, 'EVE_USER_NAME'),
                        @('Agent', '-AgentName', $AgentName, $PersistedAgentName, 'EVE_AGENT_NAME'))) {
        if ($pair[2]) {
            $raw = $pair[2]; $source = $pair[1]
        } elseif (-not [string]::IsNullOrWhiteSpace($pair[3])) {
            $raw = $pair[3]; $source = "variable existante $($pair[4])"
        } else { continue }
        $name = $raw.Trim()
        if ($name -notmatch '\A[A-Za-z0-9._-]{1,32}\z') {
            throw "Nom invalide pour $source : '$raw' (1-32 caracteres ASCII lettres/chiffres/._-)."
        }
        if ($name -ceq 'system') {
            throw "Nom refuse pour $source : 'system' est reserve au protocole."
        }
        $effective[$pair[0]] = $name
        if ($pair[2]) { $normalized[$pair[0]] = $name }
    }
    if ($effective.User -ceq $effective.Agent) {
        throw "Noms d'expediteur identiques ('$($effective.User)') : la paire effective (parametres, variables existantes conservees, defauts user/agent) doit etre distincte."
    }
    return @($normalized.User, $normalized.Agent)
}
# SID d'un compte virtuel NT SERVICE\<service> : SHA1 du nom en
# majuscules UTF-16LE, 5 uint32. Calculable avant la creation du
# service (la traduction de nom et icacls echouent tant qu'il
# n'existe pas, erreur 1332) ; verifie contre des services reels.
function Get-VirtualServiceSid([string]$ServiceName) {
    $bytes = [Text.Encoding]::Unicode.GetBytes($ServiceName.ToUpperInvariant())
    $hash = [Security.Cryptography.SHA1]::Create().ComputeHash($bytes)
    $parts = @()
    for ($i = 0; $i -lt 5; $i++) {
        $parts += [BitConverter]::ToUInt32($hash, $i * 4)
    }
    return 'S-1-5-80-' + ($parts -join '-')
}

function Resolve-AccountSid([string]$Account) {
    if ($Account -match '\A\*?(S-1-[0-9-]+)\z') { return $Matches[1] }
    if ($Account -match '\ANT SERVICE\\(.+)\z') {
        return Get-VirtualServiceSid $Matches[1]
    }
    return (New-Object Security.Principal.NTAccount($Account)).Translate(
        [Security.Principal.SecurityIdentifier]).Value
}

# Grants attendus (@{ Account; Rights }) -> map SID -> droits
# exacts, Synchronize inclus comme Windows le pose pour
# Modify/ReadAndExecute. Un meme SID en double fusionne ses droits.
function Get-EveAclExpected([array]$Grants) {
    $expected = @{}
    foreach ($grant in $Grants) {
        $sid = Resolve-AccountSid $grant.Account
        $rightsEnum = [Security.AccessControl.FileSystemRights]::$($grant.Rights)
        $rights = [int]$rightsEnum -bor
            [int][Security.AccessControl.FileSystemRights]::Synchronize
        if ($expected.ContainsKey($sid)) { $rights = $rights -bor $expected[$sid] }
        $expected[$sid] = $rights
    }
    return $expected
}

# --- Owner + reparse point -------------------------------------
# Un owner etranger garde READ_CONTROL/WRITE_DAC implicites sur
# l'objet : il peut se re-granter Modify malgre une DACL exacte
# (lecture du token, ecriture de commands.jsonl). L'owner fait
# donc partie de l'allowlist relue, enfants preexistants compris.
# Une jonction/symlink preexistant ferait suivre New-Item et
# icacls /reset /T vers un autre arbre (ACL de la cible
# reinitialisees, token/logs ecrits dedans) : refus avant toute
# pose, ecriture ou suppression recursive. Fenetre TOCTOU
# residuelle : entre controle et pose, seul un compte ayant deja
# l'ecriture sur le parent peut echanger un enfant ; une fois
# owner + DACL poses, un compte etranger ne le peut plus.
function Get-EveOwnerSid([string]$Path) {
    return (Get-Acl -LiteralPath $Path).GetOwner(
        [Security.Principal.SecurityIdentifier]).Value
}

function Assert-EveNoReparsePoint([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if ($item -and ($item.Attributes -band
            [IO.FileAttributes]::ReparsePoint)) {
        throw "Point de reparse refuse (jonction/symlink) : $Path -- supprimer le lien et relancer, aucun suivi vers la cible."
    }
}

# Descendants sans jamais descendre dans un reparse point
# (icacls /T les suit, pas ce parcours manuel). $ExcludePaths :
# sous-arbres geres separement avec leur propre ACL exacte
# (data/logs sous le parent Eve) : non descendus, non realignes,
# mais un reparse point a leur place reste refuse.
function Get-EveDescendants([string]$Dir,
        [string[]]$ExcludePaths = @()) {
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
            if ($ExcludePaths -contains $child.FullName) { continue }
            $result += $child
            if ($child.PSIsContainer) { $stack += $child.FullName }
        }
    }
    return $result
}

# Preflight lecture seule : cible absente = rien a verifier ;
# presente = dossier reel (pas un fichier, pas un lien) et aucun
# reparse point parmi les descendants qui seraient realignes,
# ecrases ou supprimes recursivement. -AllowUnreadable : plan
# -WhatIf sans les droits de lecture, controle strict a
# l'execution reelle (jamais en pose reelle).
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

function Get-EveTokenSids {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    return @($identity.User.Value) +
        @($identity.Groups | ForEach-Object { $_.Value })
}

function Test-EveAdmin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    return ([Security.Principal.WindowsPrincipal]$identity).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
}

# SID ayant un grant Allow TakeOwnership (= WRITE_OWNER) en DACL.
function Get-EveWriteOwnerSids($Acl) {
    $sids = @()
    foreach ($rule in $Acl.Access) {
        if ($rule.AccessControlType -ne 'Allow') { continue }
        if (([int]$rule.FileSystemRights -band
                [int][Security.AccessControl.FileSystemRights]::TakeOwnership) -eq 0) {
            continue
        }
        try {
            $sids += $rule.IdentityReference.Translate(
                [Security.Principal.SecurityIdentifier]).Value
        } catch { }
    }
    return $sids
}

# Un owner hors allowlist est-il corrigeable avec les droits du
# processus ? Admin (SeTakeOwnership/SeRestore), owner = compte
# ou groupe du token (droits implicites de l'owner), ou grant
# WRITE_OWNER pour un SID du token. Sinon refus avant ecriture.
function Test-EveOwnerCorrectable([string]$OwnerSid,
        [string[]]$TokenSids, [bool]$IsAdmin,
        [string[]]$WriteOwnerSids) {
    if ($IsAdmin) { return $true }
    if ($TokenSids -contains $OwnerSid) { return $true }
    foreach ($sid in $WriteOwnerSids) {
        if ($TokenSids -contains $sid) { return $true }
    }
    return $false
}

function Assert-EveOwnerAllowedOrCorrectable([string]$Path,
        [string[]]$AllowedOwnerSids, [string]$Remedy) {
    $acl = $null
    try { $acl = Get-Acl -LiteralPath $Path } catch {
        throw "ACL illisible, refus avant ecriture : $Path ($($_.Exception.Message)). $Remedy"
    }
    $ownerSid = $acl.GetOwner(
        [Security.Principal.SecurityIdentifier]).Value
    if ($AllowedOwnerSids -contains $ownerSid) { return }
    $correctable = Test-EveOwnerCorrectable $ownerSid `
        @(Get-EveTokenSids) (Test-EveAdmin) @(Get-EveWriteOwnerSids $acl)
    if (-not $correctable) {
        throw "Proprietaire etranger sur $Path : SID $ownerSid (allowlist : $($AllowedOwnerSids -join ', ')). Refus avant toute ecriture : $Remedy"
    }
}

# ACL exacte + owner d'un dossier Eve : heritage coupe, DACL
# reconstruite de zero (tout grant explicite preexistant inconnu,
# Allow comme Deny, est supprime), seuls les SID attendus avec
# les droits attendus en (OI)(CI), enfants existants realignes
# sur l'heritage (icacls /reset, apres refus de tout reparse
# point) et owner enfant etranger corrige. Audit preserve.
# $OwnerSid : owner pose en cas de correction, et normalise par
# un processus admin. $AllowedOwnerSids : owners acceptes tels
# quels (app sans admin : compte courant, Administrateurs et
# SYSTEM poses par install-services). $AllowedChildOwnerSids :
# idem enfants (app : + comptes virtuels des services,
# proprietaires legitimes de token.txt). Cote services (admin) :
# owner Administrateurs (S-1-5-32-544) partout, aucun autre
# owner accepte, enfants compris. Groupes systeme par SID.
function Set-EveDirAcl([string]$Dir, [array]$Grants,
        [string]$OwnerSid, [string[]]$AllowedOwnerSids,
        [string[]]$AllowedChildOwnerSids,
        [string[]]$ExcludePaths = @()) {
    if (-not (Get-Item -LiteralPath $Dir -Force -ErrorAction SilentlyContinue)) {
        throw "Dossier absent, ACL impossible : $Dir"
    }
    Assert-EveDirTreeSafe $Dir
    $descendants = @(Get-EveDescendants $Dir $ExcludePaths)
    # Deja exacte (owner allowliste + DACL + enfants) : rien a
    # reposer. Indispensable en reinstallation app sans admin
    # quand l'owner est Administrateurs et la DACL deja exacte
    # (pas de WRITE_DAC pour le compte courant, rien a changer).
    try {
        Assert-EveDirAcl $Dir $Grants $AllowedOwnerSids `
            $AllowedChildOwnerSids $ExcludePaths
        return
    } catch { }
    $remedy = "lancer install-services.ps1 en administrateur pour poser owner et ACL, ou supprimer/renommer l'element preexistant."
    Assert-EveOwnerAllowedOrCorrectable $Dir $AllowedOwnerSids $remedy
    $childFix = @()
    foreach ($child in $descendants) {
        Assert-EveOwnerAllowedOrCorrectable $child.FullName `
            $AllowedChildOwnerSids $remedy
        if ($AllowedChildOwnerSids -notcontains
                (Get-EveOwnerSid $child.FullName)) {
            $childFix += $child.FullName
        }
    }
    $expected = Get-EveAclExpected $Grants
    $acl = Get-Acl -LiteralPath $Dir
    $currentOwner = $acl.GetOwner(
        [Security.Principal.SecurityIdentifier]).Value
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($identity in @($acl.Access |
            ForEach-Object { $_.IdentityReference })) {
        $acl.PurgeAccessRules($identity)
    }
    $inheritance = [Security.AccessControl.InheritanceFlags]'ContainerInherit, ObjectInherit'
    foreach ($sid in $expected.Keys) {
        $rule = New-Object Security.AccessControl.FileSystemAccessRule(
            (New-Object Security.Principal.SecurityIdentifier($sid)),
            [Security.AccessControl.FileSystemRights]$expected[$sid],
            $inheritance, [Security.AccessControl.PropagationFlags]::None,
            [Security.AccessControl.AccessControlType]::Allow)
        $acl.AddAccessRule($rule)
    }
    if ($currentOwner -ne $OwnerSid -and
            ($AllowedOwnerSids -notcontains $currentOwner -or
             (Test-EveAdmin))) {
        $acl.SetOwner((New-Object Security.Principal.SecurityIdentifier(
            $OwnerSid)))
    }
    # Pose via .NET, jamais le cmdlet Set-Acl : a la repose sur une
    # DACL protegee, Set-Acl exige SeSecurityPrivilege (refus token
    # non eleve, meme avec un objet frais) alors que
    # SetAccessControl pose DACL + owner seuls, audit preserve.
    # 5.1 : methode d'instance ; 7 : extension statique.
    $setAcl = {
        param([string]$Path, $AclObject)
        $info = if ((Get-Item -LiteralPath $Path -Force).PSIsContainer) {
            New-Object IO.DirectoryInfo $Path
        } else { New-Object IO.FileInfo $Path }
        if ($PSVersionTable.PSVersion.Major -ge 6) {
            [void][Reflection.Assembly]::Load(
                'System.IO.FileSystem.AccessControl')
            [System.IO.FileSystemAclExtensions]::SetAccessControl(
                $info, $AclObject)
        } else { $info.SetAccessControl($AclObject) }
    }
    & $setAcl $Dir $acl
    foreach ($path in $childFix) {
        $childAcl = Get-Acl -LiteralPath $path
        $childAcl.SetOwner(
            (New-Object Security.Principal.SecurityIdentifier($OwnerSid)))
        & $setAcl $path $childAcl
    }
    if ($descendants.Count -gt 0 -and $ExcludePaths.Count -eq 0) {
        Invoke-Native "icacls realignement enfants $Dir" 'icacls' @("$Dir\*", '/reset', '/T')
    } else {
        # Exclusions presentes : realigner chaque descendant non
        # exclu individuellement, jamais traverser un sous-arbre
        # gere separement (data/logs sous le parent Eve).
        foreach ($child in $descendants) {
            Invoke-Native "icacls realignement $($child.FullName)" 'icacls' @($child.FullName, '/reset')
        }
    }
}

# Relecture en allowlist exacte : aucun reparse point (dossier
# et descendants), owner du dossier et de chaque enfant dans
# l'allowlist, heritage coupe, chaque regle du dossier est un
# Allow explicite (OI)(CI) d'un SID attendu avec exactement les
# droits attendus, et chaque enfant n'a que les ACE heritees
# attendues (aucun grant explicite survivant, aucun Deny).
# Un ecart fait echouer l'installation.
function Assert-EveDirAcl([string]$Dir, [array]$Grants,
        [string[]]$AllowedOwnerSids,
        [string[]]$AllowedChildOwnerSids,
        [string[]]$ExcludePaths = @()) {
    if (-not (Get-Item -LiteralPath $Dir -Force -ErrorAction SilentlyContinue)) {
        throw "Dossier absent, relecture ACL impossible : $Dir"
    }
    Assert-EveDirTreeSafe $Dir
    $descendants = @(Get-EveDescendants $Dir $ExcludePaths)
    $expected = Get-EveAclExpected $Grants
    $acl = Get-Acl -LiteralPath $Dir
    $ownerSid = $acl.GetOwner(
        [Security.Principal.SecurityIdentifier]).Value
    if ($AllowedOwnerSids -notcontains $ownerSid) {
        throw "ACL $Dir : proprietaire inattendu SID $ownerSid (allowlist : $($AllowedOwnerSids -join ', ')), operation refusee."
    }
    if (-not $acl.AreAccessRulesProtected) {
        throw "ACL $Dir : heritage non coupe, operation refusee."
    }
    $inheritance = [Security.AccessControl.InheritanceFlags]'ContainerInherit, ObjectInherit'
    $seen = @{}
    foreach ($rule in $acl.Access) {
        $sid = $null
        try {
            $sid = $rule.IdentityReference.Translate(
                [Security.Principal.SecurityIdentifier]).Value
        } catch {
            throw "ACL $Dir : grant illisible ($($rule.IdentityReference)), operation refusee."
        }
        if ($rule.IsInherited -or $rule.AccessControlType -ne 'Allow' -or
            -not $expected.ContainsKey($sid) -or $seen.ContainsKey($sid) -or
            [int]$rule.FileSystemRights -ne $expected[$sid] -or
            $rule.InheritanceFlags -ne $inheritance -or
            $rule.PropagationFlags -ne [Security.AccessControl.PropagationFlags]::None) {
            throw "ACL $Dir : grant inattendu $sid $($rule.AccessControlType) $($rule.FileSystemRights), operation refusee."
        }
        $seen[$sid] = $true
    }
    foreach ($sid in $expected.Keys) {
        if (-not $seen.ContainsKey($sid)) {
            throw "ACL $Dir : grant absent pour le SID $sid, operation refusee."
        }
    }
    foreach ($child in $descendants) {
        $childAcl = $null
        try { $childAcl = Get-Acl -LiteralPath $child.FullName } catch {
            throw "ACL $Dir : enfant illisible $($child.FullName), operation refusee."
        }
        $childOwner = $childAcl.GetOwner(
            [Security.Principal.SecurityIdentifier]).Value
        if ($AllowedChildOwnerSids -notcontains $childOwner) {
            throw "ACL $Dir : enfant $($child.FullName) proprietaire inattendu SID $childOwner (allowlist : $($AllowedChildOwnerSids -join ', ')), operation refusee."
        }
        if ($childAcl.AreAccessRulesProtected) {
            throw "ACL $Dir : enfant $($child.FullName) heritage coupe (grant explicite), operation refusee."
        }
        $childSeen = @{}
        foreach ($rule in $childAcl.Access) {
            $sid = $null
            try {
                $sid = $rule.IdentityReference.Translate(
                    [Security.Principal.SecurityIdentifier]).Value
            } catch {
                throw "ACL $Dir : enfant $($child.FullName) grant illisible, operation refusee."
            }
            $flagsOk = $rule.InheritanceFlags -eq
                [Security.AccessControl.InheritanceFlags]::None -or
                $rule.InheritanceFlags -eq $inheritance
            if (-not $rule.IsInherited -or
                $rule.AccessControlType -ne 'Allow' -or
                -not $expected.ContainsKey($sid) -or
                $childSeen.ContainsKey($sid) -or
                [int]$rule.FileSystemRights -ne $expected[$sid] -or
                -not $flagsOk -or
                $rule.PropagationFlags -ne [Security.AccessControl.PropagationFlags]::None) {
                throw "ACL $Dir : enfant $($child.FullName) grant inattendu $sid $($rule.AccessControlType) $($rule.FileSystemRights), operation refusee."
            }
            $childSeen[$sid] = $true
        }
        foreach ($sid in $expected.Keys) {
            if (-not $childSeen.ContainsKey($sid)) {
                throw "ACL $Dir : enfant $($child.FullName) grant herite absent pour le SID $sid, operation refusee."
            }
        }
    }
}

# Relecture du compte de service avant demarrage : jamais de
# demarrage sous un autre compte que le virtuel NT SERVICE\<nom>.
function Assert-ServiceAccount([string]$Name) {
    $svc = Get-CimInstance Win32_Service -Filter "Name='$Name'"
    if (-not $svc) { throw "Service $Name introuvable apres configuration." }
    if ($svc.StartName -ine "NT SERVICE\$Name") {
        throw "Service $Name : StartName '$($svc.StartName)' au lieu de 'NT SERVICE\$Name', demarrage refuse."
    }
}

# Echec partiel : les services arretes par ce script et qui
# tournaient avant sont redemarres, meme si -NoStart etait pose
# (restauration de l'etat initial, pas un demarrage demande).
$script:stoppedServices = @()
$script:verificationFailed = $false
$script:configTouched = $false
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

# Restauration des binaires sauvegardes, avant tout redemarrage.
# Ne throw jamais : l'erreur d'origine reste l'erreur rapportee,
# chaque echec de restauration est un warning explicite.
function Restore-EveBackups {
    $list = @($script:backups)
    [array]::Reverse($list)
    foreach ($backup in $list) {
        try {
            if ($backup.Bak) {
                Write-Host "[install] echec : restauration de $($backup.Dst) depuis $($backup.Bak)"
                Copy-Item $backup.Bak $backup.Dst -Force
            } elseif (Test-Path $backup.Dst) {
                Write-Host "[install] echec : suppression du nouveau fichier $($backup.Dst) (absent avant installation)"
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
            Write-Host "[install] echec : redemarrage de $name (etat initial)"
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

$bindIp = Assert-ServiceConfig $ChatPort $WebPort $TailnetIp
# Nom omis : AppEnvironmentExtra est reecrit integralement (une
# ancienne valeur de service ne survit pas), mais une variable
# Machine existante reste lue par les services : elle fait
# partie de la paire effective validee avant modification.
$persistedUserName = [Environment]::GetEnvironmentVariable('EVE_USER_NAME', 'Machine')
$persistedAgentName = [Environment]::GetEnvironmentVariable('EVE_AGENT_NAME', 'Machine')
$UserName, $AgentName = Assert-SenderNames $UserName $AgentName `
    $persistedUserName $persistedAgentName
$SourceDir = Resolve-EvePath $SourceDir
$NssmPath = Resolve-EvePath $NssmPath
$InstallDir = Resolve-EvePath $InstallDir
$DataDir = Resolve-EvePath $DataDir
$LogDir = Resolve-EvePath $LogDir
$ExecutorDir = Resolve-EvePath $ExecutorDir
if (-not $AppUser) { $AppUser = "$env:USERDOMAIN\$env:USERNAME" }
# Preflight overlap avant toute ecriture (valide aussi en
# -WhatIf) : dossiers geres distincts et freres. results n'est
# pas compare a part : dans -ExecutorDir, tout recouvrement
# avec -InstallDir/-DataDir/-LogDir impliquerait deja un
# recouvrement avec -ExecutorDir, refuse par cet appel. Les
# parents Eve de data/logs ne sont pas compares : ancetres
# voulus, geres par les exclusions ACL ci-dessous.
Assert-EveDirsDisjoint @(
    @('-InstallDir', $InstallDir),
    @('-DataDir', $DataDir),
    @('-LogDir', $LogDir),
    @('-ExecutorDir', $ExecutorDir))

# ACL exactes par dossier : data/logs en ecriture pour l'app et les
# services ; canal executeur en ecriture pour l'app seule (elle
# execute), lecture pour les services (console web :
# commands/results, serveur : repli token historique) ; dossier
# d'installation en lecture seule pour l'app et les services (les
# binaires executes par les services ne sont pas modifiables par
# l'app). SYSTEM/Administrateurs par SID.
$systemGrant = @{ Account = 'S-1-5-18'; Rights = 'FullControl' }
$adminsGrant = @{ Account = 'S-1-5-32-544'; Rights = 'FullControl' }
$svcModifyGrants = @(
    @{ Account = 'NT SERVICE\EveChatServer'; Rights = 'Modify' },
    @{ Account = 'NT SERVICE\EveConsoleWeb'; Rights = 'Modify' })
$svcReadGrants = @(
    @{ Account = 'NT SERVICE\EveChatServer'; Rights = 'ReadAndExecute' },
    @{ Account = 'NT SERVICE\EveConsoleWeb'; Rights = 'ReadAndExecute' })
$dataGrants = @($systemGrant, $adminsGrant,
    @{ Account = $AppUser; Rights = 'Modify' }) + $svcModifyGrants
$executorGrants = @($systemGrant, $adminsGrant,
    @{ Account = $AppUser; Rights = 'Modify' }) + $svcReadGrants
$installGrants = @($systemGrant, $adminsGrant,
    @{ Account = $AppUser; Rights = 'ReadAndExecute' }) + $svcReadGrants
# Owner pose partout cote services : Administrateurs. Un owner
# etranger (compte standard ayant pre-cree le dossier dans un
# emplacement partage) garderait WRITE_DAC implicite malgre la
# DACL exacte ; aucun autre owner n'est accepte, enfants compris.
$adminsSid = 'S-1-5-32-544'
# Parent Eve de data/logs (C:\ProgramData\Eve par defaut) : cree
# et possede par l'installation, il recoit le meme traitement
# (owner Administrateurs, lecture/traversee app + services),
# sinon son owner etranger pourrait renommer/remplacer data ou
# logs. Un parent personnalise non nomme Eve n'est pas touche
# (mais un parent jonction est refuse, voir preflight).
$parentGrants = @($systemGrant, $adminsGrant,
    @{ Account = $AppUser; Rights = 'ReadAndExecute' }) + $svcReadGrants
$eveParentDirs = @()
foreach ($dir in $DataDir, $LogDir) {
    $parent = Split-Path $dir -Parent
    if ($parent -and (Split-Path $parent -Leaf) -eq 'Eve' -and
            $parent -notin @($InstallDir, $DataDir, $LogDir, $ExecutorDir) -and
            $eveParentDirs -notcontains $parent) {
        $eveParentDirs += $parent
    }
}
# Parents Eve imbriques (ex. -DataDir C:\Eve\data et -LogDir
# C:\Eve\sub\Eve\logs) : le parent interieur, a l'ACL exacte
# protegee, est exclu du realignement et de la relecture du
# parent exterieur, comme tout dossier gere place dessous ;
# sinon la relecture exterieure le voit comme un enfant a
# heritage coupe et echoue apres arret des services. Les
# dossiers intermediaires non exclus (sub) restent realignes.
$parentExclude = @($InstallDir, $DataDir, $LogDir, $ExecutorDir) +
    $eveParentDirs
# Preflight lecture seule avant toute ecriture et avant l'arret
# des services (valide aussi en -WhatIf) : jonction/symlink ou
# fichier a la place d'un dossier cible, de results, du parent
# Eve ou d'un enfant qui serait realigne/ecrase, parent immediat
# jonction = refus immediat, rien n'est touche.
foreach ($dir in @($InstallDir, $DataDir, $LogDir, $ExecutorDir,
        (Join-Path $ExecutorDir 'results')) + $eveParentDirs) {
    Assert-EveDirTreeSafe $dir -AllowUnreadable:$WhatIfPreference
}
foreach ($dir in $InstallDir, $DataDir, $LogDir, $ExecutorDir) {
    $parent = Split-Path $dir -Parent
    if ($parent) { Assert-EveNoReparsePoint $parent }
}

$services = @(
    @{ Name = 'EveChatServer'; Exe = 'eve-chat-server.exe'; Port = $ChatPort
       Env = @("EVE_CHAT_BIND=${bindIp}:$ChatPort") },
    @{ Name = 'EveConsoleWeb'; Exe = 'eve-console.exe'; Port = $WebPort
       Env = @("EVE_CONSOLE_BIND=${bindIp}:$WebPort") }
)

if (-not $WhatIfPreference -and -not (Test-EveAdmin)) {
    throw 'Lancer ce script en administrateur.'
}
foreach ($svc in $services) {
    $src = Join-Path $SourceDir $svc.Exe
    if (-not (Test-Path $src)) { throw "Binaire introuvable : $src" }
}
if (-not (Test-Path $NssmPath)) { throw "nssm.exe introuvable : $NssmPath" }

try {
    # Dossiers + binaires (canal executeur inclus).
    Invoke-Step "creer $InstallDir, $DataDir, $LogDir, $ExecutorDir" {
        New-Item -ItemType Directory -Force ($eveParentDirs +
            @($InstallDir, $DataDir, $LogDir, $ExecutorDir,
              (Join-Path $ExecutorDir 'results'))) | Out-Null
    }
    $nssmDest = Join-Path $InstallDir 'nssm.exe'
    foreach ($svc in $services) {
        $existing = Get-Service $svc.Name -ErrorAction SilentlyContinue
        if ($existing -and $existing.Status -eq 'Running') {
            $name = $svc.Name
            Invoke-Step "arreter $name avant copie" {
                # Inscrit AVANT l'attente : si l'arret expire, le
                # catch sait quand meme restaurer l'etat initial.
                $script:stoppedServices += $name
                Stop-Service $name -Force
                (Get-Service $name).WaitForStatus('Stopped', '00:00:30')
            }
        }
    }
    $stamp = Get-Date -Format 'install-yyyyMMdd-HHmmss'
    Invoke-Step "copier nssm.exe et les binaires vers $InstallDir" {
        [void](Backup-EveFile $nssmDest $stamp)
        Copy-Item $NssmPath $nssmDest -Force
        foreach ($svc in $services) {
            $dst = Join-Path $InstallDir $svc.Exe
            [void](Backup-EveFile $dst $stamp)
            Copy-Item (Join-Path $SourceDir $svc.Exe) $dst -Force
            $hash = (Get-FileHash $dst -Algorithm SHA256).Hash.ToLower()
            Write-Host "  $($svc.Exe) sha256=$hash"
        }
    }

    Invoke-Step "ACL exactes owner Administrateurs data/logs/executeur/installation (SYSTEM, Administrateurs SID, $AppUser, comptes virtuels)" {
        foreach ($dir in $eveParentDirs) {
            Set-EveDirAcl $dir $parentGrants $adminsSid `
                @($adminsSid) @($adminsSid) $parentExclude
        }
        foreach ($dir in $DataDir, $LogDir) {
            Set-EveDirAcl $dir $dataGrants $adminsSid `
                @($adminsSid) @($adminsSid)
        }
        Set-EveDirAcl $ExecutorDir $executorGrants $adminsSid `
            @($adminsSid) @($adminsSid)
        Set-EveDirAcl $InstallDir $installGrants $adminsSid `
            @($adminsSid) @($adminsSid)
    }

    $hasTailscale = [bool](Get-Service 'Tailscale' -ErrorAction SilentlyContinue)
    foreach ($svc in $services) {
        $name = $svc.Name
        $exePath = Join-Path $InstallDir $svc.Exe
        $envExtra = @($svc.Env) + @("EVE_DATA_DIR=$DataDir", "EVE_LOG_DIR=$LogDir",
            "EVE_CHAT_DIR=$ExecutorDir")
        if ($UserName) { $envExtra += "EVE_USER_NAME=$UserName" }
        if ($AgentName) { $envExtra += "EVE_AGENT_NAME=$AgentName" }

        Invoke-Step "service $name (NSSM, compte virtuel, delayed-auto)" {
            $script:configTouched = $true
            if (-not (Get-Service $name -ErrorAction SilentlyContinue)) {
                Invoke-Native "nssm install $name" $nssmDest @('install', $name, $exePath)
            } else {
                Invoke-Native "nssm set Application $name" $nssmDest @('set', $name, 'Application', $exePath)
            }
            # Compte virtuel de service, jamais LocalSystem.
            Invoke-Native "sc config obj $name" 'sc.exe' @('config', $name, 'obj=', "NT SERVICE\$name")
            Invoke-Native "nssm AppDirectory $name" $nssmDest @('set', $name, 'AppDirectory', $DataDir)
            Invoke-Native "nssm AppStdout $name" $nssmDest @('set', $name, 'AppStdout', (Join-Path $LogDir "$($name.ToLower())-out.log"))
            Invoke-Native "nssm AppStderr $name" $nssmDest @('set', $name, 'AppStderr', (Join-Path $LogDir "$($name.ToLower())-err.log"))
            Invoke-Native "nssm AppRotateFiles $name" $nssmDest @('set', $name, 'AppRotateFiles', '1')
            Invoke-Native "nssm AppRotateBytes $name" $nssmDest @('set', $name, 'AppRotateBytes', '1048576')
            Invoke-Native "nssm AppExit $name" $nssmDest @('set', $name, 'AppExit', 'Default', 'Restart')
            Invoke-Native "nssm AppRestartDelay $name" $nssmDest @('set', $name, 'AppRestartDelay', '1000')
            if ($hasTailscale) {
                Invoke-Native "nssm DependOnService $name" $nssmDest @('set', $name, 'DependOnService', 'Tailscale')
            }
            Invoke-Native "nssm Start $name" $nssmDest @('set', $name, 'Start', 'SERVICE_AUTO_START')
            Invoke-Native "nssm AppEnvironmentExtra $name" $nssmDest (@('set', $name, 'AppEnvironmentExtra') + $envExtra)
            Invoke-Native "sc config delayed-auto $name" 'sc.exe' @('config', $name, 'start=', 'delayed-auto')
        }
    }

    # Verification avant demarrage : comptes de service et ACL
    # relus sur la machine, pas supposes. Un ecart = echec, et le
    # catch redemarre ce qui tournait avant.
    Invoke-Step 'relire StartName des services et ACL exactes data/logs/executeur/installation' {
        try {
            foreach ($svc in $services) { Assert-ServiceAccount $svc.Name }
            foreach ($dir in $eveParentDirs) {
                Assert-EveDirAcl $dir $parentGrants `
                    @($adminsSid) @($adminsSid) $parentExclude
            }
            foreach ($dir in $DataDir, $LogDir) {
                Assert-EveDirAcl $dir $dataGrants `
                    @($adminsSid) @($adminsSid)
            }
            Assert-EveDirAcl $ExecutorDir $executorGrants `
                @($adminsSid) @($adminsSid)
            Assert-EveDirAcl $InstallDir $installGrants `
                @($adminsSid) @($adminsSid)
        } catch {
            # Compte ou ACL douteux : ne pas redemarrer dans le catch.
            $script:verificationFailed = $true
            throw
        }
    }

    if ($TailnetIp -and -not $SkipFirewall) {
        Invoke-Step 'pare-feu : purger les anciennes regles Eve* (Tailscale) puis creer les nouvelles' {
            Get-NetFirewallRule -ErrorAction SilentlyContinue |
                Where-Object { $_.DisplayName -like 'Eve* (Tailscale)' } |
                Remove-NetFirewallRule
            foreach ($svc in $services) {
                $rule = "$($svc.Name) $($svc.Port) (Tailscale)"
                New-NetFirewallRule -DisplayName $rule -Direction Inbound `
                    -Program (Join-Path $InstallDir $svc.Exe) -Protocol TCP `
                    -LocalPort $svc.Port -InterfaceAlias $TailscaleInterface `
                    -Action Allow | Out-Null
            }
        }
    }

    if (-not $NoStart) {
        foreach ($svc in $services) {
            $name = $svc.Name
            Invoke-Step "demarrer $name" {
                Start-Service $name
                (Get-Service $name).WaitForStatus('Running', '00:00:30')
            }
        }
    }
    # Succes complet : les backups de rollback ne servent plus.
    foreach ($backup in $script:backups) {
        if ($backup.Bak) {
            Remove-Item $backup.Bak -Force -ErrorAction SilentlyContinue
        }
    }
    $script:backups = @()
} catch {
    if (-not $WhatIfPreference) {
        if ($script:backups.Count -gt 0 -and
            -not $script:verificationFailed) {
            # Un service deja redemarre avec les nouveaux binaires
            # verrouille son exe : l'arreter avant restauration.
            foreach ($svc in $services) {
                try {
                    $existing = Get-Service $svc.Name -ErrorAction SilentlyContinue
                    if ($existing -and $existing.Status -ne 'Stopped') {
                        Stop-Service $svc.Name -Force
                        (Get-Service $svc.Name).WaitForStatus('Stopped', '00:00:30')
                    }
                } catch {
                    Write-Warning "arret de $($svc.Name) avant restauration impossible : $($_.Exception.Message)"
                }
            }
        }
        Restore-EveBackups
        if ($script:configTouched) {
            Write-Warning 'configuration des services partiellement appliquee : binaires restaures, relancer install-services.ps1 pour reappliquer une configuration coherente.'
        }
    }
    if ($script:verificationFailed) {
        Write-Warning 'verification StartName/ACL en echec : services laisses arretes, corriger puis relancer.'
    } elseif (-not $WhatIfPreference) {
        Restart-StoppedServices
    }
    throw
}

Write-Host "[install] termine : bind ${bindIp} (chat $ChatPort, web $WebPort), data $DataDir, logs $LogDir, executeur $ExecutorDir"
if (-not $TailnetIp) {
    Write-Host '[install] sans -TailnetIp : ecoute locale uniquement, aucun pare-feu ajoute.'
}
