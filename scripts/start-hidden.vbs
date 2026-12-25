' start-hidden.vbs <workdir> <commandline>
' Runs a console process with NO window (style 0) and waits for it to exit.
' Used by Task Scheduler so the supervisor and Bun have no visible console.
Set sh = CreateObject("WScript.Shell")
sh.CurrentDirectory = WScript.Arguments(0)
WScript.Quit sh.Run(WScript.Arguments(1), 0, True)
