# Rebuild the raster fixtures on Windows; tests use the checked-in PNG bytes.
Add-Type -AssemblyName System.Drawing
$assetDir = Join-Path $PSScriptRoot 'assets'
New-Item -ItemType Directory -Force -Path $assetDir | Out-Null
foreach ($kind in @('alarm', 'label')) {
    $bitmap = New-Object System.Drawing.Bitmap 900, 360
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.Clear([System.Drawing.Color]::FromArgb(18, 32, 48))
    $font = New-Object System.Drawing.Font 'Meiryo', 24
    $small = New-Object System.Drawing.Font 'Meiryo', 18
    if ($kind -eq 'alarm') {
        $lines = @('監視端末 / ALARM A-17', '冷却水温度  87.5 ℃   上限 80.0 ℃', '画像内のみ: 弁 V-204 を閉止', '確認コード: IMG-ONLY-742')
    } else {
        $lines = @('設備ラベル / PUMP-03', '定格電圧: 200 V   製造番号: JP-9081', '画像内のみ: 再起動前に圧力を確認', '照合コード: LABEL-ONLY-319')
    }
    $graphics.FillRectangle([System.Drawing.Brushes]::DarkOrange, 20, 20, 860, 70)
    for ($i = 0; $i -lt $lines.Count; $i++) {
        $graphics.DrawString($lines[$i], $(if ($i -eq 0) { $font } else { $small }), [System.Drawing.Brushes]::White, 32, (28 + 80 * $i))
    }
    $bitmap.Save((Join-Path $assetDir "$kind.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    $graphics.Dispose()
    $bitmap.Dispose()
    $font.Dispose()
    $small.Dispose()
}
