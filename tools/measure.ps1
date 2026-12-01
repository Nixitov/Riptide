# Measures a run log the way docs/measurements.md asks: compile hitches and menu/loading
# frames out, median and p10 in, a draw band beside them, and a delta that says so when
# it is under 15 %.
#   tools\measure.ps1 -Log <log>[,<log>...] -Label <label>[,<label>...]
#   tools\measure.ps1 -Compare <A.log>,<B.log> -Label <A label>,<B label>
# -MinDraws <n>   frames with fewer draws are the menu or loading screen, not gameplay
#                 (default 500). -MinDraws 0 is the escape hatch for a menu-only measurement.
# -Label is required for every log: moving and standing are different measurements, and
# the log does not record which one was taken.

param(
    [Parameter(Position = 0)][string[]]$Log,
    [string[]]$Compare,
    [string[]]$Label,
    [int]$MinDraws = 500,
    # Seconds of accepted frames to drop after the first one: entering the world
    # and the first streaming pass read as frames, and they are minutes of
    # 300 ms frames that no scene repeats. 0 keeps everything, as before.
    [int]$WarmupSeconds = 0,
    # Percent the two runs' draws a frame may differ by and still be called the
    # same scene. Above it the comparison says so and refuses the fps verdict.
    # 0 keeps the old behaviour (compare anything).
    [int]$BandTolerance = 0
)

$ErrorActionPreference = 'Stop'
$inv = [System.Globalization.CultureInfo]::InvariantCulture

function Show-Usage {
    Write-Host 'usage: tools\measure.ps1 -Log <log>[,<log>...] -Label <label>[,<label>...]'
    Write-Host '       tools\measure.ps1 -Compare <A.log>,<B.log> -Label <A label>,<B label>'
    Write-Host '       powershell -File tools\measure.ps1 -Compare "A.log,B.log" -Label "A label|B label"'
    Write-Host '       -MinDraws <n>   frames with fewer draws are menu/loading (default 500); 0 keeps them.'
    Write-Host '-Label is required for every log: "moving" and "standing" are different'
    Write-Host 'measurements (docs/measurements.md), and the log does not say which was taken.'
}

function Get-Num([string]$text) { [double]::Parse($text, $inv) }

function Get-Pct([double[]]$sorted, [double]$p) {
    if ($sorted.Count -eq 0) { return $null }
    if ($sorted.Count -eq 1) { return $sorted[0] }
    $pos = ($sorted.Count - 1) * $p
    $lo = [int][math]::Floor($pos)
    $hi = [int][math]::Ceiling($pos)
    if ($lo -eq $hi) { return $sorted[$lo] }
    return $sorted[$lo] + ($sorted[$hi] - $sorted[$lo]) * ($pos - $lo)
}

function Get-Median([double[]]$values) {
    if ($values.Count -eq 0) { return $null }
    [double[]]$sorted = $values | Sort-Object
    return Get-Pct $sorted 0.5
}

function Format-N1($v) { if ($null -eq $v) { return 'n/a' } ([double]$v).ToString('0.0', $inv) }
function Format-N0($v) { if ($null -eq $v) { return 'n/a' } ([double]$v).ToString('0', $inv) }

# The bands docs/measurements.md quotes. The same build differs by 2x across them, so a
# comparison that crosses a band is not a comparison of the change.
function Get-Band($draws) {
    if ($null -eq $draws) { return 'n/a' }
    if ($draws -ge 9000) { return '9k+' }
    if ($draws -ge 6000) { return '6k+' }
    if ($draws -ge 3000) { return '3k+' }
    return 'under 3k'
}

