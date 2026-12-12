# Puts Episodist together for Windows: dist\ with episodist.exe, the context menu (DLL), its icon,
# and the package that gives Windows 11 the menu entry (episodist.msix, signed) with the
# certificate to trust it (episodist.cer). Runs on Windows, after build/build.sh windows.
#
# The signing key is made once and stays in this user's certificate store (Cert:\CurrentUser\My,
# "CN=Episodist"); only the public certificate goes to dist\.
param([string]$Root = (Split-Path $PSScriptRoot -Parent))
$ErrorActionPreference = "Stop"

$sdk = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" | Sort-Object FullName | Select-Object -Last 1
if (-not $sdk) { throw "Windows SDK (makeappx.exe) not found" }
$bin = $sdk.DirectoryName

$release = Join-Path $Root "target\docker\x86_64-pc-windows-msvc\release"
$dist = Join-Path $Root "dist"
$stage = Join-Path $env:TEMP "episodist-package"
Remove-Item $dist, $stage -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory $dist, $stage | Out-Null

Copy-Item "$release\episodist.exe", "$release\episodist_shell.dll", "$Root\package\episodist.ico" $dist
Copy-Item "$Root\package\AppxManifest.xml" $stage
Copy-Item "$Root\package\Assets" $stage -Recurse

& "$bin\makeappx.exe" pack /o /nv /d $stage /p "$dist\episodist.msix" | Out-Null
if ($LASTEXITCODE) { throw "makeappx failed" }

$cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Subject -eq "CN=Episodist" } | Select-Object -First 1
if (-not $cert) {
    $cert = New-SelfSignedCertificate -Type Custom -Subject "CN=Episodist" -KeyUsage DigitalSignature `
        -FriendlyName "Episodist package signing" -CertStoreLocation Cert:\CurrentUser\My `
        -NotAfter (Get-Date).AddYears(10) `
        -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.3", "2.5.29.19={text}")
}
Export-Certificate -Cert $cert -FilePath "$dist\episodist.cer" | Out-Null

& "$bin\signtool.exe" sign /q /fd SHA256 /sha1 $cert.Thumbprint "$dist\episodist.msix"
if ($LASTEXITCODE) { throw "signtool failed" }

Remove-Item $stage -Recurse -Force
Get-ChildItem $dist | Select-Object Name, Length
