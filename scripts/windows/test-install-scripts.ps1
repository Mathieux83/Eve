<#
.SYNOPSIS
  Tests des scripts Windows Eve : AST des 6 scripts, validations
  (IP normalisee, noms dont variables persistee, formes de
  chemins sur les 5 copies), ACL exacte owner compris sur
  dossier temporaire (grant preexistant inconnu, owner etranger,
  jonction dossier/enfant refusee cible intacte), rollback sur
  faux binaires, profil (apostrophes, encodages), WhatIf.
  N'execute aucune installation
  reelle : seuls -WhatIf et des fichiers temporaires sont touches,
  aucun vrai service n'est arrete ni demarre.
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\test-install-scripts.ps1
#>
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$script:passed = 0
$script:failures = @()
function Assert-True([bool]$Cond, [string]$Label) {
    if ($Cond) { $script:passed++; Write-Host "  ok   $Label" }
    else { $script:failures += $Label; Write-Host "  FAIL $Label" }
}
function Assert-Throws([scriptblock]$Action, [string]$Label) {
    $threw = $false
    try { & $Action | Out-Null } catch { $threw = $true }
    Assert-True $threw $Label
}
function Assert-ThrowsMessage([scriptblock]$Action,
        [string]$Pattern, [string]$Label) {
    $message = ''
    try { & $Action | Out-Null } catch { $message = $_.Exception.Message }
    Assert-True ($message -match $Pattern) $Label
}
function Get-Ast([string]$File) {
    $tokens = $null; $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseFile(
        (Join-Path $here $File), [ref]$tokens, [ref]$errors)
    Assert-True ($errors.Count -eq 0) "$File : AST sans erreur"
    return $ast
}
function Get-FunctionBlock($Ast, [string]$Name) {
    $fn = $Ast.FindAll({
        param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
                  $n.Name -eq $Name }, $true) | Select-Object -First 1
    if (-not $fn) { throw "fonction $Name introuvable" }
    return [scriptblock]::Create($fn.Extent.Text)
}
function Test-ValidateRange($Ast, [string]$File) {
    foreach ($port in 'ChatPort', 'WebPort') {
        $param = $Ast.ParamBlock.Parameters |
            Where-Object { $_.Name.VariablePath.UserPath -eq $port } |
            Select-Object -First 1
        $range = $param.Attributes |
            Where-Object { $_.TypeName.Name -eq 'ValidateRange' } |
            Select-Object -First 1
        $ok = $range -and $range.PositionalArguments.Count -eq 2 -and
              $range.PositionalArguments[0].Value -eq 1 -and
              $range.PositionalArguments[1].Value -eq 65535
        Assert-True ([bool]$ok) "$File : ValidateRange(1,65535) sur $port"
    }
}

$svcAst = Get-Ast 'install-services.ps1'
$appAst = Get-Ast 'install-app.ps1'
$depAst = Get-Ast 'deploy-services.ps1'
$uniAst = Get-Ast 'uninstall-services.ps1'
$runAst = Get-Ast 'eve-run.ps1'
$testAst = Get-Ast 'test-install-scripts.ps1'
Test-ValidateRange $svcAst 'install-services.ps1'
Test-ValidateRange $appAst 'install-app.ps1'
Test-ValidateRange $depAst 'deploy-services.ps1'

$text = @{}
foreach ($f in 'install-services.ps1', 'install-app.ps1',
               'deploy-services.ps1', 'uninstall-services.ps1',
               'eve-run.ps1') {
    $text[$f] = [IO.File]::ReadAllText((Join-Path $here $f), [Text.Encoding]::UTF8)
}
# Aucun appel natif direct (icacls/sc) hors Invoke-Native.
foreach ($pair in @(@($svcAst, 'install-services.ps1'),
                    @($appAst, 'install-app.ps1'),
                    @($uniAst, 'uninstall-services.ps1'))) {
    $direct = $pair[0].FindAll({
        param($n) $n -is [Management.Automation.Language.CommandAst] -and
                  $n.GetCommandName() -in 'icacls', 'sc.exe' }, $true)
    Assert-True ($direct.Count -eq 0) "$($pair[1]) : icacls/sc via Invoke-Native seulement"
    Assert-True ($text[$pair[1]] -match 'function Invoke-Native') "$($pair[1]) : helper Invoke-Native"
    Assert-True ($text[$pair[1]] -match 'LASTEXITCODE') "$($pair[1]) : LASTEXITCODE verifie"
}
Assert-True ($text['install-services.ps1'] -match 'S-1-5-32-544') 'install-services : SID Administrateurs'
Assert-True ($text['install-services.ps1'] -notmatch "Administrators:") 'install-services : pas de nom Administrators en dur'
Assert-True ($text['install-services.ps1'] -match 'StartName') 'install-services : relecture StartName'
Assert-True ($text['install-services.ps1'] -match 'AreAccessRulesProtected') 'install-services : relecture ACL'
Assert-True ($text['install-services.ps1'] -match [regex]::Escape("Eve* (Tailscale)")) 'install-services : purge anciennes regles Eve* (Tailscale)'
Assert-True ($text['install-services.ps1'] -match 'EVE_CHAT_DIR') 'install-services : EVE_CHAT_DIR pose aux services'
Assert-True ($text['install-services.ps1'] -match 'SetAccessRuleProtection') 'install-services : heritage ACL coupe'
Assert-True ($text['install-services.ps1'] -match 'PurgeAccessRules') 'install-services : DACL reconstruite (grants inconnus supprimes)'
Assert-True ($text['install-app.ps1'] -match 'PurgeAccessRules') 'install-app : DACL reconstruite (grants inconnus supprimes)'
Assert-True ($text['install-app.ps1'] -match 'Assert-EveDirAcl') 'install-app : relecture ACL en allowlist exacte'
foreach ($f in 'install-services.ps1', 'install-app.ps1') {
    Assert-True ($text[$f] -match 'SetOwner') "$f : owner pose (SetOwner)"
    Assert-True ($text[$f] -match 'GetOwner') "$f : owner relu (GetOwner)"
    Assert-True ($text[$f] -match 'SetAccessControl') "$f : pose ACL via .NET (SetAccessControl, sans SeSecurityPrivilege)"
    Assert-True ($text[$f] -match 'ReparsePoint') "$f : reparse point refuse"
    Assert-True ($text[$f] -match 'Assert-EveDirTreeSafe') "$f : preflight arbre"
}
Assert-True ($text['uninstall-services.ps1'] -match 'Assert-EveDirTreeSafe') 'uninstall-services : reparse refuse avant Remove-Item -Recurse'
Assert-True ($text['deploy-services.ps1'] -match 'ReparsePoint') 'deploy-services : reparse refuse avant copie'
Assert-True ($text['eve-run.ps1'] -match 'ReparsePoint') 'eve-run : reparse refuse avant execution'
Assert-True ($text['install-services.ps1'] -match '\$eveParentDirs') 'install-services : parent Eve traite ($eveParentDirs)'
# Cablage parents : $parentExclude defini, pose (Set-EveDirAcl)
# et relu (Assert-EveDirAcl) = au moins 3 occurrences texte.
Assert-True (([regex]::Matches($text['install-services.ps1'],
    [regex]::Escape('$parentExclude'))).Count -ge 3) 'install-services : parentExclude definition+pose+relecture (>= 3 occurrences)'
Assert-True ($text['install-services.ps1'] -notmatch 'function Assert-EveOwnerPreflight') 'install-services : Assert-EveOwnerPreflight morte retiree (owner preflight = install-app)'
foreach ($f in 'install-services.ps1', 'install-app.ps1', 'uninstall-services.ps1') {
    Assert-True ($text[$f] -match 'Assert-EveDirsDisjoint') "$f : preflight dossiers disjoints"
}
Assert-True ($text['install-app.ps1'] -match "GetEnvironmentVariable\('EVE_USER_NAME', 'User'\)") 'install-app : EVE_USER_NAME portee User relu'
Assert-True ($text['install-services.ps1'] -match "GetEnvironmentVariable\('EVE_USER_NAME', 'Machine'\)") 'install-services : EVE_USER_NAME portee Machine relu'
foreach ($f in 'install-services.ps1', 'install-app.ps1',
               'deploy-services.ps1', 'uninstall-services.ps1',
               'eve-run.ps1') {
    Assert-True ($text[$f] -match 'Resolve-EvePath') "$f : chemins absolutises"
}
# Rollback : inscription avant attente d'arret, restauration des
# backups avant redemarrage dans le catch (ordre dans le texte).
foreach ($pair in @(@('deploy-services.ps1', '$svc'),
                    @('install-services.ps1', '$name'))) {
    $t = $text[$pair[0]]
    $register = $t.IndexOf('$script:stoppedServices += ' + $pair[1])
    $waitStop = $t.IndexOf("WaitForStatus('Stopped'")
    Assert-True ($register -ge 0 -and $register -lt $waitStop) "$($pair[0]) : service inscrit avant l'attente d'arret"
    $catchAt = $t.LastIndexOf('} catch {')
    $restoreAt = $t.IndexOf('Restore-EveBackups', $catchAt)
    $restartAt = $t.IndexOf('Restart-StoppedServices', $catchAt)
    Assert-True ($restoreAt -gt $catchAt -and $restoreAt -lt $restartAt) "$($pair[0]) : backups restaures avant redemarrage en echec"
}
Assert-True ($text['install-app.ps1'] -match 'EVE_CHAT_DIR') 'install-app : EVE_CHAT_DIR parametrable'
Assert-True ($text['install-app.ps1'] -match 'MatchEvaluator') 'install-app : remplacement profil litteral'
Assert-True ($text['install-services.ps1'] -match 'Restart-StoppedServices') 'install-services : redemarrage si echec apres arret'
Assert-True ($text['install-services.ps1'] -match 'verificationFailed') 'install-services : pas de redemarrage si verification StartName/ACL en echec'
Assert-True ($text['deploy-services.ps1'] -match 'Restart-StoppedServices') 'deploy-services : redemarrage si echec apres arret'

