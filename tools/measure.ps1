#requires -Version 7
<#
.SYNOPSIS
  Measures what a running TinkerCanvas costs. Read-only.
.EXAMPLE
  tools\measure.ps1 -Id 1234 -Seconds 60 -Label "bar, idle desktop"
.NOTES
  CPU is a share of one core at its base speed, from processor cycles: the
  app works in bursts too short for Windows' usual CPU times, which then read
  far too low. The blur is drawn by Windows (dwm.exe), so its
  share is given too, but everything else on the screen counts towards it:
  compare it only between runs with the same windows open.
#>
param(
    [int]$Id = (Get-Process tinkercanvas | Select-Object -First 1).Id,
    [int]$Seconds = 60,
    [string]$Label = ''
)
$ErrorActionPreference = 'Stop'
$p = Get-Process -Id $Id
$cores = [Environment]::ProcessorCount
$hz = 1e6 * (Get-CimInstance Win32_Processor | Select-Object -First 1).MaxClockSpeed
Add-Type -Namespace Measure -Name Native -MemberDefinition '[DllImport("kernel32.dll")] public static extern bool QueryProcessCycleTime(IntPtr process, out ulong cycles);'
function Get-Cycle {
    [uint64]$n = 0
    if (-not [Measure.Native]::QueryProcessCycleTime($p.Handle, [ref]$n)) { throw 'cycle count not available' }
    $n
}

$dwm = { try { (Get-Counter '\Process(dwm*)\% Processor Time' -ErrorAction Stop).CounterSamples | Measure-Object CookedValue -Sum | ForEach-Object Sum } catch { $null } }
$dwmSamples = @()
$watch = [Diagnostics.Stopwatch]::StartNew()
$before = Get-Cycle
$peak = 0
while ($watch.Elapsed.TotalSeconds -lt $Seconds) {
    $dwmSamples += & $dwm   # takes about a second
    Start-Sleep -Seconds 4
    $p.Refresh()
    $peak = [Math]::Max($peak, $p.PrivateMemorySize64)
}
$p.Refresh()
$elapsed = $watch.Elapsed.TotalMilliseconds
$cpu = 100 * ((Get-Cycle) - $before) / ($elapsed / 1000) / $hz
$gpu = (Get-Counter '\GPU Engine(*)\Utilization Percentage' -ErrorAction SilentlyContinue).CounterSamples |
    Where-Object InstanceName -like "pid_$($Id)_*" | Measure-Object CookedValue -Sum

[pscustomobject]@{
    Label         = $Label
    Seconds       = [Math]::Round($elapsed / 1000)
    CpuOneCorePct = [Math]::Round($cpu, 2)
    CpuTotalPct   = [Math]::Round($cpu / $cores, 3)
    PrivateMB     = [Math]::Round($p.PrivateMemorySize64 / 1MB, 1)
    PrivatePeakMB = [Math]::Round($peak / 1MB, 1)
    WorkingSetMB  = [Math]::Round($p.WorkingSet64 / 1MB, 1)
    Threads       = $p.Threads.Count
    Handles       = $p.HandleCount
    GpuPct        = if ($gpu.Count) { [Math]::Round($gpu.Sum, 2) } else { 'none' }
    DwmCpuPct     = if ($dwmSamples) { [Math]::Round(($dwmSamples | Measure-Object -Average).Average, 1) } else { 'n/a' }
}
