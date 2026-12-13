Option Explicit
Dim sh, fso, wmi, agyProcs, petProcs, scriptDir, repoRoot, petExe, freezeFlag, wasRunning, agyRunning
Set sh = CreateObject("WScript.Shell")
Set fso = CreateObject("Scripting.FileSystemObject")
Set wmi = GetObject("winmgmts:\\.\root\cimv2")

scriptDir = fso.GetParentFolderName(WScript.ScriptFullName)
repoRoot = fso.GetParentFolderName(scriptDir)
If WScript.Arguments.Count > 0 Then
    petExe = WScript.Arguments(0)
Else
    petExe = fso.BuildPath(repoRoot, "desktop-rs\target\release\gemini-chan-pet.exe")
End If
freezeFlag = sh.ExpandEnvironmentStrings("%USERPROFILE%") & "\.antigravity-gemini-chan\benchmark-freeze.flag"
wasRunning = False

' Prevent duplicate watcher instances
Dim selfProcs, p, selfCount
Set selfProcs = wmi.ExecQuery("SELECT CommandLine FROM Win32_Process WHERE Name = 'wscript.exe'")
selfCount = 0
For Each p In selfProcs
    If InStr(1, p.CommandLine & "", "watch-antigravity-pet.vbs", 1) > 0 Then
        selfCount = selfCount + 1
    End If
Next
If selfCount > 1 Then WScript.Quit 0

Do
    On Error Resume Next
    Set agyProcs = wmi.ExecQuery("SELECT ProcessId FROM Win32_Process WHERE Name = 'Antigravity.exe'")
    agyRunning = (agyProcs.Count > 0)

    If agyRunning And Not wasRunning Then
        ' Antigravity opened -> spawn pet unless benchmark-freeze.flag is present
        If Not fso.FileExists(freezeFlag) And fso.FileExists(petExe) Then
            Set petProcs = wmi.ExecQuery("SELECT ProcessId FROM Win32_Process WHERE Name = 'gemini-chan-pet.exe'")
            If petProcs.Count = 0 Then
                sh.Run Chr(34) & petExe & Chr(34), 1, False
            End If
        End If
    ElseIf (Not agyRunning) And wasRunning Then
        ' Antigravity closed -> close pet cleanly too
        Set petProcs = wmi.ExecQuery("SELECT ProcessId FROM Win32_Process WHERE Name = 'gemini-chan-pet.exe'")
        If petProcs.Count > 0 Then
            sh.Run "taskkill /IM gemini-chan-pet.exe /F", 0, False
        End If
    End If

    wasRunning = agyRunning
    On Error GoTo 0
    WScript.Sleep 3000
Loop
