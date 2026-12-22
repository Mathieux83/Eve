<#
.SYNOPSIS
  Installe l'app bureau Eve Console, le client TUI et eve-run
  (legacy) pour l'utilisateur courant, sans droits admin.
.DESCRIPTION
  Copie les binaires vers -InstallDir (defaut %LOCALAPPDATA%\Eve),
  pose les variables d'environnement utilisateur lues par l'app et
  le client (hotes, noms d'expediteur) et ajoute les fonctions de
  profil eve / eve-run / eve-console de facon idempotente dans les
  profils PowerShell 5.1 et 7 (apostrophes du chemin doublees,
  encodage/BOM du profil preserves, remplacement litteral).
  Aucun secret dans l'environnement : le token reste dans
  token.txt, le client l'ajoute a EVE_CHAT_WS.
  Canal executeur : -ChatDir le personnalise et pose EVE_CHAT_DIR
  (lu par l'app aussi en release) ; sans -ChatDir, le dossier
  effectif est $env:EVE_CHAT_DIR s'il est pose, sinon
  C:\Users\Public\eve-chat, et aucune variable n'est ecrite (le
  defaut de l'app suffit, le client garde ses replis token). Le
  dossier est cree avec une ACL exacte reconstruite (heritage
  coupe, tout grant preexistant inconnu supprime, relecture en
  allowlist exacte owner compris : compte courant,
  Administrateurs ou SYSTEM poses par les services, lecture
  services, enfants compris) ; jonction/symlink preexistant
  (dossier, results, enfants) et owner etranger non corrigeable
  sans admin sont refuses avant toute ecriture (lancer
  install-services.ps1 en administrateur pour poser owner+ACL).
  -InstallDir et le dossier executeur effectif (-ChatDir,
  EVE_CHAT_DIR ou defaut), results compris, doivent etre
  distincts et freres : identiques ou imbriques refuses en
  preflight avant toute ecriture, aussi en -WhatIf.
  Chemins absolutises (%VAR% expanses, C:relatif refuse,
  EVE_CHAT_DIR pose absolu), IP rendue normalisee, noms
  -UserName/-AgentName valides selon le contrat Rust sur la
  paire effective (parametres, variables utilisateur existantes
  conservees, defauts), le tout avant toute modification. Sans -TailnetIp, tout pointe sur
  127.0.0.1 ; -TailnetIp est IPv4 uniquement (jamais 0.0.0.0 ni
  IPv6), ports 1-65535 distincts. -WhatIf = plan seul.
.EXAMPLE
  .\install-app.ps1 -SourceDir .\release -TailnetIp 100.64.0.10
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [Parameter(Mandatory = $true)][string]$SourceDir,
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Eve'),
    [string]$TailnetIp = '',
    [string]$ChatDir = '',
    [ValidateRange(1, 65535)][int]$ChatPort = 8765,
    [ValidateRange(1, 65535)][int]$WebPort = 8766,
    [string]$UserName = '',
    [string]$AgentName = '',
    [switch]$SkipProfile
)
$ErrorActionPreference = 'Stop'

# Validation pure (testable par AST) : ports distincts, hote IPv4.
# Retourne l'IP NORMALISEE : .NET accepte des formes que Rust
# rejette (010.0.0.1 lu en octal, 100.64.10 forme courte) ; seule
# la forme parsee est posee dans l'environnement.
function Assert-AppConfig([int]$ChatPort, [int]$WebPort, [string]$TailnetIp) {
    if ($ChatPort -eq $WebPort) {
        throw "Ports chat et web identiques : $ChatPort"
    }
    $hostIp = if ($TailnetIp) { $TailnetIp } else { '127.0.0.1' }
    $parsedIp = $null
    if (-not [Net.IPAddress]::TryParse($hostIp, [ref]$parsedIp)) {
        throw "IP invalide : $hostIp"
    }
    if ($parsedIp.AddressFamily -ne [Net.Sockets.AddressFamily]::InterNetwork) {
        throw "IP IPv6 refusee (IPv4 uniquement) : $hostIp"
    }
    if ($parsedIp.Equals([Net.IPAddress]::Any)) {
        throw "IP 0.0.0.0 refusee : poser l'IP tailnet du PC ou rien (local)."
    }
    return $parsedIp.ToString()
}

# Appel natif verifie : code de sortie non nul = erreur terminante.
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
        Write-Host "[install-app] $Label"; & $Action
    } else { Write-Host "[plan] $Label" }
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

