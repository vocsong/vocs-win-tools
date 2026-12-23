# Run the pure checks without opening windows, indexing files or requiring a Windows desktop.
$ErrorActionPreference = 'Stop'
$errors = $null
$script = [Management.Automation.Language.Parser]::ParseFile(
    (Join-Path $PSScriptRoot 'apps.ps1'), [ref]$null, [ref]$errors)
if ($errors) { throw ($errors -join ' ') }
$helpers = $script.FindAll({
    param($node)
    $node -is [Management.Automation.Language.FunctionDefinitionAst] -and
        $node.Name -in 'Select-FolderWindow', 'Assert-SearchResults'
}, $false)
foreach ($helper in $helpers) { . ([scriptblock]::Create($helper.Extent.Text)) }

$target = [pscustomobject]@{ Handle = [IntPtr]12; Folder = 'C:\scratch\folder' }
$other = [pscustomobject]@{ Handle = [IntPtr]13; Folder = 'C:\personal' }
$eligible = [IntPtr]12, [IntPtr]13
foreach ($tabs in @(@($other, $target), @($target, $other))) {
    if ((Select-FolderWindow $tabs $eligible $target.Folder) -ne $target.Handle) { throw 'Wrong window' }
}
if (Select-FolderWindow @($other) $eligible $target.Folder) { throw 'Folder changed' }
if (Select-FolderWindow @($target) @($other.Handle) $target.Folder) { throw 'Existing window' }
$other.Handle = $target.Handle
if (Select-FolderWindow @($target, $other) $eligible $target.Folder) { throw 'Shared tabs' }
$other.Handle = [IntPtr]13
$other.Folder = $target.Folder
if (Select-FolderWindow @($target, $other) $eligible $target.Folder) { throw 'Two matches' }

$good = Join-Path $PSScriptRoot 'my-REPORT.txt'
$bad = Join-Path $PSScriptRoot 'other.txt'
Assert-SearchResults @($good) 'report' 8
Assert-SearchResults @() 'report' 8
foreach ($invalid in @(@($bad), @($good, $good), @('report.txt'))) {
    $rejected = $false
    try { Assert-SearchResults $invalid 'report' 8 } catch { $rejected = $true }
    if (!$rejected) { throw 'Expected invalid result to be rejected' }
}
'Benchmark selection and result checks passed.'
