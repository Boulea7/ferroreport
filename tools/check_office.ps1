# @author Cristian Encarnacion
# Windows smoke test. Open only our local benchmark outputs, read-only.
param([ValidateSet('rust', 'node')] [string]$Engine = 'rust')
$ErrorActionPreference = 'Stop'
$root = Join-Path $PSScriptRoot '../target/office' -Resolve
$cases = @{ document = 10; report = 40 }
$wdStatisticPages = 2
$wdDoNotSaveChanges = 0
$msoTrue = -1
$msoFalse = 0

function Assert-ReportText($name, $text) {
    $data = Get-Content -Raw -Encoding utf8 (Join-Path $root "$name.json") | ConvertFrom-Json
    $ids = [regex]::Matches($text, 'R[0-9]{4}').Value
    if (($ids -join ',') -ne ($data.code -join ',')) { throw "$name - missing or disordered rows" }
    foreach ($part in @($data[0].description, $data[-1].amount, 'República Dominicana')) {
        if (!$text.Contains($part)) { throw "$name - missing $part" }
    }
}

$word = New-Object -ComObject Word.Application
try {
    foreach ($name in $cases.Keys) {
        $file = Join-Path $root "$name-$Engine.docx"
        $doc = $word.Documents.Open($file, $false, $true, $false)
        try {
            $doc.Repaginate()
            $count = $doc.ComputeStatistics($wdStatisticPages)
            Write-Output "Word $($word.Version) $file - $count pages"
            if ($count -ne $cases[$name]) { throw "Unexpected page count" }
            Assert-ReportText $name $doc.Content.Text
        } finally { $doc.Close($wdDoNotSaveChanges) }
    }
} finally { if (!$word.Documents.Count) { $word.Quit($wdDoNotSaveChanges) } }

$alreadyRunning = Get-Process POWERPNT -ErrorAction SilentlyContinue
$ppt = New-Object -ComObject PowerPoint.Application
try {
    foreach ($name in $cases.Keys) {
        $file = Join-Path $root "$name-$Engine.pptx"
        $deck = $ppt.Presentations.Open($file, $msoTrue, $msoFalse, $msoFalse)
        try {
            $count = $deck.Slides.Count
            Write-Output "PowerPoint $($ppt.Version) $file - $count slides"
            if ($count -ne $cases[$name]) { throw "Unexpected slide count" }
            $text = foreach ($slide in $deck.Slides) {
                foreach ($shape in $slide.Shapes) {
                    if ($shape.HasTextFrame) { $shape.TextFrame.TextRange.Text }
                }
            }
            Assert-ReportText $name ($text -join ' ')
        } finally { $deck.Close() }
    }
} finally { if (!$alreadyRunning -and !$ppt.Presentations.Count) { $ppt.Quit() } }