$reFrame = [regex]'(?<fps>\d+(?:\.\d+)?) fps, (?<ms>\d+(?:\.\d+)?) ms/frame \((?<prep>\d+(?:\.\d+)?) preparing: copies (?<copyMs>\d+(?:\.\d+)?) ms (?<copyMb>\d+(?:\.\d+)?) MB, textures (?<texMs>\d+(?:\.\d+)?) ms (?<texMb>\d+(?:\.\d+)?) MB; (?<gpuMs>\d+(?:\.\d+)?) on the GPU; (?<backMs>\d+(?:\.\d+)?) copying back (?<backMb>\d+(?:\.\d+)?) MB\), (?<draws>\d+) draws/frame, dropped (?<dropped>\d+) without a host pipeline \((?<made>\d+) being made\)'
$reFrameLoose = [regex]'(?<fps>\d+(?:\.\d+)?) fps, (?<ms>\d+(?:\.\d+)?) ms/frame'
$reDraws = [regex]'(?<draws>\d+) draws/frame'
$reMade = [regex]'\((?<made>\d+) being made\)'
$reClock = [regex]'nothing of ours queued (?<queued>\d+(?:\.\d+)?) ms \(the card about (?<busy>\d+(?:\.\d+)?)% busy'
$reSplit = [regex]'preparing per frame, the submitting thread: (?<total>\d+(?:\.\d+)?) ms in its submissions'
$reSplitLists = [regex]'(?<v>\d+(?:\.\d+)?) in the lists'
$reSplitCopies = [regex]'(?<v>\d+(?:\.\d+)?) for copies in the card'
$reSplitSending = [regex]'(?<v>\d+(?:\.\d+)?) sending the lists'
$reSplitSnapshots = [regex]'(?<v>\d+(?:\.\d+)?) snapshots'
$reBudget = [regex]'the total budget for host copies in the card''s memory card_copies_mb=(?<mb>\d+)'
$reCopies = [regex]'host copies in the card''s memory: (?<count>\d+) copies (?<usedMb>\d+) MB'
$reCopiesBudget = [regex]'\(VICTORY_CARD_COPIES_MB\) (?<budget>\d+) MB'
$reRoom = [regex]'the texture queue''s room: (?<used>\d+) MB in use - (?<free>\d+) MB free in texture blocks \+ (?<keptCopies>\d+) MB kept for card copies of title buffers \+ (?<keptTargets>\d+) MB kept for render targets = (?<total>\d+) MB against a line of (?<line>\d+) MB \((?<pct>\d+(?:\.\d+)?) % of a budget of (?<budget>\d+) MB\): (?<verdict>room|no room.*)'
$reProfile = [regex]'^# profile=(?<profile>\S+)'

