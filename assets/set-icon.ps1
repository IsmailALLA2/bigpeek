# Puts the icon into a finished program: assets\set-icon.ps1 bigpeek.exe
# Rust can only do this itself with Microsoft's build tools; this uses a function that every Windows has.
param([Parameter(Mandatory)][string]$Program)
$ErrorActionPreference = 'Stop'
Add-Type -Name Res -Namespace Win -MemberDefinition @'
[DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern IntPtr BeginUpdateResource(string file, bool delete);
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool UpdateResource(IntPtr h, IntPtr type, IntPtr name, ushort language, byte[] data, int size);
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool EndUpdateResource(IntPtr h, bool discard);
'@
function Check($ok) { if (-not $ok) { throw [ComponentModel.Win32Exception][Runtime.InteropServices.Marshal]::GetLastWin32Error() } }
$icon = [IO.File]::ReadAllBytes("$PSScriptRoot\icon.ico")
$count = [BitConverter]::ToUInt16($icon, 4)
$file = [Win.Res]::BeginUpdateResource((Resolve-Path $Program).Path, $false)
Check ($file -ne [IntPtr]::Zero)
# The list of sizes, where the place of each picture in the .ico file becomes its number in the program.
$group = New-Object IO.MemoryStream
$group.Write($icon, 0, 6)
for ($n = 0; $n -lt $count; $n++) {
    $entry = 6 + 16 * $n
    $size = [BitConverter]::ToInt32($icon, $entry + 8)
    $picture = New-Object byte[] $size
    [Array]::Copy($icon, [BitConverter]::ToInt32($icon, $entry + 12), $picture, 0, $size)
    Check ([Win.Res]::UpdateResource($file, [IntPtr]3, [IntPtr]($n + 1), 0, $picture, $size))
    $group.Write($icon, $entry, 12)
    $group.Write([BitConverter]::GetBytes([uint16]($n + 1)), 0, 2)
}
Check ([Win.Res]::UpdateResource($file, [IntPtr]14, [IntPtr]1, 0, $group.ToArray(), [int]$group.Length))
Check ([Win.Res]::EndUpdateResource($file, $false))
"The icon is in $Program"
