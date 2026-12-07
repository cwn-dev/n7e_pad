param([string]$Exe = "$PSScriptRoot\n7e_pad.exe", [switch]$Uninstall)
# Adds "Edit with n7e pad" to Explorer's right-click menu for files (not folders), for the current
# user only, so it needs no admin rights. On Windows 11 it is under "Show more options" (or
# Shift+right-click): the new short menu only lists handlers from packaged apps, which a registry
# entry can't add.
#   powershell -ExecutionPolicy Bypass -File context-menu.ps1 [-Exe <path to n7e_pad.exe>] [-Uninstall]
# -Exe defaults to n7e_pad.exe next to this script. The entry stores the exe's full path, so run
# this again after moving the exe.
$ErrorActionPreference = 'Stop'
# "*" is every file type but not folders. The .NET API takes it literally; the registry provider's
# -Path would treat it as a wildcard.
$key = 'Software\Classes\*\shell\n7e_pad'
if ($Uninstall) {
  [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($key, $false)
  'Removed "Edit with n7e pad" from the right-click menu.'
  return
}
if (-not (Test-Path -LiteralPath $Exe -PathType Leaf)) { throw "n7e_pad.exe not found at $Exe; pass its path with -Exe." }
$Exe = Convert-Path -LiteralPath $Exe
$verb = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($key)
$verb.SetValue('', 'Edit with n7e pad')
$verb.SetValue('Icon', $Exe)
$verb.CreateSubKey('command').SetValue('', "`"$Exe`" `"%1`"")
"Added ""Edit with n7e pad"" to the right-click menu for files, opening $Exe"
