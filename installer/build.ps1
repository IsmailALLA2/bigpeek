# Builds bigpeek-setup.msi from a finished bigpeek.exe: installer\build.ps1 bigpeek.exe
# It uses only what every Windows has: makecab and the Windows Installer itself.
param([Parameter(Mandatory)][string]$Program, [string]$Out = 'bigpeek-setup.msi')
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$exe = Get-Item $Program
$version = [regex]::Match((Get-Content "$root\Cargo.toml" -Raw), '(?m)^version = "(.+?)"').Groups[1].Value
$Out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Out)
if (Test-Path $Out) { Remove-Item $Out }

# This one must never change: it is how Windows knows that a new version replaces an old one.
$family = '{6B1F0C52-4C0E-4B7B-9C7E-3D5B1A9E7F20}'
# A new one for every build, so a corrected installer also replaces one with the same version.
$product = [guid]::NewGuid().ToString('B').ToUpper()

$cab = Join-Path ([IO.Path]::GetTempPath()) "bigpeek-$PID.cab"
& makecab.exe /D CompressionType=LZX /D CompressionMemory=21 $exe.FullName $cab | Out-Null
if ($LASTEXITCODE) { throw 'makecab failed' }

$installer = New-Object -ComObject WindowsInstaller.Installer
function Call($object, $name, $values) { $object.GetType().InvokeMember($name, 'InvokeMethod', $null, $object, $values) }
function Put($object, $name, $values) { $object.GetType().InvokeMember($name, 'SetProperty', $null, $object, $values) }
$db = Call $installer 'OpenDatabase' @($Out, 3)
function Sql($text, $record) {
    $view = Call $db 'OpenView' @($text)
    Call $view 'Execute' @($record) | Out-Null
    Call $view 'Close' $null | Out-Null
}
# Adds rows to a table. $null stays empty.
function Rows($table, $columns, $rows) {
    $names = ($columns | ForEach-Object { "``$_``" }) -join ','
    foreach ($row in $rows) {
        $record = Call $installer 'CreateRecord' @($columns.Count)
        for ($i = 0; $i -lt $columns.Count; $i++) {
            if ($null -eq $row[$i]) { continue }
            if ($row[$i] -is [int]) { Put $record 'IntegerData' @(($i + 1), $row[$i]) }
            elseif ($row[$i] -is [IO.FileInfo]) { Call $record 'SetStream' @(($i + 1), $row[$i].FullName) | Out-Null }
            else { Put $record 'StringData' @(($i + 1), $row[$i]) }
        }
        Sql "INSERT INTO ``$table`` ($names) VALUES ($((@('?') * $columns.Count) -join ','))" $record
    }
}
function Table($name, $definition, $columns, $rows) {
    Sql "CREATE TABLE ``$name`` ($definition)" $null
    Rows $name $columns $rows
}

Table 'Property' '`Property` CHAR(72) NOT NULL, `Value` LONGCHAR NOT NULL LOCALIZABLE PRIMARY KEY `Property`' @('Property', 'Value') @(
    @('ProductName', 'bigpeek'), @('ProductVersion', $version), @('ProductCode', $product), @('UpgradeCode', $family),
    @('Manufacturer', 'IsmailALLA2'), @('ProductLanguage', '1033'),
    @('ARPPRODUCTICON', 'icon.ico'), @('ARPURLINFOABOUT', 'https://github.com/IsmailALLA2/bigpeek'), @('ARPNOMODIFY', '1'),
    @('SecureCustomProperties', 'OLDER;NEWER'), @('DefaultUIFont', 'Body'), @('ErrorDialog', 'Problem'), @('OPENAPP', '1'),
    @('DoneTitle', 'bigpeek is installed'), @('DoneText', 'It is on your desktop and in the Start menu.'))
Table 'Directory' '`Directory` CHAR(72) NOT NULL, `Directory_Parent` CHAR(72), `DefaultDir` CHAR(255) NOT NULL LOCALIZABLE PRIMARY KEY `Directory`' @('Directory', 'Directory_Parent', 'DefaultDir') @(
    @('TARGETDIR', $null, 'SourceDir'), @('LocalAppDataFolder', 'TARGETDIR', '.'), @('ProgramsDir', 'LocalAppDataFolder', 'Programs'),
    @('INSTALLDIR', 'ProgramsDir', 'bigpeek'), @('ProgramMenuFolder', 'TARGETDIR', '.'), @('DesktopFolder', 'TARGETDIR', '.'))
