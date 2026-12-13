# 図形・吹き出し・画像・複数の表を1シートに持つ機能設計書（方眼紙）を、デスクトップExcelで作る。
# 使い方: powershell -ExecutionPolicy Bypass -File evals/weak-model/make_design_fixture.ps1 <出力xlsx>
# Excelが書く形（共有文字列・図形のXML・接続線の接続先）のブックを得るため、openpyxlでなくExcelで作る。
param([Parameter(Mandatory = $true)][string]$Out)
$ErrorActionPreference = 'Stop'
$Out = [System.IO.Path]::GetFullPath($Out)
$work = Join-Path ([System.IO.Path]::GetTempPath()) ("arp4-design-fixture-" + [guid]::NewGuid())
New-Item -ItemType Directory $work | Out-Null

# 画面イメージ（PNG）
Add-Type -AssemblyName System.Drawing
$png = Join-Path $work 'screen.png'
$bmp = New-Object System.Drawing.Bitmap 640, 360
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.Clear([System.Drawing.Color]::FromArgb(240, 240, 240))
$font = New-Object System.Drawing.Font ([string]'MS Gothic'), 11
$pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::Gray), 1
$g.FillRectangle([System.Drawing.Brushes]::Navy, 0, 0, 640, 28)
$g.DrawString([string]'受注登録', $font, [System.Drawing.Brushes]::White, 8, 6)
$labels = @('得意先コード', '受注日', '納期', '商品コード', '数量')
for ($i = 0; $i -lt $labels.Count; $i++) {
    $y = 48 + $i * 40
    $g.DrawString([string]$labels[$i], $font, [System.Drawing.Brushes]::Black, 24, $y + 4)
    $g.FillRectangle([System.Drawing.Brushes]::White, 160, $y, 220, 26)
    $g.DrawRectangle($pen, 160, $y, 220, 26)
}
$g.FillRectangle([System.Drawing.Brushes]::LightGray, 440, 300, 80, 32)
$g.DrawRectangle($pen, 440, 300, 80, 32)
$g.DrawString([string]'登録', $font, [System.Drawing.Brushes]::Black, 464, 308)
$g.Dispose(); $bmp.Save($png, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()

$excel = New-Object -ComObject Excel.Application
$excel.Visible = $false
$excel.DisplayAlerts = $false
try {
    $book = $excel.Workbooks.Add()
    while ($book.Worksheets.Count -gt 1) { $book.Worksheets.Item(2).Delete() }
    $book.Styles.Item('Normal').Font.Name = [string]'ＭＳ ゴシック'
    $book.Styles.Item('Normal').Font.Size = 9
    $ws = $book.Worksheets.Item(1)
    $ws.Name = [string]'処理設計'
    $ws.Columns.ColumnWidth = 2.75
    $ws.Rows.RowHeight = 13.5
    $excel.ActiveWindow.DisplayGridlines = $false

    function Set-Box($range, [string]$text, [bool]$label = $false) {
        $r = $ws.Range([string]$range)
        $r.Merge()
        # 版数は文字（1.0 を数値の 1 にしない）、日付は日付の値で yyyy/mm/dd と表示する。
        if ($text -match '^\d+\.\d+$') { $r.NumberFormatLocal = [string]'@' }
        if ($text -match '^\d{4}/\d{2}/\d{2}$') { $r.NumberFormatLocal = [string]'yyyy/mm/dd' }
        if ($text -ne '') { $r.Cells.Item(1, 1).Value = [string]$text }
        $r.VerticalAlignment = -4108
        if ($label) { $r.Interior.Color = 0xD9D9D9; $r.HorizontalAlignment = -4108 }
        foreach ($edge in 7, 8, 9, 10) { $r.Borders.Item($edge).LineStyle = 1; $r.Borders.Item($edge).Weight = 2 }
    }
    function Set-Row([int]$row, $spans, $values, [bool]$label = $false) {
        for ($i = 0; $i -lt $spans.Count; $i++) {
            $range = ($spans[$i] -replace '#', [string]$row)
            Set-Box $range ([string]$values[$i]) $label
        }
    }
    function Set-Outline($range) {
        $r = $ws.Range([string]$range)
        foreach ($edge in 7, 8, 9, 10) { $r.Borders.Item($edge).Weight = -4138 }
    }

    # 文書情報の枠
    Set-Row 1 @('A#:E#', 'F#:P#', 'Q#:U#', 'V#:AB#', 'AC#:AF#', 'AG#:AN#') @('システム名', '販売管理システム', '機能ID', 'SAL-F-010', '作成者', '山田')
    Set-Row 2 @('A#:E#', 'F#:P#', 'Q#:U#', 'V#:AB#', 'AC#:AF#', 'AG#:AN#') @('機能名', '受注登録', '作成日', '2024/04/01', '更新日', '2026/10/01')
    foreach ($c in 'A1', 'Q1', 'AC1', 'A2', 'Q2', 'AC2') { $ws.Range($c).MergeArea.Interior.Color = 0xD9D9D9 }
    Set-Outline 'A1:AN2'

    # 処理概要（文章）
    $ws.Range('A4').Value2 = [string]'■処理概要'; $ws.Range('A4').Font.Bold = $true
    Set-Box 'B5:AN6' '画面から入力した受注を検査し、受注テーブルに登録する。在庫を引き当て、引当できない明細は保留とする。'
    $ws.Range('B5').WrapText = $true

    # 処理フロー（図形と接続線）
    $ws.Range('A8').Value2 = [string]'■処理フロー'; $ws.Range('A8').Font.Bold = $true
    function Add-Step([int]$type, [string]$cell1, [string]$cell2, [string]$text, [string]$name) {
        $a = $ws.Range($cell1); $b = $ws.Range($cell2)
        $s = $ws.Shapes.AddShape($type, $a.Left, $a.Top, $b.Left + $b.Width - $a.Left, $b.Top + $b.Height - $a.Top)
        $s.Name = $name
        $s.Fill.ForeColor.RGB = 0xFFFFFF
        $s.Line.ForeColor.RGB = 0x000000
        $s.Line.Weight = 0.75
        $tr = $s.TextFrame2.TextRange
        $tr.Text = $text
        $tr.Font.Size = 9
        $tr.Font.Fill.ForeColor.RGB = 0x000000
        $tr.Font.NameFarEast = [string]'ＭＳ ゴシック'
        $s.TextFrame2.VerticalAnchor = 3
        $tr.ParagraphFormat.Alignment = 2
        return $s
    }
    function Join-Steps($from, $to, [string]$name, [int]$fromSite = 3, [int]$toSite = 1) {
        $c = $ws.Shapes.AddConnector(2, 0, 0, 10, 10)
        $c.Name = $name
        $c.ConnectorFormat.BeginConnect($from, $fromSite)
        $c.ConnectorFormat.EndConnect($to, $toSite)
        $c.Line.ForeColor.RGB = 0x000000
        $c.Line.EndArrowheadStyle = 2
        return $c
    }
    $start = Add-Step 69 'E9' 'L10' '開始' 'フロー_開始'
    $check = Add-Step 61 'E12' 'L13' '入力チェック' 'フロー_入力チェック'
    $branch = Add-Step 63 'E15' 'L17' 'エラー有無' 'フロー_判定'
    $errorShow = Add-Step 61 'R15' 'Y16' 'エラーメッセージ表示' 'フロー_エラー表示'
    $insert = Add-Step 61 'E19' 'L20' '受注登録' 'フロー_受注登録'
    $stock = Add-Step 65 'E22' 'L23' '在庫引当' 'フロー_在庫引当'
    $finish = Add-Step 69 'E25' 'L26' '終了' 'フロー_終了'
    Join-Steps $start $check '線_開始_チェック' | Out-Null
    Join-Steps $check $branch '線_チェック_判定' | Out-Null
    Join-Steps $branch $insert '線_判定_登録' | Out-Null
    Join-Steps $branch $errorShow '線_判定_エラー' 4 2 | Out-Null
    Join-Steps $insert $stock '線_登録_引当' | Out-Null
    Join-Steps $stock $finish '線_引当_終了' | Out-Null
    $yes = $ws.Shapes.AddTextbox(1, $ws.Range('M15').Left, $ws.Range('M15').Top, 40, 16)
    $yes.Name = 'ラベル_あり'; $yes.TextFrame2.TextRange.Text = [string]'あり'; $yes.TextFrame2.TextRange.Font.Size = 8
    $yes.Line.Visible = 0; $yes.Fill.Visible = 0
    $no = $ws.Shapes.AddTextbox(1, $ws.Range('I18').Left, $ws.Range('I18').Top, 40, 16)
    $no.Name = 'ラベル_なし'; $no.TextFrame2.TextRange.Text = [string]'なし'; $no.TextFrame2.TextRange.Font.Size = 8
    $no.Line.Visible = 0; $no.Fill.Visible = 0
    $a = $ws.Range('R21'); $b = $ws.Range('AF23')
    $note = $ws.Shapes.AddShape(105, $a.Left, $a.Top, $b.Left + $b.Width - $a.Left, $b.Top + $b.Height - $a.Top)
    $note.Name = '吹き出し_在庫引当'
    $note.Fill.ForeColor.RGB = 0xCCFFFF
    $note.Line.ForeColor.RGB = 0x000000
    $note.TextFrame2.TextRange.Text = [string]'在庫不足の明細は保留ファイルへ出力（部分引当はしない）'
    $note.TextFrame2.TextRange.Font.Size = 8
    $note.TextFrame2.TextRange.Font.Fill.ForeColor.RGB = 0x000000
    $note.Adjustments.Item(1) = -0.62
    $note.Adjustments.Item(2) = 0.2

    # 入力チェック（表）
    $ws.Range('A28').Value2 = [string]'■入力チェック'; $ws.Range('A28').Font.Bold = $true
    $checkSpans = @('A#:B#', 'C#:J#', 'K#:AA#', 'AB#:AF#')
    Set-Row 29 $checkSpans @('No', '項目名', 'チェック内容', 'メッセージID') $true
    $checks = @(
        @(1, '得意先コード', '必須。得意先マスタに存在すること', 'E001'),
        @(2, '受注日', '必須。日付形式（YYYY/MM/DD）', 'E002'),
        @(3, '納期', '受注日以降の日付', 'E003'),
        @(4, '商品コード', '必須。商品マスタに存在すること', 'E004'),
        @(5, '数量', '1以上99,999以下の整数', 'E005'))
    for ($i = 0; $i -lt $checks.Count; $i++) {
        $row = 30 + $i
        Set-Row $row $checkSpans @('', $checks[$i][1], $checks[$i][2], $checks[$i][3])
        $ws.Range("A$row").Value2 = [double]$checks[$i][0]
        $ws.Range("A$row").HorizontalAlignment = -4108
    }
    Set-Outline 'A29:AF34'
    $a = $ws.Range('AH31'); $b = $ws.Range('AN33')
    $rev = $ws.Shapes.AddShape(105, $a.Left, $a.Top, $b.Left + $b.Width - $a.Left, $b.Top + $b.Height - $a.Top)
    $rev.Name = '吹き出し_改訂'
    $rev.Fill.ForeColor.RGB = 0xFFFFFF
    $rev.Line.ForeColor.RGB = 0x0000FF
    $rev.TextFrame2.TextRange.Text = [string]'v1.2 で納期チェックを追加'
    $rev.TextFrame2.TextRange.Font.Size = 8
    $rev.TextFrame2.TextRange.Font.Fill.ForeColor.RGB = 0x0000FF
    $rev.Adjustments.Item(1) = -0.7
    $rev.Adjustments.Item(2) = 0.1

    # メッセージ一覧（表、入力規則とメモ）
    $ws.Range('A36').Value2 = [string]'■メッセージ一覧'; $ws.Range('A36').Font.Bold = $true
    $messageSpans = @('A#:D#', 'E#:G#', 'H#:AF#')
    Set-Row 37 $messageSpans @('ID', '区分', 'メッセージ') $true
    $messages = @(
        @('E001', 'エラー', '得意先コードが正しくありません。'),
        @('E002', 'エラー', '受注日の形式が正しくありません。'),
        @('E003', 'エラー', '納期は受注日以降を指定してください。'),
        @('E004', 'エラー', '商品コードが正しくありません。'),
        @('E005', 'エラー', '数量は1～99,999で入力してください。'))
    for ($i = 0; $i -lt $messages.Count; $i++) { Set-Row (38 + $i) $messageSpans $messages[$i] }
    Set-Outline 'A37:AF42'
    $ws.Range('E38:G42').Validation.Add(3, 1, 1, [string]'エラー,警告,情報') | Out-Null
    $ws.Range('H40').AddComment([string]'文言は業務部確認済み（2026/09）') | Out-Null

    # 画面イメージ（画像、改ページの後）
    $ws.Range('A44').Value2 = [string]'■画面イメージ'; $ws.Range('A44').Font.Bold = $true
    $a = $ws.Range('B45')
    $pic = $ws.Shapes.AddPicture($png, 0, -1, $a.Left, $a.Top, 320, 180)
    $pic.Name = '画面イメージ'

    $ws.PageSetup.PrintArea = [string]'$A$1:$AN$60'
    $ws.PageSetup.PrintTitleRows = [string]'$1:$2'
    $ws.PageSetup.Zoom = $false
    $ws.PageSetup.FitToPagesWide = 1
    $ws.PageSetup.FitToPagesTall = $false
    $ws.HPageBreaks.Add($ws.Range('A44')) | Out-Null

    # 改訂履歴
    $hist = $book.Worksheets.Add([Type]::Missing, $ws)
    $hist.Name = [string]'改訂履歴'
    $hist.Columns.ColumnWidth = 2.75
    $ws = $hist
    $histSpans = @('A#:C#', 'D#:H#', 'I#:AF#', 'AG#:AJ#')
    Set-Row 1 $histSpans @('版数', '改訂日', '改訂内容', '改訂者') $true
    Set-Row 2 $histSpans @('1.0', '2024/04/01', '新規作成', '山田')
    Set-Row 3 $histSpans @('1.1', '2025/06/01', 'メッセージ一覧を追加', '山田')
    Set-Row 4 $histSpans @('1.2', '2026/10/01', '納期チェックを追加', '佐藤')
    Set-Outline 'A1:AJ4'
    $book.Worksheets.Item(1).Activate()

    if (Test-Path $Out) { Remove-Item $Out }
    $book.SaveAs($Out, 51)
    $book.Close($false)
} finally {
    $excel.Quit()
    [System.Runtime.InteropServices.Marshal]::ReleaseComObject($excel) | Out-Null
    Remove-Item -Recurse -Force $work
}
Write-Output "wrote $Out"
