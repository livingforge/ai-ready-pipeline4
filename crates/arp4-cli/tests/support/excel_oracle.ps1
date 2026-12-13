param(
    [Parameter(Mandatory)] [ValidateSet('make', 'batch')] [string]$Mode,
    [Parameter(Mandatory)] [string]$Path
)
# Excel as the oracle for row/column writeback: `make` builds the workbook at
# $Path, whose parts hold cell positions. `batch` runs the steps listed in the
# JSON file at $Path: an `operate` step applies an insert/delete of rows,
# columns or the cells of a range with Excel itself, and a `dump` step reports
# every reference-bearing feature as Excel sees it. Excel takes longer to
# start than a step takes, so the steps share one Excel.
$ErrorActionPreference = 'Stop'

function Invoke-Operate($xl, [string]$Path, [string]$Out, [string]$Kind, [int]$At, [int]$Count, [string]$Range) {
    $wb = $xl.Workbooks.Open($Path)
    $ws = $wb.Worksheets.Item('Data')
    if ($At -gt 0) {
        $rows = "$($At):$($At + $Count - 1)"
        $columns = $ws.Range($ws.Cells.Item(1, $At), $ws.Cells.Item(1, $At + $Count - 1)).EntireColumn
    }
    switch ($Kind) {
        'insert_rows' { $null = $ws.Range($rows).EntireRow.Insert() }
        'delete_rows' { $null = $ws.Range($rows).EntireRow.Delete() }
        'insert_columns' { $null = $columns.Insert() }
        'delete_columns' { $null = $columns.Delete() }
        'insert_cells_down' { $null = $ws.Range($Range).Insert(-4121) }
        'insert_cells_right' { $null = $ws.Range($Range).Insert(-4161) }
        'delete_cells_up' { $null = $ws.Range($Range).Delete(-4162) }
        'delete_cells_left' { $null = $ws.Range($Range).Delete(-4159) }
        default { throw "Unknown operation: $Kind" }
    }
    $wb.SaveAs($Out, 51)
    $wb.Close($false)
}

function Get-Address([int]$Row, [int]$Column) {
    $letters = ''
    while ($Column -gt 0) {
        $letters = [string][char](65 + ($Column - 1) % 26) + $letters
        $Column = [math]::Floor(($Column - 1) / 26)
    }
    "$letters$Row"
}

# The top-left cells of the merges in $Range, as [row, column, address]. Each
# call to Excel costs more than Excel's own work, so the parts of the range
# that hold no merge are passed over whole: rows first, then the cells of a
# row.
function Find-Merges($Range) {
    $merged = $Range.MergeCells
    if ($merged -is [bool] -and -not $merged) { return }
    $rows = $Range.Rows.Count
    $columns = $Range.Columns.Count
    if ($rows -eq 1 -and $columns -eq 1) {
        if ($Range.MergeArea.Cells.Item(1).Address() -eq $Range.Address()) {
            , @($Range.Row, $Range.Column, $Range.MergeArea.Address($false, $false))
        }
    } elseif ($rows -gt 1) {
        $half = [math]::Floor($rows / 2)
        Find-Merges $Range.Resize($half)
        Find-Merges $Range.Offset($half).Resize($rows - $half)
    } else {
        $half = [math]::Floor($columns / 2)
        Find-Merges $Range.Resize(1, $half)
        Find-Merges $Range.Offset(0, $half).Resize(1, $columns - $half)
    }
}