# 260 = a 64-bit component that Windows recognizes by its registry value
Table 'Component' '`Component` CHAR(72) NOT NULL, `ComponentId` CHAR(38), `Directory_` CHAR(72) NOT NULL, `Attributes` SHORT NOT NULL, `Condition` CHAR(255), `KeyPath` CHAR(72) PRIMARY KEY `Component`' @('Component', 'ComponentId', 'Directory_', 'Attributes', 'Condition', 'KeyPath') @(
    , @('App', '{E0B7A2D4-6A3D-4F0B-8D55-52C1F6D0A9B3}', 'INSTALLDIR', 260, $null, 'Mark'))
Table 'Feature' '`Feature` CHAR(38) NOT NULL, `Feature_Parent` CHAR(38), `Title` CHAR(64) LOCALIZABLE, `Description` CHAR(255) LOCALIZABLE, `Display` SHORT, `Level` SHORT NOT NULL, `Directory_` CHAR(72), `Attributes` SHORT NOT NULL PRIMARY KEY `Feature`' @('Feature', 'Title', 'Display', 'Level', 'Attributes') @(, @('Main', 'bigpeek', 1, 1, 0))
Table 'FeatureComponents' '`Feature_` CHAR(38) NOT NULL, `Component_` CHAR(72) NOT NULL PRIMARY KEY `Feature_`, `Component_`' @('Feature_', 'Component_') @(, @('Main', 'App'))
Table 'File' '`File` CHAR(72) NOT NULL, `Component_` CHAR(72) NOT NULL, `FileName` CHAR(255) NOT NULL LOCALIZABLE, `FileSize` LONG NOT NULL, `Version` CHAR(72), `Language` CHAR(20), `Attributes` SHORT, `Sequence` SHORT NOT NULL PRIMARY KEY `File`' @('File', 'Component_', 'FileName', 'FileSize', 'Sequence') @(, @($exe.Name, 'App', 'bigpeek.exe', [int]$exe.Length, 1))
Table 'Media' '`DiskId` SHORT NOT NULL, `LastSequence` SHORT NOT NULL, `DiskPrompt` CHAR(64) LOCALIZABLE, `Cabinet` CHAR(255), `VolumeLabel` CHAR(32), `Source` CHAR(72) PRIMARY KEY `DiskId`' @('DiskId', 'LastSequence', 'Cabinet') @(, @(1, 1, '#app.cab'))
Table 'Icon' '`Name` CHAR(72) NOT NULL, `Data` OBJECT NOT NULL PRIMARY KEY `Name`' @('Name', 'Data') @(, @('icon.ico', (Get-Item "$root\assets\icon.ico")))
Table 'Shortcut' '`Shortcut` CHAR(72) NOT NULL, `Directory_` CHAR(72) NOT NULL, `Name` CHAR(128) NOT NULL LOCALIZABLE, `Component_` CHAR(72) NOT NULL, `Target` CHAR(72) NOT NULL, `Arguments` CHAR(255), `Description` CHAR(255) LOCALIZABLE, `Hotkey` SHORT, `Icon_` CHAR(72), `IconIndex` SHORT, `ShowCmd` SHORT, `WkDir` CHAR(72) PRIMARY KEY `Shortcut`' @('Shortcut', 'Directory_', 'Name', 'Component_', 'Target', 'Description', 'Icon_', 'IconIndex') @(
    @('Menu', 'ProgramMenuFolder', 'bigpeek', 'App', '[INSTALLDIR]bigpeek.exe', 'Opens text files that are too big for your editor', 'icon.ico', 0),
    @('Desktop', 'DesktopFolder', 'bigpeek', 'App', '[INSTALLDIR]bigpeek.exe', 'Opens text files that are too big for your editor', 'icon.ico', 0))
