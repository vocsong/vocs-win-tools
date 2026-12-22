<#
How fast the programs start, what they need, and how fast spotlight answers, next to what comes with
Windows. Prints one BENCH line per comparison, which report.py reads.

    powershell -ExecutionPolicy Bypass -File bench\apps.ps1 -Bin <folder with the .exe files>

Windows open and close by themselves for about two minutes. Only those are closed that were opened
in here, and all settings go to a folder of their own.

Windows always gives its Task Manager administrator rights, and then a normal program cannot close
it. So how fast it starts is only measured from a terminal with those rights. Without them, what it
needs is measured if it is open already.
#>
param(
    [Parameter(Mandatory)][string]$Bin,
    [int]$Turns = 5,
    [ValidateSet('start', 'needs', 'search')][string[]]$Parts = ('start', 'needs', 'search')
)
$ErrorActionPreference = 'Stop'
Add-Type @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class Win {
  delegate bool Each(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each e, IntPtr l);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint p);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  struct Box { public int l, t, r, b; }
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out Box b);
  // Only real ones. Programs also have tiny windows that nobody sees, long before the one they are
  // about, and Windows calls those visible too.
  public static List<IntPtr> Visible(string cls, uint pid) {
    var found = new List<IntPtr>();
    EnumWindows((h, l) => {
      uint p; GetWindowThreadProcessId(h, out p);
      Box b; GetWindowRect(h, out b);
      if (IsWindowVisible(h) && b.r - b.l > 200 && b.b - b.t > 100 && (pid == 0 || p == pid)) {
        var s = new StringBuilder(200); GetClassNameW(h, s, 200);
        if (cls == "" || s.ToString() == cls) found.Add(h);
      }
      return true; }, IntPtr.Zero);
    return found; }
  public static void Close(IntPtr h) { PostMessageW(h, 0x10, IntPtr.Zero, IntPtr.Zero); }
}
'@
$own = Join-Path $env:TEMP "vocs-bench-$PID"
New-Item -ItemType Directory -Force $own, "$own\folder" | Out-Null
1..200 | ForEach-Object { Set-Content "$own\folder\file $_.txt" 'x' }
$env:VOCS_EXPLORER_CONFIG = "$own\explorer.json"
$env:VOCS_TASKMGR_CONFIG = "$own\taskmgr.json"

function Get-Middle($list, $digits = 0) {
    $s = @($list | Sort-Object)
    (@($s[[math]::Floor($s.Count / 2)], $s[0], $s[-1]) | ForEach-Object { [math]::Round($_, $digits).ToString([cultureinfo]::InvariantCulture) }) -join '/'
}
function Wait-Window([scriptblock]$look, $watch) {
    while ($watch.ElapsedMilliseconds -lt 15000) {
        $h = & $look
        if ($h) { return $h }
        [Threading.Thread]::Sleep(1)
    }
    throw 'No window came.'
}
$who = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
$admin = $who.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
$open = Get-Process Taskmgr -ErrorAction SilentlyContinue | Select-Object -First 1
if ($admin -and $open) { throw 'Close the Windows Task Manager first.' }
# Memory in MB, and processor time in percent of one core. Works for programs of an administrator too.
function Measure-Program($id) {
    $p = Get-Process -Id $id
    $n = (Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Filter "IDProcess=$id").Name
    $all = (Get-Counter "\Process($n)\% Processor Time" -SampleInterval 1 -MaxSamples 8).CounterSamples.CookedValue
    ($p.PrivateMemorySize64 / 1MB), (($all | Measure-Object -Average).Average)
}

