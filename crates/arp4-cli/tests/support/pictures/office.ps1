# Has PowerPoint and Excel draw the pictures the picture-structure tests
# read as Office draws them: a flowchart of shapes joined by connectors,
# exported as a picture and as a metafile, and charts of columns, of lines,
# of bars lying along and of columns stacked. What each shows is in office.json; the texts and values drawn are
# in office-labels.json. Needs desktop PowerPoint and Excel.
#
#     powershell -ExecutionPolicy Bypass -File crates/arp4-cli/tests/support/pictures/office.ps1
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$data = Get-Content -LiteralPath (Join-Path $here 'office-labels.json') -Encoding UTF8 -Raw | ConvertFrom-Json

# A flowchart drawn by PowerPoint: shapes joined by connectors with arrowheads.
$ppt = New-Object -ComObject PowerPoint.Application
try {
    $deck = $ppt.Presentations.Add(0)
    $slide = $deck.Slides.Add(1, 12)
    $made = @()
    foreach ($s in $data.shapes) {
        $shape = $slide.Shapes.AddShape([int]$s.type, [single]$s.box[0], [single]$s.box[1], [single]$s.box[2], [single]$s.box[3])
        $shape.Fill.ForeColor.RGB = 0xF7EBDD
        $shape.Line.ForeColor.RGB = 0x000000
        $shape.Line.Weight = 1.5
        $shape.TextFrame.TextRange.Text = [string]$s.text
        $shape.TextFrame.TextRange.Font.Size = 16
        $shape.TextFrame.TextRange.Font.Color.RGB = 0x000000
        $made += $shape
    }
    foreach ($c in $data.connectors) {
        $line = $slide.Shapes.AddConnector(2, 0, 0, 10, 10)
        $line.ConnectorFormat.BeginConnect($made[[int]$c[0]], 1)
        $line.ConnectorFormat.EndConnect($made[[int]$c[1]], 1)
        $line.RerouteConnections()
        $line.Line.EndArrowheadStyle = 2
        $line.Line.ForeColor.RGB = 0x000000
        $line.Line.Weight = 1.5
    }
    $slide.Export([string](Join-Path $here 'office-flow.png'), 'PNG', 1600, 900)
    $slide.Export([string](Join-Path $here 'office-flow.emf'), 'EMF')
    $deck.Saved = -1
    $deck.Close()
} finally {
    $ppt.Quit()
}

# Charts drawn by Excel: columns side by side, lines, bars lying along, columns stacked.
$excel = New-Object -ComObject Excel.Application
$excel.Visible = $false
$excel.DisplayAlerts = $false
try {
    $book = $excel.Workbooks.Add()
    $sheet = $book.Worksheets.Item(1)
    for ($i = 0; $i -lt $data.categories.Count; $i++) {
        $sheet.Cells.Item($i + 2, 1).Value2 = [string]$data.categories[$i]
    }
    for ($n = 0; $n -lt $data.series.Count; $n++) {
        $sheet.Cells.Item(1, $n + 2).Value2 = [string]$data.series[$n].name
        for ($i = 0; $i -lt $data.series[$n].values.Count; $i++) {
            $sheet.Cells.Item($i + 2, $n + 2).Value2 = [double]$data.series[$n].values[$i]
        }
    }
    $kinds = @{ 'office-columns' = 51; 'office-lines' = 65; 'office-bars' = 57; 'office-stacked' = 52 }
    foreach ($name in $kinds.Keys) {
        $frame = $sheet.ChartObjects().Add(20, 120, 640, 400)
        $chart = $frame.Chart
        $chart.SetSourceData($sheet.Range('A1:C5'))
        $chart.ChartType = [int]$kinds[$name]
        $null = $chart.Export([string](Join-Path $here "$name.png"), 'PNG')
        $frame.Delete()
    }
    $book.Close($false)
} finally {
    $excel.Quit()
}
Get-ChildItem -LiteralPath $here -Include *.png, *.emf -Recurse | ForEach-Object { "$($_.Name) $($_.Length)" }