# 1 = the settings of the current person. The second and third put bigpeek on the "Open with" list.
Table 'Registry' '`Registry` CHAR(72) NOT NULL, `Root` SHORT NOT NULL, `Key` CHAR(255) NOT NULL LOCALIZABLE, `Name` CHAR(255) LOCALIZABLE, `Value` LONGCHAR LOCALIZABLE, `Component_` CHAR(72) NOT NULL PRIMARY KEY `Registry`' @('Registry', 'Root', 'Key', 'Name', 'Value', 'Component_') @(
    @('Mark', 1, 'Software\bigpeek', 'Version', $version, 'App'),
    @('OpenWith', 1, 'Software\Classes\Applications\bigpeek.exe\shell\open\command', $null, '"[INSTALLDIR]bigpeek.exe" "%1"', 'App'),
    @('OpenWithName', 1, 'Software\Classes\Applications\bigpeek.exe', 'FriendlyAppName', 'bigpeek', 'App'))
# Lets people type "bigpeek server.log" in a terminal; removed again with the app.
Table 'Environment' '`Environment` CHAR(72) NOT NULL, `Name` CHAR(255) NOT NULL LOCALIZABLE, `Value` CHAR(255) LOCALIZABLE, `Component_` CHAR(72) NOT NULL PRIMARY KEY `Environment`' @('Environment', 'Name', 'Value', 'Component_') @(, @('Path', '=-Path', '[~];[INSTALLDIR]', 'App'))
# 768 = replace every version up to and including this one; 2 = only notice a newer one
Table 'Upgrade' '`UpgradeCode` CHAR(38) NOT NULL, `VersionMin` CHAR(20), `VersionMax` CHAR(20), `Language` CHAR(255), `Attributes` LONG NOT NULL, `Remove` CHAR(255), `ActionProperty` CHAR(72) NOT NULL PRIMARY KEY `UpgradeCode`, `VersionMin`, `VersionMax`, `Language`, `Attributes`' @('UpgradeCode', 'VersionMin', 'VersionMax', 'Attributes', 'ActionProperty') @(
    @($family, '0.0.0', $version, 768, 'OLDER'), @($family, $version, $null, 2, 'NEWER'))
# 19 = stop with a message; 210 = start the installed program and do not wait for it
Table 'CustomAction' '`Action` CHAR(72) NOT NULL, `Type` SHORT NOT NULL, `Source` CHAR(72), `Target` CHAR(255) PRIMARY KEY `Action`' @('Action', 'Type', 'Source', 'Target') @(
    @('StopIfNewer', 19, $null, 'A newer version of bigpeek is already installed.'), @('Start', 210, $exe.Name, $null))
$steps = '`Action` CHAR(72) NOT NULL, `Condition` CHAR(255), `Sequence` SHORT PRIMARY KEY `Action`'
Table 'InstallUISequence' $steps @('Action', 'Condition', 'Sequence') @(
    @('FindRelatedProducts', $null, 25), @('StopIfNewer', 'NEWER AND NOT Installed', 30), @('CostInitialize', $null, 800), @('FileCost', $null, 900),
    @('CostFinalize', $null, 1000), @('Welcome', 'NOT Installed', 1230), @('Again', 'Installed', 1240), @('Working', $null, 1280), @('ExecuteAction', $null, 1300),
    # What to show at the end: all went well, the person stopped it, or it failed
    @('Done', $null, -1), @('Stopped', $null, -2), @('Failed', $null, -3))
Table 'InstallExecuteSequence' $steps @('Action', 'Condition', 'Sequence') @(
    @('FindRelatedProducts', $null, 25), @('StopIfNewer', 'NEWER AND NOT Installed', 30), @('ValidateProductID', $null, 700), @('CostInitialize', $null, 800),
    @('FileCost', $null, 900), @('CostFinalize', $null, 1000), @('InstallValidate', $null, 1400), @('RemoveExistingProducts', $null, 1450),
    @('InstallInitialize', $null, 1500), @('ProcessComponents', $null, 1600), @('UnpublishFeatures', $null, 1800), @('RemoveRegistryValues', $null, 2600),
    @('RemoveShortcuts', $null, 3200), @('RemoveEnvironmentStrings', $null, 3300), @('RemoveFiles', $null, 3500), @('InstallFiles', $null, 4000),
    @('CreateShortcuts', $null, 4500), @('WriteRegistryValues', $null, 5000), @('WriteEnvironmentStrings', $null, 5200), @('RegisterUser', $null, 6000),
    @('RegisterProduct', $null, 6100), @('PublishFeatures', $null, 6300), @('PublishProduct', $null, 6400), @('InstallFinalize', $null, 6600))