function Invoke-Dump($xl, [string]$Path, [string]$Out) {
    $wb = $xl.Workbooks.Open($Path, 0, $true)
    $xl.CalculateFull()
    $result = [ordered]@{ name = $wb.Name; names = [ordered]@{}; sheets = [ordered]@{} }
    foreach ($name in $wb.Names) { $result.names[$name.Name] = $name.RefersTo }
    foreach ($ws in $wb.Worksheets) {
        # The formulas of the used range in one call, a single cell's alone.
        $used = $ws.UsedRange
        $formulas = $used.Formula
        if ($formulas -isnot [Array]) {
            $formulas = New-Object 'object[,]' 1, 1
            $formulas[0, 0] = $used.Formula
        }
        $cells = [ordered]@{}
        $top = $used.Row; $left = $used.Column
        $first = $formulas.GetLowerBound(0); $firstColumn = $formulas.GetLowerBound(1)
        for ($i = 0; $i -lt $formulas.GetLength(0); $i++) {
            for ($j = 0; $j -lt $formulas.GetLength(1); $j++) {
                $formula = "$($formulas[($i + $first), ($j + $firstColumn)])"
                if ($formula -ne '') {
                    $row = $top + $i; $column = $left + $j
                    $cells[(Get-Address $row $column)] = @($formula, "$($ws.Cells.Item($row, $column).Text)")
                }
            }
        }
        # The cells that have a validation, as Excel lists them: asking each
        # cell of the range for its own takes seconds.
        $validated = @{}
        try {
            foreach ($cell in $ws.Range('A1:Q22').SpecialCells(-4174).Cells) { $validated[$cell.Address($false, $false)] = $true }
        } catch [Runtime.InteropServices.COMException] { }
        $validation = @()
        for ($row = 1; $row -le 22; $row++) {
            for ($column = 1; $column -le 17; $column++) {
                $address = Get-Address $row $column
                if (-not $validated.ContainsKey($address)) { continue }
                try { $v = $ws.Range($address).Validation; $validation += "$address $($v.Type) $($v.Formula1)" } catch { }
            }
        }
        $merges = @(Find-Merges $used | Sort-Object { $_[0] }, { $_[1] } | ForEach-Object { $_[2] })
        $result.sheets[$ws.Name] = [ordered]@{
            cells = $cells
            # Color scales, data bars, top/bottom, icon sets, unique values
            # and above average hold no formula; Excel takes seconds to say so.
            conditional = @(foreach ($f in $ws.Cells.FormatConditions) { "$($f.AppliesTo.Address($false, $false)) $($f.Type) $(if (@(3, 4, 5, 6, 8, 12) -contains $f.Type) { '' } else { try { $f.Formula1 } catch { '' } })" })
            validation = $validation
            links = @(foreach ($h in $ws.Hyperlinks) { "$($h.Range.Address($false, $false)) $($h.SubAddress)" })
            tables = @(foreach ($t in $ws.ListObjects) { "$($t.Name) $($t.Range.Address($false, $false)) $(@($t.ListColumns | ForEach-Object { $_.Name }).Count)" })
            pivots = @(foreach ($p in $ws.PivotTables()) { "$($p.Name) $($p.TableRange1.Address($false, $false)) $($p.SourceData)" })
            charts = @(foreach ($c in $ws.ChartObjects()) { foreach ($s in $c.Chart.SeriesCollection()) { $s.Formula } })
            widths = @(1..14 | ForEach-Object { $ws.Columns.Item($_).ColumnWidth })
            merges = $merges
            sparklines = @(foreach ($g in $ws.Cells.SparklineGroups) { "$($g.Location.Address($false, $false)) $($g.SourceData)" })
            print = "$($ws.PageSetup.PrintArea) $($ws.PageSetup.PrintTitleRows)"
            comments = @(foreach ($c in $ws.Comments) { "$($c.Parent.Address($false, $false)) $($c.Text())" })
            threads = @(foreach ($t in $ws.CommentsThreaded) { "$($t.Parent.Address($false, $false)) $($t.Text())" })
            controls = @(foreach ($s in $ws.Shapes) { if ($s.Type -eq 8) { "$($s.Name) $($s.TopLeftCell.Address($false, $false)) $($s.BottomRightCell.Address($false, $false)) $($s.ControlFormat.LinkedCell) $(try { $s.ControlFormat.ListFillRange } catch { '' })" } })
        }
    }
    $wb.Close($false)
    [IO.File]::WriteAllText($Out, ($result | ConvertTo-Json -Depth 6), (New-Object Text.UTF8Encoding $false))
}

