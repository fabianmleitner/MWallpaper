using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using Microsoft.Win32;

class SetupProgram
{
    const string AppName = "MWallpaper";
    const string Version = "1.0.0";
    const string RunKey = @"Software\Microsoft\Windows\CurrentVersion\Run";
    const string UninstallKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\MWallpaper";

    static string InstallDir = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", AppName);
    static string ExePath = Path.Combine(InstallDir, AppName + ".exe");
    static string UninstallerPath = Path.Combine(InstallDir, "Uninstall.exe");
    static string StartMenuLink = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.Programs), AppName + ".lnk");
    static string DesktopLink = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), AppName + ".lnk");

    [DllImport("dwmapi.dll")]
    static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int value, int size);

    static void CreateShortcut(string linkPath, string targetPath, string description)
    {
        var shellType = Type.GetTypeFromProgID("WScript.Shell");
        object shell = Activator.CreateInstance(shellType);
        object link = shellType.InvokeMember("CreateShortcut", BindingFlags.InvokeMethod, null, shell, new object[] { linkPath });
        var lt = link.GetType();
        lt.InvokeMember("TargetPath", BindingFlags.SetProperty, null, link, new object[] { targetPath });
        lt.InvokeMember("WorkingDirectory", BindingFlags.SetProperty, null, link, new object[] { Path.GetDirectoryName(targetPath) });
        lt.InvokeMember("IconLocation", BindingFlags.SetProperty, null, link, new object[] { targetPath + ",0" });
        lt.InvokeMember("Description", BindingFlags.SetProperty, null, link, new object[] { description });
        lt.InvokeMember("Save", BindingFlags.InvokeMethod, null, link, null);
        Marshal.FinalReleaseComObject(link);
        Marshal.FinalReleaseComObject(shell);
    }

    static void StopRunning(string name)
    {
        foreach (var p in Process.GetProcessesByName(name))
        {
            try
            {
                p.Kill();
                p.WaitForExit(3000);
            }
            catch
            {
            }
        }
    }

    static void DoInstall(bool startMenu, bool desktop, bool autostart, bool launch)
    {
        StopRunning(AppName);
        StopRunning("Bildwechsel");
        Directory.CreateDirectory(InstallDir);

        using (var src = Assembly.GetExecutingAssembly().GetManifestResourceStream("MWallpaper.exe"))
        {
            if (src == null)
                throw new Exception("Embedded MWallpaper.exe payload not found.");
            using (var dst = File.Create(ExePath))
                src.CopyTo(dst);
        }

        using (var src = Assembly.GetExecutingAssembly().GetManifestResourceStream("MWallpaper-Uninstall.exe"))
        {
            if (src != null)
                using (var dst = File.Create(UninstallerPath))
                    src.CopyTo(dst);
        }

        if (startMenu)
            CreateShortcut(StartMenuLink, ExePath, "MWallpaper – Per-desktop wallpaper manager");
        if (desktop)
            CreateShortcut(DesktopLink, ExePath, "MWallpaper – Per-desktop wallpaper manager");

        using (var rk = Registry.CurrentUser.CreateSubKey(RunKey))
        {
            if (autostart)
                rk.SetValue(AppName, "\"" + ExePath + "\" /tray");
            else
                rk.DeleteValue(AppName, false);
        }

        long kb = (new FileInfo(ExePath).Length + new FileInfo(UninstallerPath).Length) / 1024;
        using (var uk = Registry.CurrentUser.CreateSubKey(UninstallKey))
        {
            uk.SetValue("DisplayName", AppName);
            uk.SetValue("DisplayVersion", Version);
            uk.SetValue("Publisher", AppName);
            uk.SetValue("DisplayIcon", ExePath + ",0");
            uk.SetValue("InstallLocation", InstallDir);
            uk.SetValue("UninstallString", "\"" + UninstallerPath + "\"");
            uk.SetValue("NoModify", 1, RegistryValueKind.DWord);
            uk.SetValue("NoRepair", 1, RegistryValueKind.DWord);
            uk.SetValue("EstimatedSize", (int)Math.Max(1, kb), RegistryValueKind.DWord);
        }

        if (launch)
            Process.Start(new ProcessStartInfo(ExePath) { UseShellExecute = true });
    }

    static void DoUninstall()
    {
        if (MessageBox.Show("Remove MWallpaper from your computer?\n\nYour saved wallpaper profiles in LocalAppData will be kept.",
                            "Uninstall " + AppName, MessageBoxButton.YesNo, MessageBoxImage.Question) != MessageBoxResult.Yes)
            return;

        StopRunning(AppName);
        try { if (File.Exists(StartMenuLink)) File.Delete(StartMenuLink); } catch { }
        try { if (File.Exists(DesktopLink)) File.Delete(DesktopLink); } catch { }
        try { using (var rk = Registry.CurrentUser.OpenSubKey(RunKey, true)) if (rk != null) rk.DeleteValue(AppName, false); } catch { }
        try { Registry.CurrentUser.DeleteSubKeyTree(UninstallKey, false); } catch { }
        try { if (File.Exists(ExePath)) File.Delete(ExePath); } catch { }

        // Schedule cleanup of Uninstall.exe and install directory after exit.
        Process.Start(new ProcessStartInfo("cmd.exe", "/c timeout /t 1 /nobreak >nul & rmdir /s /q \"" + InstallDir + "\"") {
            CreateNoWindow = true,
            UseShellExecute = false,
            WindowStyle = ProcessWindowStyle.Hidden
        });
        MessageBox.Show("MWallpaper has been uninstalled.", AppName, MessageBoxButton.OK, MessageBoxImage.Information);
    }

    static SolidColorBrush Brush(string hex)
    {
        return new SolidColorBrush((Color)ColorConverter.ConvertFromString(hex));
    }

    static CheckBox MakeOption(string text, bool isChecked)
    {
        return new CheckBox {
            Content = text,
            IsChecked = isChecked,
            Foreground = Brush("#D4D7DC"),
            FontSize = 13,
            Margin = new Thickness(0, 0, 0, 10),
            Cursor = System.Windows.Input.Cursors.Hand
        };
    }

    [STAThread]
    static int Main(string[] args)
    {
        try
        {
            if (args.Contains("/uninstall"))
            {
                DoUninstall();
                return 0;
            }
            if (args.Contains("/silent"))
            {
                DoInstall(true, false, true, false);
                return 0;
            }

            var app = new Application();
            var w = new Window {
                Title = "Install " + AppName,
                Width = 460,
                Height = 390,
                ResizeMode = ResizeMode.NoResize,
                WindowStartupLocation = WindowStartupLocation.CenterScreen,
                Background = Brush("#141416"),
                Foreground = Brush("#F9FAFB"),
                FontFamily = new FontFamily("Segoe UI Variable Text, Segoe UI"),
                FontSize = 13,
                UseLayoutRounding = true
            };
            w.SourceInitialized += delegate
            {
                int dark = 1, rounded = 2, bg = 0x161414;
                var h = new System.Windows.Interop.WindowInteropHelper(w).Handle;
                DwmSetWindowAttribute(h, 20, ref dark, 4);
                DwmSetWindowAttribute(h, 33, ref rounded, 4);
                DwmSetWindowAttribute(h, 35, ref bg, 4);
            };

            var root = new DockPanel { Margin = new Thickness(28, 22, 28, 24) };

            var header = new StackPanel { Margin = new Thickness(0, 0, 0, 18) };
            header.Children.Add(new TextBlock {
                Text = AppName,
                FontFamily = new FontFamily("French Script MT, Gabriola, Georgia"),
                FontSize = 36,
                Foreground = Brush("#F9FAFB")
            });
            header.Children.Add(new TextBlock {
                Text = "Per-desktop wallpaper manager for Windows  ·  v" + Version,
                FontSize = 12.5,
                Foreground = Brush("#81858C"),
                Margin = new Thickness(2, 2, 0, 0)
            });
            DockPanel.SetDock(header, Dock.Top);
            root.Children.Add(header);

            var footer = new DockPanel { Margin = new Thickness(0, 16, 0, 0) };
            var status = new TextBlock {
                Text = "Installs to LocalAppData (no admin required)",
                FontSize = 11.5,
                Foreground = Brush("#81858C"),
                VerticalAlignment = VerticalAlignment.Center
            };

            var installBtn = new Button {
                Content = "Install",
                Background = Brush("#4868B2"),
                Foreground = Brush("#F9FAFB"),
                BorderThickness = new Thickness(0),
                Padding = new Thickness(22, 8, 22, 8),
                FontWeight = FontWeights.Medium,
                Cursor = System.Windows.Input.Cursors.Hand
            };
            var closeBtn = new Button {
                Content = "Cancel",
                Background = Brush("#262629"),
                Foreground = Brush("#D4D7DC"),
                BorderThickness = new Thickness(0),
                Padding = new Thickness(16, 8, 16, 8),
                Margin = new Thickness(0, 0, 8, 0),
                Cursor = System.Windows.Input.Cursors.Hand
            };
            closeBtn.Click += delegate { w.Close(); };

            DockPanel.SetDock(installBtn, Dock.Right);
            DockPanel.SetDock(closeBtn, Dock.Right);
            footer.Children.Add(installBtn);
            footer.Children.Add(closeBtn);
            footer.Children.Add(status);
            DockPanel.SetDock(footer, Dock.Bottom);
            root.Children.Add(footer);

            var card = new Border {
                Background = Brush("#202124"),
                BorderBrush = Brush("#18FFFFFF"),
                BorderThickness = new Thickness(1),
                CornerRadius = new CornerRadius(16),
                Padding = new Thickness(18, 16, 18, 10)
            };
            var opts = new StackPanel();
            opts.Children.Add(new TextBlock {
                Text = "Install location",
                FontSize = 11.5,
                Foreground = Brush("#81858C"),
                Margin = new Thickness(0, 0, 0, 4)
            });
            opts.Children.Add(new TextBlock {
                Text = InstallDir,
                FontSize = 12,
                Foreground = Brush("#CFD3D6"),
                TextTrimming = TextTrimming.CharacterEllipsis,
                Margin = new Thickness(0, 0, 0, 14)
            });
            var optStart = MakeOption("Create Start Menu shortcut", true);
            var optDesktop = MakeOption("Create Desktop shortcut", true);
            var optAuto = MakeOption("Start MWallpaper with Windows", true);
            var optLaunch = MakeOption("Launch MWallpaper after installation", true);
            opts.Children.Add(optStart);
            opts.Children.Add(optDesktop);
            opts.Children.Add(optAuto);
            opts.Children.Add(optLaunch);
            card.Child = opts;
            root.Children.Add(card);

            installBtn.Click += delegate
            {
                try
                {
                    installBtn.IsEnabled = false;
                    DoInstall(optStart.IsChecked == true, optDesktop.IsChecked == true,
                              optAuto.IsChecked == true, optLaunch.IsChecked == true);
                    w.Close();
                }
                catch (Exception ex)
                {
                    installBtn.IsEnabled = true;
                    MessageBox.Show(w, "Installation failed:\n" + ex.Message, AppName,
                                    MessageBoxButton.OK, MessageBoxImage.Error);
                }
            };

            w.Content = root;
            app.Run(w);
            return 0;
        }
        catch (Exception e)
        {
            MessageBox.Show(e.Message, AppName + " Setup", MessageBoxButton.OK, MessageBoxImage.Error);
            return 1;
        }
    }
}
