# Local desktop broker. Only fixed verbs, verified repository IDs and generated names.
param([string]$Op,[string]$Repo,[long]$RepoId,[long]$RunnerId,[string]$Registered,
      [string]$Display,[string]$Platform,[int]$Slot,[string]$Kind,[string]$Distro,[long]$Until,
      [switch]$Elevated,[switch]$Scheduled,[string]$LabelCode='L')
$ErrorActionPreference='Stop'
$ProgressPreference='SilentlyContinue'
$stage=4
$gh='C:\Program Files\GitHub CLI\gh.exe'
$wsl='C:\Windows\System32\wsl.exe'
$win=$Platform -ceq 'WIN'
$legacy=$Kind -ceq 'legacy'
$install=$Op -ceq 'install'
function Read-GitHub([string]$Endpoint,[string]$Verb='GET'){
    $out=& $gh api --hostname github.com --method $Verb "repos/$Repo$Endpoint" 2>$null
    if($LASTEXITCODE -ne 0){throw 'GitHub request failed'}
    if($out){return ($out | ConvertFrom-Json)}
}
function Test-Registration {
    $project=Read-GitHub ''
    if($project.id -ne $RepoId -or $project.full_name -cne $Repo -or !$project.private -or $project.archived -or !$project.permissions.admin){throw 'Repository changed'}
    if($install){
        $list=Read-GitHub '/actions/runners?per_page=100'
        if($list.total_count -ne @($list.runners).Count -or $list.runners.name -contains $Registered){throw 'Name in use'}
    }else{
        $row=Read-GitHub "/actions/runners/$RunnerId"
        $expected=if($Op -eq 'stop'){'online'}else{'offline'}
        $system=if($win){'Windows'}else{'Linux'}
        if($row.id -ne $RunnerId -or $row.name -cne $Registered -or $row.busy -isnot [bool] -or $row.busy -ne $false -or
           $row.os -ne $system -or $row.status -ne $expected){throw 'Registration changed'}
    }
}
function Invoke-Linux([string]$Code,[string]$InputLine=''){
    $vars=@($Op,$Repo,$RunnerId,$Registered,$Display,$Slot,$Kind,$user,$unit,$labels)
    $body="set -euo pipefail"+[char]10+$Code.Replace([string][char]13,'')
    $InputLine | & $wsl -d $Distro -u root -- /bin/bash -c $body stqueue @vars 1>$null 2>$null
    if($LASTEXITCODE -ne 0){throw 'WSL operation failed'}
}
try {
    if($Op -cnotin 'install','start','stop','remove' -or $Kind -cnotin 'legacy','managed' -or
       $Platform -cnotin 'WIN','LINUX' -or $RepoId -le 0 -or
       $Repo -cnotmatch '^[A-Za-z0-9][A-Za-z0-9._-]{0,99}/[A-Za-z0-9][A-Za-z0-9._-]{0,99}$' -or
       $Display -cnotmatch '^STQ-([A-Z0-9]{2,12})-(LINUX|WIN)-([0-9]{2})$'){exit 4}
    $machine=$Matches[1]
    if($Platform -cne $Matches[2] -or $Slot -ne [int]$Matches[3] -or $Slot -lt 1 -or
       $Registered -cnotmatch '^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$' -or $Distro -cnotmatch '^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$' -or
       (!$legacy -and $Registered -cne $Display) -or ($legacy -and $Op -in 'install','remove') -or
       ($install -and $RunnerId -ne 0) -or (!$install -and $RunnerId -le 0)){exit 4}
    if([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() -ge $Until){exit 2}
    # Only a bounded ASCII word is forwarded through the elevated bootstrap.
    $labels=if($win){'stq-win'}else{'stq-linux'}
    if($LabelCode -cne 'L'){
        if(!$install -or $LabelCode -cnotmatch '\AL(?:[0-9A-F]{2}){1,164}\z'){exit 4}
        $extra=[Text.Encoding]::ASCII.GetString([Convert]::FromHexString($LabelCode.Substring(1))).Split(',')
        if($extra.Count -gt 5 -or @($extra|Select-Object -Unique).Count -ne $extra.Count){exit 4}
        foreach($label in $extra){
            if($label -cnotmatch '\A[a-z0-9][a-z0-9._-]{0,31}\z' -or $label -match '^stq-|^(self-hosted|linux|windows|macos|x86|x64|arm|arm64)$'){exit 4}
        }
        $labels+=','+($extra -join ',')
    }
    # Scheduled is only issued for a fresh start/stop in a reviewed STQ session.
    # Keep the local ownership checks, GitHub checks and Windows elevation in both flows.
    if($Scheduled -and ($Op -cnotin 'stop','start' -or $Until -gt [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()+120)){exit 4}
    if(!$Elevated){
        if(!$Scheduled){
        Add-Type -AssemblyName System.Windows.Forms
        $prompt=("$Op $Display on $Distro for $Repo?"+[Environment]::NewLine+"GitHub name: $Registered"+[Environment]::NewLine)
        if($install){$prompt+="Labels: $labels"+[Environment]::NewLine+'This private repository will be able to run workflow code on this computer.'}
        if($Op -eq 'remove'){$prompt+='This removes the offline registration and service. Workspace files stay on disk.'}
        $choice=[System.Windows.Forms.MessageBox]::Show($prompt,'STQueue · Runner change','YesNo','Warning','Button2','DefaultDesktopOnly')
        if($choice -ne 'Yes' -or [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() -ge $Until){exit 2}
        }
        if($win){
            $stage=2
            $scriptFile=$PSCommandPath.Replace("'","''")
            $digest=(Get-FileHash -LiteralPath $PSCommandPath -Algorithm SHA256).Hash
            $argsList=@($Op,$Repo,$RepoId,$RunnerId,$Registered,$Display,$Platform,$Slot,$Kind,$Distro,$Until,'-LabelCode',$LabelCode) -join ' '
            $bootstrap='$ErrorActionPreference="Stop"; $b=[IO.File]::ReadAllBytes('''+$scriptFile+'''); if([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($b)) -ne "'+$digest+'"){exit 4}; & ([ScriptBlock]::Create([Text.Encoding]::UTF8.GetString($b))) '+$argsList+' -Elevated'
            if($Scheduled){$bootstrap+=' -Scheduled'}
            $encoded=[Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($bootstrap))
            $proc=Start-Process -FilePath 'C:\Program Files\PowerShell\7\pwsh.exe' -ArgumentList @('-NoProfile','-NonInteractive','-EncodedCommand',$encoded) -Verb RunAs -WindowStyle Hidden -Wait -PassThru
            exit $proc.ExitCode
        }
    }
    if($win -and ![Security.Principal.WindowsPrincipal]::new([Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)){exit 2}
    $stage=3
    Test-Registration
    $stage=4
    $user=('stq'+$machine+$Platform.Substring(0,1)+$Slot.ToString('00')).ToLowerInvariant()
    $unit="stqueue-$Display.service"
    $folder="C:\Program Files\STQueue-Runners\$Display"
    if($legacy){
        $suffix=if($Slot -gt 1){"-$Slot"}else{''}
        $folder="C:\smci\runner-win$suffix"
        $unit='actions.runner.'+$Repo.Replace('/','-')+'.'+$Registered+'.service'
    }
    if($win){
        if($install){
            if((Test-Path -LiteralPath $folder) -or (Get-LocalUser -Name $user -ErrorAction SilentlyContinue)){exit 5}
        }else{
            $metadata=Get-Content -Raw -LiteralPath "$folder\.runner"|ConvertFrom-Json
            if($metadata.agentId -ne $RunnerId -or $metadata.agentName -cne $Registered -or $metadata.gitHubUrl.TrimEnd('/') -ine "https://github.com/$Repo"){exit 4}
            $services=@(Get-CimInstance Win32_Service -Filter "Name LIKE 'actions.runner.%'" | Where-Object {$_.PathName.Trim('"') -ieq "$folder\bin\RunnerService.exe"})
            if($services.Count -ne 1 -or $services[0].Name -cnotmatch '^actions\.runner\.[A-Za-z0-9._-]+$'){exit 4}
            $svc=$services[0]
            $expectedUser=if($legacy){'smci'}else{$user}
            if($svc.StartName -ine ".\$expectedUser"){exit 4}
            if($Op -eq 'stop'){
                if($svc.State -ne 'Running' -or (Get-CimInstance Win32_Process -Filter "Name = 'Runner.Worker.exe'"|Where-Object {$_.ExecutablePath -ieq "$folder\bin\Runner.Worker.exe"})){exit 4}
            }elseif($svc.State -ne 'Stopped'){exit 4}
        }
    }else{
        Invoke-Linux @'
test "$(uname -m)" = x86_64 && test -d /run/systemd/system || exit 1
command -v runuser >/dev/null
command -v python3 >/dev/null
command -v curl >/dev/null
if [[ $1 == install ]]; then
    ! id "$8" >/dev/null 2>&1 || exit 1
    [[ ! -e /opt/stqueue/$5 && ! -L /opt/stqueue/$5 && ! -e /etc/systemd/system/$9 ]]
    exit
fi
d=/opt/stqueue/$5
acct=$8
if [[ $7 == legacy ]];then d=/home/smci/runner-$6; acct=smci;fi
[[ $(systemctl show -p User --value "$9") == "$acct" ]]
[[ $(systemctl show -p WorkingDirectory --value "$9") == "$d" ]]
runuser -u "$acct" -- python3 -I -c 'import json,sys
m=json.load(open(sys.argv[1]+"/.runner"))
assert (m["agentId"],m["agentName"],m["gitHubUrl"].rstrip("/").lower())==(int(sys.argv[2]),sys.argv[3],"https://github.com/"+sys.argv[4].lower())' "$d" "$3" "$4" "$2"
if [[ $1 == stop ]];then
    systemctl is-active --quiet "$9"
    tree=$(systemd-cgls --no-pager -u "$9")
    [[ -n $tree && $tree != *Runner.Worker* ]]
else
    state=$(systemctl show -p ActiveState --value "$9")
    [[ $state == inactive || ( $1 == start && $state == failed ) ]]
    [[ $(systemctl show -p MainPID --value "$9") == 0 ]]
fi
'@
    }
    if($install){
        $stage=6
        $os=if($win){'win'}else{'linux'}
        $assets=Read-GitHub '/actions/runners/downloads'
        $asset=$assets|Where-Object {$_.os -eq $os -and $_.architecture -eq 'x64'}|Select-Object -First 1
        if(!$asset -or $asset.sha256_checksum -notmatch '^[0-9a-f]{64}$' -or $asset.filename -cnotmatch "^actions-runner-$os-x64-([0-9]+\.[0-9]+\.[0-9]+)\.(tar\.gz|zip)$"){exit 6}
        $url="https://github.com/actions/runner/releases/download/v"+$Matches[1]+"/"+$asset.filename
        if($url -cne $asset.download_url){exit 6}
    }
    if($Op -eq "stop"){Start-Sleep -Milliseconds 1800}
    if([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() -ge $Until){exit 2}
    if($install){
        if($win){
            $folderRoot='C:\Program Files\STQueue-Runners'
            if(!(Test-Path -LiteralPath $folderRoot)){New-Item -ItemType Directory -Path $folderRoot|Out-Null}
            if((Get-Item -LiteralPath $folderRoot).Attributes -band [IO.FileAttributes]::ReparsePoint){exit 5}
            New-Item -ItemType Directory -Path $folder|Out-Null
            $zip="$folder\runner.zip"
            Invoke-WebRequest -Uri $url -OutFile $zip -TimeoutSec 180
            if((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ine $asset.sha256_checksum){exit 6}
            Expand-Archive -LiteralPath $zip -DestinationPath $folder
        }else{
            $download=@'
read -r url digest
digest=$(printf %s "$digest" | tr -d '\r')
d=/opt/stqueue/$5
install -d -o root -g root -m 755 /opt/stqueue
mkdir -m 755 "$d"
curl -fsSL --proto '=https' --proto-redir '=https' --max-time 180 "$url" -o "$d/runner.tar.gz"
echo "$digest  $d/runner.tar.gz" | sha256sum -c -
useradd --system --home-dir "$d" --shell /usr/sbin/nologin "$8"
tar --no-same-owner -xzf "$d/runner.tar.gz" -C "$d"
chown -R "$8" "$d"
chmod 700 "$d"
'@
            Invoke-Linux $download "$url $($asset.sha256_checksum)"
        }
    }
    $stage=3
    Test-Registration
    if($Scheduled -and [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() -ge $Until){exit 2}
    $stage=7
    if($install){
        $registration=(Read-GitHub '/actions/runners/registration-token' 'POST').token
        if(!$registration){exit 7}
        if($win){
            $password='Aa1!'+[Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(24))
            $account=New-LocalUser -Name $user -Password (ConvertTo-SecureString $password -AsPlainText -Force) -AccountNeverExpires -PasswordNeverExpires -UserMayNotChangePassword
            & 'C:\Windows\System32\icacls.exe' $folder /grant ("*"+$account.SID.Value+':(OI)(CI)M') |Out-Null
            if($LASTEXITCODE -ne 0){exit 7}
            Push-Location -LiteralPath $folder
            try{
                $env:ACTIONS_RUNNER_INPUT_TOKEN=$registration
                $env:ACTIONS_RUNNER_INPUT_WINDOWSLOGONPASSWORD=$password
                & .\config.cmd --unattended --url "https://github.com/$Repo" --name $Display --labels $labels --work _work --runasservice --windowslogonaccount ".\$user" *> $null
                if($LASTEXITCODE -ne 0){exit 7}
            }finally{
                $env:ACTIONS_RUNNER_INPUT_TOKEN=$null
                $env:ACTIONS_RUNNER_INPUT_WINDOWSLOGONPASSWORD=$null
                Pop-Location
            }
        }else{
            Invoke-Linux @'
d=/opt/stqueue/$5
cd "$d"
read -r token
token=$(printf %s "$token"|tr -d '\r')
export ACTIONS_RUNNER_INPUT_TOKEN="$token"
runuser -u "$8" -- ./config.sh --unattended --url "https://github.com/$2" --name "$5" --labels "${10}" --work _work
unset token ACTIONS_RUNNER_INPUT_TOKEN
runuser -u "$8" -- /bin/bash -c 'if [ ! -f runsvc.sh ];then cp bin/runsvc.sh runsvc.sh; chmod +x runsvc.sh;fi'
test ! -e "/etc/systemd/system/$9"
cat > "/etc/systemd/system/$9" <<UNIT
[Unit]
Description=STQueue runner $5
After=network-online.target
[Service]
User=$8
WorkingDirectory=$d
ExecStart=$d/runsvc.sh
Restart=always
RestartSec=10
KillMode=mixed
TimeoutStopSec=120
NoNewPrivileges=true
[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable --now "$9"
'@ $registration
        }
        $registration=$null
    }elseif($Op -eq 'remove'){
        # Only already stopped, STQ-owned installations. Preserve workspace files.
        if($win){
            Set-Service -Name $svc.Name -StartupType Disabled
        }else{Invoke-Linux 'systemctl disable "$9"; test "$(systemctl show -p ActiveState --value "$9")" = inactive'}
        Test-Registration
        Read-GitHub "/actions/runners/$RunnerId" 'DELETE'|Out-Null
        if($win){
            & 'C:\Windows\System32\sc.exe' delete $svc.Name |Out-Null
            if($LASTEXITCODE -ne 0){exit 7}
            Disable-LocalUser -Name $user
        }else{
            Invoke-Linux 'mv -n -- "/etc/systemd/system/$9" "/etc/systemd/system/$9.disabled"; systemctl daemon-reload'
        }
    }elseif($win){
        if($Op -eq 'stop'){
            if(Get-CimInstance Win32_Process -Filter "Name = 'Runner.Worker.exe'"|Where-Object {$_.ExecutablePath -ieq "$folder\bin\Runner.Worker.exe"}){exit 4}
            Stop-Service -Name $svc.Name
        }else{Start-Service -Name $svc.Name}
    }else{Invoke-Linux @'
if [[ $1 == stop ]]; then
    tree=$(systemd-cgls --no-pager -u "$9")
    [[ -n $tree && $tree != *Runner.Worker* ]]
fi
systemctl "$1" "$9"
'@
    }
    $stage=8
    for($i=0;$i -lt 12;$i++){
        Start-Sleep -Seconds 3
        $fleet=Read-GitHub '/actions/runners?per_page=100'
        $found=@($fleet.runners|Where-Object {$_.name -ceq $Registered -and ($install -or $_.id -eq $RunnerId)})
        if($Op -eq 'remove'){
            if(!$found.Count -and $fleet.total_count -eq @($fleet.runners).Count){exit 0}
        }elseif($found.Count -eq 1 -and $found[0].status -eq $(if($Op -eq 'stop'){'offline'}else{'online'})){
            if($install){
                $registeredLabels=@($found[0].labels.name)
                $missing=@($labels.Split(',') | Where-Object { $registeredLabels -notcontains $_ })
                if($missing.Count){continue}
            }
            exit 0
        }
    }
    exit 8
}catch{exit $stage}