try {
    # ---- Start ----
    if ($Parts -contains 'start') {
    $t = @{ a = @(); b = @(); c = @(); d = @() }
    foreach ($turn in 0..$Turns) {
        $sides = if ($turn % 2) { 'd', 'c', 'b', 'a' } else { 'a', 'b', 'c', 'd' }
        foreach ($side in $sides | Where-Object { $admin -or $_ -ne 'b' }) {
            $before = [Win]::Visible('CabinetWClass', 0)
            $w = [Diagnostics.Stopwatch]::StartNew()
            switch ($side) {
                a { $p = Start-Process "$Bin\vocs-taskmgr.exe" -PassThru; $h = Wait-Window { [Win]::Visible('', $p.Id) | Select-Object -First 1 } $w }
                b { $p = Start-Process "$env:SystemRoot\System32\Taskmgr.exe" -PassThru; $h = Wait-Window { [Win]::Visible('TaskManagerWindow', $p.Id) | Select-Object -First 1 } $w }
                c { $p = Start-Process "$Bin\vocs-explorer.exe" -ArgumentList "`"$own\folder`"" -PassThru; $h = Wait-Window { [Win]::Visible('', $p.Id) | Select-Object -First 1 } $w }
                d { $p = $null; Start-Process explorer.exe -ArgumentList "/n,`"$own\folder`""; $h = Wait-Window { [Win]::Visible('CabinetWClass', 0) | Where-Object { $before -notcontains $_ } | Select-Object -First 1 } $w }
            }
            $ms = $w.Elapsed.TotalMilliseconds
            if ($turn) { $t[$side] += $ms }
            Start-Sleep -Milliseconds 700
            [Win]::Close($h)
            if ($p) { if (-not $p.WaitForExit(4000)) { Stop-Process -Id $p.Id -Force -Confirm:$false } }
            Start-Sleep -Milliseconds 300
        }
    }
    if ($admin) { "BENCH|Open the task manager|start|$(Get-Middle $t.a)|1|Task Manager|$(Get-Middle $t.b)|1" }
    else { "ALONE|Open the task manager|start|$(Get-Middle $t.a)" }
    "BENCH|Open a folder in a new window|start|$(Get-Middle $t.c)|1|Explorer, already running|$(Get-Middle $t.d)|1"

    }

    # ---- What a task manager costs while it is watched ----
    if ($Parts -contains 'needs') {
    if ($admin) { $open = Start-Process "$env:SystemRoot\System32\Taskmgr.exe" -PassThru }
    $mine = Start-Process "$Bin\vocs-taskmgr.exe" -PassThru
    Start-Sleep 6
    $mb = @{ a = @(); b = @() }; $cpu = @{ a = @(); b = @() }
    foreach ($turn in 1..3) {
        $one, $two = Measure-Program $mine.Id; $mb.a += $one; $cpu.a += $two
        if ($open) { $one, $two = Measure-Program $open.Id; $mb.b += $one; $cpu.b += $two }
    }
    foreach ($p in @($mine) + $(if ($admin) { $open })) {
        [Win]::Visible('', $p.Id) | ForEach-Object { [Win]::Close($_) }
        if (-not $p.WaitForExit(4000)) { Stop-Process -Id $p.Id -Force -Confirm:$false }
    }
    if ($open) {
        "BENCH|Memory of the task manager|memory|$(Get-Middle $mb.a)|1|Task Manager|$(Get-Middle $mb.b)|1"
        "BENCH|Processor time of the task manager, of one core|percent|$(Get-Middle $cpu.a 1)|1|Task Manager|$(Get-Middle $cpu.b 1)|1"
    } else {
        "ALONE|Memory of the task manager|memory|$(Get-Middle $mb.a)"
        "ALONE|Processor time of the task manager, of one core|percent|$(Get-Middle $cpu.a 1)"
    }

    # ---- Memory of the file explorer. Explorer is also the desktop, so there is nothing to compare ----
    $p = Start-Process "$Bin\vocs-explorer.exe" -ArgumentList "`"$own\folder`"" -PassThru
    Start-Sleep 4; $p.Refresh(); $one = [math]::Round($p.PrivateMemorySize64 / 1MB)
    [Win]::Visible('', $p.Id) | ForEach-Object { [Win]::Close($_) }; [void]$p.WaitForExit(4000)
    "ALONE|Memory of the file explorer|memory|$one"

    $mine = Get-Process vocs-spotlight -ErrorAction SilentlyContinue
    $windows = Get-Process SearchHost, SearchIndexer -ErrorAction SilentlyContinue
    if ($mine -and $windows) {
        $all = foreach ($side in $mine, $windows) { [math]::Round(($side | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB) }
        "BENCH|Memory of the search box, waiting|memory|$($all[0])|1|Windows Search|$($all[1])|1"
    }
    }

    # ---- Search ----
    if ($Parts -contains 'search') {
    $words = 'readme', 'config', 'report', 'invoice', 'setup', 'photo'
    $index = New-Object -ComObject ADODB.Connection
    # It gives up after 30 seconds otherwise, which counting everything can take.
    $index.CommandTimeout = 300
    $index.Open("Provider=Search.CollatorDSO;Extended Properties='Application=Windows';")
    $ours = @(); $theirs = @()
    foreach ($turn in 0..$Turns) {
        foreach ($word in $words) {
            # By way of cmd, as PowerShell takes what a program says about itself for an error.
            $out = cmd /c "`"$Bin\vsp.exe`" --time --files --paths $word 2>&1" | Select-Object -Last 1
            if ($out -notmatch '^([\d.]+)(\S*)s in ') { throw "vsp said no time: $out" }
            $n = [double]::Parse($Matches[1], [cultureinfo]::InvariantCulture)
            # Seconds, milliseconds, or else millionths, whose sign does not survive every console.
            $n *= switch ($Matches[2]) { '' { 1000 } 'm' { 1 } default { 0.001 } }
            $w = [Diagnostics.Stopwatch]::StartNew()
            $r = $index.Execute("SELECT TOP 8 System.ItemPathDisplay FROM SystemIndex WHERE System.FileName LIKE '%$word%'")
            while (-not $r.EOF) { [void]$r.Fields.Item(0).Value; $r.MoveNext() }
            $ms = $w.Elapsed.TotalMilliseconds
            if ($turn) { $ours += $n; $theirs += $ms }
        }
    }
    # It cannot count, so this reads one short field of everything it knows.
    $r = $index.Execute("SELECT System.Size FROM SystemIndex WHERE SCOPE='file:'")
    $known = 0; while (-not $r.EOF) { $known += $r.GetRows(20000).GetLength(1) }
    "BENCH|Find files by part of their name, from an index|index|$(Get-Middle $ours 1)|1|Windows Search|$(Get-Middle $theirs 1)|1"
    "ALONE|Files known to Windows Search|files|$known"
    if ($out -match 'in ([\d,]+) files') { "ALONE|Files known to vocs-spotlight|files|$($Matches[1] -replace ',')" }
    }
} finally {
    Remove-Item -Recurse -Force $own -Confirm:$false -ErrorAction SilentlyContinue
}
