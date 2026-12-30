# Packs ab-av1, FFmpeg, or MKVToolNix from the folder tools as the package the app downloads
# for itself, and enters it in assets\tools.json.
#
#   pack_tools.ps1 -Name FFmpeg -Version 9.0.2 -Release v1.0.1 -Output D:\somewhere
#
# Run it when a file in tools changed, with the release that will carry the
# package. A tool that did not change keeps its entry, and its package stays
# with the older release.
param(
    [Parameter(Mandatory)][ValidateSet('ab-av1', 'FFmpeg', 'MKVToolNix')][string]$Name,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][ValidatePattern('^v\d+\.\d+\.\d+$')][string]$Release,
    [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = 'Stop'
$project = Split-Path $PSScriptRoot
$folder = @{ 'ab-av1' = ''; 'FFmpeg' = 'ffmpeg'; 'MKVToolNix' = 'mkvtoolnix' }[$Name]
# vcruntime140.dll is what ab-av1 needs of the Visual C++ Redistributable.
$files = if ($folder) {
    Get-ChildItem "$project\tools\$folder" -Recurse -File | ForEach-Object { $_.FullName.Substring("$project\tools\".Length).Replace('\', '/') } | Sort-Object
} else { 'ab-av1.exe', 'vcruntime140.dll' }
$zip = Join-Path $Output "$Name-$Version.zip"
if (Test-Path $zip) { throw "$zip already exists." }

Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::Open($zip, 'Create')
$hashes = [ordered]@{}
try {
    foreach ($file in $files) {
        $source = "$project\tools\$($file.Replace('/', '\'))"
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $source, $file, 'Optimal') | Out-Null
        $hashes[$file] = (Get-FileHash $source -Algorithm SHA256).Hash.ToLower()
    }
    if ($Name -eq 'ab-av1') {
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, "$project\assets\licenses\ab-av1.txt", 'LICENSE.txt', 'Optimal') | Out-Null
    }
}
finally { $archive.Dispose() }

$list = "$project\assets\tools.json"
$tools = if (Test-Path $list) { @(Get-Content $list -Raw | ConvertFrom-Json) } else { @() }
$entry = [pscustomobject][ordered]@{
    name    = $Name
    version = $Version
    link    = "https://github.com/LatinoF/LTF-AV1-Encoder/releases/download/$Release/$Name-$Version.zip"
    files   = [pscustomobject]$hashes
}
$tools = @($tools | Where-Object name -ne $Name) + $entry | Sort-Object { @('ab-av1', 'FFmpeg', 'MKVToolNix').IndexOf($_.name) }
[IO.File]::WriteAllText($list, (ConvertTo-Json @($tools) -Depth 5) + "`n")
$zip