# Validations pures extraites par AST (aucune installation lancee).
. (Get-FunctionBlock $svcAst 'Assert-ServiceConfig')
Assert-True ((Assert-ServiceConfig 8765 8766 '') -eq '127.0.0.1') 'config services : defaut local'
Assert-True ((Assert-ServiceConfig 8765 8766 '100.64.0.10') -eq '100.64.0.10') 'config services : IP tailnet acceptee'
Assert-Throws { Assert-ServiceConfig 8765 8765 '' } 'config services : ports identiques refuses'
Assert-Throws { Assert-ServiceConfig 8765 8766 '0.0.0.0' } 'config services : 0.0.0.0 refuse'
Assert-Throws { Assert-ServiceConfig 8765 8766 '::' } 'config services : :: refuse'
Assert-Throws { Assert-ServiceConfig 8765 8766 'fd7a::1' } 'config services : IPv6 refuse'
Assert-Throws { Assert-ServiceConfig 8765 8766 'pas-une-ip' } 'config services : IP invalide refusee'
Assert-True ((Assert-ServiceConfig 8765 8766 '010.0.0.1') -eq '8.0.0.1') 'config services : 010.0.0.1 rendue normalisee (octal .NET)'
Assert-True ((Assert-ServiceConfig 8765 8766 '100.64.10') -eq '100.64.0.10') 'config services : 100.64.10 rendue normalisee'
. (Get-FunctionBlock $appAst 'Assert-AppConfig')
Assert-Throws { Assert-AppConfig 9000 9000 '' } 'config app : ports identiques refuses'
Assert-Throws { Assert-AppConfig 9000 9001 '0.0.0.0' } 'config app : 0.0.0.0 refuse'
Assert-Throws { Assert-AppConfig 9000 9001 '::1' } 'config app : IPv6 refuse'
Assert-True ((Assert-AppConfig 9000 9001 '010.0.0.1') -eq '8.0.0.1') 'config app : 010.0.0.1 rendue normalisee (octal .NET)'
Assert-True ((Assert-AppConfig 9000 9001 '100.64.10') -eq '100.64.0.10') 'config app : 100.64.10 rendue normalisee'

# Noms d'expediteur : contrat Rust (1-32 ASCII [A-Za-z0-9._-],
# 'system' exact reserve, noms effectifs distincts), des deux cotes.
foreach ($pair in @(@($svcAst, 'install-services'), @($appAst, 'install-app'))) {
    . (Get-FunctionBlock $pair[0] 'Assert-SenderNames')
    $label = $pair[1]
    $names = Assert-SenderNames '' ''
    Assert-True ($names[0] -eq '' -and $names[1] -eq '') "$label noms : absents acceptes (defauts)"
    $names = Assert-SenderNames ' alice ' 'nova-1_.x'
    Assert-True ($names[0] -eq 'alice' -and $names[1] -eq 'nova-1_.x') "$label noms : trim + format Rust acceptes"
    Assert-True ((Assert-SenderNames ('n' * 32) '')[0].Length -eq 32) "$label noms : 32 caracteres acceptes"
    Assert-True ((Assert-SenderNames 'System' '')[0] -eq 'System') "$label noms : 'System' accepte (seul 'system' exact est reserve, contrat Rust)"
    Assert-Throws { Assert-SenderNames 'system' '' } "$label noms : -UserName system refuse"
    Assert-Throws { Assert-SenderNames '' 'system' } "$label noms : -AgentName system refuse"
    Assert-Throws { Assert-SenderNames 'alice' 'alice' } "$label noms : noms identiques refuses"
    Assert-Throws { Assert-SenderNames 'agent' '' } "$label noms : -UserName agent refuse (defaut agent)"
    Assert-Throws { Assert-SenderNames '' 'user' } "$label noms : -AgentName user refuse (defaut user)"
    Assert-Throws { Assert-SenderNames ('n' * 33) '' } "$label noms : 33 caracteres refuses"
    Assert-Throws { Assert-SenderNames 'bad name' '' } "$label noms : espace interne refuse"
    Assert-Throws { Assert-SenderNames 'bad/name' '' } "$label noms : slash refuse"
    Assert-Throws { Assert-SenderNames "caf$([char]0xE9)" '' } "$label noms : accent refuse (ASCII seulement)"
    Assert-Throws { Assert-SenderNames '   ' '' } "$label noms : blanc seul refuse"
    # Paire effective avec variable persistee conservee (nom omis).
    Assert-Throws { Assert-SenderNames '' 'alice' 'alice' '' } "$label noms : -AgentName egal a EVE_USER_NAME existant refuse"
    Assert-Throws { Assert-SenderNames 'alice' '' '' 'alice' } "$label noms : -UserName egal a EVE_AGENT_NAME existant refuse"
    $names = Assert-SenderNames '' 'nova' 'alice' ''
    Assert-True ($names[0] -eq '' -and $names[1] -eq 'nova') "$label noms : persistee valide conservee, non reecrite"
    $names = Assert-SenderNames 'bob' 'alice' 'alice' ''
    Assert-True ($names[0] -eq 'bob' -and $names[1] -eq 'alice') "$label noms : persistee ecrasee par parametre, paire valide"
    Assert-Throws { Assert-SenderNames '' 'nova' 'bad name' '' } "$label noms : variable existante invalide refusee"
    Assert-Throws { Assert-SenderNames '' 'nova' 'system' '' } "$label noms : variable existante system refusee"
    $names = Assert-SenderNames '' '' 'alice' 'nova'
    Assert-True ($names[0] -eq '' -and $names[1] -eq '') "$label noms : paire persistee valide acceptee sans reecriture"
}

# Chemins : formes acceptees/refusees, boucle sur les 5 copies
# (duplication assumee, aucun module commun).
$env:EVE_TEST_DIR = 'C:\EveTestFix3'
try {
    foreach ($pair in @(@($svcAst, 'install-services'),
                        @($appAst, 'install-app'),
                        @($depAst, 'deploy-services'),
                        @($uniAst, 'uninstall-services'),
                        @($runAst, 'eve-run'))) {
        . (Get-FunctionBlock $pair[0] 'Resolve-EvePath')
        $label = $pair[1]
        Assert-True ([IO.Path]::IsPathRooted((Resolve-EvePath 'relatif\dossier'))) "$label chemins : relatif absolutise"
        Assert-True ((Resolve-EvePath 'a\..\b') -eq (Join-Path (Get-Location).Path 'b')) "$label chemins : .. normalise"
        Assert-True ((Resolve-EvePath 'C:\Program Files\Eve') -eq 'C:\Program Files\Eve') "$label chemins : absolu lecteur inchange"
        Assert-True ((Resolve-EvePath 'C:/Eve') -eq 'C:\Eve') "$label chemins : C:/ normalise en C:\"
        Assert-True ((Resolve-EvePath '\\serveur\partage\Eve') -eq '\\serveur\partage\Eve') "$label chemins : UNC accepte"
        Assert-True ((Resolve-EvePath '//serveur/partage/Eve') -eq '\\serveur\partage\Eve') "$label chemins : UNC // normalise"
        Assert-True ((Resolve-EvePath '~\eve') -eq (Join-Path $HOME 'eve')) "$label chemins : ~ resolu depuis le profil"
        Assert-True ((Resolve-EvePath '%EVE_TEST_DIR%\sub') -eq 'C:\EveTestFix3\sub') "$label chemins : %VAR% expanse"
        Assert-True ((Resolve-EvePath '%ProgramData%\Eve') -eq (Join-Path $env:ProgramData 'Eve')) "$label chemins : %ProgramData% expanse, pas litteral"
        Assert-True ((Resolve-EvePath '\racine') -eq (Join-Path (Get-Location).Path 'racine')) "$label chemins : \racine resolu depuis le dossier courant"
        Assert-Throws { Resolve-EvePath 'C:relatif\eve' } "$label chemins : drive-relatif C:relatif refuse"
        Assert-Throws { Resolve-EvePath 'C:' } "$label chemins : drive-relatif C: seul refuse"
        Assert-Throws { Resolve-EvePath '%EVE_VARIABLE_INCONNUE_FIX3%\Eve' } "$label chemins : variable inconnue refusee"
        Assert-Throws { Resolve-EvePath '  ' } "$label chemins : vide refuse"
    }
} finally {
    Remove-Item Env:EVE_TEST_DIR -ErrorAction SilentlyContinue
}

