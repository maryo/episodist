# Puts Episodist together for Windows: dist\episodist.exe, the one file (the context menu's DLL,
# its icon, package and certificate are inside it). Runs after build/build.sh windows.
param([string]$Root = (Split-Path $PSScriptRoot -Parent))
$ErrorActionPreference = "Stop"

$release = Join-Path $Root "target\docker\x86_64-pc-windows-msvc\release"
$dist = Join-Path $Root "dist"
Remove-Item $dist -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory $dist | Out-Null
Copy-Item "$release\episodist.exe" $dist
Get-ChildItem $dist | Select-Object Name, Length
