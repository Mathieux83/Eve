# Preuve live étape 2 Eve Core (port 2027) : registre 51, affectations,
# progression, refus, export shadow. Laisse Core en marche (PID affiché)
# pour la preuve Dashboard ; rollback = arrêter ce PID, export consultable.
# Aucun jeton affiché. Production v5 jamais écrite.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Net.Http
$wt = Split-Path (Split-Path $PSScriptRoot)
$work = Join-Path $env:USERPROFILE "Documents\DEV\eve\work"
$data = "$work\eve-core-etape2-data"
$results = [ordered]@{}
function Check($name, $cond, $detail) {
    $results[$name] = [ordered]@{ ok = [bool]$cond; detail = "$detail" }
    Write-Output ("{0} {1} {2}" -f $(if ($cond) { 'PASS' } else { 'FAIL' }), $name, $detail)
    if (-not $cond) { throw "échec $name : $detail" }
}
function ProdPids {
    $map = @{}
    foreach ($p in 8765, 8766, 8767, 8768) {
        $c = Get-NetTCPConnection -State Listen -LocalPort $p -ErrorAction SilentlyContinue | Select-Object -First 1
        $map["$p"] = if ($c) { $c.OwningProcess } else { $null }
    }
    return $map
}
function Count4625 {
    try {
        $ev = Get-WinEvent -FilterHashtable @{LogName = 'Security'; Id = 4625 } -MaxEvents 5000 -ErrorAction Stop
        return @($ev | Where-Object { $_.Message -match 'Logon Type:\s+2\b' }).Count
    } catch { return -1 }
}
$prodBefore = ProdPids
$results['prod_before'] = $prodBefore
$results['4625_type2_before'] = Count4625
$prodStatus = "$env:USERPROFILE\eve-chat\status.json"
$prodHashBefore = if (Test-Path $prodStatus) { (Get-FileHash $prodStatus -Algorithm SHA256).Hash } else { $null }

Set-Location "$wt\eve-core"
cmd /c "cargo build --release --bin eve-core --example registry-probe > %TEMP%\eve2-release.log 2>&1"
if ($LASTEXITCODE -ne 0) { Get-Content "$env:TEMP\eve2-release.log" -Tail 30; throw 'cargo build release échoué' }
$exe = "$wt\eve-core\target\release\eve-core.exe"
$probe = "$wt\eve-core\target\release\examples\registry-probe.exe"

if (Test-Path $data) { Remove-Item -LiteralPath $data -Recurse -Force }
New-Item -ItemType Directory -Force -Path $data | Out-Null
$env:EVE_CORE_DATA_DIR = $data
$tailnetIp = $env:EVE_CORE_TAILNET_IP
if (-not $tailnetIp) { throw "EVE_CORE_TAILNET_IP requis (IP tailnet reelle du PC, jamais en dur)" }
if (-not $env:EVE_CORE_ALLOW) { $env:EVE_CORE_ALLOW = $tailnetIp }
$env:EVE_CORE_BIND = "127.0.0.1,${tailnetIp}"
$env:EVE_CORE_PORT = '2027'
$env:EVE_CORE_REGISTRY_SEED = "$wt\eve-core\registry-seed.json"
$env:EVE_CORE_ORIGINS = 'tauri://localhost,http://localhost:5173,http://127.0.0.1:5173,http://127.0.0.1:5174'
& $exe init-client agent-vm agent-vm 'agents:read,agents:write' | Out-Null
& $exe init-client dashboard-pc dashboard-pc 'agents:read' | Out-Null
& $exe init-client iphone iphone 'agents:read' | Out-Null
$tokWrite = (Get-Content "$data\agent-vm.token" -Raw).Trim()
$tokRead = (Get-Content "$data\dashboard-pc.token" -Raw).Trim()
$tokIphone = (Get-Content "$data\iphone.token" -Raw).Trim()

