# Rehearse the update from Impulse 1.1.0, on a machine that is thrown away after.
# .github/workflows/rehearse-update.yml makes the files that this needs.
param(
    [Parameter(Mandatory)] [string] $Real,      # The installer of 1.1.0 as it was released.
    [Parameter(Mandatory)] [string] $Old,       # 1.1.0, but looking for updates on this machine.
    [Parameter(Mandatory)] [string] $First,     # The folder with 9.9.0: installer and latest.json.
    [Parameter(Mandatory)] [string] $Second,    # The same with 9.9.1.
    [Parameter(Mandatory)] [string] $Pictures   # Where screenshots go.
)
$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'This replaces the installed Impulse and its settings. Only run it in CI.' }

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing, System.Windows.Forms
$program = "$env:LOCALAPPDATA\Impulse"
$settings = "$env:APPDATA\com.ciddan.impulse"
$cache = "$env:LOCALAPPDATA\com.ciddan.impulse"
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$uninstall = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Impulse'
$shortcut = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Impulse.lnk"
$served = Join-Path $env:RUNNER_TEMP 'served'
$script:failed = 0
$script:picture = 0

function Check([string] $What, [bool] $Ok) {
    if ($Ok) { Write-Host "  ok      $What" } else { Write-Host "  FAILED  $What"; $script:failed++ }
}
function Wait-For([scriptblock] $Condition, [int] $Seconds = 60) {
    $end = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $end) {
        try { $found = & $Condition; if ($found) { return $found } } catch { }
        Start-Sleep -Milliseconds 300
    }
}
function Save-Picture([string] $Name) {
    $script:picture++
    try {
        $area = [Windows.Forms.Screen]::PrimaryScreen.Bounds
        $image = New-Object Drawing.Bitmap $area.Width, $area.Height
        [Drawing.Graphics]::FromImage($image).CopyFromScreen($area.Location, [Drawing.Point]::Empty, $area.Size)
        $image.Save((Join-Path $Pictures ('{0:00} {1}.png' -f $script:picture, $Name)))
    } catch { Write-Host "  no picture: $_" }
}
function Get-Running([string] $Option) {
    Get-CimInstance Win32_Process -Filter "Name='impulse.exe'" |
        Where-Object { $_.ExecutablePath -like "$program\*" -and $_.CommandLine -like "*$Option*" }
}
function Get-Version { (Get-ItemProperty $uninstall).DisplayVersion }

Add-Type @'
using System; using System.Collections.Generic; using System.Diagnostics; using System.Runtime.InteropServices; using System.Threading;
public class Front {
    public struct Point { public int X, Y; }
    public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point point);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindowW(string kind, string title);
    [DllImport("user32.dll")] static extern int GetWindowLongW(IntPtr window, int what);
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern void mouse_event(uint what, uint x, uint y, uint data, UIntPtr extra);

    // Not the process's MainWindowHandle: that can be a helper window of WinUI.
    public static IntPtr Find() { return FindWindowW("WinUIDesktopWin32WindowClass", "Impulse"); }
    // Whether it stays above windows that the user goes to.
    public static bool IsKept(IntPtr window) { return (GetWindowLongW(window, -20) & 8) != 0; }
    public static void Click(int x, int y) {
        SetCursorPos(x, y);
        mouse_event(2, 0, 0, 0, UIntPtr.Zero);
        Thread.Sleep(100);
        mouse_event(4, 0, 0, 0, UIntPtr.Zero);
    }
    // Whether nothing covers the middle of the window.
    public static bool Is(IntPtr window) {
        Rect r; uint own, seen;
        if (!GetWindowRect(window, out r)) return false;
        var middle = new Point { X = (r.Left + r.Right) / 2, Y = (r.Top + r.Bottom) / 2 };
        GetWindowThreadProcessId(window, out own);
        GetWindowThreadProcessId(WindowFromPoint(middle), out seen);
        return own == seen;
    }

    // Which program was active and when, to see why a window isn't in front.
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    static readonly List<string> seenActive = new List<string>();
    public static void Watch() {
        var thread = new Thread(() => {
            var last = "";
            while (true) {
                uint process; var name = "none";
                GetWindowThreadProcessId(GetForegroundWindow(), out process);
                try { if (process != 0) name = Process.GetProcessById((int) process).ProcessName + " " + process; } catch (Exception) { name = "ended " + process; }
                if (name != last) lock (seenActive) seenActive.Add(DateTime.UtcNow.ToString("HH:mm:ss.fff") + " " + name);
                last = name;
                Thread.Sleep(20);
            }
        });
        thread.IsBackground = true;
        thread.Start();
    }
    public static string[] Active() { lock (seenActive) return seenActive.ToArray(); }
}
'@
[Front]::Watch()
$automation = [System.Windows.Automation.AutomationElement]
function Find-Button([string] $Name) {
    $named = New-Object System.Windows.Automation.PropertyCondition $automation::NameProperty, $Name
    $title = New-Object System.Windows.Automation.PropertyCondition $automation::NameProperty, 'Impulse'
    foreach ($window in $automation::RootElement.FindAll('Children', $title)) {
        $button = $window.FindFirst('Descendants', $named)
        if ($button -and $button.Current.IsEnabled) { return $button }
    }
}
function Start-Update([string] $Button) {
    $found = Wait-For { Find-Button $Button } 90
    Check "the window offers the update" ($null -ne $found)
    Save-Picture 'offer'
    if (-not $found) { return }
    $found.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}

