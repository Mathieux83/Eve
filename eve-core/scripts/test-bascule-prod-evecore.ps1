# Tests bascule-prod-evecore.ps1 (etape 9, Otto ID10) - aucun geste
# systeme : plan/refus/healthcheck lecture seule, invariants PS 5.1
# (porte sante sans -SkipCertificateCheck, quoting Start-Process
# chemins a espaces), re-copie data /E idempotente prouvee en statique.
# La porte sante reelle contre le shadow 2027 se teste par
# -HealthCheck avec la config locale (jamais commitee, jamais affichee).
$ErrorActionPreference = 'Continue'
$script = Join-Path $PSScriptRoot 'bascule-prod-evecore.ps1'
$text = Get-Content -LiteralPath $script -Raw
# Code hors commentaires : les commentaires nomment les interdits
# (-SkipCertificateCheck, /MIR) pour expliquer, ils ne les executent pas.
$code = ($text -split "`n" | Where-Object { $_ -notmatch '^\s*#' }) -join "`n"
$fail = 0
$count = 0
function Check($label, $cond) {
  $script:count++
  if ($cond) { "OK   $label" } else { "FAIL $label"; $script:fail++ }
}
function Run-Bascule([string[]]$BArgs) {
  $out = & powershell.exe -NoProfile -NonInteractive -File $script @BArgs 2>&1 | Out-String
  return @{ Code = $LASTEXITCODE; Out = $out }
}

# --- Porte sante compatible Windows PowerShell 5.1 ---
Check 'aucun -SkipCertificateCheck (absent de PS 5.1)' ($code -notmatch 'SkipCertificateCheck')
Check 'ServerCertificateValidationCallback pose' ($text -match 'ServerCertificateValidationCallback')
Check 'callback restaure (pose + finally)' (([regex]::Matches($text, 'ServerCertificateValidationCallback')).Count -ge 2 -and $text -match 'finally')
Check 'Invoke-WebRequest -UseBasicParsing' ($text -match 'Invoke-WebRequest[^\r\n]*-UseBasicParsing')
Check 'catch 401 fail-closed accepte' ($text -match 'StatusCode[^\r\n]*-eq 401')
Check 'fonction Test-HealthGate unique' ($text -match 'function Test-HealthGate')
Check 'mode -HealthCheck lecture seule declare' ($text -match '\[switch\]\$HealthCheck')
Check 'callback delegue compile Add-Type (thread TLS sans Runspace)' ($text -match 'EveCoreTrustAllCerts')
Check 'aucun callback scriptblock (no Runspace PS 5.1)' ($code -notmatch 'ServerCertificateValidationCallback = \{')

# --- Rollback superviseur : ArgumentList chaine quotee ---
Check 'rollback aucun ArgumentList tableau superviseur' ($text -notmatch "ArgumentList '-NoProfile','-File',\`$SupervisorScript")
Check 'rollback chaine quotee construite' ($text -match [regex]::Escape('$supervisorArgString = ''-NoProfile -File "'' + $SupervisorScript + ''"'''))
Check 'rollback Start-Process chaine unique' ($text -match 'Start-Process powershell\.exe -ArgumentList \$supervisorArgString')

# --- Data prod deja migree : re-copie /E idempotente a chaque Execute ---
$backupIdx = $text.IndexOf("Invoke-Robocopy 'backup data prod'")
$copyIdx = $text.IndexOf("Invoke-Robocopy 'copie data complete'")
$envIdx = $text.IndexOf("Invoke-Step 'nssm env complet'")
Check 'copie data complete /E shadow vers prod' ($text -match [regex]::Escape("Invoke-Robocopy 'copie data complete' @(`$DataSource, `$DataDir, '/E'"))
Check 'aucun argument robocopy /MIR (jamais de miroir)' ($code -notmatch "'/MIR'")
Check 'ordre backup prod avant re-copie avant env' ($backupIdx -ge 0 -and $copyIdx -gt $backupIdx -and $envIdx -gt $copyIdx)
Check 'exclusions copie logs/pid/stop/QR' ($text -match "'copie data complete'[^\r\n]*'supervisor\.stop'")

# --- Comportements sans geste ---
$plan = Run-Bascule @('-Plan')
Check 'plan exit 0' ($plan.Code -eq 0)
Check 'plan annonce re-copie /E idempotente' ($plan.Out -match 're-copie /E idempotente')
Check 'plan annonce porte sante PS 5.1 401' (($plan.Out -match 'PowerShell 5\.1') -and ($plan.Out -match '401'))
$noGo = Run-Bascule @('-Execute')
Check 'execute sans go refuse exit 2' ($noGo.Code -eq 2)
$id = [Security.Principal.WindowsIdentity]::GetCurrent()
$isAdmin = (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole(
  [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
  $uac = Run-Bascule @('-Execute', '-ConfirmGoMathieux')
  Check 'execute non-eleve refuse exit 3 UAC' (($uac.Code -eq 3) -and ($uac.Out -match 'UAC'))
} else {
  'SKIP refus UAC (session deja elevee)'
}
$hcNoIp = Run-Bascule @('-HealthCheck')
Check 'healthcheck sans TailnetIp refuse exit 4' ($hcNoIp.Code -eq 4)
$hcDead = Run-Bascule @('-HealthCheck', '-TailnetIp', '127.0.0.1', '-Port', '9')
Check 'healthcheck port mort refuse exit 4' ($hcDead.Code -eq 4)

# --- Repro quoting PS 5.1 : tableau casse, chaine quotee passe ---
$tmpRoot = Join-Path $env:TEMP ('eve-bascule-test-' + [guid]::NewGuid().ToString('N'))
try {
  $dirSpaces = Join-Path $tmpRoot 'dir with spaces'
  New-Item -ItemType Directory -Force -Path $dirSpaces | Out-Null
  $dummy = Join-Path $dirSpaces 'supervisor dummy.ps1'
  [IO.File]::WriteAllText($dummy, "param([string]`$Marker)`r`nSet-Content -LiteralPath `$Marker -Value 'ok'`r`n",
    (New-Object Text.UTF8Encoding($false)))
  $markerOld = Join-Path $tmpRoot 'marker-old.txt'
  $old = Start-Process powershell.exe -ArgumentList '-NoProfile', '-File', $dummy, $markerOld `
    -WindowStyle Hidden -Wait -PassThru
  Check 'repro ArgumentList tableau chemin espaces echoue' `
    ($old.ExitCode -ne 0 -and -not (Test-Path -LiteralPath $markerOld))
  $markerNew = Join-Path $tmpRoot 'marker-new.txt'
  $argString = '-NoProfile -File "' + $dummy + '" "' + $markerNew + '"'
  $new = Start-Process powershell.exe -ArgumentList $argString `
    -WindowStyle Hidden -Wait -PassThru
  Check 'ArgumentList chaine quotee chemin espaces passe' `
    ($new.ExitCode -eq 0 -and (Test-Path -LiteralPath $markerNew))
} finally {
  if (Test-Path -LiteralPath $tmpRoot) {
    Remove-Item -LiteralPath $tmpRoot -Recurse -Force -ErrorAction SilentlyContinue
  }
}

"RESULTAT $($count - $fail)/$count"
if ($fail -gt 0) { exit 1 }
exit 0