$core = Start-Process -FilePath $exe -WorkingDirectory "$wt\eve-core" -WindowStyle Minimized `
    -RedirectStandardOutput "$data\core.out.log" -RedirectStandardError "$data\core.err.log" -PassThru
$results['core_pid'] = $core.Id
Write-Output "CORE PID $($core.Id) data $data"

function Req($method, $url, $token, $body) {
    $client = New-Object System.Net.Http.HttpClient
    $client.Timeout = [TimeSpan]::FromSeconds(10)
    $msg = New-Object System.Net.Http.HttpRequestMessage([System.Net.Http.HttpMethod]::new($method), $url)
    if ($token) { $msg.Headers.Authorization = New-Object System.Net.Http.Headers.AuthenticationHeaderValue('Bearer', $token) }
    if ($null -ne $body) {
        $json = $body | ConvertTo-Json -Depth 10 -Compress
        $msg.Content = New-Object System.Net.Http.StringContent($json, [Text.Encoding]::UTF8, 'application/json')
    }
    $resp = $client.SendAsync($msg).GetAwaiter().GetResult()
    $text = $resp.Content.ReadAsStringAsync().GetAwaiter().GetResult()
    $client.Dispose()
    return @{ status = [int]$resp.StatusCode; body = ($text | ConvertFrom-Json -ErrorAction SilentlyContinue) }
}
$base = 'http://127.0.0.1:2027'
$tail = "http://${tailnetIp}:2027"
$health = $null
foreach ($i in 1..40) {
    try { $health = Req 'GET' "$base/api/v1/health" $tokRead $null; if ($health.status -eq 200) { break } } catch {}
    Start-Sleep -Milliseconds 250
}
Check 'health' ($health.status -eq 200) "status=$($health.status) tls=$($health.body.tls) write=$($health.body.write_policy)"
Check 'import51' ($health.body.registry.identities_total -eq 51) "identities=$($health.body.registry.identities_total)"
function Cmd($token, $type, $payload) {
    Req 'POST' "$base/api/v1/agents/commands" $token @{ type = $type; id = [guid]::NewGuid().ToString('N'); payload = $payload }
}
# Bob projet A
$r = Cmd $tokWrite 'agents.assign' @{ agent_id = 1; job = 'Supervision étape 2 A'; parent_agent_id = 0; project_id = 'projet-a'; repo_id = 'Eve'; points = @(@{ point_id = '2.1'; weight = 30 }, @{ point_id = '2.2'; weight = 20 }) }
Check 'assign_bob_a' ($r.status -eq 200 -and $r.body.card.parent.name -eq 'Eve') "status=$($r.status)"
$r = Cmd $tokWrite 'agents.assign' @{ agent_id = 1; job = 'Double' }
Check 'double_assign_refused' ($r.status -eq 409 -and $r.body.code -eq 'already_assigned') "status=$($r.status) code=$($r.body.code)"
$r = Cmd $tokWrite 'agents.prove_point' @{ agent_id = 1; point_id = '2.1'; evidence = 'cargo test ok' }
Check 'prove_2_1' ($r.status -eq 200) "status=$($r.status)"
$r = Cmd $tokWrite 'agents.declare_estimate' @{ agent_id = 1; estimate_pct = 80 }
$bob = (Req 'GET' "$base/api/v1/agents/1" $tokRead $null).body
Check 'official60_estimate80' ($bob.progress_official_pct -eq 60 -and $bob.progress_estimate_pct -eq 80) "official=$($bob.progress_official_pct) estimate=$($bob.progress_estimate_pct)"
# Théo enfant, parent agrégat, blocked figé
$r = Cmd $tokWrite 'agents.assign' @{ agent_id = 28; job = 'Point worker'; parent_agent_id = 1; project_id = 'projet-a'; repo_id = 'Eve'; points = @(@{ point_id = 'w1'; weight = 50 }) }
Check 'assign_theo' ($r.status -eq 200) "status=$($r.status)"
$r = Cmd $tokWrite 'agents.prove_point' @{ agent_id = 28; point_id = 'w1'; evidence = 'test ok' }
$bob = (Req 'GET' "$base/api/v1/agents/1" $tokRead $null).body
Check 'parent_aggregate80' ($bob.progress_official_pct -eq 80 -and $bob.progress_own_pct -eq 60 -and $bob.sub_worker_count -eq 1 -and $bob.sub_workers[0].name -eq 'Théo') "official=$($bob.progress_official_pct) own=$($bob.progress_own_pct) subs=$($bob.sub_worker_count)"
$r = Cmd $tokWrite 'agents.set_status' @{ agent_id = 28; status = 'blocked'; reason = 'attente live' }
$theo = (Req 'GET' "$base/api/v1/agents/28" $tokRead $null).body
$bob = (Req 'GET' "$base/api/v1/agents/1" $tokRead $null).body
Check 'blocked_frozen' ($theo.frozen -eq $true -and $theo.progress_official_pct -eq 99 -and $bob.progress_official_pct -eq 80 -and $bob.points_total_weight -eq 100) "theo=$($theo.progress_official_pct) bob=$($bob.progress_official_pct)/$($bob.points_total_weight)"
$r = Cmd $tokWrite 'agents.declare_estimate' @{ agent_id = 28; estimate_pct = 10 }
Check 'blocked_estimate_refused' ($r.status -eq 409) "status=$($r.status) code=$($r.body.code)"
# Clôtures A, Bob projet B, historique séparé
$r = Cmd $tokWrite 'agents.unassign' @{ agent_id = 28; outcome = 'done'; summary = 'Worker A clos' }
$r = Cmd $tokWrite 'agents.unassign' @{ agent_id = 1; outcome = 'done'; summary = 'A clos' }
$r = Cmd $tokWrite 'agents.assign' @{ agent_id = 1; job = 'Supervision étape 2 B'; parent_agent_id = 0; project_id = 'projet-b'; repo_id = 'Eve'; points = @(@{ point_id = '2.1'; weight = 30 }, @{ point_id = '2.2'; weight = 20 }) }
Check 'assign_bob_b' ($r.status -eq 200) "status=$($r.status)"
$histA = (Req 'GET' "$base/api/v1/agents/1/history?project_id=projet-a" $tokRead $null).body
$histB = (Req 'GET' "$base/api/v1/agents/1/history?project_id=projet-b" $tokRead $null).body
Check 'history_separated' ($histA.history.Count -eq 1 -and $histB.history.Count -eq 1 -and $histA.history[0].summary -eq 'A clos') "A=$($histA.history.Count) B=$($histB.history.Count)"
$mem = (Req 'GET' "$base/api/v1/agents/1/memory/export" $tokRead $null).body
Check 'memory_export' ($mem.history_md -match 'projet-a' -and $mem.history_md -match 'projet-b' -and $mem.profile_md -match 'Bob') "directory=$($mem.directory)"
# CLI adapter compatible status-agent
$env:EVE_CORE_TOKEN_FILE = "$data\agent-vm.token"
$env:EVE_CORE_URL = 'http://127.0.0.1:2027'
$cliOut = & $exe agent upsert --name Kevin --task 'Point CLI live' --status running --started-at '2026-12-24T22:30:00+01:00' --progress '40 %' --parent Eve --project projet-b --repo Eve 2>&1
Check 'cli_upsert' ($LASTEXITCODE -eq 0) "exit=$LASTEXITCODE"
$kevin = (Req 'GET' "$base/api/v1/agents/2" $tokRead $null).body
Check 'cli_estimate40' ($kevin.status -eq 'running' -and $kevin.progress_estimate_pct -eq 40 -and $kevin.progress_official_pct -eq $null) "status=$($kevin.status) estimate=$($kevin.progress_estimate_pct) official=$($kevin.progress_official_pct)"
$cliOut = & $exe agent set-status --name Kevin --status blocked 2>&1
Check 'cli_set_status' ($LASTEXITCODE -eq 0) "exit=$LASTEXITCODE"
$r = Cmd $tokWrite 'agents.unassign' @{ agent_id = 2; outcome = 'done'; summary = 'CLI clos' }
# Plafond 99 puis validation 100, estimation 100 refusée
$r = Cmd $tokWrite 'agents.prove_point' @{ agent_id = 1; point_id = '2.1'; evidence = 'cargo test ok' }
$r = Cmd $tokWrite 'agents.prove_point' @{ agent_id = 1; point_id = '2.2'; evidence = 'commit local' }
$bob = (Req 'GET' "$base/api/v1/agents/1" $tokRead $null).body
Check 'cap99_before_validation' ($bob.progress_official_pct -eq 99) "official=$($bob.progress_official_pct)"
$r = Cmd $tokWrite 'agents.declare_estimate' @{ agent_id = 1; estimate_pct = 100 }
Check 'estimate100_refused' ($r.status -eq 422) "status=$($r.status)"
$r = Cmd $tokWrite 'agents.validate' @{ agent_id = 1; evidence = 'validateur étape 2 live' }
$bob = (Req 'GET' "$base/api/v1/agents/1" $tokRead $null).body
Check 'validated100' ($bob.progress_official_pct -eq 100 -and $bob.validated -eq $true) "official=$($bob.progress_official_pct)"
# Auth / scopes / tailnet lecture seule
$r = Req 'GET' "$base/api/v1/agents" $null $null
Check 'auth_no_token' ($r.status -eq 401) "status=$($r.status)"
$r = Cmd $tokRead 'agents.set_job' @{ agent_id = 1; job = 'Interdit' }
Check 'scope_read_only' ($r.status -eq 403 -and $r.body.code -eq 'forbidden_scope') "status=$($r.status)"
$r = Cmd $tokIphone 'agents.set_job' @{ agent_id = 1; job = 'Interdit' }
Check 'iphone_write_refused' ($r.status -eq 403) "status=$($r.status) code=$($r.body.code)"
$r = Req 'POST' "$tail/api/v1/agents/commands" $tokWrite @{ type = 'agents.set_job'; id = [guid]::NewGuid().ToString('N'); payload = @{ agent_id = 1; job = 'Tailnet interdit' } }
Check 'tailnet_write_refused' ($r.status -eq 403 -and $r.body.details.reason -eq 'write_loopback_only_tls_pending') "status=$($r.status) reason=$($r.body.details.reason)"
$r = Req 'GET' "$tail/api/v1/agents/1" $tokRead $null
Check 'tailnet_read_scoped' ($r.status -eq 200 -and $r.body.name -eq 'Bob') "status=$($r.status)"
$env:EVE_CORE_URL = "http://${tailnetIp}:2027"
$ErrorActionPreference = 'Continue'
$cliOut = & $exe agent list 2>&1
$cliExit = $LASTEXITCODE
$ErrorActionPreference = 'Stop'
$env:EVE_CORE_URL = 'http://127.0.0.1:2027'
Check 'cli_tailnet_refused' ($cliExit -ne 0 -and "$cliOut" -match 'loopback') "exit=$cliExit"
# Push p95 (Bob running, alternance blocked/running)
$probeOut = & $probe 'ws://127.0.0.1:2027/ws' $base "$data\dashboard-pc.token" "$data\agent-vm.token" 40
$probeJson = $probeOut | ConvertFrom-Json
$results['probe'] = $probeJson
Check 'push_p95_lt250' ($probeJson.push_p95_ms -lt 250 -and $probeJson.identities_snapshot -eq 51) "p95=$($probeJson.push_p95_ms)ms max=$($probeJson.push_max_ms)ms n=$($probeJson.push_n)"
# Export v5 shadow, prod intacte
$export = (Req 'GET' "$base/api/v1/registry/export-v5" $tokRead $null).body
$exportFile = "$data\status-source.core-shadow.json"
Check 'export_v5_shadow' ((Test-Path $exportFile) -and $export.agents[0].agent_id -eq 1) "file=$exportFile agents=$($export.agents.Count)"
$prodHashAfter = if (Test-Path $prodStatus) { (Get-FileHash $prodStatus -Algorithm SHA256).Hash } else { $null }
$results['prod_status_hash_unchanged'] = ($prodHashBefore -eq $prodHashAfter)
$prodAfter = ProdPids
$results['prod_after'] = $prodAfter
Check 'prod_pids_unchanged' (($prodBefore | ConvertTo-Json -Compress) -eq ($prodAfter | ConvertTo-Json -Compress)) "before=$($prodBefore | ConvertTo-Json -Compress) after=$($prodAfter | ConvertTo-Json -Compress)"
$results['4625_type2_after'] = Count4625
$results | ConvertTo-Json -Depth 8 | Set-Content -Encoding UTF8 "$data\live-results.json"
Write-Output "LIVE OK core_pid=$($core.Id) results=$data\live-results.json 4625 $($results['4625_type2_before'])->$($results['4625_type2_after'])"