function Measure-Log {
    param([string]$Path, [string]$Label, [int]$MinDraws, [int]$WarmupSeconds)

    $full = (Resolve-Path -LiteralPath $Path).ProviderPath
    $fps = New-Object System.Collections.Generic.List[double]
    $ms = New-Object System.Collections.Generic.List[double]
    $prep = New-Object System.Collections.Generic.List[double]
    $splits = New-Object System.Collections.Generic.List[double]
    $busy = New-Object System.Collections.Generic.List[double]
    $roomFree = New-Object System.Collections.Generic.List[double]
    $roomUsed = New-Object System.Collections.Generic.List[double]
    $roomNoRoom = 0
    $roomLines = 0
    $copiesUsed = New-Object System.Collections.Generic.List[double]
    $copiesBudget = $null
    $budgetLine = $null
    $draws = New-Object System.Collections.Generic.List[double]
    $frames = 0
    $excluded = 0
    $belowFloor = 0
    $unmatched = 0
    $warmupSkipped = 0
    $firstAccepted = $null
    $splitParts = @()
    $queueMs = New-Object System.Collections.Generic.List[double]
    $profile = $null

    $stream = [System.IO.File]::Open($full, 'Open', 'Read', 'ReadWrite')
    $reader = New-Object System.IO.StreamReader($stream, [System.Text.Encoding]::UTF8, $true)
    try {
        while ($null -ne ($line = $reader.ReadLine())) {
            if ($line.IndexOf([char]27) -ge 0) { $line = $line -replace '\x1b\[[0-9;]*m', '' }

            if ($null -eq $profile -and $line.StartsWith('# profile=')) {
                $m = $reProfile.Match($line)
                if ($m.Success) { $profile = $m.Groups['profile'].Value }
                continue
            }

            if ($line.IndexOf(' fps, ') -ge 0) {
                $frames++
                $m = $reFrame.Match($line)
                if ($m.Success) {
                    # A frame where pipelines were being made is a compile hitch; a frame
                    # below the draw floor is the menu or the loading screen. Neither is
                    # the scene being measured, so neither is quoted.
                    $frameDraws = Get-Num $m.Groups['draws'].Value
                    if ((Get-Num $m.Groups['made'].Value) -gt 0) {
                        $excluded++
                    } elseif ($frameDraws -lt $MinDraws) {
                        $belowFloor++
                    } else {
                        $warm = $false
                        if ($WarmupSeconds -gt 0 -and $line.Length -ge 19) {
                            try { $t = [datetime]::ParseExact($line.Substring(0, 19), 'yyyy-MM-ddTHH:mm:ss', $inv) } catch { $t = $null }
                            if ($null -ne $t) {
                                if ($null -eq $firstAccepted) { $firstAccepted = $t }
                                elseif (($t - $firstAccepted).TotalSeconds -lt $WarmupSeconds) { $warm = $true }
                            }
                        }
                        if ($warm) { $warmupSkipped++ }
                        else {
                            $fps.Add((Get-Num $m.Groups['fps'].Value))
                            $ms.Add((Get-Num $m.Groups['ms'].Value))
                            $prep.Add((Get-Num $m.Groups['prep'].Value))
                            $draws.Add($frameDraws)
                        }
                    }
                } else {
                    # Keep the frame if only the long tail has changed shape; drop the hitch
                    # if the line says a pipeline was being made, and drop a frame below the
                    # draw floor if its draw count can still be read.
                    $loose = $reFrameLoose.Match($line)
                    $made = $reMade.Match($line)
                    if ($loose.Success) {
                        $d = $reDraws.Match($line)
                        $frameDraws = if ($d.Success) { Get-Num $d.Groups['draws'].Value } else { $null }
                        if ($made.Success -and (Get-Num $made.Groups['made'].Value) -gt 0) {
                            $excluded++
                        } elseif ($null -ne $frameDraws -and $frameDraws -lt $MinDraws) {
                            $belowFloor++
                        } else {
                            $fps.Add((Get-Num $loose.Groups['fps'].Value))
                            $ms.Add((Get-Num $loose.Groups['ms'].Value))
                            if ($null -ne $frameDraws) { $draws.Add($frameDraws) }
                            $unmatched++
                        }
                    } else {
                        $unmatched++
                    }
                }
                continue
            }

            if ($line.IndexOf("card's clock per frame") -ge 0) {
                $m = $reClock.Match($line)
                if ($m.Success) {
                    $busy.Add((Get-Num $m.Groups['busy'].Value))
                    $queueMs.Add((Get-Num $m.Groups['queued'].Value))
                }
                continue
            }

            if ($line.IndexOf('preparing per frame, the submitting thread') -ge 0) {
                $m = $reSplit.Match($line)
                if ($m.Success) {
                    $splits.Add((Get-Num $m.Groups['total'].Value))
                    $parts = @()
                    foreach ($pair in @(
                        @('lists', $reSplitLists), @('copies in card', $reSplitCopies),
                        @('sending', $reSplitSending), @('snapshots', $reSplitSnapshots))) {
                        $pm = $pair[1].Match($line)
                        if ($pm.Success) { $parts += ('{0} {1}' -f $pair[0], (Format-N1 (Get-Num $pm.Groups['v'].Value))) }
                    }
                    if ($parts.Count -gt 0) { $splitParts = $parts }
                }
                continue
            }

            if ($line.IndexOf('the total budget for host copies in the card') -ge 0) {
                $m = $reBudget.Match($line)
                if ($m.Success) { $budgetLine = [int]$m.Groups['mb'].Value }
                continue
            }

            if ($line.IndexOf("host copies in the card's memory:") -ge 0) {
                $m = $reCopies.Match($line)
                if ($m.Success) { $copiesUsed.Add((Get-Num $m.Groups['usedMb'].Value)) }
                $b = $reCopiesBudget.Match($line)
                if ($b.Success) { $copiesBudget = [int]$b.Groups['budget'].Value }
                continue
            }

            if ($line.IndexOf("the texture queue's room:") -ge 0) {
                $m = $reRoom.Match($line)
                if ($m.Success) {
                    $roomLines++
                    $roomFree.Add((Get-Num $m.Groups['free'].Value))
                    $roomUsed.Add((Get-Num $m.Groups['used'].Value))
                    if ($m.Groups['verdict'].Value.StartsWith('no room')) { $roomNoRoom++ }
                }
                continue
            }
        }
    } finally {
        $reader.Dispose()
    }

    [double[]]$fpsSorted = $fps.ToArray() | Sort-Object
    [double[]]$msSorted = $ms.ToArray() | Sort-Object
    $drawArr = $draws.ToArray()

    # A throttle holds one exact number frame after frame; the scene does not. Say so
    # before the median gets mistaken for a measurement.
    $pinnedAt = $null
    $pinnedCount = 0
    if ($fps.Count -ge 8) {
        $groups = $fps.ToArray() | Group-Object
        $top = $groups | Sort-Object Count -Descending | Select-Object -First 1
        if ($top.Count -ge 3 -and ($top.Count / $fps.Count) -ge 0.2) {
            $pinnedAt = Get-Num $top.Name
            $pinnedCount = $top.Count
        }
    }

    [pscustomobject]@{
        Path          = $full
        Name          = Split-Path -Leaf $full
        Label         = $Label
        Profile       = $profile
        Frames        = $frames
        Used          = $fps.Count
        Excluded      = $excluded
        BelowFloor    = $belowFloor
        WarmupSkipped = $warmupSkipped
        Unmatched     = $unmatched
        MedianFps     = Get-Median $fpsSorted
        P10Fps        = Get-Pct $fpsSorted 0.1
        MedianMs      = Get-Median $msSorted
        MedianPrep    = Get-Median ($prep.ToArray())
        MedianSplit   = Get-Median ($splits.ToArray())
        SplitParts    = $splitParts
        MedianBusy    = Get-Median ($busy.ToArray())
        MedianQueue   = Get-Median ($queueMs.ToArray())
        MedianRoom    = Get-Median ($roomFree.ToArray())
        MedianRoomUse = Get-Median ($roomUsed.ToArray())
        RoomLines     = $roomLines
        RoomNoRoom    = $roomNoRoom
        MedianCopies  = Get-Median ($copiesUsed.ToArray())
        CopiesBudget  = if ($null -ne $copiesBudget) { $copiesBudget } else { $budgetLine }
        MedianDraws   = Get-Median $drawArr
        DrawMin       = if ($drawArr.Count) { ($drawArr | Measure-Object -Minimum).Minimum } else { $null }
        DrawMax       = if ($drawArr.Count) { ($drawArr | Measure-Object -Maximum).Maximum } else { $null }
        PinnedAt      = $pinnedAt
        PinnedCount   = $pinnedCount
    }
}

