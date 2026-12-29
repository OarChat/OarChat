<#
.SYNOPSIS
  Package an OarChat Quiet Precision v5.0 native Windows `.exe` installer (Inno Setup 6.7+)
  from the directory emitted by `nsh package --target windows`.

.DESCRIPTION
  - Guarantees Inno Setup >= 6.7.0 (required for `WizardStyle=modern dynamic windows11` and
    dual-theme Retina PNG branding); automatically installs pinned Inno Setup 6.7.4 with
    SHA-256 verification when the host image lacks it or carries an older version.
  - Compiles `scripts/installer/oarchat-windows.iss` targeting native `x86_64` (`x64compatible`)
    or native `aarch64` (`arm64`) with `{app}\app\` isolation for 100% zstd delta compatibility.
  - Enforces Authenticode code signing (`signtool.exe`) by default (fail closed for releases);
    pass `-AllowUnsigned` explicitly only for local non-release development builds.
  - Imports the PFX into `Cert:\CurrentUser\My` via `X509Certificate2Collection.Import`
    and signs by SHA-1 certificate thumbprint (`/sha1`), never passing PFX passwords on process argv
    or writing unencrypted password arguments to `signtool.exe` / `ISCC.exe`.

.EXAMPLE
  pwsh -File scripts/package_windows_exe.ps1 `
    -AppDir "$env:RUNNER_TEMP/oarchat-dist/OarChat" `
    -OutFile "$env:RUNNER_TEMP/oarchat-exe/OarChat-1.0.3-windows-x86_64-setup.exe" `
    -Version "1.0.3" `
    -Arch "x86_64"
#>

[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)]
  [string]$AppDir,

  [Parameter(Mandatory = $true)]
  [string]$OutFile,

  [Parameter(Mandatory = $true)]
  [string]$Version,

  [Parameter(Mandatory = $true)]
  [ValidateSet('x86_64', 'aarch64')]
  [string]$Arch,

  [string]$CertPfxBase64 = $env:WINDOWS_CERT_PFX_BASE64,
  [string]$CertPassword = $env:WINDOWS_CERT_PASSWORD,
  [string]$TimestampUrl = 'http://timestamp.digicert.com',
  [string]$UpdaterZipPath = '',
  [switch]$AllowUnsigned
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$InnoVersion = '6.7.4'
$InnoUrl = 'https://github.com/jrsoftware/issrc/releases/download/is-6_7_4/innosetup-6.7.4.exe'
$InnoSha256 = 'a549929319f9120716677c685535ca4671e4b937b5fdc87e2585f32d8eb30e8c'

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$IssPath = Join-Path $RepoRoot 'scripts\installer\oarchat-windows.iss'

function ConvertTo-FourPartVersion([string]$SemVer) {
  if ($SemVer -match '^(\d+)\.(\d+)\.(\d+)') {
    return "$($Matches[1]).$($Matches[2]).$($Matches[3]).0"
  }
  throw "Invalid semantic version '$SemVer' (expected X.Y.Z or X.Y.Z-pre)"
}

function Find-IsccExecutable {
  $candidates = @()
  if ($env:INNO_SETUP_ISCC) { $candidates += $env:INNO_SETUP_ISCC }
  $cmd = Get-Command 'iscc.exe' -ErrorAction SilentlyContinue
  if ($cmd) { $candidates += $cmd.Source }
  $candidates += @(
    (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
    'C:\Program Files (x86)\Inno Setup 6\ISCC.exe',
    'C:\Program Files\Inno Setup 6\ISCC.exe'
  )

  foreach ($path in ($candidates | Where-Object { $_ -and (Test-Path $_) } | Select-Object -Unique)) {
    $ver = (Get-Item $path).VersionInfo.FileVersionRaw
    if ($ver -and $ver -ge [Version]'6.7.0.0') {
      Write-Host "Using existing Inno Setup $ver at $path"
      return $path
    }
    Write-Host "Found older Inno Setup ($ver) at $path; upgrading to $InnoVersion..."
  }

  $tempRoot = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { [System.IO.Path]::GetTempPath() }
  $innoDir = Join-Path $tempRoot "inno-setup-$InnoVersion"
  $cachedIscc = Join-Path $innoDir 'ISCC.exe'
  if (Test-Path $cachedIscc) {
    return $cachedIscc
  }

  $installerPath = Join-Path $tempRoot "innosetup-$InnoVersion.exe"
  Write-Host "Downloading pinned Inno Setup $InnoVersion from $InnoUrl ..."
  Invoke-WebRequest -Uri $InnoUrl -OutFile $installerPath -UseBasicParsing
  $actualHash = (Get-FileHash -Path $installerPath -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($actualHash -ne $InnoSha256) {
    Remove-Item -Force -ErrorAction SilentlyContinue $installerPath
    throw "Inno Setup SHA-256 mismatch! Expected $InnoSha256, got $actualHash"
  }

  Write-Host "Installing Inno Setup $InnoVersion into $innoDir ..."
  $proc = Start-Process -FilePath $installerPath `
    -ArgumentList "/VERYSILENT /CURRENTUSER /SUPPRESSMSGBOXES /NORESTART /SP- /DIR=`"$innoDir`"" `
    -Wait -PassThru
  Remove-Item -Force -ErrorAction SilentlyContinue $installerPath
  if ($proc.ExitCode -ne 0) {
    throw "Inno Setup installer exited with code $($proc.ExitCode)"
  }
  if (-not (Test-Path $cachedIscc)) {
    throw "Expected ISCC.exe at $cachedIscc after installing Inno Setup $InnoVersion"
  }
  return $cachedIscc
}