# Preflight owner : dossier + enfants existants, avant ecriture.
function Assert-EveOwnerPreflight([string]$Dir,
        [string[]]$AllowedOwnerSids,
        [string[]]$AllowedChildOwnerSids, [string]$Remedy) {
    if (-not (Get-Item -LiteralPath $Dir -Force -ErrorAction SilentlyContinue)) {
        return
    }
    Assert-EveOwnerAllowedOrCorrectable $Dir $AllowedOwnerSids $Remedy
    foreach ($child in @(Get-EveDescendants $Dir)) {
        Assert-EveOwnerAllowedOrCorrectable $child.FullName `
            $AllowedChildOwnerSids $Remedy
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

# Bloc de profil : chemin en chaine PowerShell a apostrophes
# simples, apostrophes du chemin doublees (C:\Users\O'Brien\...).
function Get-EveProfileBlock([string]$InstallDir) {
    $escaped = $InstallDir.Replace("'", "''")
    return @"
# >>> Eve (install-app) >>>
function eve { & '$escaped\eve-chat.exe' @args }
function eve-run { powershell -ExecutionPolicy Bypass -File '$escaped\eve-run.ps1' }
function eve-console { Start-Process '$escaped\eve-console-app.exe' }
# <<< Eve (install-app) <<<
"@
}

# Remplacement idempotent du bloc marque, litteral : le
# MatchEvaluator empeche l'interpretation de $1/$& du nouveau bloc.
function Update-EveProfileContent([string]$Content, [string]$Block) {
    $pattern = '(?ms)^# >>> Eve \(install-app\) >>>.*?^# <<< Eve \(install-app\) <<<\r?\n?'
    if ($Content -match $pattern) {
        $evaluator = [Text.RegularExpressions.MatchEvaluator]{
            param($match) $Block }
        return [regex]::Replace($Content, $pattern, $evaluator)
    }
    if ($Content -and -not $Content.EndsWith("`n")) { $Content += "`r`n" }
    return $Content + $Block
}

# Lecture de profil en preservant l'encodage : BOM UTF-8 / UTF-16
# detecte et reemis a l'ecriture ; sans BOM, UTF-8 strict si le
# contenu s'y decode, sinon encodage ANSI systeme (profil PS 5.1
# historique) conserve tel quel.
function Read-ProfileFile([string]$Path) {
    if (-not (Test-Path $Path)) {
        return @{ Text = ''; Encoding = (New-Object Text.UTF8Encoding $false) }
    }
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and
        $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF) {
        $encoding = New-Object Text.UTF8Encoding $true
    } elseif ($bytes.Length -ge 2 -and $bytes[0] -eq 0xFF -and $bytes[1] -eq 0xFE) {
        $encoding = New-Object Text.UnicodeEncoding $false, $true
    } elseif ($bytes.Length -ge 2 -and $bytes[0] -eq 0xFE -and $bytes[1] -eq 0xFF) {
        $encoding = New-Object Text.UnicodeEncoding $true, $true
    } else {
        try {
            $strict = New-Object Text.UTF8Encoding $false, $true
            [void]$strict.GetString($bytes)
            $encoding = New-Object Text.UTF8Encoding $false
        } catch {
            $encoding = [Text.Encoding]::Default
        }
    }
    $text = $encoding.GetString($bytes)
    if ($text.StartsWith([char]0xFEFF)) { $text = $text.Substring(1) }
    return @{ Text = $text; Encoding = $encoding }
}

function Write-ProfileFile([string]$Path, [string]$Text, [Text.Encoding]$Encoding) {
    [IO.File]::WriteAllText($Path, $Text, $Encoding)
}

