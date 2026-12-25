# Eve Core etape 9 - checklist shadow : sante tous canaux + coexistence
# mesuree + inventaire retrait v5/ports. Lecture seule par defaut.
# -Rehearse : rejoue en plus le rollback shadow (run-bascule-prep.ps1
# -RehearseRollback, verrou shadow seulement, v5 jamais touchee).
# Aucune bascule, aucun retrait, aucun service installe ici.
param(
  [switch]$Rehearse,
  [string]$CoreUrl = $env:EVE_CORE_URL,
  [string]$DataDir = "$env:USERPROFILE\Documents\DEV\eve\work\eve-core-shadow-data"
)
if (-not $CoreUrl) {
  if ($env:EVE_CORE_HOST) { $CoreUrl = "https://${env:EVE_CORE_HOST}:2027" }
  else { throw "EVE_CORE_HOST ou EVE_CORE_URL requis (nom tailnet reel, jamais en dur)" }
}
$ErrorActionPreference = 'Continue'
$fail = 0
function Ok($label, $cond) {
  if ($cond) { "OK   $label" } else { "FAIL $label"; $script:fail++ }
}

'== Processus coexistence (shadow + prod v5) =='
$procs = Get-Process eve-console-app, eve-core, eve-session-bridge, eve-chat-server, eve-pty-relay, 'Eve Dashboard' -ErrorAction SilentlyContinue
$procs | Select-Object Id, ProcessName, SessionId,
  @{n='WS_MB'; e={[math]::Round($_.WorkingSet64/1MB,1)}},
  @{n='CPU_s'; e={[math]::Round($_.CPU,1)}}, StartTime | Format-Table -AutoSize
Ok 'v5 prod eve-console-app presente' ([bool]($procs | Where-Object ProcessName -eq 'eve-console-app'))
Ok 'Core shadow eve-core present' ([bool]($procs | Where-Object ProcessName -eq 'eve-core'))
Ok 'pont session eve-session-bridge present' ([bool]($procs | Where-Object ProcessName -eq 'eve-session-bridge'))

'== Ports inventaire retrait v5 (rien retire) =='
$listen = Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue |
  Where-Object LocalPort -in 2027, 8765, 8766, 8767, 8768
$listen | Select-Object LocalAddress, LocalPort, OwningProcess | Format-Table -AutoSize
foreach ($port in 2027, 8765, 8766, 8767, 8768) {
  Ok "port $port en ecoute" ([bool]($listen | Where-Object LocalPort -eq $port))
}
'Retrait futur (go separe) : 8765 EveChatServer, 8766 eve-console v5,'
'8767/8768 relay PTY, taches Eve* et dossiers Public\eve-chat - inventaire'
'complet dans eve-core/docs/etape9-service-bascule.md. Rien retire ici.'

'== Sante Core tous canaux (GET /api/v1/health, jeton jamais affiche) =='
$tokenFile = Join-Path $DataDir 'dashboard-pc.token'
if (-not (Test-Path -LiteralPath $tokenFile)) { "FAIL jeton dashboard absent: $tokenFile"; $fail++ }
else {
  $token = (Get-Content -LiteralPath $tokenFile -Raw).Trim()
  try {
    # curl.exe : TLS reel (cert Tailscale), validation certificat active.
    $raw = curl.exe -sS -m 10 -H "Authorization: Bearer $token" "$CoreUrl/api/v1/health"
    if ($LASTEXITCODE -ne 0) { throw "curl health exit $LASTEXITCODE" }
    $h = $raw | ConvertFrom-Json
    "status=$($h.status) shadow=$($h.shadow) tls=$($h.tls) seq_head=$($h.seq_head) uptime_s=$($h.uptime_s) subscribers=$($h.subscribers)"
    Ok 'health status ok' ($h.status -eq 'ok')
    Ok 'health shadow true (bascule non appliquee)' ($h.shadow -eq $true)
    Ok 'canal agents/registre' ($null -ne $h.registry.identities_total)
    Ok 'canal plans' ($null -ne $h.plans.plans_total)
    Ok 'canal chat' ($null -ne $h.chat.messages_total)
    Ok 'canal panel' ($null -ne $h.panel.allowlist)
    Ok 'canal run' ($null -ne $h.run.shadow)
    Ok 'canal pty' ($null -ne $h.pty.shadow)
    "registry identities=$($h.registry.identities_total) plans=$($h.plans.plans_total) chat_msgs=$($h.chat.messages_total) panel_agent_online=$($h.panel.agent_online)"
    "run=$($h.run | ConvertTo-Json -Compress) pty=$($h.pty | ConvertTo-Json -Compress)"
  } catch { "FAIL health: $($_.Exception.Message)"; $fail++ }
}

'== Journal shadow (seam migration SQLite WAL) =='
$journal = Join-Path $DataDir 'events.jsonl'
if (Test-Path -LiteralPath $journal) {
  $item = Get-Item -LiteralPath $journal
  "events.jsonl bytes=$($item.Length) modified=$($item.LastWriteTime.ToString('o'))"
  Ok 'journal present et non vide' ($item.Length -gt 0)
} else { 'FAIL journal absent'; $fail++ }

if ($Rehearse) {
  '== Rollback rejoue shadow (run-bascule-prep -RehearseRollback) =='
  & (Join-Path $PSScriptRoot 'run-bascule-prep.ps1') -RehearseRollback
  Ok 'rollback shadow rejoue' ($LASTEXITCODE -eq 0)
}

if ($fail -gt 0) { "RESULTAT: $fail echec(s)"; exit 1 }
'RESULTAT: OK shadow sain, coexistence mesuree, bascule/retrait NON appliques.'
