$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)
try {
    Add-Type -AssemblyName System.Windows.Forms
    [System.Windows.Forms.Application]::EnableVisualStyles()
    $folder = $env:LYCORIS_SOURCE_PICKER_KIND -eq 'folder'
    $tables = $env:LYCORIS_SOURCE_PICKER_KIND -eq 'audio-tables'
    $titleSave = $env:LYCORIS_SOURCE_PICKER_KIND -eq 'title-save'
    $movieDecoder = $env:LYCORIS_SOURCE_PICKER_KIND -eq 'movie-decoder'
    $messageFont = $env:LYCORIS_SOURCE_PICKER_KIND -eq 'message-font'
    $lycostateSave = $env:LYCORIS_SOURCE_PICKER_KIND -eq 'lycostate-save'
    $lycostateLoad = $env:LYCORIS_SOURCE_PICKER_KIND -eq 'lycostate-load'
    $dialog = if ($folder) {
        [System.Windows.Forms.FolderBrowserDialog]::new()
    } elseif ($lycostateSave) {
        [System.Windows.Forms.SaveFileDialog]::new()
    } else {
        [System.Windows.Forms.OpenFileDialog]::new()
    }
    $owner = [System.Windows.Forms.Form]::new()
    try {
        $owner.ShowInTaskbar = $false
        $owner.TopMost = $true
        $initial = $env:LYCORIS_SOURCE_PICKER_PATH
        if ($folder) {
            $dialog.Description = 'Open extracted Lycoris Tales game folder'
            $dialog.ShowNewFolderButton = $false
            if ([System.IO.File]::Exists($initial)) {
                $initial = [System.IO.Path]::GetDirectoryName($initial)
            }
            if ([System.IO.Directory]::Exists($initial)) {
                $dialog.SelectedPath = $initial
            }
        } elseif ($lycostateSave) {
            $dialog.Title = 'Save Lycoris state'
            $dialog.Filter = 'Lycoris state (*.lycostate)|*.lycostate|All files (*.*)|*.*'
            $dialog.DefaultExt = 'lycostate'
            $dialog.AddExtension = $true
            $dialog.OverwritePrompt = $true
            $dialog.CheckPathExists = $true
            $dialog.RestoreDirectory = $true
            if ([System.IO.Directory]::Exists($initial)) {
                $dialog.InitialDirectory = $initial
                $dialog.FileName = 'save.lycostate'
            } elseif ([System.IO.File]::Exists($initial)) {
                $dialog.InitialDirectory = [System.IO.Path]::GetDirectoryName($initial)
                $dialog.FileName = [System.IO.Path]::GetFileName($initial)
            } elseif (-not [string]::IsNullOrWhiteSpace($initial)) {
                $candidate = [System.IO.Path]::GetFullPath($initial)
                $parent = [System.IO.Path]::GetDirectoryName($candidate)
                if ([System.IO.Directory]::Exists($parent)) {
                    $dialog.InitialDirectory = $parent
                    $dialog.FileName = [System.IO.Path]::GetFileName($candidate)
                }
            }
        } elseif ($lycostateLoad) {
            $dialog.Title = 'Load Lycoris state'
            $dialog.Filter = 'Lycoris state (*.lycostate)|*.lycostate|All files (*.*)|*.*'
            $dialog.CheckFileExists = $true
            $dialog.Multiselect = $false
            $dialog.RestoreDirectory = $true
            if ([System.IO.Directory]::Exists($initial)) {
                $dialog.InitialDirectory = $initial
            } elseif ([System.IO.File]::Exists($initial)) {
                $dialog.InitialDirectory = [System.IO.Path]::GetDirectoryName($initial)
                $dialog.FileName = [System.IO.Path]::GetFileName($initial)
            }
        } elseif ($tables) {
            $dialog.Title = 'Choose the three SAC reference tables (pass1, idct, pass3)'
            $dialog.Filter = 'All files (*.*)|*.*'
            $dialog.CheckFileExists = $true
            $dialog.Multiselect = $true
            $dialog.RestoreDirectory = $true
            if ([System.IO.Directory]::Exists($initial)) {
                $dialog.InitialDirectory = $initial
            } elseif ([System.IO.File]::Exists($initial)) {
                $dialog.InitialDirectory = [System.IO.Path]::GetDirectoryName($initial)
            }
        } elseif ($messageFont) {
            $dialog.Title = 'Choose a message font'
            $dialog.Filter = 'Font files (*.ttf;*.otf)|*.ttf;*.otf|All files (*.*)|*.*'
            $dialog.CheckFileExists = $true
            $dialog.Multiselect = $false
            $dialog.RestoreDirectory = $true
            if ([System.IO.Directory]::Exists($initial)) {
                $dialog.InitialDirectory = $initial
            } elseif ([System.IO.File]::Exists($initial)) {
                $dialog.InitialDirectory = [System.IO.Path]::GetDirectoryName($initial)
                $dialog.FileName = [System.IO.Path]::GetFileName($initial)
            }
        } elseif ($movieDecoder) {
            $dialog.Title = 'Choose an FFmpeg-compatible MPEG-2 decoder executable'
            $dialog.Filter = 'Executables (*.exe)|*.exe|All files (*.*)|*.*'
            $dialog.CheckFileExists = $true
            $dialog.Multiselect = $false
            $dialog.RestoreDirectory = $true
            if ([System.IO.Directory]::Exists($initial)) {
                $dialog.InitialDirectory = $initial
            } elseif ([System.IO.File]::Exists($initial)) {
                $dialog.InitialDirectory = [System.IO.Path]::GetDirectoryName($initial)
                $dialog.FileName = [System.IO.Path]::GetFileName($initial)
            }
        } elseif ($titleSave) {
            $dialog.Title = 'Import extracted Lycoris Tales title payload'
            $dialog.Filter = 'Extracted title payload (*.bin;*.dat)|*.bin;*.dat|All files (*.*)|*.*'
            $dialog.CheckFileExists = $true
            $dialog.Multiselect = $false
            $dialog.RestoreDirectory = $true
            if ([System.IO.Directory]::Exists($initial)) {
                $dialog.InitialDirectory = $initial
            } elseif ([System.IO.File]::Exists($initial)) {
                $dialog.InitialDirectory = [System.IO.Path]::GetDirectoryName($initial)
                $dialog.FileName = [System.IO.Path]::GetFileName($initial)
            }
        } else {
            $dialog.Title = 'Open Lycoris Tales ISO'
            $dialog.Filter = 'ISO disc images (*.iso)|*.iso|All files (*.*)|*.*'
            $dialog.CheckFileExists = $true
            $dialog.Multiselect = $false
            $dialog.RestoreDirectory = $true
            if ([System.IO.Directory]::Exists($initial)) {
                $dialog.InitialDirectory = $initial
            } elseif ([System.IO.File]::Exists($initial)) {
                $dialog.InitialDirectory = [System.IO.Path]::GetDirectoryName($initial)
                $dialog.FileName = [System.IO.Path]::GetFileName($initial)
            }
        }
        if ($dialog.ShowDialog($owner) -eq [System.Windows.Forms.DialogResult]::OK) {
            if ($folder) { [Console]::Write($dialog.SelectedPath) }
            elseif ($tables) { [Console]::Write(($dialog.FileNames -join "`n")) }
            else { [Console]::Write($dialog.FileName) }
        }
    } finally {
        $dialog.Dispose()
        $owner.Dispose()
    }
} catch {
    exit 1
}
