# Rebuild the password-encrypted workbook on Windows with desktop Excel; tests
# use the checked-in bytes. Excel writes Agile encryption (AES-256, SHA-512).
# The password is built from code points so the script reads the same in any
# console code page: "ARP 暗号 4".
$ErrorActionPreference = 'Stop'
$password = 'ARP ' + [char]0x6697 + [char]0x53F7 + ' 4'
$fixtures = Join-Path $PSScriptRoot '../document-roundtrip/fixtures'
$fixtures = (Resolve-Path $fixtures).Path

$excel = New-Object -ComObject Excel.Application
try {
    $excel.DisplayAlerts = $false
    $book = $excel.Workbooks.Open((Join-Path $fixtures 'order.xlsx'))
    $book.Password = $password
    $book.SaveAs((Join-Path $PSScriptRoot 'order.xlsx'), 51)
    $book.Close($false)
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($book)
} finally {
    $excel.Quit()
    [void][Runtime.InteropServices.Marshal]::ReleaseComObject($excel)
}
