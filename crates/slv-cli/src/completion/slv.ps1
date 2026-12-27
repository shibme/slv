# Suggestions of slv for PowerShell. They come from slv itself. Nothing else in the line is ever
# run.

Register-ArgumentCompleter -Native -CommandName slv -ScriptBlock {
    param($typed, $line, $cursor)
    $words = @($line.CommandElements | Select-Object -Skip 1 |
        Where-Object { $_.Extent.EndOffset -lt $cursor } | ForEach-Object {
            $isText = $_ -is [System.Management.Automation.Language.StringConstantExpressionAst]
            if ($isText) { $_.Value } else { $_.Extent.Text }
        })
    $before = "$typed"
    $typed = $before.Trim("'", '"')
    $option = if ($typed -match '^-[^=]*=') { $Matches[0] } else { '' }
    # Up to version 7.2, PowerShell leaves out an empty argument.
    $isOld = -not $PSNativeCommandArgumentPassing -or $PSNativeCommandArgumentPassing -eq 'Legacy'
    $last = if ($typed -eq '' -and $isOld) { '""' } else { $typed }
    $program = if (Get-Command slv -CommandType Application -ErrorAction Ignore) { 'slv' }
    else { $line.CommandElements[0].Extent.Text }
    # On Windows, PowerShell expects an old encoding from programs.
    $encoding = [Console]::OutputEncoding
    try { [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false) } catch { }
    $answer = @(& $program __complete @words $last 2> $null)
    try { [Console]::OutputEncoding = $encoding } catch { }
    if ($answer.Count -eq 0) { return }
    # Without any suggestion, PowerShell would look for files. What is already there keeps it from
    # that, and so does an empty text.
    if ($answer.Count -eq 1 -and $answer[0] -eq ':4') { return $before }
    $answer | Select-Object -SkipLast 1 | ForEach-Object {
        $name, $description = $_ -split "`t", 2
        if (-not $description) { $description = $name }
        $text = $option + $name
        if ($text -match "[^\w.,/\\:=@%+-]") { $text = "'" + $text.Replace("'", "''") + "'" }
        [System.Management.Automation.CompletionResult]::new($text, $name, 'ParameterValue', $description)
    }
}
