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

class UninstallProgram
{
    const string AppName = "MWallpaper";
    const string RunKey = @"Software\Microsoft\Windows\CurrentVersion\Run";
    const string UninstallKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\MWallpaper";

    static string InstallDir = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", AppName);
    static string DataDir = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), AppName);
    static string ExePath = Path.Combine(InstallDir, AppName + ".exe");
    static string StartMenuLink = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.Programs), AppName + ".lnk");
    static string DesktopLink = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), AppName + ".lnk");

    [DllImport("dwmapi.dll")]
    static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int value, int size);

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

    static void DoUninstall(bool removeProfiles)
    {
        StopRunning(AppName);
        try { if (File.Exists(StartMenuLink)) File.Delete(StartMenuLink); } catch { }
        try { if (File.Exists(DesktopLink)) File.Delete(DesktopLink); } catch { }
        try { using (var rk = Registry.CurrentUser.OpenSubKey(RunKey, true)) if (rk != null) rk.DeleteValue(AppName, false); } catch { }
        try { Registry.CurrentUser.DeleteSubKeyTree(UninstallKey, false); } catch { }
        try { if (File.Exists(ExePath)) File.Delete(ExePath); } catch { }

        if (removeProfiles)
        {
            try { if (Directory.Exists(DataDir)) Directory.Delete(DataDir, true); } catch { }
        }

        string self = Assembly.GetExecutingAssembly().Location;
        if (self.StartsWith(InstallDir, StringComparison.OrdinalIgnoreCase))
        {
            Process.Start(new ProcessStartInfo("cmd.exe", "/c timeout /t 1 /nobreak >nul & rmdir /s /q \"" + InstallDir + "\"") {
                CreateNoWindow = true,
                UseShellExecute = false,
                WindowStyle = ProcessWindowStyle.Hidden
            });
        }
        else
        {
            try { if (Directory.Exists(InstallDir)) Directory.Delete(InstallDir, true); } catch { }
        }
    }

    static SolidColorBrush Brush(string hex)
    {
        return new SolidColorBrush((Color)ColorConverter.ConvertFromString(hex));
    }

    [STAThread]
    static int Main(string[] args)
    {
        try
        {
            if (args.Contains("/silent"))
            {
                DoUninstall(args.Contains("/purge"));
                return 0;
            }

            var app = new Application();
            var w = new Window {
                Title = "Uninstall " + AppName,
                Width = 440,
                Height = 290,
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

            var header = new StackPanel { Margin = new Thickness(0, 0, 0, 16) };
            header.Children.Add(new TextBlock {
                Text = AppName,
                FontFamily = new FontFamily("French Script MT, Gabriola, Georgia"),
                FontSize = 34,
                Foreground = Brush("#F9FAFB")
            });
            header.Children.Add(new TextBlock {
                Text = "Remove MWallpaper from your computer",
                FontSize = 12.5,
                Foreground = Brush("#81858C"),
                Margin = new Thickness(2, 2, 0, 0)
            });
            DockPanel.SetDock(header, Dock.Top);
            root.Children.Add(header);

            var footer = new DockPanel { Margin = new Thickness(0, 16, 0, 0) };
            var uninstallBtn = new Button {
                Content = "Uninstall",
                Background = Brush("#C43B3B"),
                Foreground = Brush("#F9FAFB"),
                BorderThickness = new Thickness(0),
                Padding = new Thickness(20, 8, 20, 8),
                FontWeight = FontWeights.Medium,
                Cursor = System.Windows.Input.Cursors.Hand
            };
            var cancelBtn = new Button {
                Content = "Cancel",
                Background = Brush("#262629"),
                Foreground = Brush("#D4D7DC"),
                BorderThickness = new Thickness(0),
                Padding = new Thickness(16, 8, 16, 8),
                Margin = new Thickness(0, 0, 8, 0),
                Cursor = System.Windows.Input.Cursors.Hand
            };
            cancelBtn.Click += delegate { w.Close(); };

            DockPanel.SetDock(uninstallBtn, Dock.Right);
            DockPanel.SetDock(cancelBtn, Dock.Right);
            footer.Children.Add(uninstallBtn);
            footer.Children.Add(cancelBtn);
            DockPanel.SetDock(footer, Dock.Bottom);
            root.Children.Add(footer);

            var card = new Border {
                Background = Brush("#202124"),
                BorderBrush = Brush("#18FFFFFF"),
                BorderThickness = new Thickness(1),
                CornerRadius = new CornerRadius(16),
                Padding = new Thickness(18, 16, 18, 14)
            };
            var opts = new StackPanel();
            opts.Children.Add(new TextBlock {
                Text = "This will stop MWallpaper and remove the app, shortcuts, and autostart entry.",
                Foreground = Brush("#CFD3D6"),
                TextWrapping = TextWrapping.Wrap,
                FontSize = 12.5,
                Margin = new Thickness(0, 0, 0, 14)
            });
            var optPurge = new CheckBox {
                Content = "Also remove saved wallpaper profiles",
                IsChecked = false,
                Foreground = Brush("#A3A8B0"),
                FontSize = 12.5,
                Cursor = System.Windows.Input.Cursors.Hand
            };
            opts.Children.Add(optPurge);
            card.Child = opts;
            root.Children.Add(card);

            uninstallBtn.Click += delegate
            {
                try
                {
                    uninstallBtn.IsEnabled = false;
                    DoUninstall(optPurge.IsChecked == true);
                    w.Close();
                }
                catch (Exception ex)
                {
                    uninstallBtn.IsEnabled = true;
                    MessageBox.Show(w, "Uninstall failed:\n" + ex.Message, AppName,
                                    MessageBoxButton.OK, MessageBoxImage.Error);
                }
            };

            w.Content = root;
            app.Run(w);
            return 0;
        }
        catch (Exception e)
        {
            MessageBox.Show(e.Message, AppName + " Uninstaller", MessageBoxButton.OK, MessageBoxImage.Error);
            return 1;
        }
    }
}
