$ErrorActionPreference = 'Stop'
$fx = "$env:windir\Microsoft.NET\Framework64\v4.0.30319"

& "$fx\csc.exe" /nologo /target:winexe /platform:x64 /optimize+ /codepage:65001 `
    /win32icon:MWallpaper.ico /resource:Main.xaml,Main.xaml /resource:MWallpaperTray.ico,MWallpaperTray.ico `
    /r:"$fx\WPF\PresentationFramework.dll" /r:"$fx\WPF\PresentationCore.dll" /r:"$fx\WPF\WindowsBase.dll" `
    /r:System.Xaml.dll /r:System.Windows.Forms.dll /r:System.Drawing.dll /r:System.Xml.dll /r:System.Core.dll `
    /out:MWallpaper.exe MWallpaper.cs

& "$fx\csc.exe" /nologo /target:winexe /platform:x64 /optimize+ /codepage:65001 `
    /win32icon:MWallpaper.ico `
    /r:"$fx\WPF\PresentationFramework.dll" /r:"$fx\WPF\PresentationCore.dll" /r:"$fx\WPF\WindowsBase.dll" `
    /r:System.Xaml.dll /r:System.Core.dll `
    /out:MWallpaper-Uninstall.exe Uninstaller.cs

& "$fx\csc.exe" /nologo /target:winexe /platform:x64 /optimize+ /codepage:65001 `
    /win32icon:MWallpaper.ico /resource:MWallpaper.exe,MWallpaper.exe /resource:MWallpaper-Uninstall.exe,MWallpaper-Uninstall.exe `
    /r:"$fx\WPF\PresentationFramework.dll" /r:"$fx\WPF\PresentationCore.dll" /r:"$fx\WPF\WindowsBase.dll" `
    /r:System.Xaml.dll /r:System.Core.dll `
    /out:MWallpaper-Setup.exe Installer.cs

exit $LASTEXITCODE