function Find-SignTool {
  $cmd = Get-Command 'signtool.exe' -ErrorAction SilentlyContinue
  if ($cmd) { return $cmd.Source }
  $kitsRoot = 'C:\Program Files (x86)\Windows Kits\10\bin'
  if (Test-Path $kitsRoot) {
    $preferred = if ($Arch -eq 'aarch64') { @('arm64', 'x64') } else { @('x64', 'x86') }
    foreach ($sub in $preferred) {
      $found = Get-ChildItem -Path $kitsRoot -Filter 'signtool.exe' -Recurse -ErrorAction SilentlyContinue |
        Where-Object { $_.Directory.Name -ieq $sub } |
        Sort-Object FullName -Descending |
        Select-Object -First 1
      if ($found) { return $found.FullName }
    }
  }
  throw 'Windows signing credentials were provided, but signtool.exe could not be located.'
}

# 1. Fail-closed signing credential check (before downloading Inno Setup or compiling)
$HasCertPfx = -not [string]::IsNullOrWhiteSpace($CertPfxBase64)
$HasCertPass = -not [string]::IsNullOrWhiteSpace($CertPassword)
if ($HasCertPfx -and -not $HasCertPass) {
  throw 'WINDOWS_CERT_PFX_BASE64 is set, but WINDOWS_CERT_PASSWORD is empty.'
}
if (-not $HasCertPfx) {
  if (-not $AllowUnsigned) {
    throw 'Authenticode code signing is required for Windows release builds (set WINDOWS_CERT_PFX_BASE64 and WINDOWS_CERT_PASSWORD). Pass -AllowUnsigned explicitly only for local non-release development builds.'
  }
  Write-Warning 'Explicit -AllowUnsigned specified without WINDOWS_CERT_PFX_BASE64; building unsigned local development installer.'
}

# 2. Validate packaged app directory & brand assets
$AppDirFull = (Resolve-Path $AppDir).Path
foreach ($rel in @('OarChat.exe', 'nsh\icon.ico', 'nsh\app.json', 'nsh\assets\nsh-updater.json')) {
  $req = Join-Path $AppDirFull $rel
  if (-not (Test-Path $req)) {
    throw "Missing expected packaged file: $req"
  }
}
foreach ($art in @('wizard-side-light.png', 'wizard-side-dark.png', 'wizard-small-light.png', 'wizard-small-dark.png')) {
  $artPath = Join-Path $RepoRoot "apps\oarchat\assets\installer\windows\$art"
  if (-not (Test-Path $artPath)) {
    throw "Missing Windows installer artwork: $artPath (run: node scripts/generate_windows_installer_assets.mjs)"
  }
}

$OutDir = Split-Path -Parent $OutFile
if (-not $OutDir) { $OutDir = (Get-Location).Path }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDirFull = (Resolve-Path $OutDir).Path
$OutBaseName = [System.IO.Path]::GetFileNameWithoutExtension($OutFile)
$ExpectedExe = Join-Path $OutDirFull "$OutBaseName.exe"
$NumericVersion = ConvertTo-FourPartVersion $Version

$IsccExe = Find-IsccExecutable

# 3. Authenticode code signing via ephemeral CurrentUser\My store (no /p password on argv)
$importedThumbprints = [System.Collections.Generic.List[string]]::new()
$certCollection = $null
$IsccArgs = @(
  "/DAppVersion=$Version",
  "/DAppNumericVersion=$NumericVersion",
  "/DAppArch=$Arch",
  "/DRepoRoot=$RepoRoot",
  "/DOutDir=$OutDirFull",
  "/DOutBaseFilename=$OutBaseName"
)