$hostIp = Assert-AppConfig $ChatPort $WebPort $TailnetIp
# Nom omis : la variable utilisateur existante (sinon Machine,
# lue aussi par l'app) survit a la reinstallation, elle fait
# partie de la paire effective validee avant modification.
$persistedUserName = [Environment]::GetEnvironmentVariable('EVE_USER_NAME', 'User')
if (-not $persistedUserName) {
    $persistedUserName = [Environment]::GetEnvironmentVariable('EVE_USER_NAME', 'Machine')
}
$persistedAgentName = [Environment]::GetEnvironmentVariable('EVE_AGENT_NAME', 'User')
if (-not $persistedAgentName) {
    $persistedAgentName = [Environment]::GetEnvironmentVariable('EVE_AGENT_NAME', 'Machine')
}
$UserName, $AgentName = Assert-SenderNames $UserName $AgentName `
    $persistedUserName $persistedAgentName
$SourceDir = Resolve-EvePath $SourceDir
$InstallDir = Resolve-EvePath $InstallDir
$chatDirBound = $PSBoundParameters.ContainsKey('ChatDir') -and $ChatDir
$effectiveChatDir = if ($chatDirBound) { $ChatDir }
    elseif ($env:EVE_CHAT_DIR) { $env:EVE_CHAT_DIR }
    else { 'C:\Users\Public\eve-chat' }
$effectiveChatDir = Resolve-EvePath $effectiveChatDir
# Preflight overlap avant toute ecriture (valide aussi en
# -WhatIf) : -InstallDir et le dossier executeur effectif
# distincts et freres. results n'est pas compare a part : dans
# le dossier executeur, tout recouvrement avec -InstallDir
# impliquerait deja un recouvrement avec l'executeur, refuse
# par cet appel.
$chatDirLabel = if ($chatDirBound) { '-ChatDir' }
    else { '-ChatDir (effectif : EVE_CHAT_DIR ou defaut)' }
Assert-EveDirsDisjoint @(
    @('-InstallDir', $InstallDir),
    @($chatDirLabel, $effectiveChatDir))
$files = @('eve-console-app.exe', 'eve-chat.exe')
foreach ($file in $files) {
    if (-not (Test-Path (Join-Path $SourceDir $file))) {
        throw "Binaire introuvable : $(Join-Path $SourceDir $file)"
    }
}
# eve-run.ps1 : depuis la source, sinon a cote de ce script.
$eveRunSrc = Join-Path $SourceDir 'eve-run.ps1'
if (-not (Test-Path $eveRunSrc)) {
    $eveRunSrc = Join-Path $PSScriptRoot 'eve-run.ps1'
}
# Canal executeur : cree + ACL exacte reconstruite et relue en
# allowlist exacte owner compris, comme install-services.ps1.
# SYSTEM et Administrateurs par SID (S-1-5-18 / S-1-5-32-544,
# noms localises indifferents), ecriture pour le compte courant
# (l'app execute), lecture pour les comptes virtuels des
# services (SID calcules, valables avant creation des services).
# Owner accepte tel quel : compte courant (creation par l'app),
# Administrateurs ou SYSTEM (poses par install-services) ; un
# owner etranger corrigeable avec les droits du processus est
# corrige vers le compte courant, sinon refus avant ecriture.
# Enfants : + comptes virtuels (token.txt cree par le serveur).
$appUser = "$env:USERDOMAIN\$env:USERNAME"
$currentSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$executorGrants = @(
    @{ Account = 'S-1-5-18'; Rights = 'FullControl' },
    @{ Account = 'S-1-5-32-544'; Rights = 'FullControl' },
    @{ Account = $appUser; Rights = 'Modify' },
    @{ Account = 'NT SERVICE\EveChatServer'; Rights = 'ReadAndExecute' },
    @{ Account = 'NT SERVICE\EveConsoleWeb'; Rights = 'ReadAndExecute' })
$executorOwnerSids = @($currentSid, 'S-1-5-32-544', 'S-1-5-18')
$executorChildOwnerSids = $executorOwnerSids + @(
    (Get-VirtualServiceSid 'EveChatServer'),
    (Get-VirtualServiceSid 'EveConsoleWeb'))
# Preflight lecture seule avant toute ecriture, copie comprise
# (valide aussi en -WhatIf) : jonction/fichier a la place d'un
# dossier cible, results ou enfant, owner etranger non
# corrigeable sans admin = refus immediat, rien n'est touche.
Assert-EveDirTreeSafe $InstallDir
Assert-EveDirTreeSafe $effectiveChatDir
Assert-EveDirTreeSafe (Join-Path $effectiveChatDir 'results')
Assert-EveOwnerPreflight $effectiveChatDir $executorOwnerSids `
    $executorChildOwnerSids 'lancer install-services.ps1 en administrateur pour poser owner et ACL du canal executeur, ou supprimer/renommer le dossier preexistant.'
