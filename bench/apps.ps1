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
    [ValidateRange(1, 1000)][int]$Turns = 5,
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
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr h, Each e, IntPtr l);
  public static bool MultipleTabs(IntPtr window) {
    int tabs = 0;
    EnumChildWindows(window, (h, l) => {
      var s = new StringBuilder(100); GetClassNameW(h, s, 100);
      if (s.ToString() == "ShellTabWindowClass") tabs++;
      return tabs < 2;
    }, IntPtr.Zero);
    return tabs > 1;
  }
  public static void Close(IntPtr h) { PostMessageW(h, 0x10, IntPtr.Zero, IntPtr.Zero); }
}
'@
$own = Join-Path $env:TEMP ("vocs-bench-" + [guid]::NewGuid().ToString('N'))
$folder = Join-Path $own 'folder'
$previous = $env:VOCS_EXPLORER_CONFIG, $env:VOCS_TASKMGR_CONFIG, $env:VOCS_SPOTLIGHT_CONFIG

# Shell.Windows can expose one entry per tab, with a shared top-level handle.
function Select-FolderWindow($Tabs, $Eligible, [string]$Path) {
    $matching = @($Tabs | Where-Object {
        $Eligible -contains $_.Handle -and [string]::Equals($_.Folder, $Path, [StringComparison]::OrdinalIgnoreCase)
    })
    if ($matching.Count -ne 1) { return }
    $handle = $matching[0].Handle
    if (@($Tabs | Where-Object { $_.Handle -eq $handle }).Count -eq 1) { return $handle }
}

function Get-FolderWindow($Shell, $Before, $Path) {
    $eligible = @([Win]::Visible('CabinetWClass', 0) | Where-Object { $Before -notcontains $_ })
    if (!$eligible.Count) { return }
    try {
        $tabs = @(foreach ($window in $Shell.Windows()) {
            $handle = [IntPtr]$window.HWND
            if ($eligible -contains $handle) {
                [pscustomobject]@{ Handle = $handle; Folder = $window.Document.Folder.Self.Path }
            }
        })
        $chosen = Select-FolderWindow $tabs $eligible $Path
        if ($chosen -and ![Win]::MultipleTabs($chosen)) { return $chosen }
    } catch {
        # A window disappeared or is still navigating. Never guess which one to close.
        return
    }
}