try {
  if ($HasCertPfx) {
    $SignTool = Find-SignTool

    $pfxBytes = [Convert]::FromBase64String($CertPfxBase64.Trim())
    try {
      $certCollection = [System.Security.Cryptography.X509Certificates.X509Certificate2Collection]::new()
      $storageFlags = [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::UserKeySet `
        -bor [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::PersistKeySet
      $certCollection.Import($pfxBytes, $CertPassword, $storageFlags)
    } finally {
      [Array]::Clear($pfxBytes, 0, $pfxBytes.Length)
    }

    $leafCert = $certCollection | Where-Object { $_.HasPrivateKey } | Select-Object -First 1
    if (-not $leafCert) {
      throw 'Provided WINDOWS_CERT_PFX_BASE64 does not contain a certificate with a private key.'
    }
    $certThumbprint = $leafCert.Thumbprint
    if ($certThumbprint -notmatch '^[0-9A-Fa-f]{40}$') {
      throw "Unexpected signing certificate thumbprint format: $certThumbprint"
    }

    $userStore = [System.Security.Cryptography.X509Certificates.X509Store]::new(
      [System.Security.Cryptography.X509Certificates.StoreName]::My,
      [System.Security.Cryptography.X509Certificates.StoreLocation]::CurrentUser
    )
    $userStore.Open([System.Security.Cryptography.X509Certificates.OpenFlags]::ReadWrite)
    try {
      $existingThumbprints = @{}
      foreach ($existingCert in $userStore.Certificates) {
        $existingThumbprints[$existingCert.Thumbprint] = $true
      }
      foreach ($cert in $certCollection) {
        if (-not $existingThumbprints.ContainsKey($cert.Thumbprint)) {
          $userStore.Add($cert)
          $importedThumbprints.Add($cert.Thumbprint)
        }
      }
    } finally {
      $userStore.Close()
    }

    # Sign OarChat.exe in place using store thumbprint (/s My /sha1) when producing a fresh
    # release alongside -UpdaterZipPath so both the setup installer and updater .zip share
    # byte-identical signed binaries. When -UpdaterZipPath is omitted (re-packaging an existing
    # signed release .zip), preserve an already-valid Authenticode signature on OarChat.exe
    # byte-for-byte so nsh-updater zstd delta SHA-256 base hashes match the published release,
    # and fail closed if OarChat.exe is unsigned or invalidly signed.
    $appExe = Join-Path $AppDirFull 'OarChat.exe'
    if ([string]::IsNullOrWhiteSpace($UpdaterZipPath)) {
      $existingSig = Get-AuthenticodeSignature -FilePath $appExe
      if ($existingSig.Status -ne 'Valid') {
        throw "Refusing to re-sign $appExe without -UpdaterZipPath (Status=$($existingSig.Status): $($existingSig.StatusMessage)); re-signing would break nsh-updater delta SHA-256 base parity with the published release archive."
      }
      Write-Host "Preserving existing valid Authenticode signature on $appExe (thumbprint $($existingSig.SignerCertificate.Thumbprint)) for nsh-updater delta parity."
    } else {
      Write-Host "Signing $appExe with signtool.exe (thumbprint $certThumbprint) ..."
      & $SignTool sign /fd SHA256 /s My /sha1 $certThumbprint /tr $TimestampUrl /td SHA256 /d 'OarChat' $appExe
      if ($LASTEXITCODE -ne 0) { throw "signtool failed signing OarChat.exe (exit $LASTEXITCODE)" }

      $appSig = Get-AuthenticodeSignature -FilePath $appExe
      if ($appSig.Status -ne 'Valid') {
        throw "Authenticode signature verification failed on $appExe (Status=$($appSig.Status): $($appSig.StatusMessage))"
      }

      if (Test-Path $UpdaterZipPath) {
        Write-Host "Repackaging signed updater archive $UpdaterZipPath ..."
        Remove-Item -Force $UpdaterZipPath
        Compress-Archive -Path $AppDirFull -DestinationPath $UpdaterZipPath -CompressionLevel Optimal
      }
    }

    $signSpec = "`"$SignTool`" sign /fd SHA256 /s My /sha1 $certThumbprint /tr $TimestampUrl /td SHA256 /d `"OarChat Setup`" `$f"
    $IsccArgs += "/Soarchat_sign=$signSpec"
    $IsccArgs += '/DSignToolName=oarchat_sign'
  }

  $IsccArgs += "/DSourceDir=$AppDirFull"
  $IsccArgs += $IssPath

  Write-Host "Compiling Windows installer ($Arch) via $IsccExe ..."
  & $IsccExe @IsccArgs
  if ($LASTEXITCODE -ne 0) {
    throw "ISCC.exe failed with exit code $LASTEXITCODE"
  }

  if (-not (Test-Path $ExpectedExe)) {
    throw "Expected Windows installer not produced at $ExpectedExe"
  }

  if ($HasCertPfx -or -not $AllowUnsigned) {
    $sig = Get-AuthenticodeSignature -FilePath $ExpectedExe
    if ($sig.Status -ne 'Valid') {
      throw "Authenticode signature verification failed on $ExpectedExe (Status=$($sig.Status): $($sig.StatusMessage))"
    }
    Write-Host "Verified valid Authenticode signature: $($sig.SignerCertificate.Subject)"
  }

  $sizeMb = [Math]::Round((Get-Item $ExpectedExe).Length / 1MB, 2)
  Write-Host "Created Windows installer: $ExpectedExe ($sizeMb MB)"
} finally {
  foreach ($tp in $importedThumbprints) {
    $certItemPath = "Cert:\CurrentUser\My\$tp"
    if (Test-Path $certItemPath) {
      try {
        Remove-Item -Path $certItemPath -DeleteKey -Force -ErrorAction Stop
      } catch {
        Remove-Item -Path $certItemPath -Force -ErrorAction SilentlyContinue
      }
    }
  }
  if ($null -ne $certCollection) {
    foreach ($cert in $certCollection) {
      $cert.Dispose()
    }
  }
}