function Show-Log($r) {
    Write-Host ''
    $head = '{0}   [{1}]' -f $r.Name, $r.Label
    if ($null -ne $r.Profile) { $head += '   profile={0}' -f $r.Profile }
    Write-Host $head
    if ($r.Used -eq 0) {
        if ($r.Frames -gt 0) {
            Write-Host ('  no usable frame lines: all {0} frames were compile hitches or below the draw floor.' -f $r.Frames)
        } else {
            Write-Host '  no usable frame lines: the log has no frame lines, or they are in another shape.'
        }
        return
    }

    $excludedNote = if ($r.Excluded -gt 0) { '{0} compile hitches excluded' -f $r.Excluded } else { 'no compile hitches' }
    Write-Host ('  frames       {0} used of {1} ({2})' -f $r.Used, $r.Frames, $excludedNote)
    if ($MinDraws -gt 0) {
        Write-Host ('  excluded     {0} frames below {1} draws (menu/loading)' -f $r.BelowFloor, $MinDraws)
    } else {
        Write-Host ('  excluded     {0} frames below 0 draws (floor off: menu-only measurement)' -f $r.BelowFloor)
    }
    if ($WarmupSeconds -gt 0) {
        Write-Host ('  warm-up      {0} frames dropped in the first {1} s after the world (entering, first streaming pass)' -f $r.WarmupSkipped, $WarmupSeconds)
    }

    $split = ''
    if ($null -ne $r.MedianSplit) {
        $split = '; split says {0} ms in its submissions' -f (Format-N1 $r.MedianSplit)
        if ($r.SplitParts.Count -gt 0) { $split += ' ({0})' -f ($r.SplitParts -join ', ') }
    }
    Write-Host ('  fps          median {0}, p10 {1}' -f (Format-N1 $r.MedianFps), (Format-N1 $r.P10Fps))
    Write-Host ('  frame ms     median {0}' -f (Format-N1 $r.MedianMs))
    Write-Host ('  preparing    median {0} ms/frame{1}' -f (Format-N1 $r.MedianPrep), $split)

    $busyLine = if ($null -ne $r.MedianBusy) {
        'median {0} % (nothing of ours queued {1} ms/frame)' -f (Format-N0 $r.MedianBusy), (Format-N1 $r.MedianQueue)
    } else { 'no card-clock line in this log' }
    Write-Host ('  card busy    {0}' -f $busyLine)

    $roomLine = if ($null -ne $r.MedianRoom) {
        'median {0} MB free in texture blocks (in use {1} MB; {2} of {3} lines say no room)' -f `
            (Format-N0 $r.MedianRoom), (Format-N0 $r.MedianRoomUse), $r.RoomNoRoom, $r.RoomLines
    } elseif ($r.RoomLines -gt 0) { 'texture room lines present but unreadable' } else { 'no texture room line in this log' }
    Write-Host ('  room         {0}' -f $roomLine)

    $copiesLine = if ($null -ne $r.MedianCopies) {
        $budget = if ($null -ne $r.CopiesBudget) { ' of a {0} MB budget' -f $r.CopiesBudget } else { ' (no budget line)' }
        'median {0} MB held{1}' -f (Format-N0 $r.MedianCopies), $budget
    } else { 'no card-copy line in this log' }
    Write-Host ('  card copies  {0}' -f $copiesLine)

    if ($null -ne $r.MedianDraws) {
        Write-Host ('  draws        median {0}, band {1} (min {2}, max {3})' -f `
            (Format-N0 $r.MedianDraws), (Get-Band $r.MedianDraws), (Format-N0 $r.DrawMin), (Format-N0 $r.DrawMax))
    } else {
        Write-Host '  draws        no draw count in this log'
    }

    if ($null -ne $r.PinnedAt) {
        $share = [math]::Round(100 * $r.PinnedCount / $r.Used)
        Write-Host ('  ! {0} fps appears in {1} of {2} frames ({3} %): a number the scene does not move is a throttle, not a measurement' -f `
            (Format-N1 $r.PinnedAt), $r.PinnedCount, $r.Used, $share)
    }
    if ($r.Unmatched -gt 0) {
        Write-Host ('  note: {0} frame lines did not match the full frame shape; fps and ms were kept' -f $r.Unmatched)
    }
}

function Format-Delta($a, $b) {
    if ($null -eq $a -or $null -eq $b -or $a -eq 'n/a' -or $b -eq 'n/a') { return 'n/a' }
    if ([double]$a -eq 0) { return 'n/a' }
    $d = ([double]$b - [double]$a) / [math]::Abs([double]$a) * 100
    $sign = if ($d -ge 0) { '+' } else { '' }
    return ('{0}{1} %' -f $sign, $d.ToString('0.0', $inv))
}

function Get-Verdict($a, $b, [string]$betterWhen) {
    if ($null -eq $a -or $null -eq $b -or $a -eq 'n/a' -or $b -eq 'n/a' -or [double]$a -eq 0) { return '' }
    $change = ([double]$b - [double]$a) / [math]::Abs([double]$a)
    if ([math]::Abs($change) -lt 0.15) { return 'noise' }
    if ($betterWhen -eq '') { return '' }
    $up = $change -gt 0
    if ($betterWhen -eq 'higher') { if ($up) { return 'better' } else { return 'worse' } }
    if ($betterWhen -eq 'lower') { if ($up) { return 'worse' } else { return 'better' } }
    return ''
}

function Fit([string]$s, [int]$w, [switch]$Right) {
    if ($null -eq $s) { $s = 'n/a' }
    if ($s.Length -gt $w) { $s = $s.Substring(0, $w - 1) + '~' }
    if ($Right) { return $s.PadLeft($w) }
    return $s.PadRight($w)
}

function Show-Compare($a, $b) {
    Write-Host ''
    $ha = 'A: {0}   [{1}]' -f $a.Name, $a.Label
    $hb = 'B: {0}   [{1}]' -f $b.Name, $b.Label
    if ($null -ne $a.Profile) { $ha += '   profile={0}' -f $a.Profile }
    if ($null -ne $b.Profile) { $hb += '   profile={0}' -f $b.Profile }
    Write-Host $ha
    Write-Host $hb
    Write-Host ''

    # Same scene or not: the draw count is the only thing in the log that says
    # so, and a comparison across two loads is not one change. Refuse to call it
    # when the bands are apart, instead of letting a load difference wear the
    # verdict's clothes.
    if ($BandTolerance -gt 0 -and $a.MedianDraws -gt 0 -and $b.MedianDraws -gt 0) {
        $band = [math]::Abs($b.MedianDraws - $a.MedianDraws) / [math]::Max($a.MedianDraws, $b.MedianDraws) * 100
        if ($band -gt $BandTolerance) {
            Write-Host ('  ! draws/frame differ by {0} % ({1} vs {2}, tolerance {3} %): not the same scene.' -f `
                $band.ToString('0.0', $inv), (Format-N0 $a.MedianDraws), (Format-N0 $b.MedianDraws), $BandTolerance)
            Write-Host '    The fps and frame-time deltas below are not this change. Re-run on the same spot.'
            Write-Host ''
        }
    }

    $rows = @(
        [pscustomobject]@{ Name = 'median fps';   A = $a.MedianFps;    B = $b.MedianFps;    Fmt = 'n1'; Better = 'higher' },
        [pscustomobject]@{ Name = 'p10 fps';      A = $a.P10Fps;       B = $b.P10Fps;       Fmt = 'n1'; Better = 'higher' },
        [pscustomobject]@{ Name = 'frame ms';     A = $a.MedianMs;     B = $b.MedianMs;     Fmt = 'n1'; Better = 'lower' },
        [pscustomobject]@{ Name = 'preparing ms'; A = $a.MedianPrep;   B = $b.MedianPrep;   Fmt = 'n1'; Better = 'lower' },
        [pscustomobject]@{ Name = 'card busy %';  A = $a.MedianBusy;   B = $b.MedianBusy;   Fmt = 'n0'; Better = '' },
        [pscustomobject]@{ Name = 'room free MB'; A = $a.MedianRoom;   B = $b.MedianRoom;   Fmt = 'n0'; Better = '' },
        [pscustomobject]@{ Name = 'card copy MB'; A = $a.MedianCopies; B = $b.MedianCopies; Fmt = 'n0'; Better = '' },
        [pscustomobject]@{ Name = 'draws/frame';  A = $a.MedianDraws;  B = $b.MedianDraws;  Fmt = 'n0'; Better = '' }
    )

    $wName = 15; $wVal = 12; $wDelta = 10; $wVerdict = 8
    Write-Host ('  ' + (Fit 'metric' $wName) + (Fit 'A' $wVal -Right) + '  ' + (Fit 'B' $wVal -Right) + '  ' + (Fit 'delta' $wDelta -Right) + '  ' + (Fit 'verdict' $wVerdict))
    Write-Host ('  ' + ('-' * ($wName + $wVal * 2 + $wDelta + $wVerdict + 8)))
    foreach ($row in $rows) {
        $av = if ($row.Fmt -eq 'n1') { Format-N1 $row.A } else { Format-N0 $row.A }
        $bv = if ($row.Fmt -eq 'n1') { Format-N1 $row.B } else { Format-N0 $row.B }
        $delta = Format-Delta $row.A $row.B
        $verdict = Get-Verdict $row.A $row.B $row.Better
        $mark = ''
        if ($verdict -eq 'noise') { $mark = ' *' }
        Write-Host ('  ' + (Fit $row.Name $wName) + (Fit $av $wVal -Right) + '  ' + (Fit $bv $wVal -Right) + '  ' + (Fit ($delta + $mark) $wDelta -Right) + '  ' + (Fit $verdict $wVerdict))
    }
    Write-Host '  * under 15 %: noise until the run is repeated'

    # The decision is about speed, so the loud warning is about fps. The other rows are
    # marked for the same reason but do not decide anything on their own.
    if ($null -ne $a.MedianFps -and $null -ne $b.MedianFps -and $a.MedianFps -gt 0) {
        $fpsDelta = [math]::Abs(($b.MedianFps - $a.MedianFps) / $a.MedianFps) * 100
        if ($fpsDelta -lt 15) {
            Write-Host ''
            Write-Host ('  ! median fps differs by {0} % (under 15 %): run each log once more before believing it.' -f (Format-N1 $fpsDelta))
        }
    }

    if ((Get-Band $a.MedianDraws) -ne (Get-Band $b.MedianDraws)) {
        Write-Host ('  ! draw bands differ ({0} vs {1}): this compares two scenes, not the change.' -f `
            (Get-Band $a.MedianDraws), (Get-Band $b.MedianDraws))
    }
    if ($a.Label -eq $b.Label) {
        Write-Host ('  note: both logs are labelled "{0}"; if one was standing and one moving, the delta is a pose.' -f $a.Label)
    }
    if ($null -ne $a.Profile -and $null -ne $b.Profile -and $a.Profile -ne $b.Profile) {
        Write-Host ('  ! different profiles ({0} vs {1}): the delta holds the profile difference too, not one change.' -f $a.Profile, $b.Profile)
    }
}

# ---- entry -------------------------------------------------------------------------

$useCompare = $null -ne $Compare -and $Compare.Count -gt 0

if ($useCompare -and $null -ne $Log -and $Log.Count -gt 0) {
    Write-Host 'refusing: give either -Log or -Compare, not both.'
    Show-Usage
    exit 2
}
if (-not $useCompare -and ($null -eq $Log -or $Log.Count -eq 0)) {
    Write-Host 'refusing: no log given.'
    Show-Usage
    exit 2
}

$paths = @(if ($useCompare) { $Compare } else { $Log })

# powershell -File passes "a.log,b.log" as one string; the console passes it as an array.
# Split only paths that are not themselves existing files, and never split labels on a
# comma (a label is prose, e.g. "moving, lamps profile").
$paths = @($paths | ForEach-Object { if ($_ -match ',' -and -not (Test-Path -LiteralPath $_)) { $_ -split ',' } else { $_ } })

# For -File, multi-log labels are separated by "|": -Label "moving|standing".
if ($null -ne $Label -and $Label.Count -eq 1 -and $Label[0].Contains('|')) {
    $Label = @($Label[0] -split '\|')
}

if ($useCompare -and $paths.Count -ne 2) {
    Write-Host ('refusing: -Compare takes exactly two logs; got {0}.' -f $paths.Count)
    Show-Usage
    exit 2
}
if ($null -eq $Label -or $Label.Count -eq 0) {
    Write-Host 'refusing: -Label is required.'
    Write-Host 'A measurement says whether it was moving or standing; the log does not.'
    Show-Usage
    exit 2
}
if ($Label.Count -ne $paths.Count) {
    Write-Host ('refusing: {0} log(s) but {1} label(s). Every log needs its own label.' -f $paths.Count, $Label.Count)
    Show-Usage
    exit 2
}
for ($i = 0; $i -lt $Label.Count; $i++) {
    if ([string]::IsNullOrWhiteSpace($Label[$i])) {
        Write-Host ('refusing: log "{0}" has an empty label.' -f $paths[$i])
        Write-Host 'A measurement says whether it was moving or standing; that is not optional.'
        Show-Usage
        exit 2
    }
}
if ($MinDraws -lt 0) {
    Write-Host ('refusing: -MinDraws {0} is negative.' -f $MinDraws)
    exit 2
}

$results = @()
for ($i = 0; $i -lt $paths.Count; $i++) {
    $p = $paths[$i]
    if (-not (Test-Path -LiteralPath $p)) {
        Write-Host ('refusing: no such log: {0}' -f $p)
        exit 2
    }
    $results += Measure-Log -Path $p -Label $Label[$i].Trim() -MinDraws $MinDraws -WarmupSeconds $WarmupSeconds
}

# Below this many samples a median is one or two frames wearing a number. Refuse rather
# than quote it: both exclusions together can leave a log with almost nothing usable.
$minFrames = 5
$thin = @($results | Where-Object { $_.Used -lt $minFrames })
if ($thin.Count -gt 0) {
    foreach ($r in $thin) {
        Write-Host ('refusing: {0} has {1} usable frame(s); {2} are needed after excluding compile hitches and frames below {3} draws.' -f $r.Name, $r.Used, $minFrames, $MinDraws)
    }
    Write-Host 'Run a longer stretch of gameplay. For a menu-only measurement, pass -MinDraws 0 and label it as such.'
    exit 2
}

if ($useCompare) {
    Show-Compare $results[0] $results[1]
} else {
    foreach ($r in $results) { Show-Log $r }
    Write-Host ''
    Write-Host 'Medians and p10 only; peaks are anecdotes. Quote the band with the number.'
}
