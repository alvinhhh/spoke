#!/usr/bin/env pwsh
# Stands in for mt.exe where the Windows SDK cannot run. The project calls it with mt.exe's own arguments:
#   -nologo -manifest <first> <second> ... -out:<file>
# The result keeps the last manifest, which is the app's, and adds what the others declare.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$out = ''
$inputs = [Collections.Generic.List[string]]::new()
for ($i = 0; $i -lt $args.Count; $i++) {
    $argument = [string] $args[$i]
    if ($argument -in '-nologo', '-manifest') { continue }
    # PowerShell hands over -out:<file> as two arguments.
    elseif ($argument -in '-out', '-out:') { $out = [string] $args[++$i] }
    elseif ($argument.StartsWith('-')) { throw "Unsupported option $argument" }
    else { $inputs.Add($argument) }
}
if (-not $out -or $inputs.Count -eq 0) { throw 'Expected -manifest <files> -out:<file>.' }

$merged = [Xml.XmlDocument]::new()
$merged.Load($inputs[$inputs.Count - 1])
foreach ($path in $inputs.GetRange(0, $inputs.Count - 1)) {
    $part = [Xml.XmlDocument]::new()
    $part.Load($path)
    if ($part.DocumentElement.LocalName -ne 'assembly') { throw "$path is not an assembly manifest." }
    foreach ($node in $part.DocumentElement.ChildNodes) {
        if ($node.NodeType -ne [Xml.XmlNodeType]::Element) { continue }
        if ($node.LocalName -eq 'assemblyIdentity') { throw "$path would replace the app's identity." }
        [void] $merged.DocumentElement.AppendChild($merged.ImportNode($node, $true))
    }
}
$merged.Save($out)