# The windows. Sizes are in the units of the Windows Installer, about 1.33 pixels.
Add-Type -AssemblyName System.Drawing
$picture = Join-Path ([IO.Path]::GetTempPath()) "bigpeek-$PID.bmp"
$bitmap = New-Object Drawing.Bitmap 300, 624, ([Drawing.Imaging.PixelFormat]::Format24bppRgb)
$g = [Drawing.Graphics]::FromImage($bitmap)
$g.SmoothingMode = 'AntiAlias'; $g.InterpolationMode = 'HighQualityBicubic'
$g.Clear([Drawing.Color]::FromArgb(9, 36, 43))
$logo = [Drawing.Image]::FromFile("$root\assets\icon.png")
$g.DrawImage($logo, 60, 60, 180, 180)
# Lines of a log, with the one you look for
$widths = 150, 180, 110, 165, 135, 175, 95
for ($i = 0; $i -lt $widths.Count; $i++) {
    $color = if ($i -eq 3) { [Drawing.Color]::FromArgb(255, 180, 60) } else { [Drawing.Color]::FromArgb(24, 66, 76) }
    $g.FillRectangle((New-Object Drawing.SolidBrush $color), 60, (330 + 34 * $i), $widths[$i], 10)
}
$g.Dispose(); $logo.Dispose(); $bitmap.Save($picture, 'Bmp'); $bitmap.Dispose()
Table 'Binary' '`Name` CHAR(72) NOT NULL, `Data` OBJECT NOT NULL PRIMARY KEY `Name`' @('Name', 'Data') @(, @('Picture', (Get-Item $picture)))
Table 'TextStyle' '`TextStyle` CHAR(72) NOT NULL, `FaceName` CHAR(32) NOT NULL, `Size` SHORT NOT NULL, `Color` LONG, `StyleBits` SHORT PRIMARY KEY `TextStyle`' @('TextStyle', 'FaceName', 'Size') @(
    @('Body', 'Segoe UI', 9), @('Heading', 'Segoe UI Semibold', 17))

$dialogs = @(); $controls = New-Object Collections.ArrayList; $events = New-Object Collections.ArrayList
function Control($dialog, $name, $type, $x, $y, $w, $h, $attributes, $text, $property, $next) {
    [void]$controls.Add(@($dialog, $name, $type, $x, $y, $w, $h, $attributes, $property, $text, $next))
}
# Buttons from right to left: @(name, text, @(@(event, argument, condition), ...)). The last one is the main one.
function Buttons($dialog, $y, $right, $buttons, $first) {
    for ($i = 0; $i -lt $buttons.Count; $i++) {
        $name, $text, $does = $buttons[$i]
        $next = if ($i) { $buttons[$i - 1][0] } elseif ($first) { $first } else { $buttons[-1][0] }
        Control $dialog $name 'PushButton' ($right - 62 * ($i + 1)) $y 56 17 3 $text $null $next
        $n = 0
        foreach ($e in $does) { [void]$events.Add(@($dialog, $name, $e[0], $e[1], $(if ($e[2]) { $e[2] } else { '1' }), (++$n))) }
    }
}
# A page with the picture on the left. No text over it: Windows makes that flicker. 131075 = text where & is just a letter
function Page($name, $attributes, $title, $text, $buttons, $first) {
    $script:dialogs += , @($name, 50, 50, 370, 270, $attributes, 'bigpeek setup', $buttons[-1][0], $buttons[-1][0], $buttons[0][0])
    Buttons $name 243 370 $buttons $first
    Control $name 'Picture' 'Bitmap' 0 0 113 234 1 'Picture'
    Control $name 'Edge' 'Line' 0 234 370 0 1
    Control $name 'Title' 'Text' 132 24 226 30 131075 "{\Heading}$title"
    Control $name 'Text' 'Text' 132 62 222 110 131075 $text
}
# A small question on top of a page
function Question($name, $text, $buttons) {
    $script:dialogs += , @($name, 50, 40, 270, 90, 3, 'bigpeek setup', $buttons[-1][0], $buttons[-1][0], $buttons[0][0])
    Buttons $name 66 270 $buttons
    Control $name 'Text' 'Text' 14 14 242 44 131075 $text
}
$return = , @('EndDialog', 'Return'); $exit = , @('EndDialog', 'Exit')
Page 'Welcome' 3 'Install bigpeek' "Opens text files that are too big for your editor.`r`n`r`nVersion $version, for you only. No administrator rights needed.`r`n`r`nIt goes into:`r`n[INSTALLDIR]" @(@('Cancel', 'Cancel', $exit), @('Install', '&Install', $return))
Page 'Again' 3 'bigpeek is already installed' 'Repair puts missing files and shortcuts back.' @(
    @('Cancel', 'Cancel', $exit),
    @('Remove', '&Remove', @(@('[DoneTitle]', 'bigpeek is removed'), @('[DoneText]', 'Your own files were not touched.'), @('[OPENAPP]', '{}'), @('Remove', 'ALL'), @('EndDialog', 'Return'))),
    @('Repair', 'Re&pair', @(@('[DoneTitle]', 'bigpeek is repaired'), @('ReinstallMode', 'amus'), @('Reinstall', 'ALL'), @('EndDialog', 'Return'))))
