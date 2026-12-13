param(
    [Parameter(Mandatory = $true)][string]$Folder
)
# Writes the first sheet of every workbook in the folder as NAME.pdf beside
# it, as Excel prints it with its gridlines and its row and column headings,
# fitted to one page wide. The workbooks are not saved. A workbook Excel
# does not open is told and left without a PDF.
$ErrorActionPreference = 'Stop'
$excel = New-Object -ComObject Excel.Application
$excel.Visible = $false
$excel.DisplayAlerts = $false
try {
    foreach ($file in Get-ChildItem -LiteralPath $Folder -Filter *.xlsx) {
        $target = [string][System.IO.Path]::ChangeExtension($file.FullName, '.pdf')
        if (Test-Path -LiteralPath $target) { continue }
        $book = $null
        try {
            $book = $excel.Workbooks.Open([string]$file.FullName, 0, $true)
            $sheet = $book.Worksheets.Item(1)
            try { $excel.PrintCommunication = $false } catch {}
            $setup = $sheet.PageSetup
            $setup.PrintArea = ''
            $setup.PrintGridlines = $true
            $setup.PrintHeadings = $true
            $setup.Orientation = 2
            $setup.Zoom = $false
            $setup.FitToPagesWide = 1
            $setup.FitToPagesTall = $false
            try { $excel.PrintCommunication = $true } catch {}
            $sheet.ResetAllPageBreaks()
            $sheet.ExportAsFixedFormat(0, $target)
        } catch {
            try { $excel.PrintCommunication = $true } catch {}
            Write-Output ("skipped {0}: {1}" -f [string]$file.Name, $_.Exception.Message)
        } finally {
            if ($null -ne $book) { $book.Close($false) }
        }
    }
} finally {
    $excel.Quit()
    [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
}
