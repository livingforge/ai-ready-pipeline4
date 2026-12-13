# Runs the tests that need Excel, Word, PowerPoint and the Japanese OCR of
# Windows. -Only runs those whose names (file::test) match one of the
# patterns, as "ocr", "render" or "excel::"; the others are listed as not run.
param([string[]]$Only = @())
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$cargo = Get-Command cargo -ErrorAction SilentlyContinue
if ($cargo) {
    $cargoExe = $cargo.Source
} else {
    $cargoExe = Join-Path $env:USERPROFILE '.cargo/bin/cargo.exe'
    if (-not (Test-Path -LiteralPath $cargoExe)) {
        throw 'cargo was not found in PATH or the user Cargo bin directory.'
    }
}

$cases = @(
    @('excel_corpus', 'native_windows_ocr_reads_imported_image'),
    @('text_formats', 'native_word_import_ocr_reads_embedded_image'),
    @('text_formats', 'native_pdf_import_ocr_reads_a_page_drawn_from_an_image'),
    @('text_formats', 'native_pdf_import_ocr_reads_transparent_and_oversized_images'),
    @('office_images', 'native_ocr_reads_metafile_and_svg_pictures'),
    @('office_images', 'native_ocr_reads_a_ruled_table_as_rows_and_columns'),
    @('picture_structure', 'native_ocr_reads_what_pictures_show'),
    @('picture_structure', 'native_ocr_reads_what_office_drew'),
    @('picture_structure', 'native_ocr_reads_most_letters_of_the_pictures'),
    @('picture_structure', 'native_ocr_reads_a_label_the_way_the_document_writes_it'),
    @('picture_structure', 'native_ocr_reads_a_picture_scanned_on_its_side'),
    @('picture_structure', 'native_ocr_reads_a_table_pasted_slanted_on_a_level_page'),
    @('picture_structure', 'native_ocr_parts_a_page_into_its_columns_and_its_table'),
    @('picture_structure', 'native_metafile_is_read_from_its_records_where_windows_draws_it'),
    @('document_structure', 'native_excel_render_registers_range_and_preserves_original'),
    @('excel_corpus', 'native_diagram_render_uses_visual_anchors'),
    @('excel', 'native_structural_edits_match_excel'),
    @('excel', 'native_cell_shifts_match_excel'),
    @('encrypted_originals', 'native_office_worker_saves_unprotected_copies'),
    @('binary_originals', 'native_office_converts_binary_originals_in_their_place'),
    @('agent_edits', 'native_render_draws_exported_candidates'),
    @('agent_edits', 'native_render_widens_to_what_a_change_shows'),
    @('agent_edits', 'native_export_writes_the_results_excel_calculates')
)
$skipped = @()
if ($Only.Count -gt 0) {
    $all = $cases
    $cases = @($all | Where-Object { $name = "$($_[0])::$($_[1])"; @($Only | Where-Object { $name -match $_ }).Count -gt 0 })
    $skipped = @($all | Where-Object { $cases -notcontains $_ } | ForEach-Object { "$($_[0])::$($_[1])" })
    if ($cases.Count -eq 0) {
        throw "No native test matches: $($Only -join ', ')"
    }
}
$failed = @()
Push-Location $root
try {
    foreach ($case in $cases) {
        $testFile = $case[0]
        $testName = $case[1]
        Write-Output "Running native test: $testFile::$testName"
        & $cargoExe test --locked -p arp4-cli --test integration "${testFile}::$testName" -- --ignored --exact --nocapture
        if ($LASTEXITCODE -ne 0) {
            $failed += "$testFile::$testName"
        }
    }
} finally {
    Pop-Location
}
if ($failed.Count -gt 0) {
    if ($skipped.Count -gt 0) {
        Write-Output "Not run ($($skipped.Count)): $($skipped -join ', ')"
    }
    throw "Native Office tests failed: $($failed -join ', ')"
}
Write-Output "Native Office tests: $($cases.Count) passed."
if ($skipped.Count -gt 0) {
    Write-Output "Not run ($($skipped.Count)): $($skipped -join ', ')"
}
