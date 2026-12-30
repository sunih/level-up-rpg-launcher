# Ejecutar con PowerShell 7. La clave permanece cifrada con DPAPI para la cuenta local.
param([Parameter(Mandatory)][string]$Exe,[Parameter(Mandatory)][version]$Version,[Parameter(Mandatory)][string]$Destino)
$ErrorActionPreference='Stop'
if($Version.Build -lt 0 -or $Version.Revision -ge 0){throw 'Usa una versión de tres números, por ejemplo 2.1.0.'}
$exeFile=Get-Item -LiteralPath $Exe
if($exeFile.Length -gt 32MB -or $exeFile.Length -lt 1){throw 'Peso de ejecutable no válido.'}
if($exeFile.VersionInfo.ProductVersion -ne $Version.ToString()){throw 'La versión del ejecutable no coincide.'}
$keyFile=Join-Path $PSScriptRoot 'firma.dpapi'
$private=[Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($keyFile),$null,[Security.Cryptography.DataProtectionScope]::CurrentUser)
$key=[Security.Cryptography.ECDsa]::Create()
try {
    $read=0
    $key.ImportPkcs8PrivateKey($private,[ref]$read)
    $sha=(Get-FileHash -LiteralPath $exeFile.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $body=[Text.Encoding]::UTF8.GetBytes("levelup-1|$Version|$($exeFile.Length)|$sha")
    $sig=$key.SignData($body,[Security.Cryptography.HashAlgorithmName]::SHA256)
    $meta=[ordered]@{version=$Version.ToString();size=$exeFile.Length;sha256=$sha;signature=[Convert]::ToHexString($sig)}
    [IO.File]::WriteAllText($Destino,($meta|ConvertTo-Json),[Text.UTF8Encoding]::new($false))
} finally {
    [Array]::Clear($private,0,$private.Length)
    $key.Dispose()
}
