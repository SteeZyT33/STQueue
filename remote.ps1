[CmdletBinding()]
param([switch]$Stop)
$ErrorActionPreference='Stop'
$ts = 'C:\Program Files\Tailscale\tailscale.exe'
$viewer = Join-Path $PSScriptRoot 'stq-remote.exe'
# Agent check-ins already own 47874. Never proxy the check-in listener.
$viewerPort = 47875
$backend = "http://127.0.0.1:$viewerPort"
$collector = Join-Path $PSScriptRoot 'stq.exe'
function Read-TailState {
    $json = & $ts status --json
    if (!$json) { throw 'Start Tailscale on Windows and sign in first.' }
    $json | ConvertFrom-Json
}
function Read-ServeMap {
    $json = & $ts serve status --json
    if ($LASTEXITCODE -or !$json) { throw 'Cannot verify Tailscale Serve configuration.' }
    $json | ConvertFrom-Json
}
function Test-RemoteMapping($map, $hostname) {
    $site = $map.Web."$hostname"
    $allowed = @($site.Handlers.PSObject.Properties.Name)
    return ($map.TCP."8443".HTTPS -and $allowed.Count -eq 1 -and $allowed[0] -eq '/' -and
            $site.Handlers.'/'.Proxy -eq $backend -and !$map.AllowFunnel."$hostname")
}
function Read-RemoteProcess {
    Get-Process -Name 'stq-remote' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $viewer }
}
if (!(Test-Path -LiteralPath $viewer -PathType Leaf)) {throw 'Missing STQueue remote viewer. Install the matching STQueue package.'}
if ($Stop) {
    # Close access first, even if the VPN client is currently signed out.
    foreach ($p in @(Read-RemoteProcess)) {
        Stop-Process -InputObject $p
        [void]$p.WaitForExit(5000)
    }
    Write-Host 'STQueue remote viewer stopped.'
    if (Test-Path -LiteralPath $ts) {
        $state = Read-TailState
        $name = ([string]$state.Self.DNSName).TrimEnd('.') + ':8443'
        $map = Read-ServeMap
        if (Test-RemoteMapping $map $name) {
            & $ts serve --https=8443 off
            if ($LASTEXITCODE) {throw 'Check Serve status for a remaining HTTPS mapping.'}
        } elseif ($map.TCP."8443") {
            Write-Warning 'Existing HTTPS configuration is different and was left unchanged.'
        }
    }
    return
}
if (!(Test-Path -LiteralPath $ts -PathType Leaf)) {
    $pending = Get-CimInstance Win32_Process -Filter "Name='winget.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -match 'install\s+.*Tailscale\.Tailscale' }
    if ($pending) {throw 'The Tailscale installer is running. Finish the Windows approval and run STQueue Remote again.'}
    Write-Host 'Install Tailscale from the verified WinGet package. Approve the Windows installer.'
    & winget.exe install --id Tailscale.Tailscale -e --source winget --accept-source-agreements --accept-package-agreements
    if (!(Test-Path -LiteralPath $ts -PathType Leaf)) { throw 'Finish the Windows installation and retry.' }
    Start-Sleep -Seconds 3
}
$state = Read-TailState
if ($state.BackendState -ne 'Running') {
    Write-Host 'Sign in to Tailscale on this PC. Use the same account on your iPhone.'
    & $ts up
    $state = Read-TailState
}
if ($state.BackendState -ne 'Running' -or !$state.Self.Online) {throw 'Finish signing in to Tailscale on this PC.'}
$dns = ([string]$state.Self.DNSName).TrimEnd('.')
if ($dns -notmatch '^[a-zA-Z0-9.-]+\.ts\.net$') {throw 'Check MagicDNS settings for this PC.'}
$name = $dns + ':8443'
$url = 'https://' + $name + '/'
$map = Read-ServeMap
$existing = Test-RemoteMapping $map $name
if ($map.AllowFunnel."$name" -or ($map.TCP."8443" -and !$existing) -or ($map.Web."$name" -and !$existing)) {
    throw 'Port 8443 is already configured for another service. No Serve or Funnel route was changed.'
}
if (@(Read-RemoteProcess).Count) {
    if ($existing) { Write-Host "Already running. On your enrolled iPhone open $url"; return }
    throw 'Stop the existing STQueue remote viewer before reconfiguring it.'
}
$phones = @($state.Peer.PSObject.Properties.Value | Where-Object {
    $_.OS -eq 'iOS' -and $_.UserID -eq $state.Self.UserID -and $_.UserID -and !$_.Expired -and !$_.Tags
})
if (!$phones.Count) {throw 'Open Tailscale on your iPhone, sign in to this account, allow the VPN, then run this launcher again.'}
Write-Host 'Select your iPhone. That device will be able to read STQueue and enable Pi approvals.'
for ($i=0; $i -lt $phones.Count; $i++) {
    $display = ([string]$phones[$i].HostName) -replace '[^a-zA-Z0-9_. -]','?'
    Write-Host ("[{0}] {1}  {2}" -f ($i+1),$display,$phones[$i].TailscaleIPs[0])
}
$index = 0
if (![int]::TryParse((Read-Host 'Device number, or Enter to cancel'),[ref]$index) -or $index -lt 1 -or $index -gt $phones.Count) {return}
$device = $phones[$index-1]
if ($state.Self.ID -notmatch '^[a-zA-Z0-9_-]+$' -or $device.ID -notmatch '^[a-zA-Z0-9_-]+$') {throw 'Invalid device identity.'}
if (!$existing) {
    Write-Host "Private link $url"
    Write-Host "The HTTPS certificate can put $dns in public certificate transparency logs. Access stays private."
    if ((Read-Host 'Enable private HTTPS on 8443? Type YES') -cne 'YES') {return}
}
$service = Get-NetTCPConnection -State Listen -LocalPort 47871 -LocalAddress '127.0.0.1' -ErrorAction SilentlyContinue
if (!$service) {
    $p = Start-Process -FilePath $collector -ArgumentList '--serve' -WorkingDirectory $PSScriptRoot -WindowStyle Hidden -PassThru
    Start-Sleep -Seconds 3
    if ($p.HasExited) {throw 'Start the STQueue collector first.'}
} elseif ((Get-Process -Id $service.OwningProcess).Path -notin @($collector,(Join-Path $PSScriptRoot 'STQueue.exe'))) {throw 'Unexpected collector listener.'}
if (Get-NetTCPConnection -State Listen -LocalPort $viewerPort -ErrorAction SilentlyContinue) {throw "Port $viewerPort is already occupied."}
$process = Start-Process -FilePath $viewer -ArgumentList @('--tailscale',$state.Self.ID,$device.ID) -WindowStyle Hidden -WorkingDirectory $PSScriptRoot -PassThru
try {
    for($i=0; $i -lt 30; $i++) {
        if ($process.HasExited) {throw 'Start failed. Recheck the Tailscale account and selected phone.'}
        $listener=Get-NetTCPConnection -LocalAddress '127.0.0.1' -LocalPort $viewerPort -State Listen -ErrorAction SilentlyContinue
        if ($listener.OwningProcess -eq $process.Id) {break}
        Start-Sleep -Milliseconds 350
    }
    if ($listener.OwningProcess -ne $process.Id) {throw 'Could not verify the private listener.'}
    if (!$existing) {
        $map=Read-ServeMap
        if ($map.TCP."8443" -or $map.Web."$name" -or $map.AllowFunnel."$name") {throw 'Serve configuration changed. Restart setup.'}
        & $ts serve --bg --https=8443 $backend
        if ($LASTEXITCODE) {throw 'Check Tailscale HTTPS and Serve permissions.'}
    }
    if (!(Test-RemoteMapping (Read-ServeMap) $name)) {throw 'Could not verify private Serve mapping.'}
    Write-Host "Open $url in Safari with Tailscale connected."
    Write-Host 'History > Failures > Job > AI Inspector > Enable Pi for 1 hour'
    Write-Host 'Run STQueue Remote again after a PC restart. Use Stop STQueue Remote to revoke access.'
} catch {
    if (!$process.HasExited) {Stop-Process -InputObject $process}
    throw
}