# 1 = stays open while Windows works
Page 'Working' 1 'One moment' 'This takes a few seconds.' (, @('Cancel', 'Cancel', (, @('SpawnDialog', 'Stop'))))
Control 'Working' 'Bar' 'ProgressBar' 132 100 218 8 65537
Page 'Done' 3 '[DoneTitle]' '[DoneText]' (, @('Finish', '&Finish', @(@('DoAction', 'Start', 'OPENAPP'), @('EndDialog', 'Return')))) 'Open'
Control 'Done' 'Open' 'CheckBox' 14 245 180 14 3 '&Open bigpeek now' 'OPENAPP' 'Finish'
Page 'Stopped' 3 'Nothing was changed' 'You stopped before the end. Open this file again whenever you like.' (, @('Close', '&Close', $exit))
Page 'Failed' 3 'That did not work' 'Windows could not finish, and put everything back as it was. Restart your computer and try once more.' (, @('Close', '&Close', $exit))
Question 'Stop' 'Stop now? Everything goes back to how it was.' @(@('No', '&Continue', $return), @('Yes', '&Stop', $exit))
Question 'MsiRMFilesInUse' 'bigpeek is open. It has to close before it can be replaced.' @(@('Cancel', 'Cancel', $exit), @('Close', 'C&lose it', @(@('RMShutdownAndRestart', '0'), @('EndDialog', 'Return'))))
# Windows fills in this one, and shows the buttons that fit the problem.
$dialogs += , @('Problem', 50, 40, 270, 105, 65539, 'bigpeek setup', 'ErrorText', $null, $null)
Control 'Problem' 'ErrorText' 'Text' 14 14 242 58 131075 'Something went wrong.'
foreach ($b in @(@('A', 'Cancel', 'ErrorAbort'), @('C', 'Cancel', 'ErrorCancel'), @('I', '&Ignore', 'ErrorIgnore'), @('N', '&No', 'ErrorNo'), @('O', 'OK', 'ErrorOk'), @('R', '&Try again', 'ErrorRetry'), @('Y', '&Yes', 'ErrorYes'))) {
    Control 'Problem' $b[0] 'PushButton' 100 80 56 17 3 $b[1]
    [void]$events.Add(@('Problem', $b[0], 'EndDialog', $b[2], '1', 1))
}
Table 'Dialog' '`Dialog` CHAR(72) NOT NULL, `HCentering` SHORT NOT NULL, `VCentering` SHORT NOT NULL, `Width` SHORT NOT NULL, `Height` SHORT NOT NULL, `Attributes` LONG, `Title` CHAR(128) LOCALIZABLE, `Control_First` CHAR(50) NOT NULL, `Control_Default` CHAR(50), `Control_Cancel` CHAR(50) PRIMARY KEY `Dialog`' @(
    'Dialog', 'HCentering', 'VCentering', 'Width', 'Height', 'Attributes', 'Title', 'Control_First', 'Control_Default', 'Control_Cancel') $dialogs
