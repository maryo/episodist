# Makes the package that gives Windows 11 the context menu entry (package\episodist.msix, signed)
# and the certificate to trust it (package\episodist.cer). Both go inside episodist.exe and into
# git; run this on Windows only when package\AppxManifest.xml or its Assets change.
#
# The signing key is made once and stays in this user's certificate store (Cert:\CurrentUser\My,
# "CN=Episodist"); only the public certificate is written out.
param([string]$Root = (Split-Path $PSScriptRoot -Parent))
$ErrorActionPreference = "Stop"

$sdk = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\makeappx.exe" | Sort-Object FullName | Select-Object -Last 1
if (-not $sdk) { throw "Windows SDK (makeappx.exe) not found" }
$bin = $sdk.DirectoryName

$package = Join-Path $Root "package"
$stage = Join-Path $env:TEMP "episodist-package"
Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory $stage | Out-Null
Copy-Item "$package\AppxManifest.xml" $stage
Copy-Item "$package\Assets" $stage -Recurse

& "$bin\makeappx.exe" pack /o /nv /d $stage /p "$package\episodist.msix" | Out-Null
if ($LASTEXITCODE) { throw "makeappx failed" }

$cert = Get-ChildItem Cert:\CurrentUser\My | Where-Object { $_.Subject -eq "CN=Episodist" } | Select-Object -First 1
if (-not $cert) {
    $cert = New-SelfSignedCertificate -Type Custom -Subject "CN=Episodist" -KeyUsage DigitalSignature `
        -FriendlyName "Episodist package signing" -CertStoreLocation Cert:\CurrentUser\My `
        -NotAfter (Get-Date).AddYears(10) `
        -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.3", "2.5.29.19={text}")
}
Export-Certificate -Cert $cert -FilePath "$package\episodist.cer" | Out-Null

& "$bin\signtool.exe" sign /q /fd SHA256 /sha1 $cert.Thumbprint "$package\episodist.msix"
if ($LASTEXITCODE) { throw "signtool failed" }

Remove-Item $stage -Recurse -Force
Get-ChildItem "$package\episodist.msix", "$package\episodist.cer" | Select-Object Name, Length
