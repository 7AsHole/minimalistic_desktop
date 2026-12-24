# Read-only soak monitor. Pipe to Export-Csv to keep a report.
param([ValidateRange(1,86400)][int]$IntervalSeconds=60,
      [ValidateRange(1,100000)][int]$Samples=1440)
$ErrorActionPreference='Stop'
$app=Get-Process -Name 'Minimalistic Desktop','minimalistic_gpui' -ErrorAction SilentlyContinue | Select-Object -First 1
if (!$app) { throw 'Minimalistic Desktop is not running.' }
$time=Get-Date
$cpu=$app.TotalProcessorTime.TotalSeconds
for($i=0;$i -lt $Samples;$i++){
    Start-Sleep -Seconds $IntervalSeconds
    $app.Refresh()
    if($app.HasExited){break}
    $now=Get-Date
    $current=$app.TotalProcessorTime.TotalSeconds
    [pscustomobject]@{
        Timestamp=$now.ToString('o')
        ProcessId=$app.Id
        PrivateMiB=[math]::Round($app.PrivateMemorySize64/1MB,2)
        WorkingSetMiB=[math]::Round($app.WorkingSet64/1MB,2)
        Handles=$app.HandleCount
        Threads=$app.Threads.Count
        CpuPercent=[math]::Round(100*($current-$cpu)/[math]::Max(0.001,($now-$time).TotalSeconds)/[Environment]::ProcessorCount,2)
    }
    $time=$now
    $cpu=$current
}
