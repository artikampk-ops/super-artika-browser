<#
.SYNOPSIS
  Logs the total memory (working set) of an app's whole process tree every 10 seconds.
  Use the same script for ARTIKA Browser 1.3.14 and Super ARTIKA M0 so the numbers compare.
.EXAMPLE
  .\measure-tree.ps1 -Name "ARTIKA Browser" -Minutes 15 -Out artika-1.3.14.csv
  .\measure-tree.ps1 -Name "super-artika-m0" -Minutes 15 -Out m0.csv
#>
param(
  [Parameter(Mandatory = $true)][string]$Name,
  [int]$Minutes = 15,
  [int]$Interval = 10,
  [string]$Out = "measure-$($Name -replace '\W','_').csv"
)

function Get-Tree([string]$RootName) {
  $all = Get-CimInstance Win32_Process
  $byParent = @{}
  foreach ($p in $all) { $byParent[[int]$p.ParentProcessId] += @($p) }
  $names = @($all | Where-Object { $_.Name -ieq "$RootName.exe" -or $_.Name -ieq $RootName })
  $ids = @{}
  foreach ($p in $names) { $ids[[int]$p.ProcessId] = $true }
  # Roots are matching processes whose parent does not match.
  $roots = @($names | Where-Object { -not $ids.ContainsKey([int]$_.ParentProcessId) })
  $tree = New-Object System.Collections.Generic.List[object]
  $queue = New-Object System.Collections.Generic.Queue[object]
  foreach ($r in $roots) { $queue.Enqueue($r) }
  while ($queue.Count -gt 0) {
    $p = $queue.Dequeue(); $tree.Add($p)
    foreach ($c in @($byParent[[int]$p.ProcessId])) { if ($c) { $queue.Enqueue($c) } }
  }
  return $tree
}

"time,processes,tree_working_set_mb,tree_private_mb,system_free_mb" | Out-File -Encoding utf8 $Out
$end = (Get-Date).AddMinutes($Minutes)
while ((Get-Date) -lt $end) {
  $tree = Get-Tree $Name
  $ws = ($tree | Measure-Object -Property WorkingSetSize -Sum).Sum / 1MB
  $priv = ($tree | Measure-Object -Property PrivatePageCount -Sum).Sum / 1MB
  $free = (Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1KB
  $line = "{0},{1},{2:F0},{3:F0},{4:F0}" -f (Get-Date -Format s), $tree.Count, $ws, $priv, $free
  $line | Out-File -Append -Encoding utf8 $Out
  Write-Host $line
  Start-Sleep -Seconds $Interval
}
Write-Host "Saved $Out"