Invoke-Step "copier l'app et le client vers $InstallDir" {
    New-Item -ItemType Directory -Force $InstallDir | Out-Null
    foreach ($file in $files) {
        Copy-Item (Join-Path $SourceDir $file) (Join-Path $InstallDir $file) -Force
        $hash = (Get-FileHash (Join-Path $InstallDir $file) -Algorithm SHA256).Hash.ToLower()
        Write-Host "  $file sha256=$hash"
    }
    if (Test-Path $eveRunSrc) {
        Copy-Item $eveRunSrc (Join-Path $InstallDir 'eve-run.ps1') -Force
    }
}
Invoke-Step "canal executeur $effectiveChatDir (creation + ACL exacte owner compris + relecture)" {
    New-Item -ItemType Directory -Force $effectiveChatDir,
        (Join-Path $effectiveChatDir 'results') | Out-Null
    try {
        Set-EveDirAcl $effectiveChatDir $executorGrants $currentSid `
            $executorOwnerSids $executorChildOwnerSids
    } catch {
        throw "ACL du canal executeur impossible sans droits sur $effectiveChatDir " +
            "(dossier existant d'un autre proprietaire ?) : lancer " +
            "install-services.ps1 en administrateur. Detail : $($_.Exception.Message)"
    }
    Assert-EveDirAcl $effectiveChatDir $executorGrants `
        $executorOwnerSids $executorChildOwnerSids
}
$envVars = [ordered]@{
    EVE_CONSOLE_WS_HOST  = "${hostIp}:$ChatPort"
    EVE_CONSOLE_WEB_HOST = "${hostIp}:$WebPort"
    EVE_CHAT_WS          = "ws://${hostIp}:$ChatPort/"
}
# EVE_CHAT_DIR seulement si personnalise explicitement : le poser
# au defaut changerait les replis token du client TUI.
if ($chatDirBound) { $envVars['EVE_CHAT_DIR'] = $effectiveChatDir }
if ($UserName) { $envVars['EVE_USER_NAME'] = $UserName }
if ($AgentName) { $envVars['EVE_AGENT_NAME'] = $AgentName }
Invoke-Step "variables utilisateur : $($envVars.Keys -join ', ')" {
    foreach ($key in $envVars.Keys) {
        [Environment]::SetEnvironmentVariable($key, $envVars[$key], 'User')
        Set-Item "Env:$key" $envVars[$key]
        Write-Host "  $key=$($envVars[$key])"
    }
}
if (-not $SkipProfile) {
    $block = Get-EveProfileBlock $InstallDir
    $profiles = @(
        (Join-Path $HOME 'Documents\WindowsPowerShell\Microsoft.PowerShell_profile.ps1'),
        (Join-Path $HOME 'Documents\PowerShell\Microsoft.PowerShell_profile.ps1')
    )
    foreach ($profilePath in $profiles) {
        Invoke-Step "fonctions eve/eve-run/eve-console dans $profilePath" {
            $dir = Split-Path $profilePath -Parent
            New-Item -ItemType Directory -Force $dir | Out-Null
            $read = Read-ProfileFile $profilePath
            $content = Update-EveProfileContent $read.Text $block
            Write-ProfileFile $profilePath $content $read.Encoding
        }
    }
}
Write-Host '[install-app] termine. Rouvrir un terminal pour les fonctions et variables.'
