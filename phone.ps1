[CmdletBinding()]
param([switch]$CheckOnly, [switch]$AllowPrivateWiFi)
$ErrorActionPreference = 'Stop'
$viewer = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot 'stq-mobile.exe')).Path
$collector = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot 'stq.exe')).Path
$profile = @(Get-NetConnectionProfile | Where-Object {
    $_.InterfaceAlias -eq 'Wi-Fi' -and $_.NetworkCategory -eq 'Private'
})
if ($profile.Count -ne 1) { throw 'Connect the PC to its private home Wi-Fi first.' }
$addresses = @(Get-NetIPAddress -InterfaceIndex $profile[0].InterfaceIndex -AddressFamily IPv4 |
    Where-Object { $_.AddressState -eq 'Preferred' -and $_.PrefixLength -eq 24 -and
        $_.IPAddress -match '^(10\.|192\.168\.|172\.(1[6-9]|2[0-9]|3[01])\.)' })
if ($addresses.Count -ne 1) { throw 'The phone preview requires one private /24 Wi-Fi address.' }
$ip = $addresses[0].IPAddress
$subnet = $ip -replace '\.\d+$','.0/24'
$ruleName = 'STQueue-Mobile-47873-WiFi-Preview'
$rule = Get-NetFirewallRule -PolicyStore ActiveStore -Name $ruleName -ErrorAction SilentlyContinue
if ($rule) {
    $scope = $rule | Get-NetFirewallAddressFilter
    $ports = $rule | Get-NetFirewallPortFilter
    $program = $rule | Get-NetFirewallApplicationFilter
    if ($rule.Enabled -ne 'True' -or $rule.Action -ne 'Allow' -or $rule.Profile -ne 'Private' -or
        $program.Program -ne $viewer -or $ports.LocalPort -ne 47873 -or $ip -notin $scope.LocalAddress) {
        throw 'The current STQueue firewall rule differs from this preview. Check the PC address, program path and network.'
    }
}
if ($CheckOnly) {
    [pscustomobject]@{PrivateWiFi=$ip; Scope=$subnet; FirewallRule=[bool]$rule; Viewer=$viewer}
    return
}
if ($AllowPrivateWiFi) {
    if (-not $rule) {
        New-NetFirewallRule -Name $ruleName -DisplayName 'STQueue mobile preview (private Wi-Fi only)' -Profile Private -InterfaceAlias 'Wi-Fi' -Direction Inbound -Action Allow -Enabled True -Program $viewer -Protocol TCP -LocalPort 47873 -LocalAddress $ip -RemoteAddress $subnet -EdgeTraversalPolicy Block -PolicyStore ActiveStore | Out-Null
    }
    return
}
$service = Get-NetTCPConnection -State Listen -LocalPort 47871 -LocalAddress '127.0.0.1' -ErrorAction SilentlyContinue
if (!$service) {
    $p = Start-Process -FilePath $collector -ArgumentList '--serve' -WindowStyle Hidden -WorkingDirectory $PSScriptRoot -PassThru
    Start-Sleep -Seconds 3
    if ($p.HasExited) { throw 'The STQueue collector did not start.' }
} elseif ((Get-Process -Id $service.OwningProcess).Path -notin @($collector, (Join-Path $PSScriptRoot 'STQueue.exe'))) {
    throw 'A different program is using port 47871.'
}
if (!$rule) {
    Write-Host "Windows approval is needed to allow this viewer on $subnet, TCP port 47873, private Wi-Fi only."
    $approved = Start-Process -FilePath "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -WorkingDirectory "$env:SystemRoot\System32" -ArgumentList @('-NoProfile','-NonInteractive','-File',('"' + $PSCommandPath + '"'),'-AllowPrivateWiFi') -Verb RunAs -WindowStyle Hidden -Wait -PassThru
    if ($approved.ExitCode -ne 0) { throw 'Phone access was not enabled. No wider rule was attempted.' }
    Get-NetFirewallRule -PolicyStore ActiveStore -Name $ruleName -ErrorAction Stop | Out-Null
}
# Upgrade only when someone opens the launcher on this PC. Do not interrupt an
# existing paired tab during a collector update or copy its in-memory credentials.
$pending = Join-Path $PSScriptRoot '.local\phone-next.exe'
if (Test-Path -LiteralPath $pending -PathType Leaf) {
    $expected = (Get-Content -LiteralPath "$pending.sha256" -Raw).Trim()
    if ($expected -notmatch '^[0-9a-fA-F]{64}$' -or (Get-FileHash -LiteralPath $pending -Algorithm SHA256).Hash -ne $expected) {throw 'Staged phone build checksum mismatch.'}
    if ((Get-FileHash -LiteralPath $viewer -Algorithm SHA256).Hash -ne $expected) {
        $old = @(Get-Process -Name 'stq-mobile' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $viewer })
        if ($old.Count -gt 1) { throw 'Multiple STQueue phone instances. Close them before pairing.' }
        if ($old.Count -eq 1) {
            Stop-Process -InputObject $old[0]
            if (-not $old[0].WaitForExit(5000)) { throw 'Cannot close previous phone viewer.' }
        }
        Copy-Item -LiteralPath $pending -Destination $viewer -Force
        if ((Get-FileHash -LiteralPath $viewer -Algorithm SHA256).Hash -ne $expected) {throw 'Verify the phone installation before pairing.'}
    }
    Remove-Item -LiteralPath $pending
    Remove-Item -LiteralPath "$pending.sha256"
}
$listener = Get-NetTCPConnection -State Listen -LocalPort 47873 -ErrorAction SilentlyContinue
if (!$listener) {
    $p = Start-Process -FilePath $viewer -ArgumentList @('--wifi',$ip) -WindowStyle Hidden -WorkingDirectory $PSScriptRoot -PassThru
    Start-Sleep -Seconds 2
    if ($p.HasExited) { throw 'The STQueue phone viewer did not start.' }
} elseif ($listener.LocalAddress -ne $ip -or (Get-Process -Id $listener.OwningProcess).Path -ne $viewer) {
    throw 'The existing listener does not match this preview. Check port 47873.'
}
$pair = Get-NetTCPConnection -State Listen -LocalPort 47872 -LocalAddress '127.0.0.1'
if ((Get-Process -Id $pair.OwningProcess).Path -ne $viewer) { throw 'The pairing page is unavailable.' }
Start-Process -FilePath 'http://127.0.0.1:47872/connect' -WindowStyle Normal