# Dossiers geres disjoints : validation pure extraite par AST
# des 3 copies (install-services, install-app, uninstall).
# Freres et prefixe textuel acceptes ; identiques (casse,
# separateurs, slash final) et imbriques refuses, message
# nommant les deux parametres.
foreach ($pair in @(@($svcAst, 'install-services'),
                    @($appAst, 'install-app'),
                    @($uniAst, 'uninstall-services'))) {
    . (Get-FunctionBlock $pair[0] 'Assert-EveDirsDisjoint')
    $label = $pair[1]
    $ok = $true
    try {
        Assert-EveDirsDisjoint @(
            @('-DataDir', 'C:\ProgramData\Eve\data'),
            @('-LogDir', 'C:\ProgramData\Eve\logs'))
    } catch { $ok = $false }
    Assert-True $ok "$label disjoint : data/logs freres sous parent Eve acceptes"
    $ok = $true
    try {
        Assert-EveDirsDisjoint @(
            @('-DataDir', 'C:\Eve'),
            @('-LogDir', 'C:\EveData'))
    } catch { $ok = $false }
    Assert-True $ok "$label disjoint : prefixe textuel C:\Eve / C:\EveData accepte"
    $ok = $true
    try {
        Assert-EveDirsDisjoint @(
            @('-DataDir', '\\serveur\partage\Eve'),
            @('-LogDir', '\\serveur\partage\EveData'))
    } catch { $ok = $false }
    Assert-True $ok "$label disjoint : UNC freres acceptes"
    Assert-ThrowsMessage {
        Assert-EveDirsDisjoint @(
            @('-DataDir', 'C:\EveData\'),
            @('-LogDir', 'c:/evedata'))
    } '-DataDir.*-LogDir' "$label disjoint : identiques (casse/separateurs/slash final) refuses, message nomme les deux"
    Assert-ThrowsMessage {
        Assert-EveDirsDisjoint @(
            @('-DataDir', 'C:\EveData'),
            @('-LogDir', 'C:\EveData\logs'))
    } '-LogDir.*dans -DataDir' "$label disjoint : imbrique descendant refuse"
    Assert-ThrowsMessage {
        Assert-EveDirsDisjoint @(
            @('-LogDir', 'C:\EveData\logs'),
            @('-DataDir', 'C:\EveData'))
    } '-LogDir.*dans -DataDir' "$label disjoint : imbrique ancetre refuse (ordre inverse)"
    Assert-Throws {
        Assert-EveDirsDisjoint @(
            @('-DataDir', 'C:\'),
            @('-LogDir', 'C:\Eve\logs'))
    } "$label disjoint : racine lecteur ancetre refusee"
    Assert-Throws {
        Assert-EveDirsDisjoint @(
            @('-DataDir', '\\serveur\partage\Eve'),
            @('-LogDir', '\\serveur\partage\Eve\logs'))
    } "$label disjoint : UNC imbrique refuse"
}

# Invoke-Native : throw sur code non nul.
. (Get-FunctionBlock $svcAst 'Invoke-Native')
Invoke-Native 'cmd ok' 'cmd.exe' @('/c', 'exit 0')
Assert-True $true 'Invoke-Native : exit 0 accepte'
Assert-Throws { Invoke-Native 'cmd ko' 'cmd.exe' @('/c', 'exit 3') } 'Invoke-Native : exit 3 throw'

# Profil : apostrophes, remplacement litteral, idempotence.
. (Get-FunctionBlock $appAst 'Get-EveProfileBlock')
. (Get-FunctionBlock $appAst 'Update-EveProfileContent')
. (Get-FunctionBlock $appAst 'Read-ProfileFile')
. (Get-FunctionBlock $appAst 'Write-ProfileFile')
$block = Get-EveProfileBlock "C:\Users\O'Brien\Eve"
Assert-True ($block -match [regex]::Escape("O''Brien")) "profil : apostrophe doublee (O'Brien)"
$tokens = $null; $errors = $null
[void][Management.Automation.Language.Parser]::ParseInput($block, [ref]$tokens, [ref]$errors)
Assert-True ($errors.Count -eq 0) "profil : bloc O'Brien parse sans erreur"
$old = "# avant`r`n# >>> Eve (install-app) >>>`r`nfunction eve { 'ancien `$1 `$&' }`r`n# <<< Eve (install-app) <<<`r`n# apres`r`n"
$updated = Update-EveProfileContent $old $block
Assert-True ($updated -match [regex]::Escape("O''Brien")) 'profil : bloc remplace'
Assert-True ($updated -notmatch 'ancien') 'profil : ancien bloc parti'
Assert-True ($updated -match '# avant' -and $updated -match '# apres') 'profil : reste preserve'
Assert-True ((Update-EveProfileContent $updated $block) -eq $updated) 'profil : idempotent'
$dollarBlock = "# >>> Eve (install-app) >>>`nfunction eve { '`$1 `$& `$`$' }`n# <<< Eve (install-app) <<<`n"
$lit = Update-EveProfileContent $old $dollarBlock
Assert-True ($lit.Contains('$1 $& $$')) 'profil : $1/$& litteraux (MatchEvaluator)'

# Encodages de profil preserves (BOM UTF-8, UTF-16 LE, UTF-8 sans BOM).
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("eve-test-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force $tmp | Out-Null
try {
    $cases = @(
        @{ Name = 'utf8-bom'; Enc = (New-Object Text.UTF8Encoding $true); Bom = @(0xEF, 0xBB, 0xBF) },
        @{ Name = 'utf16-le'; Enc = (New-Object Text.UnicodeEncoding $false, $true); Bom = @(0xFF, 0xFE) },
        @{ Name = 'utf8'; Enc = (New-Object Text.UTF8Encoding $false); Bom = @() }
    )
    foreach ($case in $cases) {
        $path = Join-Path $tmp ($case.Name + '.ps1')
        $content = "# caf$([char]0xE9)`r`n" + $old
        [IO.File]::WriteAllText($path, $content, $case.Enc)
        $read = Read-ProfileFile $path
        Write-ProfileFile $path (Update-EveProfileContent $read.Text $block) $read.Encoding
        $bytes = [IO.File]::ReadAllBytes($path)
        $bomOk = $true
        for ($i = 0; $i -lt $case.Bom.Count; $i++) {
            if ($bytes[$i] -ne $case.Bom[$i]) { $bomOk = $false }
        }
        if ($case.Bom.Count -eq 0 -and $bytes[0] -eq 0xEF) { $bomOk = $false }
        Assert-True $bomOk "profil $($case.Name) : BOM preserve"
        $again = Read-ProfileFile $path
        Assert-True ($again.Text.Contains("caf$([char]0xE9)")) "profil $($case.Name) : accent preserve"
        Assert-True ($again.Text.Contains("O''Brien")) "profil $($case.Name) : bloc a jour"
    }

    # ACL exacte : grant explicite preexistant inconnu (Authenticated
    # Users Modify, Everyone Full, Deny Users en ecriture) + enfant
    # Everyone. Apres Set-EveDirAcl, seuls les SID attendus
    # subsistent, enfant realigne ; la relecture refuse tout grant
    # rajoute ou modifie. Compte virtuel volontairement inexistant :
    # son SID est calcule. Deny en droits d'ecriture explicites
    # (WD,AD,WEA,WA), jamais le W d'icacls : W inclut Synchronize,
    # qui bloque l'enumeration du dossier (Get-ChildItem, .NET, dir)
    # pour un token non eleve sans SeBackupPrivilege (runner CI) ;
    # un token eleve le masque. Le Deny reste un preexistant inconnu
    # a purger par la reconstruction.
    $me = "$env:USERDOMAIN\$env:USERNAME"
    $meSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    foreach ($pair in @(@($svcAst, 'install-services'),
                        @($appAst, 'install-app'))) {
        . (Get-FunctionBlock $pair[0] 'Invoke-Native')
        . (Get-FunctionBlock $pair[0] 'Get-VirtualServiceSid')
        . (Get-FunctionBlock $pair[0] 'Resolve-AccountSid')
        . (Get-FunctionBlock $pair[0] 'Get-EveAclExpected')
        . (Get-FunctionBlock $pair[0] 'Get-EveOwnerSid')
        . (Get-FunctionBlock $pair[0] 'Assert-EveNoReparsePoint')
        . (Get-FunctionBlock $pair[0] 'Get-EveDescendants')
        . (Get-FunctionBlock $pair[0] 'Assert-EveDirTreeSafe')
        . (Get-FunctionBlock $pair[0] 'Get-EveTokenSids')
        . (Get-FunctionBlock $pair[0] 'Test-EveAdmin')
        . (Get-FunctionBlock $pair[0] 'Get-EveWriteOwnerSids')
        . (Get-FunctionBlock $pair[0] 'Test-EveOwnerCorrectable')
        . (Get-FunctionBlock $pair[0] 'Assert-EveOwnerAllowedOrCorrectable')
        if ($pair[1] -eq 'install-app') {
            . (Get-FunctionBlock $pair[0] 'Assert-EveOwnerPreflight')
        }
        . (Get-FunctionBlock $pair[0] 'Set-EveDirAcl')
        . (Get-FunctionBlock $pair[0] 'Assert-EveDirAcl')
        $label = $pair[1]
        $aclDir = Join-Path $tmp "acl-$label"
        New-Item -ItemType Directory -Force $aclDir | Out-Null
        [IO.File]::WriteAllText((Join-Path $aclDir 'enfant.txt'), 'x')
        Invoke-Native 'icacls preexistant' 'icacls' @($aclDir, '/grant',
            '*S-1-5-11:(OI)(CI)M', '*S-1-1-0:(OI)(CI)F')
        Invoke-Native 'icacls deny preexistant' 'icacls' @($aclDir, '/deny',
            '*S-1-5-32-545:(OI)(CI)(WD,AD,WEA,WA)')
        Invoke-Native 'icacls enfant preexistant' 'icacls' @(
            (Join-Path $aclDir 'enfant.txt'), '/grant', '*S-1-1-0:F')
        $grants = @(
            @{ Account = 'S-1-5-18'; Rights = 'FullControl' },
            @{ Account = 'S-1-5-32-544'; Rights = 'FullControl' },
            @{ Account = $me; Rights = 'Modify' },
            @{ Account = 'NT SERVICE\EveSvcInexistantTest'; Rights = 'ReadAndExecute' })
        if ($label -eq 'install-services' -and (Test-EveAdmin)) {
            $ownerSid = 'S-1-5-32-544'
            $allowedOwners = @('S-1-5-32-544')
            $allowedChildOwners = @('S-1-5-32-544')
        } else {
            # Sans admin (runner CI), poser l'owner Administrateurs
            # est impossible (groupe en deny-only : SetOwner refuse,
            # "security identifier is not allowed to be the owner") :
            # la copie install-services est alors exercee avec
            # l'owner compte courant, reconstruction DACL exacte,
            # purge du Deny, enfant explicite et refus inconnus
            # compris. La pose owner Administrateurs reste couverte
            # en admin (cette section + sequence services).
            if ($label -eq 'install-services') {
                Write-Host '  note install-services ACL : sans admin, owner compte courant (pose owner Administrateurs couverte en admin)'
            }
            $ownerSid = $meSid
            $allowedOwners = @($meSid, 'S-1-5-32-544', 'S-1-5-18')
            $allowedChildOwners = $allowedOwners +
                @((Get-VirtualServiceSid 'EveSvcInexistantTest'))
        }
        Assert-Throws { Assert-EveDirAcl $aclDir $grants $allowedOwners $allowedChildOwners } "$label ACL : relecture refuse l'etat preexistant inconnu avant reconstruction"
        if ($label -eq 'install-services' -and -not (Test-EveAdmin)) {
            Assert-Throws { Assert-EveDirAcl $aclDir $grants @('S-1-5-32-544') @('S-1-5-32-544') } 'install-services ACL : allowlist owner Administrateurs seul refuse l''owner compte courant'
        }
        Set-EveDirAcl $aclDir $grants $ownerSid $allowedOwners $allowedChildOwners
        $aclOk = $true
        try { Assert-EveDirAcl $aclDir $grants $allowedOwners $allowedChildOwners } catch { $aclOk = $false }
        Assert-True $aclOk "$label ACL : allowlist exacte apres reconstruction"
        Assert-True ($allowedOwners -contains (Get-EveOwnerSid $aclDir)) "$label ACL : owner dossier dans l'allowlist"
        Assert-True ($allowedChildOwners -contains (Get-EveOwnerSid (Join-Path $aclDir 'enfant.txt'))) "$label ACL : owner enfant dans l'allowlist"
        # Grant explicite rajoute sur un enfant : relecture refuse,
        # Set-EveDirAcl repare (realigne), relecture repasse.
        Invoke-Native 'icacls enfant explicite' 'icacls' @(
            (Join-Path $aclDir 'enfant.txt'), '/grant', '*S-1-1-0:F')
        Assert-Throws { Assert-EveDirAcl $aclDir $grants $allowedOwners $allowedChildOwners } "$label ACL : relecture refuse un grant explicite enfant"
        Set-EveDirAcl $aclDir $grants $ownerSid $allowedOwners $allowedChildOwners
        $aclOk = $true
        try { Assert-EveDirAcl $aclDir $grants $allowedOwners $allowedChildOwners } catch { $aclOk = $false }
        Assert-True $aclOk "$label ACL : enfant explicite repare par reconstruction"
        $sids = @((Get-Acl $aclDir).Access | ForEach-Object {
            $_.IdentityReference.Translate(
                [Security.Principal.SecurityIdentifier]).Value })
        Assert-True ($sids -notcontains 'S-1-5-11') "$label ACL : Authenticated Users preexistant supprime"
        Assert-True ($sids -notcontains 'S-1-1-0') "$label ACL : Everyone preexistant supprime"
        Assert-True ($sids -notcontains 'S-1-5-32-545') "$label ACL : Deny Users preexistant supprime"
        Assert-True ($sids -contains (Get-VirtualServiceSid 'EveSvcInexistantTest')) "$label ACL : SID virtuel pose avant creation du service"
        $childSids = @((Get-Acl (Join-Path $aclDir 'enfant.txt')).Access |
            ForEach-Object { $_.IdentityReference.Translate(
                [Security.Principal.SecurityIdentifier]).Value })
        Assert-True ($childSids -notcontains 'S-1-1-0') "$label ACL : enfant realigne, Everyone parti"
        Invoke-Native 'icacls rajout inconnu' 'icacls' @($aclDir, '/grant',
            '*S-1-5-11:(OI)(CI)M')
        Assert-Throws { Assert-EveDirAcl $aclDir $grants $allowedOwners $allowedChildOwners } "$label ACL : relecture refuse un grant inconnu rajoute"
        Invoke-Native 'icacls retrait inconnu' 'icacls' @($aclDir, '/remove:g',
            '*S-1-5-11')
        Invoke-Native 'icacls droits modifies' 'icacls' @($aclDir, '/grant:r',
            "${me}:(OI)(CI)F")
        Assert-Throws { Assert-EveDirAcl $aclDir $grants $allowedOwners $allowedChildOwners } "$label ACL : relecture refuse des droits modifies"
        Invoke-Native 'icacls nettoyage test' 'icacls' @($aclDir, '/grant',
            "${me}:(OI)(CI)F", '/T')
        Remove-Item $aclDir -Recurse -Force
    }

    # Owner corrigeable : logique pure, des deux cotes.
    foreach ($pair in @(@($svcAst, 'install-services'),
                        @($appAst, 'install-app'))) {
        . (Get-FunctionBlock $pair[0] 'Test-EveOwnerCorrectable')
        $label = $pair[1]
        Assert-True (Test-EveOwnerCorrectable 'S-1-5-32-546' @($meSid) $true @()) "$label owner : admin corrige un owner etranger"
        Assert-True (Test-EveOwnerCorrectable $meSid @($meSid) $false @()) "$label owner : owner du token corrigeable sans admin"
        Assert-True (Test-EveOwnerCorrectable 'S-1-5-32-546' @($meSid) $false @($meSid)) "$label owner : grant WRITE_OWNER corrigeable sans admin"
        Assert-True (-not (Test-EveOwnerCorrectable 'S-1-5-32-546' @($meSid) $false @())) "$label owner : etranger sans droit non corrigeable (refus)"
        Assert-True (-not (Test-EveOwnerCorrectable 'S-1-5-32-546' @($meSid) $false @('S-1-5-32-545'))) "$label owner : WRITE_OWNER d'un autre SID ne corrige pas"
    }

    # Jonction preexistante (dossier et enfant) + owner etranger,
    # sur temporaires uniquement, des deux cotes. Preuve avant/
    # apres : SDDL complete de la cible inchangee, rien cree dedans.
    foreach ($pair in @(@($svcAst, 'install-services'),
                        @($appAst, 'install-app'))) {
        . (Get-FunctionBlock $pair[0] 'Invoke-Native')
        . (Get-FunctionBlock $pair[0] 'Get-VirtualServiceSid')
        . (Get-FunctionBlock $pair[0] 'Resolve-AccountSid')
        . (Get-FunctionBlock $pair[0] 'Get-EveAclExpected')
        . (Get-FunctionBlock $pair[0] 'Get-EveOwnerSid')
        . (Get-FunctionBlock $pair[0] 'Assert-EveNoReparsePoint')
        . (Get-FunctionBlock $pair[0] 'Get-EveDescendants')
        . (Get-FunctionBlock $pair[0] 'Assert-EveDirTreeSafe')
        . (Get-FunctionBlock $pair[0] 'Get-EveTokenSids')
        . (Get-FunctionBlock $pair[0] 'Test-EveAdmin')
        . (Get-FunctionBlock $pair[0] 'Get-EveWriteOwnerSids')
        . (Get-FunctionBlock $pair[0] 'Test-EveOwnerCorrectable')
        . (Get-FunctionBlock $pair[0] 'Assert-EveOwnerAllowedOrCorrectable')
        if ($pair[1] -eq 'install-app') {
            . (Get-FunctionBlock $pair[0] 'Assert-EveOwnerPreflight')
        }
        . (Get-FunctionBlock $pair[0] 'Set-EveDirAcl')
        . (Get-FunctionBlock $pair[0] 'Assert-EveDirAcl')
        $label = $pair[1]
        $grants = @(
            @{ Account = 'S-1-5-18'; Rights = 'FullControl' },
            @{ Account = 'S-1-5-32-544'; Rights = 'FullControl' },
            @{ Account = $me; Rights = 'Modify' },
            @{ Account = 'NT SERVICE\EveSvcInexistantTest'; Rights = 'ReadAndExecute' })
        if ($label -eq 'install-services') {
            $ownerSid = 'S-1-5-32-544'
            $allowedOwners = @('S-1-5-32-544')
            $allowedChildOwners = @('S-1-5-32-544')
        } else {
            $ownerSid = $meSid
            $allowedOwners = @($meSid, 'S-1-5-32-544', 'S-1-5-18')
            $allowedChildOwners = $allowedOwners +
                @((Get-VirtualServiceSid 'EveSvcInexistantTest'))
        }
        $target = Join-Path $tmp "jonction-cible-$label"
        New-Item -ItemType Directory -Force $target | Out-Null
        [IO.File]::WriteAllText((Join-Path $target 'secret.txt'), 's')
        $sddlAvant = (Get-Acl $target).Sddl
        $link = Join-Path $tmp "jonction-lien-$label"
        New-Item -ItemType Junction -Path $link -Target $target | Out-Null
        Assert-Throws { Set-EveDirAcl $link $grants $ownerSid $allowedOwners $allowedChildOwners } "$label jonction : Set-EveDirAcl refuse un dossier jonction"
        Assert-Throws { Assert-EveDirAcl $link $grants $allowedOwners $allowedChildOwners } "$label jonction : relecture refuse un dossier jonction"
        Assert-True ((Get-Acl $target).Sddl -eq $sddlAvant) "$label jonction : ACL de la cible inchangees"
        Assert-True (-not (Test-Path (Join-Path $target 'results'))) "$label jonction : rien cree dans la cible"
        [IO.Directory]::Delete($link, $false)
        $parentDir = Join-Path $tmp "jonction-parent-$label"
        New-Item -ItemType Directory -Force $parentDir | Out-Null
        $childLink = Join-Path $parentDir 'sous-lien'
        New-Item -ItemType Junction -Path $childLink -Target $target | Out-Null
        Assert-Throws { Set-EveDirAcl $parentDir $grants $ownerSid $allowedOwners $allowedChildOwners } "$label jonction : Set-EveDirAcl refuse un enfant jonction"
        Assert-True ((Get-Acl $target).Sddl -eq $sddlAvant) "$label jonction enfant : ACL de la cible inchangees"
        [IO.Directory]::Delete($childLink, $false)
        Remove-Item $parentDir -Recurse -Force
        Remove-Item $target -Recurse -Force
        # Owner etranger (Guests) dossier + enfant : jamais accepte
        # par la relecture ; corrige selon les droits du processus
        # de test, ou refuse sans changement. Poser un owner tiers
        # exige admin : section sautee (dite) sans admin.
        if (Test-EveAdmin) {
            $foreignDir = Join-Path $tmp "owner-etranger-$label"
            New-Item -ItemType Directory -Force $foreignDir | Out-Null
            [IO.File]::WriteAllText((Join-Path $foreignDir 'enfant.txt'), 'x')
            Invoke-Native 'icacls owner etranger dossier' 'icacls' @(
                $foreignDir, '/setowner', '*S-1-5-32-546')
            Invoke-Native 'icacls owner etranger enfant' 'icacls' @(
                (Join-Path $foreignDir 'enfant.txt'), '/setowner', '*S-1-5-32-546')
            Assert-Throws { Assert-EveDirAcl $foreignDir $grants $allowedOwners $allowedChildOwners } "$label owner : relecture refuse un owner etranger"
            $setThrew = $false
            try {
                Set-EveDirAcl $foreignDir $grants $ownerSid $allowedOwners $allowedChildOwners
            } catch { $setThrew = $true }
            if ($setThrew) {
                Assert-True ((Get-EveOwnerSid $foreignDir) -eq 'S-1-5-32-546') "$label owner : refus sans changement d'owner"
            } else {
                Assert-True ((Get-EveOwnerSid $foreignDir) -eq $ownerSid) "$label owner : owner etranger corrige vers l'owner attendu"
                Assert-True ($allowedChildOwners -contains (Get-EveOwnerSid (Join-Path $foreignDir 'enfant.txt'))) "$label owner : owner enfant etranger corrige"
                $aclOk = $true
                try { Assert-EveDirAcl $foreignDir $grants $allowedOwners $allowedChildOwners } catch { $aclOk = $false }
                Assert-True $aclOk "$label owner : allowlist exacte apres correction"
            }
            Invoke-Native 'icacls nettoyage owner' 'icacls' @(
                $foreignDir, '/grant', "${me}:(OI)(CI)F", '/T')
            Remove-Item $foreignDir -Recurse -Force
        } else {
            Write-Host "  skip $label owner etranger : poser un owner tiers exige admin"
        }
    }

    # uninstall : arbre a supprimer contenant une jonction refuse.
    . (Get-FunctionBlock $uniAst 'Assert-EveNoReparsePoint')
    . (Get-FunctionBlock $uniAst 'Get-EveDescendants')
    . (Get-FunctionBlock $uniAst 'Assert-EveDirTreeSafe')
    $uniTarget = Join-Path $tmp 'uninstall-cible'
    New-Item -ItemType Directory -Force $uniTarget | Out-Null
    [IO.File]::WriteAllText((Join-Path $uniTarget 'secret.txt'), 's')
    $uniTree = Join-Path $tmp 'uninstall-arbre'
    New-Item -ItemType Directory -Force $uniTree | Out-Null
    New-Item -ItemType Junction -Path (Join-Path $uniTree 'lien') -Target $uniTarget | Out-Null
    Assert-Throws { Assert-EveDirTreeSafe $uniTree } 'uninstall jonction : arbre avec enfant jonction refuse avant suppression'
    Assert-Throws { Assert-EveDirTreeSafe (Join-Path $uniTree 'lien') } 'uninstall jonction : dossier jonction refuse avant suppression'
    [IO.Directory]::Delete((Join-Path $uniTree 'lien'), $false)
    Remove-Item $uniTree, $uniTarget -Recurse -Force

    # Parent Eve : data exclu du realignement/relecture du parent
    # (ACL exacte propre), enfant inconnu repare, jonction refusee.
    . (Get-FunctionBlock $svcAst 'Invoke-Native')
    . (Get-FunctionBlock $svcAst 'Get-VirtualServiceSid')
    . (Get-FunctionBlock $svcAst 'Resolve-AccountSid')
    . (Get-FunctionBlock $svcAst 'Get-EveAclExpected')
    . (Get-FunctionBlock $svcAst 'Get-EveOwnerSid')
    . (Get-FunctionBlock $svcAst 'Assert-EveNoReparsePoint')
    . (Get-FunctionBlock $svcAst 'Get-EveDescendants')
    . (Get-FunctionBlock $svcAst 'Assert-EveDirTreeSafe')
    . (Get-FunctionBlock $svcAst 'Get-EveTokenSids')
    . (Get-FunctionBlock $svcAst 'Test-EveAdmin')
    . (Get-FunctionBlock $svcAst 'Get-EveWriteOwnerSids')
    . (Get-FunctionBlock $svcAst 'Test-EveOwnerCorrectable')
    . (Get-FunctionBlock $svcAst 'Assert-EveOwnerAllowedOrCorrectable')
    . (Get-FunctionBlock $svcAst 'Set-EveDirAcl')
    . (Get-FunctionBlock $svcAst 'Assert-EveDirAcl')
    $eveParent = Join-Path $tmp 'Eve'
    $eveData = Join-Path $eveParent 'data'
    New-Item -ItemType Directory -Force $eveData | Out-Null
    [IO.File]::WriteAllText((Join-Path $eveData 'token.txt'), 't')
    [IO.File]::WriteAllText((Join-Path $eveParent 'inconnu.txt'), 'i')
    Invoke-Native 'icacls inconnu parent' 'icacls' @(
        (Join-Path $eveParent 'inconnu.txt'), '/grant', '*S-1-1-0:F')
    $parentAllowed = @($meSid, 'S-1-5-32-544', 'S-1-5-18')
    $parentChildAllowed = $parentAllowed +
        @((Get-VirtualServiceSid 'EveSvcInexistantTest'))
    $dataGrantsTest = @(
        @{ Account = 'S-1-5-18'; Rights = 'FullControl' },
        @{ Account = 'S-1-5-32-544'; Rights = 'FullControl' },
        @{ Account = $me; Rights = 'Modify' },
        @{ Account = 'NT SERVICE\EveSvcInexistantTest'; Rights = 'Modify' })
    $parentGrantsTest = @(
        @{ Account = 'S-1-5-18'; Rights = 'FullControl' },
        @{ Account = 'S-1-5-32-544'; Rights = 'FullControl' },
        @{ Account = $me; Rights = 'ReadAndExecute' },
        @{ Account = 'NT SERVICE\EveSvcInexistantTest'; Rights = 'ReadAndExecute' })
    Set-EveDirAcl $eveData $dataGrantsTest $meSid $parentAllowed $parentChildAllowed
    $dataSddl = (Get-Acl $eveData).Sddl
    Set-EveDirAcl $eveParent $parentGrantsTest $meSid $parentAllowed $parentChildAllowed @($eveData)
    $aclOk = $true
    try { Assert-EveDirAcl $eveParent $parentGrantsTest $parentAllowed $parentChildAllowed @($eveData) } catch { $aclOk = $false }
    Assert-True $aclOk 'parent Eve : allowlist exacte avec data exclu'
    Assert-True ((Get-Acl $eveData).Sddl -eq $dataSddl) 'parent Eve : ACL de data inchangees par le parent'
    $inconnuSids = @((Get-Acl (Join-Path $eveParent 'inconnu.txt')).Access |
        ForEach-Object { $_.IdentityReference.Translate(
            [Security.Principal.SecurityIdentifier]).Value })
    Assert-True ($inconnuSids -notcontains 'S-1-1-0') 'parent Eve : enfant inconnu realigne, Everyone parti'
    Assert-Throws { Assert-EveDirAcl $eveParent $parentGrantsTest $parentAllowed $parentChildAllowed } 'parent Eve : sans exclusion, data explicite fait echouer la relecture'
    # Parent exact en ReadAndExecute pour le compte courant :
    # creer la jonction exige l'ecriture (un token eleve passe par
    # le grant Administrateurs, un token non eleve non). Grant
    # temporaire heritable (le lien herite l'ecriture pour poser
    # le reparse ; data, DACL protegee, n'est pas touchee), apres
    # les relectures du parent.
    Invoke-Native 'icacls ecriture parent jonction' 'icacls' @(
        $eveParent, '/grant', "${me}:(OI)(CI)M")
    New-Item -ItemType Junction -Path (Join-Path $eveParent 'lien') -Target $eveData | Out-Null
    Assert-Throws { Set-EveDirAcl $eveParent $parentGrantsTest $meSid $parentAllowed $parentChildAllowed @($eveData) } 'parent Eve : enfant jonction refuse malgre exclusion data'
    [IO.Directory]::Delete((Join-Path $eveParent 'lien'), $false)
    Invoke-Native 'icacls nettoyage parent' 'icacls' @(
        $eveParent, '/grant', "${me}:(OI)(CI)F", '/T')
    Remove-Item $eveParent -Recurse -Force

    # Parents Eve imbriques (cas exact -DataDir <tmp>\Eve\data,
    # -LogDir <tmp>\Eve\sub\Eve\logs) : le parent interieur, a
    # l'ACL exacte protegee, est exclu du realignement et de la
    # relecture du parent exterieur (comme tout dossier gere
    # place dessous) ; sequence de l'installeur rejouee sur
    # temporaires, intermediaire sub non exclu realigne.
    Assert-True ($text['install-services.ps1'] -match '\$parentExclude = @\(\$InstallDir, \$DataDir, \$LogDir, \$ExecutorDir\)') 'install-services : parents Eve interieurs exclus via parentExclude'
    $nestedRoot = Join-Path $tmp 'parents-imbriques'
    $outerEve = Join-Path $nestedRoot 'Eve'
    $nestedData = Join-Path $outerEve 'data'
    $innerEve = Join-Path $outerEve 'sub\Eve'
    $nestedLogs = Join-Path $innerEve 'logs'
    New-Item -ItemType Directory -Force $nestedData, $nestedLogs | Out-Null
    [IO.File]::WriteAllText((Join-Path $nestedData 'token.txt'), 't')
    [IO.File]::WriteAllText((Join-Path $outerEve 'sub\inconnu.txt'), 'i')
    Invoke-Native 'icacls inconnu sub' 'icacls' @(
        (Join-Path $outerEve 'sub\inconnu.txt'), '/grant', '*S-1-1-0:F')
    $nestedExclude = @((Join-Path $nestedRoot 'install'),
        $nestedData, $nestedLogs, (Join-Path $nestedRoot 'executor'),
        $outerEve, $innerEve)
    foreach ($dir in $outerEve, $innerEve) {
        Set-EveDirAcl $dir $parentGrantsTest $meSid $parentAllowed $parentChildAllowed $nestedExclude
    }
    foreach ($dir in $nestedData, $nestedLogs) {
        Set-EveDirAcl $dir $dataGrantsTest $meSid $parentAllowed $parentChildAllowed
    }
    $nestedOk = $true
    try {
        foreach ($dir in $outerEve, $innerEve) {
            Assert-EveDirAcl $dir $parentGrantsTest $parentAllowed $parentChildAllowed $nestedExclude
        }
        foreach ($dir in $nestedData, $nestedLogs) {
            Assert-EveDirAcl $dir $dataGrantsTest $parentAllowed $parentChildAllowed
        }
    } catch { $nestedOk = $false }
    Assert-True $nestedOk 'parents Eve imbriques : ACL exacte exterieur/interieur/data/logs'
    $innerSddl = (Get-Acl $innerEve).Sddl
    Set-EveDirAcl $outerEve $parentGrantsTest $meSid $parentAllowed $parentChildAllowed $nestedExclude
    Assert-True ((Get-Acl $innerEve).Sddl -eq $innerSddl) 'parents Eve imbriques : ACL interieure inchangee par le parent exterieur'
    $subSids = @((Get-Acl (Join-Path $outerEve 'sub\inconnu.txt')).Access |
        ForEach-Object { $_.IdentityReference.Translate(
            [Security.Principal.SecurityIdentifier]).Value })
    Assert-True ($subSids -notcontains 'S-1-1-0') 'parents Eve imbriques : intermediaire sub non exclu realigne, Everyone parti'
    Assert-Throws { Assert-EveDirAcl $outerEve $parentGrantsTest $parentAllowed $parentChildAllowed @($nestedData, $nestedLogs) } 'parents Eve imbriques : sans exclusion interieure, relecture exterieure echoue'
    Invoke-Native 'icacls nettoyage imbriques' 'icacls' @(
        $nestedRoot, '/grant', "${me}:(OI)(CI)F", '/T')
    Remove-Item $nestedRoot -Recurse -Force

    # Sequence services complete sur temporaires + reinstallation
    # app apres services (owner Administrateurs, DACL deja exacte :
    # Set-EveDirAcl ne repose rien). Poser owner Administrateurs
    # exige admin : section sautee (dite) sans admin.
    if (Test-EveAdmin) {
        $simRoot = Join-Path $tmp 'sequence-services'
        $simParent = Join-Path $simRoot 'Eve'
        $simData = Join-Path $simParent 'data'
        $simLogs = Join-Path $simParent 'logs'
        $simExecutor = Join-Path $simRoot 'eve-chat'
        $simInstall = Join-Path $simRoot 'install'
        New-Item -ItemType Directory -Force $simData, $simLogs,
            (Join-Path $simExecutor 'results'), $simInstall | Out-Null
        [IO.File]::WriteAllText((Join-Path $simData 'token.txt'), 't')
        [IO.File]::WriteAllText((Join-Path $simExecutor 'commands.jsonl'), '{}')
        [IO.File]::WriteAllText((Join-Path $simInstall 'eve-console.exe'), 'x')
        $simSystem = @{ Account = 'S-1-5-18'; Rights = 'FullControl' }
        $simAdmins = @{ Account = 'S-1-5-32-544'; Rights = 'FullControl' }
        $simSvcModify = @(
            @{ Account = 'NT SERVICE\EveChatServer'; Rights = 'Modify' },
            @{ Account = 'NT SERVICE\EveConsoleWeb'; Rights = 'Modify' })
        $simSvcRead = @(
            @{ Account = 'NT SERVICE\EveChatServer'; Rights = 'ReadAndExecute' },
            @{ Account = 'NT SERVICE\EveConsoleWeb'; Rights = 'ReadAndExecute' })
        $simDataGrants = @($simSystem, $simAdmins,
            @{ Account = $me; Rights = 'Modify' }) + $simSvcModify
        $simExecutorGrants = @($simSystem, $simAdmins,
            @{ Account = $me; Rights = 'Modify' }) + $simSvcRead
        $simInstallGrants = @($simSystem, $simAdmins,
            @{ Account = $me; Rights = 'ReadAndExecute' }) + $simSvcRead
        $simParentGrants = $simInstallGrants
        $simExclude = @($simInstall, $simData, $simLogs, $simExecutor)
        Set-EveDirAcl $simParent $simParentGrants 'S-1-5-32-544' @('S-1-5-32-544') @('S-1-5-32-544') $simExclude
        Set-EveDirAcl $simData $simDataGrants 'S-1-5-32-544' @('S-1-5-32-544') @('S-1-5-32-544')
        Set-EveDirAcl $simLogs $simDataGrants 'S-1-5-32-544' @('S-1-5-32-544') @('S-1-5-32-544')
        Set-EveDirAcl $simExecutor $simExecutorGrants 'S-1-5-32-544' @('S-1-5-32-544') @('S-1-5-32-544')
        Set-EveDirAcl $simInstall $simInstallGrants 'S-1-5-32-544' @('S-1-5-32-544') @('S-1-5-32-544')
        $simOk = $true
        try {
            Assert-EveDirAcl $simParent $simParentGrants @('S-1-5-32-544') @('S-1-5-32-544') $simExclude
            Assert-EveDirAcl $simData $simDataGrants @('S-1-5-32-544') @('S-1-5-32-544')
            Assert-EveDirAcl $simLogs $simDataGrants @('S-1-5-32-544') @('S-1-5-32-544')
            Assert-EveDirAcl $simExecutor $simExecutorGrants @('S-1-5-32-544') @('S-1-5-32-544')
            Assert-EveDirAcl $simInstall $simInstallGrants @('S-1-5-32-544') @('S-1-5-32-544')
        } catch { $simOk = $false }
        Assert-True $simOk 'sequence services temp : parent/data/logs/executeur/install allowlist exacte'
        Assert-True ((Get-EveOwnerSid $simExecutor) -eq 'S-1-5-32-544') 'sequence services temp : owner executeur Administrateurs'
        Assert-True ((Get-EveOwnerSid (Join-Path $simData 'token.txt')) -eq 'S-1-5-32-544') 'sequence services temp : owner enfant Administrateurs'
        # Reinstallation app : owner Administrateurs accepte tel
        # quel, DACL deja exacte, rien repose (owner inchange).
        $appAllowed = @($meSid, 'S-1-5-32-544', 'S-1-5-18')
        $appChildAllowed = $appAllowed + @(
            (Get-VirtualServiceSid 'EveChatServer'),
            (Get-VirtualServiceSid 'EveConsoleWeb'))
        Set-EveDirAcl $simExecutor $simExecutorGrants $meSid $appAllowed $appChildAllowed
        Assert-True ((Get-EveOwnerSid $simExecutor) -eq 'S-1-5-32-544') 'reinstall app apres services : owner Administrateurs conserve, rien repose'
        $simOk = $true
        try { Assert-EveDirAcl $simExecutor $simExecutorGrants $appAllowed $appChildAllowed } catch { $simOk = $false }
        Assert-True $simOk 'reinstall app apres services : allowlist app exacte'
        Invoke-Native 'icacls nettoyage sequence' 'icacls' @(
            $simRoot, '/grant', "${me}:(OI)(CI)F", '/T')
        Remove-Item $simRoot -Recurse -Force
    } else {
        Write-Host '  skip sequence services temp : poser owner Administrateurs exige admin'
    }

    # Rollback binaires (faux fichiers, aucun service) : restauration
    # des deux, suppression d'un fichier absent avant, backup
    # manquant = warning sans masquer les autres restaurations.
    foreach ($pair in @(@($depAst, 'deploy-services'),
                        @($svcAst, 'install-services'))) {
        . (Get-FunctionBlock $pair[0] 'Backup-EveFile')
        . (Get-FunctionBlock $pair[0] 'Restore-EveBackups')
        $label = $pair[1]
        $rbDir = Join-Path $tmp "rollback-$label"
        New-Item -ItemType Directory -Force $rbDir | Out-Null
        $exe1 = Join-Path $rbDir 'eve-chat-server.exe'
        $exe2 = Join-Path $rbDir 'eve-console.exe'
        [IO.File]::WriteAllText($exe1, 'ancien1')
        [IO.File]::WriteAllText($exe2, 'ancien2')
        $script:backups = @()
        [void](Backup-EveFile $exe1 'test')
        [void](Backup-EveFile $exe2 'test')
        [IO.File]::WriteAllText($exe1, 'nouveau1')
        [IO.File]::WriteAllText($exe2, 'nouveau2')
        Restore-EveBackups
        Assert-True ([IO.File]::ReadAllText($exe1) -eq 'ancien1') "$label rollback : binaire 1 restaure"
        Assert-True ([IO.File]::ReadAllText($exe2) -eq 'ancien2') "$label rollback : binaire 2 restaure"
        $nouveau = Join-Path $rbDir 'nouveau.exe'
        $script:backups = @()
        [void](Backup-EveFile $nouveau 'test')
        [IO.File]::WriteAllText($nouveau, 'nouveau')
        Restore-EveBackups
        Assert-True (-not (Test-Path $nouveau)) "$label rollback : fichier absent avant supprime"
        $script:backups = @(
            @{ Dst = $exe1; Bak = (Join-Path $rbDir 'absent.bak') },
            @{ Dst = $exe2; Bak = "$exe2.bak-test" })
        [IO.File]::WriteAllText($exe2, 'nouveau2')
        Restore-EveBackups
        Assert-True ([IO.File]::ReadAllText($exe2) -eq 'ancien2') "$label rollback : backup manquant ne bloque pas l'autre restauration"
    }

    # WhatIf : plan seul, aucun dossier cree.
    $src = Join-Path $tmp 'release'
    New-Item -ItemType Directory -Force $src | Out-Null
    foreach ($exe in 'eve-chat-server.exe', 'eve-console.exe',
                     'eve-console-app.exe', 'eve-chat.exe', 'nssm.exe') {
        [IO.File]::WriteAllText((Join-Path $src $exe), 'factice')
    }
    $installDir = Join-Path $tmp 'ProgramFilesEve'
    $out = & (Join-Path $here 'install-services.ps1') -SourceDir $src `
        -NssmPath (Join-Path $src 'nssm.exe') -TailnetIp '100.64.0.10' `
        -InstallDir $installDir -DataDir (Join-Path $tmp 'data') `
        -LogDir (Join-Path $tmp 'logs') -ExecutorDir (Join-Path $tmp 'executor') `
        -WhatIf *>&1 | Out-String
    Assert-True ($out -match '\[plan\]') 'install-services -WhatIf : plan affiche'
    Assert-True (-not (Test-Path $installDir)) 'install-services -WhatIf : rien cree'
    Assert-Throws {
        & (Join-Path $here 'install-services.ps1') -SourceDir $src `
            -NssmPath (Join-Path $src 'nssm.exe') -ChatPort 8765 -WebPort 8765 -WhatIf
    } 'install-services -WhatIf : ports identiques refuses'
    Assert-Throws {
        & (Join-Path $here 'install-services.ps1') -SourceDir $src `
            -NssmPath (Join-Path $src 'nssm.exe') -TailnetIp '0.0.0.0' -WhatIf
    } 'install-services -WhatIf : 0.0.0.0 refuse'
    Assert-Throws {
        & (Join-Path $here 'install-services.ps1') -SourceDir $src `
            -NssmPath (Join-Path $src 'nssm.exe') -ChatPort 0 -WhatIf
    } 'install-services : ValidateRange refuse le port 0'

    $appDir = Join-Path $tmp 'AppEve'
    $out = & (Join-Path $here 'install-app.ps1') -SourceDir $src `
        -InstallDir $appDir -ChatDir (Join-Path $tmp 'executor') -WhatIf *>&1 | Out-String
    Assert-True ($out -match '\[plan\]') 'install-app -WhatIf : plan affiche'
    Assert-True (-not (Test-Path $appDir)) 'install-app -WhatIf : rien cree'

    # Overlap dossiers geres en -WhatIf : refus preflight avant
    # toute ecriture, rien cree ; freres (parent Eve) et prefixe
    # textuel acceptes en plan.
    Assert-ThrowsMessage {
        & (Join-Path $here 'install-services.ps1') -SourceDir $src `
            -NssmPath (Join-Path $src 'nssm.exe') `
            -InstallDir (Join-Path $tmp 'ov-install') `
            -DataDir (Join-Path $tmp 'ov-data') `
            -LogDir (Join-Path $tmp 'ov-data\logs') `
            -ExecutorDir (Join-Path $tmp 'ov-executor') -WhatIf
    } '-LogDir.*dans -DataDir' 'install-services -WhatIf : LogDir dans DataDir refuse'
    Assert-True (-not (Test-Path (Join-Path $tmp 'ov-data'))) 'install-services overlap : rien cree'
    Assert-ThrowsMessage {
        & (Join-Path $here 'install-services.ps1') -SourceDir $src `
            -NssmPath (Join-Path $src 'nssm.exe') `
            -InstallDir (Join-Path $tmp 'OV-SAME') `
            -DataDir (Join-Path $tmp 'ov-same') `
            -LogDir (Join-Path $tmp 'ov-logs') `
            -ExecutorDir (Join-Path $tmp 'ov-executor') -WhatIf
    } '-InstallDir.*-DataDir' 'install-services -WhatIf : InstallDir = DataDir (casse) refuse'
    Assert-ThrowsMessage {
        & (Join-Path $here 'install-services.ps1') -SourceDir $src `
            -NssmPath (Join-Path $src 'nssm.exe') `
            -InstallDir (Join-Path $tmp 'ov-install') `
            -DataDir (Join-Path $tmp 'ov-executor2\data') `
            -LogDir (Join-Path $tmp 'ov-logs') `
            -ExecutorDir (Join-Path $tmp 'ov-executor2') -WhatIf
    } '-DataDir.*dans -ExecutorDir' 'install-services -WhatIf : DataDir dans ExecutorDir refuse'
    $out = & (Join-Path $here 'install-services.ps1') -SourceDir $src `
        -NssmPath (Join-Path $src 'nssm.exe') `
        -InstallDir (Join-Path $tmp 'ov2-install') `
        -DataDir (Join-Path $tmp 'ov2\Eve\data') `
        -LogDir (Join-Path $tmp 'ov2\Eve\logs') `
        -ExecutorDir (Join-Path $tmp 'ov2-executor') -WhatIf *>&1 | Out-String
    Assert-True ($out -match '\[plan\]') 'install-services -WhatIf : data/logs freres sous parent Eve acceptes'
    Assert-True (-not (Test-Path (Join-Path $tmp 'ov2'))) 'install-services freres : rien cree en WhatIf'
    $out = & (Join-Path $here 'install-services.ps1') -SourceDir $src `
        -NssmPath (Join-Path $src 'nssm.exe') `
        -InstallDir (Join-Path $tmp 'ov4-install') `
        -DataDir (Join-Path $tmp 'ov4\Eve\data') `
        -LogDir (Join-Path $tmp 'ov4\Eve\sub\Eve\logs') `
        -ExecutorDir (Join-Path $tmp 'ov4-executor') -WhatIf *>&1 | Out-String
    Assert-True ($out -match '\[plan\]') 'install-services -WhatIf : parents Eve imbriques acceptes'
    Assert-True (-not (Test-Path (Join-Path $tmp 'ov4'))) 'install-services parents imbriques : rien cree en WhatIf'
    Assert-ThrowsMessage {
        & (Join-Path $here 'install-services.ps1') -SourceDir $src `
            -NssmPath (Join-Path $src 'nssm.exe') `
            -InstallDir (Join-Path $tmp 'ov5-executor\results') `
            -DataDir (Join-Path $tmp 'ov5-data') `
            -LogDir (Join-Path $tmp 'ov5-logs') `
            -ExecutorDir (Join-Path $tmp 'ov5-executor') -WhatIf
    } '-InstallDir.*dans -ExecutorDir' 'install-services -WhatIf : InstallDir = results refuse via ExecutorDir'
    $out = & (Join-Path $here 'install-services.ps1') -SourceDir $src `
        -NssmPath (Join-Path $src 'nssm.exe') `
        -InstallDir (Join-Path $tmp 'ov3-install') `
        -DataDir (Join-Path $tmp 'Eve') `
        -LogDir (Join-Path $tmp 'EveData') `
        -ExecutorDir (Join-Path $tmp 'ov3-executor') -WhatIf *>&1 | Out-String
    Assert-True ($out -match '\[plan\]') 'install-services -WhatIf : prefixe textuel Eve/EveData accepte'

    Assert-ThrowsMessage {
        & (Join-Path $here 'install-app.ps1') -SourceDir $src `
            -InstallDir (Join-Path $tmp 'ov-chat\app') `
            -ChatDir (Join-Path $tmp 'ov-chat') -WhatIf
    } '-InstallDir.*dans -ChatDir' 'install-app -WhatIf : InstallDir dans ChatDir refuse'
    Assert-True (-not (Test-Path (Join-Path $tmp 'ov-chat'))) 'install-app overlap : rien cree'
    Assert-ThrowsMessage {
        & (Join-Path $here 'install-app.ps1') -SourceDir $src `
            -InstallDir (Join-Path $tmp 'ov-app') `
            -ChatDir (Join-Path $tmp 'ov-app\chat') -WhatIf
    } '-ChatDir.*dans -InstallDir' 'install-app -WhatIf : ChatDir dans InstallDir refuse'
    Assert-ThrowsMessage {
        & (Join-Path $here 'install-app.ps1') -SourceDir $src `
            -InstallDir (Join-Path $tmp 'ov-chat2\results') `
            -ChatDir (Join-Path $tmp 'ov-chat2') -WhatIf
    } '-InstallDir.*dans -ChatDir' 'install-app -WhatIf : InstallDir = results refuse via ChatDir'
    Assert-ThrowsMessage {
        & (Join-Path $here 'install-app.ps1') -SourceDir $src `
            -InstallDir (Join-Path $tmp 'ov-same-app') `
            -ChatDir (Join-Path $tmp 'OV-SAME-APP') -WhatIf
    } '-InstallDir.*-ChatDir' 'install-app -WhatIf : InstallDir = ChatDir (casse) refuse'
    $out = & (Join-Path $here 'install-app.ps1') -SourceDir $src `
        -InstallDir (Join-Path $tmp 'EveApp') `
        -ChatDir (Join-Path $tmp 'EveAppData') -WhatIf *>&1 | Out-String
    Assert-True ($out -match '\[plan\]') 'install-app -WhatIf : prefixe textuel EveApp/EveAppData accepte'
    Assert-True (-not (Test-Path (Join-Path $tmp 'EveApp'))) 'install-app freres : rien cree en WhatIf'

    # Jonction preexistante en -WhatIf : validation refuse avant
    # ecriture, cible intacte, rien cree.
    $junctionTarget = Join-Path $tmp 'whatif-cible'
    New-Item -ItemType Directory -Force $junctionTarget | Out-Null
    [IO.File]::WriteAllText((Join-Path $junctionTarget 'secret.txt'), 's')
    $junctionSddl = (Get-Acl $junctionTarget).Sddl
    $junctionChat = Join-Path $tmp 'whatif-executor-lien'
    New-Item -ItemType Junction -Path $junctionChat -Target $junctionTarget | Out-Null
    Assert-Throws {
        & (Join-Path $here 'install-app.ps1') -SourceDir $src `
            -InstallDir $appDir -ChatDir $junctionChat -WhatIf
    } 'install-app -WhatIf : ChatDir jonction refuse avant ecriture'
    Assert-True (-not (Test-Path $appDir)) 'install-app jonction : rien cree'
    Assert-True ((Get-Acl $junctionTarget).Sddl -eq $junctionSddl) 'install-app jonction : ACL cible inchangees'
    [IO.Directory]::Delete($junctionChat, $false)
    $junctionExecutor = Join-Path $tmp 'whatif-svc-lien'
    New-Item -ItemType Junction -Path $junctionExecutor -Target $junctionTarget | Out-Null
    Assert-Throws {
        & (Join-Path $here 'install-services.ps1') -SourceDir $src `
            -NssmPath (Join-Path $src 'nssm.exe') `
            -InstallDir $installDir -DataDir (Join-Path $tmp 'data') `
            -LogDir (Join-Path $tmp 'logs') -ExecutorDir $junctionExecutor -WhatIf
    } 'install-services -WhatIf : ExecutorDir jonction refuse avant ecriture'
    Assert-True ((Get-Acl $junctionTarget).Sddl -eq $junctionSddl) 'install-services jonction : ACL cible inchangees'
    [IO.Directory]::Delete($junctionExecutor, $false)
    Remove-Item $junctionTarget -Recurse -Force

    $depDir = Join-Path $tmp 'deploy'
    New-Item -ItemType Directory -Force $depDir | Out-Null
    foreach ($exe in 'eve-chat-server.exe', 'eve-console.exe') {
        [IO.File]::WriteAllText((Join-Path $depDir $exe), 'installe')
    }
    $out = & (Join-Path $here 'deploy-services.ps1') -SourceDir $src `
        -InstallDir $depDir -WhatIf *>&1 | Out-String
    Assert-True ($out -match '\[plan\]') 'deploy-services -WhatIf : plan affiche'
    Assert-True (-not (Get-ChildItem $depDir -Filter '*.bak-*')) 'deploy-services -WhatIf : aucun backup'

    $out = & (Join-Path $here 'uninstall-services.ps1') -WhatIf *>&1 | Out-String
    Assert-True ($out -match '\[plan\]') 'uninstall-services -WhatIf : plan affiche'

    # Overlap uninstall : refuse des qu'une suppression recursive
    # est demandee, accepte sans (aucun arbre touche).
    Assert-ThrowsMessage {
        & (Join-Path $here 'uninstall-services.ps1') `
            -InstallDir (Join-Path $tmp 'ov-uni\install') `
            -DataRoot (Join-Path $tmp 'ov-uni') -RemoveData -WhatIf
    } '-InstallDir.*dans -DataRoot' 'uninstall -WhatIf : InstallDir dans DataRoot + -RemoveData refuse'
    Assert-ThrowsMessage {
        & (Join-Path $here 'uninstall-services.ps1') `
            -InstallDir (Join-Path $tmp 'ov-uni2') `
            -DataRoot (Join-Path $tmp 'OV-UNI2') -RemoveBinaries -WhatIf
    } '-InstallDir.*-DataRoot' 'uninstall -WhatIf : InstallDir = DataRoot (casse) + -RemoveBinaries refuse'
    $out = & (Join-Path $here 'uninstall-services.ps1') `
        -InstallDir (Join-Path $tmp 'ov-uni\install') `
        -DataRoot (Join-Path $tmp 'ov-uni') -WhatIf *>&1 | Out-String
    Assert-True ($out -match '\[plan\]') 'uninstall -WhatIf : overlap sans suppression accepte (rien touche)'

    # Chemins relatifs en -WhatIf : le plan montre des absolus.
    Push-Location $tmp
    try {
        $out = & (Join-Path $here 'install-app.ps1') -SourceDir 'release' `
            -InstallDir 'relapp' -ChatDir 'relexecutor' -WhatIf *>&1 | Out-String
        # Out-String replie les lignes longues : comparer sans espaces.
        $flat = $out -replace '\s', ''
        Assert-True ($flat.Contains(((Join-Path $tmp 'relapp') -replace '\s', ''))) 'install-app -WhatIf relatif : InstallDir absolutise'
        Assert-True ($flat.Contains(((Join-Path $tmp 'relexecutor') -replace '\s', ''))) 'install-app -WhatIf relatif : ChatDir absolutise (EVE_CHAT_DIR)'
        Assert-True (-not (Test-Path (Join-Path $tmp 'relapp'))) 'install-app -WhatIf relatif : rien cree'
        $out = & (Join-Path $here 'install-services.ps1') -SourceDir 'release' `
            -NssmPath 'release\nssm.exe' -TailnetIp '100.64.10' `
            -InstallDir 'relsvc' -DataDir 'reldata' -LogDir 'rellogs' `
            -ExecutorDir 'relexec2' -WhatIf *>&1 | Out-String
        $flat = $out -replace '\s', ''
        Assert-True ($flat.Contains(((Join-Path $tmp 'relsvc') -replace '\s', ''))) 'install-services -WhatIf relatif : InstallDir absolutise'
        Assert-True ($flat.Contains(((Join-Path $tmp 'reldata') -replace '\s', ''))) 'install-services -WhatIf relatif : DataDir absolutise'
        Assert-True ($flat.Contains(((Join-Path $tmp 'relexec2') -replace '\s', ''))) 'install-services -WhatIf relatif : ExecutorDir absolutise'
        Assert-True ($out -match 'bind 100\.64\.0\.10') 'install-services -WhatIf : IP 100.64.10 annoncee normalisee'
        $out = & (Join-Path $here 'deploy-services.ps1') -SourceDir 'release' `
            -InstallDir 'deploy' -WhatIf *>&1 | Out-String
        Assert-True ($out -match '\[plan\]') 'deploy-services -WhatIf relatif : plan affiche'
    } finally {
        Pop-Location
    }

    # Noms invalides : refus avant toute modification, meme en -WhatIf.
    Assert-Throws {
        & (Join-Path $here 'install-app.ps1') -SourceDir $src `
            -InstallDir $appDir -UserName 'system' -WhatIf
    } 'install-app : -UserName system refuse avant modification'
    Assert-Throws {
        & (Join-Path $here 'install-services.ps1') -SourceDir $src `
            -NssmPath (Join-Path $src 'nssm.exe') `
            -UserName 'alice' -AgentName 'alice' -WhatIf
    } 'install-services : noms identiques refuses avant modification'
    Assert-Throws {
        & (Join-Path $here 'install-services.ps1') -SourceDir $src `
            -NssmPath (Join-Path $src 'nssm.exe') -AgentName 'bad name' -WhatIf
    } 'install-services : -AgentName invalide refuse avant modification'
    Assert-True (-not (Test-Path $appDir)) 'noms refuses : rien cree'
} finally {
    Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host ""
Write-Host "test-install-scripts : $($script:passed) ok, $($script:failures.Count) echec(s)"
if ($script:failures.Count -gt 0) {
    $script:failures | ForEach-Object { Write-Host "  echec : $_" }
    exit 1
}