$xl = New-Object -ComObject Excel.Application
$xl.DisplayAlerts = $false
try {
    switch ($Mode) {
        'make' {
            $wb = $xl.Workbooks.Add()
            while ($wb.Worksheets.Count -lt 3) { $null = $wb.Worksheets.Add([Type]::Missing, $wb.Worksheets.Item($wb.Worksheets.Count)) }
            $data = $wb.Worksheets.Item(1); $data.Name = 'Data'
            $summary = $wb.Worksheets.Item(2); $summary.Name = 'Summary'
            $pivotSheet = $wb.Worksheets.Item(3); $pivotSheet.Name = 'Pivot'
            $data.Range('A1:D1').Value2 = [object[]]@('Item', 'Qty', 'Price', 'Amount')
            for ($r = 2; $r -le 11; $r++) {
                $data.Cells.Item($r, 1).Value2 = [string]"Item$r"
                $data.Cells.Item($r, 2).Value2 = [double]$r
                $data.Cells.Item($r, 3).Value2 = [double](10 * $r)
            }
            $table = $data.ListObjects.Add(1, $data.Range('A1:D11'), [Type]::Missing, 1)
            $table.Name = 'Sales'
            $table.ListColumns.Item(4).DataBodyRange.Formula = '=[@Qty]*[@Price]'
            $data.Range('F2').Formula = '=B2*2+$C$2'
            $data.Range('F2:F11').FillDown()
            $data.Range('G1').Formula = '=SUM(B2:B11)+LOG10(C5)'
            $data.Range('G2').Formula = '=COUNTIF(A2:A11,"A5")'
            $rule = $data.Range('B2:B11').FormatConditions.Add(2, [Type]::Missing, '=$B2>5')
            $rule.Interior.Color = 255
            $null = $data.Range('C2:C11').FormatConditions.AddDatabar()
            $data.Range('J1').Value2 = 'a'; $data.Range('J2').Value2 = 'b'
            $data.Range('H2:H20').Validation.Add(3, 1, 1, '=$J$1:$J$2')
            $data.Range('I2:I20').Validation.Add(1, 1, 5, '=B2')
            $null = $data.Hyperlinks.Add($data.Range('K5'), '', 'Data!A5', '', 'go')
            $data.Range('L2:M3').Merge()
            $data.Columns.Item(3).ColumnWidth = 20
            $data.Range('F:G').ColumnWidth = 15
            $null = $data.Range('E2:E11').SparklineGroups.Add(1, 'Data!B2:C11')
            $null = $wb.Names.Add('Qty', '=Data!$B$2:$B$11')
            $data.PageSetup.PrintArea = '$A$1:$G$11'
            $data.PageSetup.PrintTitleRows = '$1:$1'
            $null = $data.Range('B5').AddComment('note on B5')
            $null = $data.Range('C7').AddCommentThreaded('thread on C7')
            $checkbox = $data.CheckBoxes().Add($data.Range('O3').Left, $data.Range('O3').Top, 60, 15)
            $checkbox.LinkedCell = '$P$3'
            $list = $summary.ListBoxes().Add($summary.Range('D2').Left, $summary.Range('D2').Top, 80, 60)
            $list.ListFillRange = 'Data!$A$2:$A$11'
            $list.LinkedCell = 'Data!$P$4'
            $summary.Range('A1').Formula = '=SUM(Data!B2:B11)'
            $summary.Range('A2').Formula = '=Data!B5'
            $summary.Range('A3').Formula = '=SUM(Qty)+SUM(Sales[Qty])'
            $summary.Range('B1').Formula = '=Data!C2*2'
            $summary.Range('B1:B10').FillDown()
            $chart = $summary.ChartObjects().Add(200, 50, 300, 200).Chart
            $chart.ChartType = 51
            $null = $chart.SeriesCollection().NewSeries()
            $chart.SeriesCollection(1).Values = '=Data!$B$2:$B$11'
            $cache = $wb.PivotCaches().Create(1, 'Data!R1C1:R11C3')
            $pivot = $cache.CreatePivotTable($pivotSheet.Range('A3'), 'PT')
            $pivot.PivotFields('Item').Orientation = 1
            $null = $pivot.AddDataField($pivot.PivotFields('Qty'))
            $wb.SaveAs($Path, 51)
            $wb.Close($false)
        }
        'batch' {
            $steps = Get-Content -LiteralPath $Path -Raw -Encoding UTF8 | ConvertFrom-Json
            foreach ($step in $steps) {
                switch ($step.mode) {
                    'operate' { Invoke-Operate $xl $step.path $step.out $step.kind $step.at $step.count $step.range }
                    'dump' { Invoke-Dump $xl $step.path $step.out }
                    default { throw "Unknown step: $($step.mode)" }
                }
            }
        }
    }
} finally {
    $xl.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($xl)
}
