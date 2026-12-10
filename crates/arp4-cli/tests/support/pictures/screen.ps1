# Has Windows draw a screen of its own controls for the picture-structure
# tests: text fields named by labels before them, a list to choose from,
# boxes and round buttons to tick, and buttons. The texts drawn are in
# screen-labels.json; the screen is saved as windows-screen.png.
#
#     powershell -ExecutionPolicy Bypass -File crates/arp4-cli/tests/support/pictures/screen.ps1
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$data = Get-Content -LiteralPath (Join-Path $here 'screen-labels.json') -Encoding UTF8 -Raw | ConvertFrom-Json

$form = New-Object System.Windows.Forms.Form
$form.Text = [string]$data.title
$form.ClientSize = New-Object System.Drawing.Size(640, 420)
$form.Font = New-Object System.Drawing.Font('Meiryo UI', 14)
$form.FormBorderStyle = 'FixedDialog'
$form.StartPosition = 'Manual'
$form.Location = New-Object System.Drawing.Point(-2000, -2000)
$form.ShowInTaskbar = $false

function Place($control, $x, $y, $w, $h) {
    $control.Location = New-Object System.Drawing.Point($x, $y)
    $control.Size = New-Object System.Drawing.Size($w, $h)
    $form.Controls.Add($control)
}

$y = 24
foreach ($field in $data.fields) {
    $label = New-Object System.Windows.Forms.Label
    $label.Text = [string]$field.label
    Place $label 24 ($y + 4) 170 32
    $box = New-Object System.Windows.Forms.TextBox
    $box.Text = [string]$field.value
    Place $box 210 $y 380 34
    $y += 52
}
$label = New-Object System.Windows.Forms.Label
$label.Text = [string]$data.choice.label
Place $label 24 ($y + 4) 170 32
$list = New-Object System.Windows.Forms.ComboBox
$list.DropDownStyle = 'DropDownList'
$null = $list.Items.Add([string]$data.choice.value)
$list.SelectedIndex = 0
Place $list 210 $y 380 34
$y += 60
$x = 210
foreach ($check in $data.checks) {
    $box = New-Object System.Windows.Forms.CheckBox
    $box.Text = [string]$check.text
    $box.Checked = [bool]$check.checked
    Place $box $x $y 200 34
    $x += 210
}
$y += 48
$x = 210
foreach ($radio in $data.radios) {
    $button = New-Object System.Windows.Forms.RadioButton
    $button.Text = [string]$radio.text
    $button.Checked = [bool]$radio.checked
    Place $button $x $y 120 34
    $x += 130
}
$y += 64
$x = 300
foreach ($text in $data.buttons) {
    $button = New-Object System.Windows.Forms.Button
    $button.Text = [string]$text
    Place $button $x $y 140 44
    $x += 160
}

$form.Show()
# Nothing chosen: the first field would show its text selected.
$form.ActiveControl = $null
foreach ($control in $form.Controls) {
    if ($control -is [System.Windows.Forms.TextBox]) { $control.SelectionLength = 0 }
}
$form.Refresh()
[System.Windows.Forms.Application]::DoEvents()
$picture = New-Object System.Drawing.Bitmap($form.ClientSize.Width, $form.ClientSize.Height)
$form.DrawToBitmap($picture, (New-Object System.Drawing.Rectangle(0, 0, $form.Width, $form.Height)))
# The client area alone: without the title bar and the border.
$corner = $form.PointToScreen((New-Object System.Drawing.Point(0, 0)))
$whole = New-Object System.Drawing.Bitmap($form.Width, $form.Height)
$form.DrawToBitmap($whole, (New-Object System.Drawing.Rectangle(0, 0, $form.Width, $form.Height)))
$inside = New-Object System.Drawing.Rectangle(($corner.X - $form.Left), ($corner.Y - $form.Top), $form.ClientSize.Width, $form.ClientSize.Height)
$client = $whole.Clone($inside, $whole.PixelFormat)
$client.Save([string](Join-Path $here 'windows-screen.png'), [System.Drawing.Imaging.ImageFormat]::Png)
$form.Close()
"windows-screen.png $($client.Width)x$($client.Height)"
