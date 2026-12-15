# Run from an interactive PowerShell terminal on a Windows desktop.
# The child process owns a disposable window. No provider or calendar is used.
param(
    [string]$Nova = (Join-Path $PSScriptRoot '..\target\debug\nova.exe'),
    [switch]$Fixture,
    [string]$Title,
    [string]$Receipt
)
$ErrorActionPreference = 'Stop'

if ($Fixture) {
    Add-Type -AssemblyName System.Windows.Forms
    $form = New-Object System.Windows.Forms.Form
    $form.Text = $Title
    $form.Width = 340
    $form.Height = 190
    $form.TopMost = $true
    $form.StartPosition = 'Manual'
    $form.Left = 15
    $form.Top = 15
    $status = New-Object System.Windows.Forms.Label
    $status.Text = 'Demo Ready'
    $status.SetBounds(50,20,200,35)
    $button = New-Object System.Windows.Forms.Button
    $button.Text = 'Start Demo'
    $button.SetBounds(50,65,200,50)
    $button.Add_Click({
        [IO.File]::AppendAllText($Receipt, 'press')
        $status.Text = 'Demo Complete'
        $button.Enabled = $false
    })
    $form.Controls.AddRange(@($status,$button))
    $form.Add_Shown({ [IO.File]::WriteAllText($Receipt,'ready') })
    [System.Windows.Forms.Application]::Run($form)
    exit
}

$Title = 'NovaLive-' + [Guid]::NewGuid().ToString('N')
$Receipt = Join-Path ([IO.Path]::GetTempPath()) ($Title + '.txt')
$process = Start-Process -FilePath (Get-Process -Id $PID).Path -ArgumentList @(
    '-NoProfile','-STA','-File',('"{0}"' -f $PSCommandPath),
    '-Fixture','-Title',$Title,'-Receipt',('"{0}"' -f $Receipt)
) -WindowStyle Hidden -PassThru
try {
    for ($i=0; $i -lt 100 -and !(Test-Path -LiteralPath $Receipt); $i++) {
        if ($process.HasExited) { throw 'Test window exited before startup' }
        Start-Sleep -Milliseconds 100
    }
    if (!(Test-Path -LiteralPath $Receipt)) { throw 'Timed out waiting for the test window' }
    Start-Sleep -Milliseconds 700
    & $Nova live --window $Title --port 1 --max-steps 1 --expect 'Demo Complete' 'click Start Demo'
    if ($LASTEXITCODE -ne 0 -or [IO.File]::ReadAllText($Receipt) -ne 'ready') {
        throw 'Preview failed or performed input'
    }
    & $Nova live --window $Title --port 1 --max-steps 1 --expect 'Demo Complete' --execute 'click Start Demo'
    if ($LASTEXITCODE -ne 0 -or [IO.File]::ReadAllText($Receipt) -ne 'readypress') {
        throw 'Expected exactly one verified press'
    }
    Write-Output 'Verified preview, one UIA press and exact completion text.'
} finally {
    if (!$process.HasExited) { $process.Kill(); $process.WaitForExit() }
    Remove-Item -LiteralPath $Receipt -ErrorAction SilentlyContinue
}
