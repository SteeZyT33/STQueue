# Read only. No profile, service commands, environment files or tool execution.
$ErrorActionPreference='Stop'
$rows=@(Get-CimInstance Win32_Service -Filter "Name LIKE 'actions.runner.%'" | ForEach-Object {
    @{name=$_.Name;state=$_.State.ToLowerInvariant();startup=$_.StartMode.ToLowerInvariant()
      account=$_.StartName;location=$_.PathName.Trim('"');pid=$_.ProcessId}
})
$tools=@{
  git='Git\cmd\git.exe';node='nodejs\node.exe';pwsh='PowerShell\7\pwsh.exe'
  dotnet='dotnet\dotnet.exe';rust='Rust*\bin\rustc.exe'
  python='Python3*\python.exe';java='Java\*\bin\java.exe'
}
$found=@(foreach($key in $tools.Keys){
    if(Test-Path -Path ("C:\Program Files\"+$tools[$key]) -PathType Leaf -ErrorAction SilentlyContinue){$key}
})
if('java' -notin $found -and (Test-Path 'C:\Program Files\Microsoft\jdk-*\bin\java.exe' -PathType Leaf -ErrorAction SilentlyContinue)){$found+='java'}
$worker=@(Get-CimInstance Win32_Process -Filter "Name = 'Runner.Worker.exe'").Count -gt 0
@{services=$rows;tools=$found;worker=$worker;disk=[long][math]::Floor([IO.DriveInfo]::new('C').AvailableFreeSpace/1GB)
  memory=[long][math]::Floor((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory/1MB)} | ConvertTo-Json -Depth 4 -Compress
