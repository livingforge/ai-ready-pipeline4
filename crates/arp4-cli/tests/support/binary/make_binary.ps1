# Rebuild the binary Office fixtures on Windows with desktop Excel, Word and
# PowerPoint; tests use the checked-in bytes. Each is the Open XML fixture of
# the same name saved in the binary format. macro-sheet.xls also holds an
# Excel 4.0 macro sheet, which only a macro-enabled format keeps.
$ErrorActionPreference = 'Stop'
$fixtures = Join-Path $PSScriptRoot '../document-roundtrip/fixtures'
$fixtures = (Resolve-Path $fixtures).Path
# Plain strings: Word does not take the wrapped ones cmdlets return as a file name.
function Fixture([string]$name) { [string](Join-Path $fixtures $name) }
function Binary([string]$name) { [string](Join-Path $PSScriptRoot $name) }

$word = New-Object -ComObject Word.Application
try {
    # wdAlertsNone: saving in the binary format otherwise asks about features it loses.
    $word.DisplayAlerts = 0
    $document = $word.Documents.Open((Fixture 'order.docx'), $false, $true)
    # wdFormatDocument
    $document.SaveAs2((Binary 'order.doc'), 0)
    $document.Close(0)
} finally {
    $word.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($word)
}

$powerpoint = New-Object -ComObject PowerPoint.Application
try {
    # ppAlertsNone
    $powerpoint.DisplayAlerts = 1
    # Read-only, titled, without a window.
    $presentation = $powerpoint.Presentations.Open((Fixture 'order.pptx'), -1, 0, 0)
    # ppSaveAsPresentation
    $presentation.SaveAs((Binary 'order.ppt'), 1)
    $presentation.Close()
} finally {
    $powerpoint.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($powerpoint)
}

$excel = New-Object -ComObject Excel.Application
try {
    $excel.DisplayAlerts = $false
    $book = $excel.Workbooks.Open((Fixture 'order.xlsx'), 0, $true)
    # xlExcel8
    $book.SaveAs((Binary 'order.xls'), 56)
    [void]$book.Excel4MacroSheets.Add()
    $book.SaveAs((Binary 'macro-sheet.xls'), 56)
    $book.Close($false)
} finally {
    $excel.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
}

# Office stamps the names of whoever saved the files; replace them before committing.
#   python scrub_names.py "<Office user name>" "<Windows account name>"