# Equalizer APO as far as Impulse looks at it, so that nothing asks to install it.
$apo = Join-Path $env:RUNNER_TEMP 'EqualizerAPO'
New-Item "$apo\config" -ItemType Directory -Force | Out-Null
Set-Content "$apo\config\config.txt" 'Include: Impulse\Impulse.txt'
New-Item 'HKLM:\SOFTWARE\EqualizerAPO' -Force | Out-Null
Set-ItemProperty 'HKLM:\SOFTWARE\EqualizerAPO' InstallPath $apo
Set-ItemProperty 'HKLM:\SOFTWARE\EqualizerAPO' ConfigPath "$apo\config"

$state = @'
{
  "master_enabled": false,
  "headroom_db": -4.5,
  "compensate_shelf": true,
  "assignments": {
    "{11111111-2222-3333-4444-555555555555}": {
      "source": "oratory1990",
      "form": "over-ear",
      "name": "HIFIMAN Edition XS",
      "has_ir": true,
      "bass_gain_db": 2.5,
      "bass_fc": 120.0
    }
  },
  "device_names": {
    "{11111111-2222-3333-4444-555555555555}": "Headphones"
  },
  "kept_other_eq": []
}
'@
function Install-Old([string] $Installer) {
    $setup = Start-Process $Installer '/S' -PassThru
    Check '1.1.0 installs' ($setup.WaitForExit(180000) -and $setup.ExitCode -eq 0)
    New-Item $settings -ItemType Directory -Force | Out-Null
    [IO.File]::WriteAllText("$settings\state.json", $state)
    Set-ItemProperty $run Impulse "`"$program\impulse.exe`" --minimized"
    Check 'it is 1.1.0' ((Get-Version) -eq '1.1.0')
}
function Test-Settings {
    $now = Get-Content "$settings\state.json" -Raw | ConvertFrom-Json
    $profile = $now.assignments.'{11111111-2222-3333-4444-555555555555}'
    Check 'settings are kept' ($now.headroom_db -eq -4.5 -and -not $now.master_enabled -and
        $profile.name -eq 'HIFIMAN Edition XS' -and $profile.bass_gain_db -eq 2.5)
    Check 'start with Windows is kept' (
        (Get-ItemProperty $run).Impulse -eq "`"$program\impulse.exe`" --minimized")
}
function Test-Native([string] $Version) {
    $window = Wait-For { Get-Running '--window' } 120
    Check "$Version opens its window" ($null -ne $window)
    Check "it is $Version" ((Get-Version) -eq $Version)
    $switch = Wait-For { Find-Button 'Equalization' } 30
    Check 'the window shows the settings' ($null -ne $switch)
    $front = Wait-For { [Front]::Is([Front]::Find()) } 10
    Check 'and is in front of the others' ([bool] $front)
    Write-Host "          active lately: $(([Front]::Active() | Select-Object -Last 8) -join ', ')"
    Save-Picture "native $Version"
    # An empty part of the desktop, at the lower right.
    $screen = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
    [Front]::Click(($screen.Right - 20), ($screen.Bottom - 20))
    $free = Wait-For { -not [Front]::IsKept([Front]::Find()) } 5
    Check 'but not for good' ([bool] $free)
    Test-Settings
    $missing = Get-Content "$program\files.txt" | Where-Object { -not (Test-Path "$program\$_") }
    Check 'every file is there' ($null -eq $missing)
    Check 'the Start menu has it' (Test-Path $shortcut)
    Check 'only one copy runs' (@(Get-Running '').Count -eq 2)
}
function Remove-Impulse {
    Get-Running '' | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Start-Sleep 1
    # Without _?= it goes on in a copy of itself, and there is nothing to wait for.
    Start-Process "$program\uninstall.exe" '/S' -Wait
    $gone = Wait-For { -not (Test-Path $program) } 60
    if (-not $gone) { Get-ChildItem $program -Recurse | Select-Object -First 20 | Out-Host }
    Check 'uninstalling removes the program' ([bool] $gone)
    Check 'and its entry in Windows' (-not (Test-Path $uninstall))
    Check 'and start with Windows' ($null -eq (Get-ItemProperty $run).Impulse)
    Check 'and the Start menu entry' (-not (Test-Path $shortcut))
    Check 'but not the settings' (Test-Path "$settings\state.json")
    Remove-Item $settings, $cache -Recurse -Force -ErrorAction SilentlyContinue
}
function Publish-Version([string] $Folder) {
    New-Item $served -ItemType Directory -Force | Out-Null
    Copy-Item "$Folder\*" $served -Force
}