function Assert-SearchResults($Paths, [string]$Word, [int]$Limit) {
    if ($Paths.Count -gt $Limit) { throw "More than $Limit results for $Word" }
    $compare = [cultureinfo]::InvariantCulture.CompareInfo
    $options = [Globalization.CompareOptions]'IgnoreCase,IgnoreNonSpace'
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($path in $Paths) {
        $leaf = [IO.Path]::GetFileName($path) -replace '[\u00f8\u00d8]', 'o'
        if (![IO.Path]::IsPathRooted($path) -or $compare.IndexOf($leaf, $Word, $options) -lt 0 -or !$seen.Add($path)) {
            throw "Invalid or duplicate indexed path for $Word"
        }
    }
}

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
    New-Item -ItemType Directory -Path $folder -Force | Out-Null
    1..200 | ForEach-Object { Set-Content -LiteralPath "$folder\file $_.txt" 'x' }
    $env:VOCS_EXPLORER_CONFIG = "$own\explorer.json"
    $env:VOCS_TASKMGR_CONFIG = "$own\taskmgr.json"
    # Spotlight stores its index beside an explicit config path.
    $env:VOCS_SPOTLIGHT_CONFIG = "$own\spotlight.json"

    # ---- Start ----
    if ($Parts -contains 'start') {
    $shell = New-Object -ComObject Shell.Application
    $t = @{ a = @(); b = @(); c = @(); d = @() }
    foreach ($turn in 0..$Turns) {
        $pair = @{}
        $sides = if ($turn % 2) { 'd', 'c', 'b', 'a' } else { 'a', 'b', 'c', 'd' }
        foreach ($side in $sides | Where-Object { $admin -or $_ -ne 'b' }) {
            $before = [Win]::Visible('CabinetWClass', 0)
            $w = [Diagnostics.Stopwatch]::StartNew()
            switch ($side) {
                a { $p = Start-Process "$Bin\vocs-taskmgr.exe" -PassThru; $h = Wait-Window { [Win]::Visible('', $p.Id) | Select-Object -First 1 } $w }
                b { $p = Start-Process "$env:SystemRoot\System32\Taskmgr.exe" -PassThru; $h = Wait-Window { [Win]::Visible('TaskManagerWindow', $p.Id) | Select-Object -First 1 } $w }
                c { $p = Start-Process "$Bin\vocs-explorer.exe" -ArgumentList "`"$own\folder`"" -PassThru; $h = Wait-Window { [Win]::Visible('', $p.Id) | Select-Object -First 1 } $w }
                d {
                    $p = $null
                    Start-Process explorer.exe -ArgumentList ('/n,"{0}"' -f $folder)
                    $h = $null
                    while (!$h -and $w.ElapsedMilliseconds -lt 15000) {
                        $h = Get-FolderWindow $shell $before $folder
                        if (!$h) { [Threading.Thread]::Sleep(10) }
                    }
                }
            }
            $ms = $w.Elapsed.TotalMilliseconds
            Start-Sleep -Milliseconds 700
            if ($side -eq 'd' -and (!$h -or (Get-FolderWindow $shell $before $folder) -ne $h)) {
                Write-Warning 'Skipped the Explorer trial. No unambiguous new window still showed the benchmark folder.'
                continue
            }
            if ($side -ne 'd' -and (!$p -or !$p.Id -or $p.HasExited -or [Win]::Visible('', $p.Id) -notcontains $h)) {
                throw 'The benchmark process or its window disappeared before cleanup.'
            }
            [Win]::Close($h)
            if ($turn) {
                if ($side -in 'c', 'd') { $pair[$side] = $ms } else { $t[$side] += $ms }
            }
            if ($p) { if (-not $p.WaitForExit(4000)) { Stop-Process -Id $p.Id -Force -Confirm:$false } }
            Start-Sleep -Milliseconds 300
        }
        if ($pair.Count -eq 2) { $t.c += $pair.c; $t.d += $pair.d }
    }
    if ($admin) { "BENCH|Open the task manager|ms|$(Get-Middle $t.a)|1|Task Manager|$(Get-Middle $t.b)|1" }
    else { "ALONE|Open the task manager|ms|$(Get-Middle $t.a)" }
    if ($t.c.Count) {
        "BENCH|Open a folder in a new window|ms|$(Get-Middle $t.c)|1|Explorer, already running|$(Get-Middle $t.d)|1"
    }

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
    # A zero PID means every process to Win.Visible. Only close processes started above.
    $started = @($mine)
    if ($admin) { $started += $open }
    foreach ($p in $started) {
        if (!$p -or !$p.Id -or $p.HasExited) { continue }
        [Win]::Visible('', $p.Id) | ForEach-Object { [Win]::Close($_) }
        if (-not $p.WaitForExit(4000)) { Stop-Process -Id $p.Id -Force -Confirm:$false }
    }
    if ($open) {
        "BENCH|Memory of the task manager|MB|$(Get-Middle $mb.a)|1|Task Manager|$(Get-Middle $mb.b)|1"
        "BENCH|Processor time of the task manager, of one core|% of one core|$(Get-Middle $cpu.a 1)|1|Task Manager|$(Get-Middle $cpu.b 1)|1"
    } else {
        "ALONE|Memory of the task manager|MB|$(Get-Middle $mb.a)"
        "ALONE|Processor time of the task manager, of one core|% of one core|$(Get-Middle $cpu.a 1)"
    }

    # ---- Memory of the file explorer. Explorer is also the desktop, so there is nothing to compare ----
    $p = Start-Process "$Bin\vocs-explorer.exe" -ArgumentList "`"$own\folder`"" -PassThru
    Start-Sleep 4
    if (!$p -or !$p.Id -or $p.HasExited) { throw 'The benchmark Explorer process is unavailable.' }
    $p.Refresh(); $one = [math]::Round($p.PrivateMemorySize64 / 1MB)
    [Win]::Visible('', $p.Id) | ForEach-Object { [Win]::Close($_) }; [void]$p.WaitForExit(4000)
    "ALONE|Memory of the file explorer|MB|$one"

    $mine = Get-Process vocs-spotlight -ErrorAction SilentlyContinue
    $windows = Get-Process SearchHost, SearchIndexer -ErrorAction SilentlyContinue
    if ($mine -and $windows) {
        $all = foreach ($side in $mine, $windows) { [math]::Round(($side | Measure-Object PrivateMemorySize64 -Sum).Sum / 1MB) }
        "BENCH|Memory of the search box, waiting|MB|$($all[0])|1|Windows Search|$($all[1])|1"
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
    $ourCount = 0; $theirCount = 0
    $info = [Diagnostics.ProcessStartInfo]::new((Join-Path $Bin 'vsp.exe'))
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.StandardOutputEncoding = [Text.Encoding]::UTF8
    $info.StandardErrorEncoding = [Text.Encoding]::UTF8
    foreach ($turn in 0..$Turns) {
        foreach ($word in $words) {
            # Keep the reported internal time separate from the UTF-8 path stream.
            $info.Arguments = "--time --files --paths $word"
            $vsp = [Diagnostics.Process]::Start($info)
            try {
                $errors = $vsp.StandardError.ReadToEndAsync()
                $paths = @(while ($null -ne ($line = $vsp.StandardOutput.ReadLine())) { $line })
                $vsp.WaitForExit()
                $out = $errors.Result.Trim()
                if ($vsp.ExitCode -ne 0 -or $out -notmatch '^([\d.]+)(m|\u00b5|n)?s in ([\d,]+) files$') {
                    throw "vsp did not report a valid search time: $out"
                }
                $n = [double]::Parse($Matches[1], [cultureinfo]::InvariantCulture)
                $ourIndex = $Matches[3] -replace ','
                $n *= switch ([string]$Matches[2]) { '' { 1000 } 'm' { 1 } 'n' { 0.000001 } default { 0.001 } }
            } finally { $vsp.Dispose() }
            Assert-SearchResults $paths $word 50

            $w = [Diagnostics.Stopwatch]::StartNew()
            $r = $index.Execute("SELECT TOP 8 System.ItemPathDisplay FROM SystemIndex WHERE SCOPE='file:' AND System.FileName LIKE '%$word%'")
            $results = @(while (-not $r.EOF) { [string]$r.Fields.Item(0).Value; $r.MoveNext() })
            $ms = $w.Elapsed.TotalMilliseconds
            $r.Close()
            Assert-SearchResults $results $word 8
            if ($turn) {
                $ours += $n; $theirs += $ms
                $ourCount += $paths.Count; $theirCount += $results.Count
            }
        }
    }
    # It cannot count, so this reads one short field of everything it knows.
    $r = $index.Execute("SELECT System.Size FROM SystemIndex WHERE SCOPE='file:'")
    $known = 0; while (-not $r.EOF) { $known += $r.GetRows(20000).GetLength(1) }
    $r.Close()
    $index.Close()
    "BENCH|Find files by part of their name, from an index|ms|$(Get-Middle $ours 1)|$ourCount|Windows Search|$(Get-Middle $theirs 1)|$theirCount"
    "ALONE|Files known to Windows Search|files|$known"
    "ALONE|Files known to vocs-spotlight|files|$ourIndex"
    }
} finally {
    $env:VOCS_EXPLORER_CONFIG, $env:VOCS_TASKMGR_CONFIG, $env:VOCS_SPOTLIGHT_CONFIG = $previous
    Remove-Item -Recurse -Force -LiteralPath $own -Confirm:$false -ErrorAction SilentlyContinue
}
