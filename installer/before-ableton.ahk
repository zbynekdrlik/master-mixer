; Read by the start script of the master Ableton (AutoHotkey v1) before it does anything.
; While master-mixer has the hall, an Ableton started beside it would find the card taken. So it asks,
; and "no" is also the answer of nobody: the same script runs at each log-on of the computer.
; It is in the folder `site` of the mixer, and that script begins with the line
; #Include *i C:\ProgramData\master-mixer\site\before-ableton.ahk
; Both go as soon as the Ableton is no longer the way back (#3).
BeforeAbleton("C:\ProgramData\master-mixer\data\on.json", "http://127.0.0.1:8500/api/off")

BeforeAbleton(OnFile, Off)
{
    FileRead, MixerOn, %OnFile%
    if not InStr(MixerOn, "true")
        return
    ; 4 yes and no, 32 a question, 256 "no" is chosen, 262144 above all windows.
    MsgBox, 262436, Hala hrá cez nový mixer, Prepnúť halu späť na Ableton?`n`nÁno: mixer sa vypne a spustí sa hlavný Ableton. Hala bude asi pol minúty ticho.`nNie: nič sa nezmení a Ableton sa nespustí., 60
    IfMsgBox, No
        ExitApp
    IfMsgBox, Timeout
        ExitApp
    Answer := 0
    try
    {
        ; Answered when the card is free, and with an error when it may not be.
        Ask := ComObjCreate("WinHttp.WinHttpRequest.5.1")
        Ask.SetTimeouts(2000, 2000, 5000, 20000)
        Ask.Open("POST", Off, false)
        Ask.Send()
        Answer := Ask.Status
    }
    if (Answer = 200)
        return
    if (Answer = 0)
    {
        ; A mixer that does not answer is ended. Its task starts it again, and then it is off.
        FileDelete, %OnFile%
        FileAppend, false`n, %OnFile%, UTF-8-RAW
        if not ErrorLevel
        {
            RunWait, %ComSpec% /c taskkill /F /IM mm-mixer.exe, , Hide
            Process, WaitClose, mm-mixer.exe, 10
            if not ErrorLevel
                return
        }
    }
    MsgBox, 262160, Hala hrá cez nový mixer, Mixer možno ešte drží zvukovú kartu`, preto sa Ableton nespustil.`n`nO minútu klikni na ikonu znova. Keby Ableton potom nehral`, počítač treba vypnúť a zapnúť.
    ExitApp
}