Write-Host '1. The released 1.1.0, and the new installer the way 1.1.0 starts it'
Install-Old $Real
Start-Process "$program\impulse.exe" '--minimized'
Check '1.1.0 runs' ($null -ne (Wait-For { Test-Path "$cache\EBWebView" }))
Start-Sleep 5
$setup = Start-Process (Get-Item "$First\*-setup.exe").FullName '/P /UPDATE /R /ARGS --minimized' -PassThru
$ended = $setup.WaitForExit(180000)
if (-not $ended) { Save-Picture 'installer hangs' }
Check 'the installer finishes by itself' ($ended -and $setup.ExitCode -eq 0)
Test-Native '9.9.0'
# It can still be in use when the new version starts, and goes at the next start.
Get-Running '' | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Start-Sleep 2
Start-Process "$program\impulse.exe" '--minimized'
Check 'the old browser data goes' ([bool] (Wait-For { -not (Test-Path "$cache\EBWebView") } 20))
Start-Sleep 2
Check 'and it starts without a window when told to' ($null -eq (Get-Running '--window'))
Remove-Impulse

Write-Host '2. 1.1.0 updates itself'
Publish-Version $First
$server = Start-Process python "-m http.server 8123 --bind 127.0.0.1 --directory `"$served`"" -PassThru -WindowStyle Hidden
try {
    Install-Old $Old
    Start-Process "$program\impulse.exe"
    Start-Update 'Install & restart'
    Test-Native '9.9.0'

    Write-Host '3. The native version updates itself'
    # As if 9.9.0 had a file that 9.9.1 doesn't have any more.
    Set-Content "$program\gone.dll" 'x'
    Add-Content "$program\files.txt" 'gone.dll'
    Get-Running '' | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Publish-Version $Second
    Start-Sleep 1
    Start-Process "$program\impulse.exe"
    Start-Update 'Install and restart'
    Check '9.9.1 is installed' ([bool] (Wait-For { (Get-Version) -eq '9.9.1' } 120))
    Test-Native '9.9.1'
    Check 'the old file is gone' (-not (Test-Path "$program\gone.dll"))
    Check 'and the list of old files' (-not (Test-Path "$program\files.old.txt"))
    Remove-Impulse
} finally {
    Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue
}

if ($script:failed) { throw "$($script:failed) checks failed" }
Write-Host 'Everything passed.'