Table 'Control' '`Dialog_` CHAR(72) NOT NULL, `Control` CHAR(50) NOT NULL, `Type` CHAR(20) NOT NULL, `X` SHORT NOT NULL, `Y` SHORT NOT NULL, `Width` SHORT NOT NULL, `Height` SHORT NOT NULL, `Attributes` LONG, `Property` CHAR(50), `Text` LONGCHAR LOCALIZABLE, `Control_Next` CHAR(50), `Help` CHAR(50) LOCALIZABLE PRIMARY KEY `Dialog_`, `Control`' @(
    'Dialog_', 'Control', 'Type', 'X', 'Y', 'Width', 'Height', 'Attributes', 'Property', 'Text', 'Control_Next') $controls
Table 'ControlEvent' '`Dialog_` CHAR(72) NOT NULL, `Control_` CHAR(50) NOT NULL, `Event` CHAR(50) NOT NULL, `Argument` CHAR(255) NOT NULL, `Condition` CHAR(255), `Ordering` SHORT PRIMARY KEY `Dialog_`, `Control_`, `Event`, `Argument`, `Condition`' @(
    'Dialog_', 'Control_', 'Event', 'Argument', 'Condition', 'Ordering') $events
Table 'ControlCondition' '`Dialog_` CHAR(72) NOT NULL, `Control_` CHAR(50) NOT NULL, `Action` CHAR(50) NOT NULL, `Condition` CHAR(255) NOT NULL PRIMARY KEY `Dialog_`, `Control_`, `Action`, `Condition`' @('Dialog_', 'Control_', 'Action', 'Condition') @(, @('Done', 'Open', 'Hide', 'NOT OPENAPP'))
Table 'EventMapping' '`Dialog_` CHAR(72) NOT NULL, `Control_` CHAR(50) NOT NULL, `Event` CHAR(50) NOT NULL, `Attribute` CHAR(50) NOT NULL PRIMARY KEY `Dialog_`, `Control_`, `Event`' @('Dialog_', 'Control_', 'Event', 'Attribute') @(, @('Working', 'Bar', 'SetProgress', 'Progress'))
Table 'CheckBox' '`Property` CHAR(72) NOT NULL, `Value` CHAR(64) PRIMARY KEY `Property`' @('Property', 'Value') @(, @('OPENAPP', '1'))
# Empty, but without it Windows cannot ask to close a bigpeek that is open
Table 'ListBox' '`Property` CHAR(72) NOT NULL, `Order` SHORT NOT NULL, `Value` CHAR(64) NOT NULL, `Text` CHAR(64) LOCALIZABLE PRIMARY KEY `Property`, `Order`' @() @()
Rows '_Streams' @('Name', 'Data') @(, @('app.cab', (Get-Item $cab)))

# 15 is 'compressed' (2) and 'only for this person, needs no administrator' (8)
$info = $db.GetType().InvokeMember('SummaryInformation', 'GetProperty', $null, $db, @(12))
foreach ($entry in @(@(1, 1252), @(2, 'Installation Database'), @(3, 'bigpeek'), @(4, 'IsmailALLA2'), @(5, 'Installer'), @(7, 'x64;1033'),
        @(9, ('{' + [guid]::NewGuid().ToString().ToUpper() + '}')), @(14, 500), @(15, 10), @(18, 'bigpeek'), @(19, 2))) { Put $info 'Property' $entry }
Call $info 'Persist' $null | Out-Null
Call $db 'Commit' $null | Out-Null
$info = $db = $null
[GC]::Collect(); [GC]::WaitForPendingFinalizers()
Remove-Item $cab, $picture
"bigpeek $version -> $Out ($([math]::Round((Get-Item $Out).Length / 1MB, 1)) MB)"
