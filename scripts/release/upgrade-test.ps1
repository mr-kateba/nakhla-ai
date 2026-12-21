# Installs the public 1.2.0 on a clean Windows, then the new installer over it, and checks the result.
# For the build server only (it installs and removes programs): refuses to run elsewhere.
param([string]$Old, [string]$New, [string]$Version)
if ($env:GITHUB_ACTIONS -ne 'true') { Write-Error 'Build server only.'; exit 1 }
$ErrorActionPreference = 'Stop'
$script:bad = 0
function Check($ok, $what) { if ($ok) { "ok   $what" } else { "FAIL $what"; $script:bad++ } }
function Entries { Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' | Where-Object { $_.DisplayName -like 'Nakhla AI*' } }

$oldKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\c49735a5-1532-5a9d-b234-dbcf447ed60b'
Start-Process $Old -ArgumentList '/S' -Wait
$oldDir = (Get-ItemProperty 'HKCU:\Software\c49735a5-1532-5a9d-b234-dbcf447ed60b').InstallLocation
Check (Test-Path "$oldDir\Nakhla AI.exe") "1.2.0 installed in $oldDir"
Check (Test-Path $oldKey) '1.2.0 listed in installed apps'

# Data of the old app, and the old app left running (an update usually finds it closing).
$data = "$env:APPDATA\Blazma AI"
New-Item -ItemType Directory -Force "$data\chats", "$data\models" | Out-Null
Set-Content "$data\chats\keep.json" '{"id":"keep","title":"keep","messages":[]}'
Set-Content "$data\models\keep.gguf" 'x'
Start-Process "$oldDir\Nakhla AI.exe"
Start-Sleep 8

$p = Start-Process $New -ArgumentList '/S' -Wait -PassThru
Check ($p.ExitCode -eq 0) "new installer finished ($($p.ExitCode))"
$dir = "$env:LOCALAPPDATA\Nakhla AI"
Check (Test-Path "$dir\nakhla-ai.exe") "new app in $dir"
Check (-not (Test-Path $oldKey)) 'old entry gone from installed apps'
Check (-not (Test-Path "$oldDir\Nakhla AI.exe")) 'old program files gone'
$e = @(Entries)
Check ($e.Count -eq 1 -and $e[0].DisplayVersion -eq $Version) "one entry, version $($e[0].DisplayVersion)"
Check ((Test-Path "$data\chats\keep.json") -and (Test-Path "$data\models\keep.gguf")) 'old chats and models kept'
$sh = New-Object -ComObject WScript.Shell
foreach ($l in "$([Environment]::GetFolderPath('Desktop'))\Nakhla AI.lnk", "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Nakhla AI.lnk") {
  Check ((Test-Path $l) -and $sh.CreateShortcut($l).TargetPath -eq "$dir\nakhla-ai.exe") "shortcut opens the new app: $l"
}

# Again over itself: nothing of 1.x left to remove, still one entry.
$p = Start-Process $New -ArgumentList '/S' -Wait -PassThru
Check ($p.ExitCode -eq 0 -and @(Entries).Count -eq 1) 'installing again works'
if ($script:bad) { "$script:bad failed"; exit 1 }
'all upgrade checks passed'
