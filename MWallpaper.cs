using Microsoft.Win32.SafeHandles;
using System.Diagnostics;
using System;
using System.IO;
using System.Linq;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using System.Windows.Threading;
using System.Xml.Serialization;
using Microsoft.Win32;
using Forms = System.Windows.Forms;
using Drawing = System.Drawing;

[ComImport, Guid("B92B56A9-8B55-4E14-9A89-0199BBB6F93B"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface Wallpaper
{
    void SetWallpaper([MarshalAs(UnmanagedType.LPWStr)] string id, [MarshalAs(UnmanagedType.LPWStr)] string path);
    [return:MarshalAs(UnmanagedType.LPWStr)]
    string GetWallpaper([MarshalAs(UnmanagedType.LPWStr)] string id);
    [return:MarshalAs(UnmanagedType.LPWStr)]
    string GetMonitorDevicePathAt(uint i);
    uint GetMonitorDevicePathCount();
    void GetMonitorRECT([MarshalAs(UnmanagedType.LPWStr)] string id, out Bounds rect);
    void SetBackgroundColor(uint color);
    uint GetBackgroundColor();
    void SetPosition(int pos);
    int GetPosition();
}
[StructLayout(LayoutKind.Sequential)]
struct Bounds
{
    public int left, top, right, bottom;
}
class Display
{
    public string id, name, original;
    public Forms.Screen screen;
}
public class Choice
{
    public string desktop, monitor, value;
    public Choice Copy()
    {
        return (Choice)MemberwiseClone();
    }
}
class Program
{
    const string appName = "MWallpaper";
    const string desktops = @"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops";
    const string run = @"Software\Microsoft\Windows\CurrentVersion\Run";
    static string folder =
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), appName);
    static string legacyFolder =
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Bildwechsel");
    static string file = Path.Combine(folder, "Profile.xml");
    static string exe = System.Reflection.Assembly.GetExecutingAssembly().Location;
    static string autoCommand = "\"" + exe + "\" /tray";
    static XmlSerializer xml = new XmlSerializer(typeof(List<Choice>));
    static System.Threading.Mutex mutex;
    static System.Threading.EventWaitHandle activate;
    Window w;
    Forms.NotifyIcon tray;
    List<Choice> saved = new List<Choice>(), draft = new List<Choice>();
    List<Display> displays = new List<Display>();
    List<string> ids = new List<string>();
    string current, selected, layout;
    bool dirty, exit, check, applying;

    readonly DispatcherTimer verify = new DispatcherTimer(DispatcherPriority.Background);
    int retries;
    bool refresh, trace, positionSet;
    readonly Stopwatch clock = new Stopwatch();
    int writes;
    Wallpaper session;
    long shellTicks;

    [DllImport("kernel32.dll")]
    static extern IntPtr GetCurrentProcess();
    [DllImport("kernel32.dll")]
    static extern bool SetProcessWorkingSetSize(IntPtr proc, IntPtr min, IntPtr max);

    T Timed<T>(Func<T> call)
    {
        if (!trace)
            return call();
        long t = Stopwatch.GetTimestamp();
        try
        {
            return call();
        }
        finally
        {
            shellTicks += Stopwatch.GetTimestamp() - t;
        }
    }
    void Disconnect()
    {
        positionSet = false;
        if (session != null)
        {
            Marshal.ReleaseComObject(session);
            session = null;
        }
    }
    static readonly string log = Path.Combine(folder, "switch.log");
    void TraceTime(string kind, double ms)
    {
        if (!trace)
            return;
        try
        {
            Directory.CreateDirectory(folder);
            File.AppendAllText(log, DateTime.Now.ToString("HH:mm:ss.fff") + " " + kind + " " +
                                        ms.ToString("F3", System.Globalization.CultureInfo.InvariantCulture) +
                                        " ms, writes=" + writes + Environment.NewLine);
        }
        catch (IOException)
        {
        }
    }
    [DllImport("advapi32.dll")]
    static extern int RegNotifyChangeKeyValue(SafeRegistryHandle key, bool subtree, uint filter, SafeWaitHandle signal,
                                              bool async);
    // Keep the registration on one persistent thread. Re-arm before notifying the UI.
    void Watch()
    {
        var dispatch = w.Dispatcher;
        using (var signal = new System.Threading.AutoResetEvent(false))
        {
            var events = new System.Threading.WaitHandle[] { signal, activate };
            while (!dispatch.HasShutdownStarted)
            {
                try
                {
                    using (var key = Registry.CurrentUser.OpenSubKey(desktops.Substring(desktops.IndexOf('\\') + 1)))
                    {
                        if (key == null)
                            throw new IOException();
                        bool registered = false;
                        while (!dispatch.HasShutdownStarted)
                        {
                            if (!registered)
                            {
                                if (RegNotifyChangeKeyValue(key.Handle, false, 4, signal.SafeWaitHandle, true) != 0)
                                    break;
                                registered = true;
                                long stamp = Stopwatch.GetTimestamp();
                                dispatch.BeginInvoke(DispatcherPriority.Send, new Action(() => Tick(false, stamp)));
                            }
                            int result = System.Threading.WaitHandle.WaitAny(events, 15000);
                            if (result == 0)
                                registered = false;
                            else if (result == 1)
                                dispatch.BeginInvoke(new Action(Show));
                            else
                                dispatch.BeginInvoke(new Action(() => Tick(true, 0)));
                        }
                    }
                }
                catch (Exception)
                {
                    if (dispatch.HasShutdownStarted)
                        return;
                }
                if (activate.WaitOne(250))
                    dispatch.BeginInvoke(new Action(Show));
                dispatch.BeginInvoke(new Action(() => Tick(true, 0)));
            }
        }
    }
    T UI<T>(string name)
        where T : class
    {
        return (T)w.FindName(name);
    }
    static string Read(string key, string name)
    {
        return Registry.GetValue(key, name, null) as string;
    }
    static byte[] Bytes(string name)
    {
        return Registry.GetValue(desktops, name, null) as byte[];
    }
    static string Active()
    {
        var b = Bytes("CurrentVirtualDesktop");
        if (b == null || b.Length != 16)
            return null;
        return new Guid(b).ToString("B");
    }
    static List<string> Desktops()
    {
        var bytes = Bytes("VirtualDesktopIDs");
        var result = new List<string>();
        if (bytes != null)
            for (int i = 0; i + 16 <= bytes.Length; i += 16)
                result.Add(new Guid(bytes.Skip(i).Take(16).ToArray()).ToString("B"));
        return result;
    }
    static string Title(string id, int index)
    {
        string name = Read(desktops + @"\Desktops\" + id, "Name");
        return String.IsNullOrWhiteSpace(name) ? "Desktop " + (index + 1) : name;
    }
    static Wallpaper Connect()
    {
        return (Wallpaper)Activator.CreateInstance(
            Type.GetTypeFromCLSID(new Guid("C2CF3110-460E-4FC1-B9D0-8A1C0C9CC4BD")));
    }
    static string Layout()
    {
        return String.Join("|", Forms.Screen.AllScreens.Select(s => s.DeviceName + s.Bounds + s.Primary));
    }
    void Detect()
    {
        Disconnect();
        var api = Connect();
        var found = new List<Display>();
        try
        {
            for (uint i = 0; i < api.GetMonitorDevicePathCount(); i++)
            {
                var id = api.GetMonitorDevicePathAt(i);
                Bounds r;
                try
                {
                    api.GetMonitorRECT(id, out r);
                }
                catch (COMException)
                {
                    continue;
                }
                var screen = Forms.Screen.AllScreens.FirstOrDefault(
                    s => s.Bounds.Left == r.left && s.Bounds.Top == r.top && s.Bounds.Width == r.right - r.left &&
                         s.Bounds.Height == r.bottom - r.top);
                if (screen == null || found.Any(d => d.screen.DeviceName == screen.DeviceName))
                    continue;
                string path = api.GetWallpaper(id);
                if (String.IsNullOrEmpty(path))
                {
                    uint c = api.GetBackgroundColor();
                    path = String.Format("#{0:X2}{1:X2}{2:X2}", c & 255, (c >> 8) & 255, (c >> 16) & 255);
                }
                found.Add(new Display { id = id, name = "Display " + screen.DeviceName.Replace(@"\\.\DISPLAY", ""),
                                        screen = screen, original = path });
            }
            // Keep the already-initialized COM proxy warm to avoid cold-start latency on first desktop switch.
            session = api;
            api = null;
        }
        finally
        {
            if (api != null)
                Marshal.FinalReleaseComObject(api);
        }
        if (found.Count == 0)
            throw new Exception("Windows reported no active displays.");
        displays = found.OrderBy(d => d.name).ToList();
        layout = Layout();
    }
    void Populate()
    {
        foreach (string desk in ids)
            foreach (var d in displays)
            {
                if (draft.Any(c => c.desktop == desk && c.monitor == d.id))
                    continue;
                string wallpaper = Read(desktops + @"\Desktops\" + desk, "Wallpaper");
                draft.Add(new Choice { desktop = desk, monitor = d.id,
                                       value = desk != current && !String.IsNullOrEmpty(wallpaper) ? wallpaper
                                                                                                   : d.original });
            }
    }
    void Reset()
    {
        draft = saved.Select(c => c.Copy()).ToList();
        Populate();
        dirty = false;
        if (w.IsVisible || check)
            Render();
        else
            refresh = true;
    }
    void Status(string msg)
    {
        bool quiet = msg == "" || msg == "All changes saved" || msg == "Discarded";
        UI<TextBlock>("Status").Text = quiet ? "" : msg;
        var pending = UI<DockPanel>("Pending");
        var next = (!quiet || dirty || UI<Button>("Save").IsEnabled) ? Visibility.Visible : Visibility.Collapsed;
        bool showing = pending.Visibility != Visibility.Visible && next == Visibility.Visible;
        pending.Visibility = next;
        if (showing && w.IsVisible && !check)
            Fade(pending, 0, 1, 160);
    }
    static string Resolve(string value)
    {
        if (!value.StartsWith("#"))
            return value;
        string path = Path.Combine(folder, value.Substring(1) + ".png");
        if (!File.Exists(path))
        {
            Directory.CreateDirectory(folder);
            using (var bmp = new Drawing.Bitmap(64, 64)) using (var g = Drawing.Graphics.FromImage(bmp))
            {
                g.Clear(Drawing.ColorTranslator.FromHtml(value));
                bmp.Save(path, Drawing.Imaging.ImageFormat.Png);
            }
        }
        return path;
    }
    void Commit()
    {
        try
        {
            foreach (var c in draft.Where(c => ids.Contains(c.desktop) && displays.Any(d => d.id == c.monitor)))
            {
                if (!File.Exists(Resolve(c.value)))
                    throw new Exception(Title(c.desktop, ids.IndexOf(c.desktop)) + " – Missing file: " + c.value);
            }
            Directory.CreateDirectory(folder);
            string tmp = file + ".tmp";
            using (var f = File.Create(tmp)) xml.Serialize(f, draft);
            if (File.Exists(file))
                File.Replace(tmp, file, null);
            else
                File.Move(tmp, file);
            saved = draft.Select(c => c.Copy()).ToList();
            dirty = false;
            Render();
            Status("All changes saved");
            BeginApply(false);
        }
        catch (Exception e)
        {
            Error(e);
        }
    }

    void Later(int ms)
    {
        verify.Stop();
        verify.Interval = TimeSpan.FromMilliseconds(ms);
        verify.Start();
    }
    void BeginApply(bool force)
    {
        verify.Stop();
        retries = 2;
        Apply(force);
    }
    bool StillActive()
    {
        var id = Active();
        if (id != null)
            return id == current;
        return Desktops().SequenceEqual(new[] { current });
    }
    Choice FindSaved(string desktopId, string monitorId)
    {
        for (int i = 0; i < saved.Count; i++)
        {
            var c = saved[i];
            if (c.desktop == desktopId && c.monitor == monitorId)
                return c;
        }
        return null;
    }
    void ApplyChoices(bool force, Func<bool> stillActive, Func<string, string> get, Action<string, string> set)
    {
        int count = displays.Count;
        var targets = new Choice[count];
        bool allSame = count > 1 && count == Forms.Screen.AllScreens.Length;
        string sharedVal = null;
        for (int i = 0; i < count; i++)
        {
            var t = FindSaved(current, displays[i].id);
            targets[i] = t;
            if (t == null)
                allSame = false;
            else if (i == 0)
                sharedVal = t.value;
            else if (allSame && t.value != sharedVal)
                allSame = false;
        }
        // One shell call for a shared background, only when every attached display is covered.
        if (!check && allSame)
        {
            string common = Resolve(sharedVal);
            bool differs = force;
            if (!differs)
            {
                for (int i = 0; i < count; i++)
                    if (!String.Equals(get(displays[i].id), common, StringComparison.OrdinalIgnoreCase))
                    {
                        differs = true;
                        break;
                    }
            }
            if (differs)
            {
                if (!File.Exists(common))
                    throw new IOException("Missing file – " + common);
                if (stillActive())
                    set(null, common);
            }
            return;
        }
        List<string> errors = null;
        for (int i = 0; i < count; i++)
        {
            var d = displays[i];
            var c = targets[i];
            if (c == null)
                continue;
            if (!stillActive())
            {
                if (!check)
                    Later(25);
                return;
            }
            try
            {
                string path = Resolve(c.value);
                if (!force && String.Equals(get(d.id), path, StringComparison.OrdinalIgnoreCase))
                    continue;
                if (!File.Exists(path))
                    throw new Exception("Missing file – " + path);
                if (stillActive())
                    set(d.id, path);
            }
            catch (Exception e)
            {
                if (errors == null)
                    errors = new List<string>();
                errors.Add(d.name + " – " + e.Message);
            }
        }
        if (errors != null && errors.Count > 0)
            throw new Exception(String.Join("\n", errors));
    }
    void Apply(bool force)
    {
        verify.Stop();
        if (check || applying || !saved.Any(c => c.desktop == current))
            return;
        applying = true;
        writes = 0;
        shellTicks = 0;
        clock.Restart();
        try
        {
            if (!StillActive())
                return;
            if (session == null)
                session = Timed(Connect);
            if (!positionSet && StillActive())
            {
                if (Timed(session.GetPosition) != 4 && StillActive())
                    Timed(() =>
                          {
                              session.SetPosition(4);
                              return true;
                          });
                positionSet = true;
            }
            ApplyChoices(force, StillActive, id => Timed(() => session.GetWallpaper(id)),
                         (id, path) =>
                         {
                             writes++;
                             Timed(() =>
                                   {
                                       session.SetWallpaper(id, path);
                                       return true;
                                   });
                         });
            if (!dirty)
                Status("All changes saved");
        }
        catch (Exception e)
        {
            Disconnect();
            Status(e.Message);
            if (retries == 0 && !w.IsVisible)
                tray.ShowBalloonTip(4000, appName, e.Message, Forms.ToolTipIcon.Warning);
        }
        finally
        {
            applying = false;
            TraceTime(retries == 2 ? "apply" : "verify", clock.Elapsed.TotalMilliseconds);
            TraceTime("shell", shellTicks * 1000.0 / Stopwatch.Frequency);
            if (retries-- > 0)
                Later(retries == 1 ? 220 : 850);
        }
    }

    void Tick(bool fallback, long stamp)
    {
        if (applying)
        {
            Later(25);
            return;
        }
        try
        {
            var now = Active();
            var list = Desktops();
            if (now == null && list.Count == 1)
                now = list[0];
            if (!list.Contains(now))
            {
                Later(100);
                return;
            }
            bool changed = current != now, hardware = fallback && layout != Layout(),
                 topology = !ids.SequenceEqual(list);
            if (hardware)
                Detect();
            current = now;
            ids = list;
            if (changed || hardware || topology)
            {
                double dispatchMs = (Stopwatch.GetTimestamp() - stamp) * 1000.0 / Stopwatch.Frequency;
                BeginApply(false);
                if (changed)
                    TraceTime(stamp == 0 ? "fallback" : "dispatch", stamp == 0 ? 0 : dispatchMs);
                if (!ids.Contains(selected) || (changed && !dirty))
                    selected = current;
                if (hardware || topology)
                    Populate();
                refresh = true;
                w.Dispatcher.BeginInvoke(DispatcherPriority.Background,
                                         new Action(() =>
                                                    {
                                                        if (refresh && w.IsVisible &&
                                                            w.WindowState != WindowState.Minimized)
                                                            Render();
                                                    }));
            }
            else if (verify.IsEnabled && !fallback && stamp == 0)
                Apply(false);
        }
        catch (Exception e)
        {
            Status(e.Message);
        }
    }
    static SolidColorBrush Paint(string hex)
    {
        return new SolidColorBrush((Color)ColorConverter.ConvertFromString(hex));
    }
    static TextBlock Label(string text, double size, string color)
    {
        return new TextBlock { Text = text, FontSize = size, Foreground = Paint(color),
                               TextTrimming = TextTrimming.CharacterEllipsis };
    }
    static Button ButtonFor(string title, Action click)
    {
        var b = new Button { Content = title };
        b.Click += delegate
        {
            click();
        };
        return b;
    }
    readonly Dictionary<string, BitmapImage> cache =
        new Dictionary<string, BitmapImage>(StringComparer.OrdinalIgnoreCase);
    BitmapImage Load(string path)
    {
        BitmapImage img;
        if (cache.TryGetValue(path, out img))
            return img;
        img = new BitmapImage();
        using (var stream = File.OpenRead(path))
        {
            img.BeginInit();
            img.CacheOption = BitmapCacheOption.OnLoad;
            img.DecodePixelWidth = 900;
            img.StreamSource = stream;
            img.EndInit();
            img.Freeze();
        }
        if (cache.Count >= 10)
            cache.Clear();
        cache[path] = img;
        return img;
    }
    void ReleasePreviewResources()
    {
        var map = UI<Canvas>("Map");
        if (map != null)
            map.Children.Clear();
        frames.Clear();
        cache.Clear();
        refresh = true;
        GC.Collect(2, GCCollectionMode.Optimized);
        try
        {
            SetProcessWorkingSetSize(GetCurrentProcess(), (IntPtr)(-1), (IntPtr)(-1));
        }
        catch
        {
        }
    }
    void Change(Choice c, string value)
    {
        c.value = value;
        dirty = true;
        Render();
        Status("Unsaved changes");
    }
    void Pick(Choice c)
    {
        var dialog = new OpenFileDialog { Filter = "Images|*.jpg;*.jpeg;*.png;*.bmp;*.tif;*.tiff",
                                          Title = "Choose wallpaper image" };
        if (dialog.ShowDialog(w) != true)
            return;
        try
        {
            cache.Remove(dialog.FileName);
            Load(dialog.FileName);
            Change(c, dialog.FileName);
        }
        catch (Exception e)
        {
            Error(e);
        }
    }
    void ColorFor(Choice c)
    {
        using (var dialog =
                   new Forms.ColorDialog { FullOpen = true, Color = c.value.StartsWith("#")
                                                                        ? Drawing.ColorTranslator.FromHtml(c.value)
                                                                        : Drawing.Color.Black })
        {
            if (dialog.ShowDialog() == Forms.DialogResult.OK)
                Change(c, "#" + (dialog.Color.ToArgb() & 0xffffff).ToString("X6"));
        }
    }
    bool syncing;
    readonly List<Border> frames = new List<Border>();
    string focusedDisplay;
    static TextBlock Icon(string code)
    {
        return new TextBlock { Text = code, FontFamily = new FontFamily("Segoe Fluent Icons"), FontSize = 13.5,
                               VerticalAlignment = VerticalAlignment.Center, Margin = new Thickness(0, 0, 9, 0) };
    }
    static void Accessible(FrameworkElement element, string name)
    {
        System.Windows.Automation.AutomationProperties.SetName(element, name);
    }
    void DropTarget(FrameworkElement target, Choice choice)
    {
        target.AllowDrop = true;
        target.PreviewDragOver += (s, e) =>
        {
            e.Effects = e.Data.GetDataPresent(DataFormats.FileDrop) ? DragDropEffects.Copy : DragDropEffects.None;
            e.Handled = true;
        };
        target.Drop += (s, e) =>
        {
            e.Handled = true;
            var files = e.Data.GetData(DataFormats.FileDrop) as string[];
            if (files == null || files.Length != 1)
            {
                Status("Please drop a single image file.");
                return;
            }
            try
            {
                if (!new[] { ".jpg", ".jpeg", ".png", ".bmp", ".tif", ".tiff" }.Contains(
                        Path.GetExtension(files[0]).ToLowerInvariant()))
                    throw new IOException("Please choose a JPG, PNG, BMP, or TIFF image.");
                cache.Remove(files[0]);
                Load(files[0]);
                focusedDisplay = choice.monitor;
                Change(choice, files[0]);
            }
            catch (Exception ex)
            {
                Error(ex);
            }
        };
    }
    void Navigation()
    {
        var tabs = UI<ListBox>("Tabs");
        syncing = true;
        try
        {
            if (!ids.SequenceEqual(tabs.Items.Cast<ListBoxItem>().Select(item => (string)item.Tag)))
            {
                tabs.Items.Clear();
                foreach (var id in ids)
                    tabs.Items.Add(new ListBoxItem { Tag = id });
            }
            for (int i = 0; i < ids.Count; i++)
            {
                string id = ids[i], title = Title(id, i);
                var item = (ListBoxItem)tabs.Items[i];
                var line = new DockPanel();
                var icon = Icon("\uE7F4");
                icon.Foreground = Paint(id == selected ? "#F9FAFB" : "#A3A8B0");
                line.Children.Add(icon);
                if (id == current)
                {
                    var activeTag = new TextBlock { Text = "Active", FontSize = 11.5, Foreground = Paint("#A3A8B0"),
                                                    Margin = new Thickness(8, 0, 0, 0),
                                                    VerticalAlignment = VerticalAlignment.Center };
                    DockPanel.SetDock(activeTag, Dock.Right);
                    line.Children.Add(activeTag);
                }
                line.Children.Add(new TextBlock { Text = title, VerticalAlignment = VerticalAlignment.Center,
                                                  FontWeight = id == selected ? FontWeights.Medium : FontWeights.Normal,
                                                  TextTrimming = TextTrimming.CharacterEllipsis });
                item.Content = line;
                item.ToolTip = title + (id == current ? " · Active in Windows" : "");
                Accessible(item, (string)item.ToolTip);
            }
            tabs.SelectedIndex = ids.IndexOf(selected);
        }
        finally
        {
            syncing = false;
        }
    }
    Choice FocusedChoice()
    {
        return draft.First(c => c.desktop == selected && c.monitor == focusedDisplay);
    }
    void SelectDisplay(Display d)
    {
        focusedDisplay = d.id;
        for (int i = 0; i < frames.Count; i++)
        {
            bool active = displays[i].id == d.id;
            frames[i].BorderBrush = Paint(active ? "#55FFFFFF" : "#14FFFFFF");
            frames[i].BorderThickness = new Thickness(1);
            frames[i].Effect = new System.Windows.Media.Effects.DropShadowEffect {
                Color = Colors.Black,
                BlurRadius = active ? 22 : 12,
                ShadowDepth = active ? 4 : 2,
                Opacity = active ? 0.55 : 0.30
            };
            var marker = (Border)((Button)frames[i].Child).Content;
            marker.Background = Paint(active ? "#F9FAFB" : "#CC1B1B1C");
            marker.BorderBrush = Paint(active ? "#F9FAFB" : "#24FFFFFF");
            ((TextBlock)marker.Child).Foreground = Paint(active ? "#0F1115" : "#CFD3D6");
        }
        var c = FocusedChoice();
        var bounds = d.screen.Bounds;
        string details = bounds.Width + " × " + bounds.Height + (d.screen.Primary ? "  ·  Primary" : "");
        var title = UI<TextBlock>("MonitorName");
        title.Text = d.name;
        var sub = UI<TextBlock>("Details");
        sub.Text = details + "  ·  " + Path.GetFileName(c.value);
        sub.ToolTip = c.value;
        Accessible(UI<Button>("Image"), "Choose image for " + d.name);
        Accessible(UI<Button>("Color"), "Choose color for " + d.name);
    }
    void ArrangeMap()
    {
        var map = UI<Canvas>("Map");
        if (map.ActualWidth < 30 || map.ActualHeight < 30 || frames.Count != displays.Count)
            return;
        var total = displays.Select(d => d.screen.Bounds).Aggregate(Drawing.Rectangle.Union);
        double scale = Math.Min(map.ActualWidth / total.Width, map.ActualHeight / total.Height);
        double left = (map.ActualWidth - total.Width * scale) / 2, top = (map.ActualHeight - total.Height * scale) / 2;
        for (int i = 0; i < frames.Count; i++)
        {
            var bounds = displays[i].screen.Bounds;
            var frame = frames[i];
            frame.Width = Math.Max(1, bounds.Width * scale - 10);
            frame.Height = Math.Max(1, bounds.Height * scale - 10);
            Canvas.SetLeft(frame, left + (bounds.Left - total.Left) * scale + 5);
            Canvas.SetTop(frame, top + (bounds.Top - total.Top) * scale + 5);
        }
    }
    static void Fade(UIElement el, double from, double to, int ms, Action done = null)
    {
        var anim = new System.Windows.Media.Animation.DoubleAnimation(from, to, TimeSpan.FromMilliseconds(ms)) {
            EasingFunction = new System.Windows.Media.Animation.CubicEase {
                EasingMode = System.Windows.Media.Animation.EasingMode.EaseOut
            }
        };
        if (done != null)
            anim.Completed += delegate { done(); };
        el.BeginAnimation(UIElement.OpacityProperty, anim);
    }
    bool collapsed;
    double SidebarTargetWidth()
    {
        var width = w.ActualWidth > 0 ? w.ActualWidth : w.Width;
        return width < 850 ? 196 : 232;
    }
    void ToggleSidebar()
    {
        collapsed = !collapsed;
        var sidebar = UI<Border>("Sidebar");
        var expand = UI<Button>("Expand");
        UI<ColumnDefinition>("Rail").Width = GridLength.Auto;
        double target = collapsed ? 0 : SidebarTargetWidth();
        if (collapsed)
        {
            expand.Visibility = Visibility.Visible;
            Fade(expand, 0, 1, 180);
            var wAnim = new System.Windows.Media.Animation.DoubleAnimation(
                sidebar.ActualWidth > 0 ? sidebar.ActualWidth : SidebarTargetWidth(), 0,
                TimeSpan.FromMilliseconds(220)) {
                EasingFunction = new System.Windows.Media.Animation.CubicEase {
                    EasingMode = System.Windows.Media.Animation.EasingMode.EaseOut
                }
            };
            wAnim.Completed += delegate
            {
                if (collapsed)
                    sidebar.Visibility = Visibility.Collapsed;
            };
            sidebar.BeginAnimation(FrameworkElement.WidthProperty, wAnim);
            Fade(sidebar, sidebar.Opacity, 0, 160);
        }
        else
        {
            expand.Visibility = Visibility.Collapsed;
            sidebar.Visibility = Visibility.Visible;
            var wAnim = new System.Windows.Media.Animation.DoubleAnimation(
                0, target, TimeSpan.FromMilliseconds(220)) {
                EasingFunction = new System.Windows.Media.Animation.CubicEase {
                    EasingMode = System.Windows.Media.Animation.EasingMode.EaseOut
                }
            };
            sidebar.BeginAnimation(FrameworkElement.WidthProperty, wAnim);
            Fade(sidebar, 0, 1, 200);
        }
    }
    [DllImport("dwmapi.dll")]
    static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int value, int size);
    void Resize()
    {
        UI<ColumnDefinition>("Rail").Width = GridLength.Auto;
        var sidebar = UI<Border>("Sidebar");
        sidebar.BeginAnimation(FrameworkElement.WidthProperty, null);
        sidebar.Width = collapsed ? 0 : SidebarTargetWidth();
    }
    void Render()
    {
        refresh = false;
        Navigation();
        UI<Button>("Cancel").Visibility = dirty ? Visibility.Visible : Visibility.Collapsed;
        UI<Button>("Save").IsEnabled =
            dirty || displays.Any(d => !saved.Any(c => c.desktop == selected && c.monitor == d.id));
        UI<TextBlock>("Heading").Text = Title(selected, ids.IndexOf(selected));
        var activeBadge = UI<UIElement>("ActiveBadge");
        if (activeBadge != null)
            activeBadge.Visibility = selected == current ? Visibility.Visible : Visibility.Collapsed;
        var map = UI<Canvas>("Map");
        map.Children.Clear();
        frames.Clear();
        UI<Button>("Save").Visibility = UI<Button>("Save").IsEnabled ? Visibility.Visible : Visibility.Collapsed;
        Status(dirty ? "Unsaved changes" : "");
        foreach (var d in displays)
        {
            var c = draft.First(x => x.desktop == selected && x.monitor == d.id);
            var bounds = d.screen.Bounds;
            string number = d.name.Substring(d.name.LastIndexOf(' ') + 1);
            string details = bounds.Width + " × " + bounds.Height + (d.screen.Primary ? "  ·  Primary" : "");
            bool solid = c.value.StartsWith("#");

            Brush fill = Paint("#232324");
            bool missing = false;
            try
            {
                if (solid)
                    fill = Paint(c.value);
                else if (!check || c.value.StartsWith(folder, StringComparison.OrdinalIgnoreCase) ||
                         c.value.StartsWith(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows),
                                                         @"Web\Wallpaper"),
                                            StringComparison.OrdinalIgnoreCase))
                    fill = new ImageBrush(Load(c.value)) { Stretch = Stretch.UniformToFill };
            }
            catch
            {
                missing = true;
            }
            var badge = Label(number, 12, "#CFD3D6");
            badge.FontWeight = FontWeights.Medium;
            badge.HorizontalAlignment = HorizontalAlignment.Center;
            badge.VerticalAlignment = VerticalAlignment.Center;
            var monitor = ButtonFor("", () => SelectDisplay(d));
            monitor.MouseDoubleClick += (sender, e) =>
            {
                e.Handled = true;
                SelectDisplay(d);
                Pick(c);
            };
            monitor.GotKeyboardFocus += delegate
            {
                SelectDisplay(d);
            };
            monitor.Tag = "screen";
            monitor.Background = fill;
            monitor.Padding = new Thickness(0);
            monitor.BorderThickness = new Thickness(0);
            monitor.BorderBrush = Brushes.Transparent;
            monitor.HorizontalContentAlignment = HorizontalAlignment.Left;
            monitor.VerticalContentAlignment = VerticalAlignment.Top;
            monitor.Content = new Border { Child = badge,
                                           Background = Paint("#CC1B1B1C"),
                                           BorderBrush = Paint("#24FFFFFF"),
                                           BorderThickness = new Thickness(1),
                                           CornerRadius = new CornerRadius(8),
                                           Margin = new Thickness(12, 12, 0, 0),
                                           Padding = new Thickness(8, 0, 8, 0),
                                           MinWidth = 26,
                                           Height = 24 };
            monitor.ToolTip = d.name + " · " + details + "\nClick to select · Double-click to choose image · Drop image here";
            Accessible(monitor, "Edit " + d.name);
            var frame = new Border { CornerRadius = new CornerRadius(16), BorderBrush = Paint("#14FFFFFF"),
                                     BorderThickness = new Thickness(1), Background = Paint("#1B1B1C"),
                                     Child = monitor, ClipToBounds = false };
            frames.Add(frame);
            map.Children.Add(frame);
            DropTarget(monitor, c);

            if (missing)
                monitor.ToolTip = "Missing image – " + c.value;
            monitor.MouseEnter += delegate
            {
                if (d.id != focusedDisplay)
                    frame.BorderBrush = Paint("#36FFFFFF");
            };
            monitor.MouseLeave += delegate
            {
                if (d.id != focusedDisplay)
                    frame.BorderBrush = Paint("#14FFFFFF");
            };
        }
        SelectDisplay(displays.FirstOrDefault(d => d.id == focusedDisplay) ??
                      displays.FirstOrDefault(d => d.screen.Primary) ?? displays[0]);
        Resize();
        ArrangeMap();
    }

    [DllImport("user32.dll")]
    static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
    void Identify()
    {
        foreach (var d in displays)
        {
            string number = d.name.Substring(d.name.LastIndexOf(' ') + 1);
            var stack = new StackPanel { Orientation = Orientation.Horizontal,
                                         HorizontalAlignment = HorizontalAlignment.Center,
                                         VerticalAlignment = VerticalAlignment.Center };
            var pill = new Border { Background = Paint("#F9FAFB"), CornerRadius = new CornerRadius(12),
                                    Padding = new Thickness(14, 4, 14, 4), Margin = new Thickness(0, 0, 14, 0),
                                    VerticalAlignment = VerticalAlignment.Center,
                                    Child = new TextBlock { Text = number, FontSize = 24, FontWeight = FontWeights.Medium,
                                                            Foreground = Paint("#0F1115") } };
            var label = Label(d.name, 22, "#F9FAFB");
            label.FontWeight = FontWeights.Medium;
            label.VerticalAlignment = VerticalAlignment.Center;
            stack.Children.Add(pill);
            stack.Children.Add(label);
            var card = new Border { Background = Paint("#F2232324"), BorderBrush = Paint("#29FFFFFF"),
                                    BorderThickness = new Thickness(1), CornerRadius = new CornerRadius(20),
                                    Margin = new Thickness(12), Child = stack };
            var popup = new Window { WindowStyle = WindowStyle.None,
                                     AllowsTransparency = true,
                                     ResizeMode = ResizeMode.NoResize,
                                     Width = 340,
                                     Height = 112,
                                     Opacity = 0,
                                     Background = Brushes.Transparent,
                                     Topmost = true,
                                     ShowActivated = false,
                                     ShowInTaskbar = false,
                                     Content = card };
            popup.Show();
            var b = d.screen.Bounds;
            SetWindowPos(new System.Windows.Interop.WindowInteropHelper(popup).Handle, IntPtr.Zero,
                         b.Left + b.Width / 2 - 170, b.Top + b.Height / 2 - 56, 0, 0, 0x15);
            Fade(popup, 0, 1, 180);
            var timer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(2.8) };
            timer.Tick += delegate
            {
                timer.Stop();
                Fade(popup, 1, 0, 200, () => popup.Close());
            };
            timer.Start();
        }
    }
    void Error(Exception e)
    {
        MessageBox.Show(w, e.Message, appName, MessageBoxButton.OK, MessageBoxImage.Warning);
    }
    void Show()
    {
        if (refresh)
            Render();
        w.Show();
        w.WindowState = WindowState.Normal;
        w.Activate();
    }
    static Drawing.Icon LoadTrayIcon()
    {
        try
        {
            var stream = System.Reflection.Assembly.GetExecutingAssembly().GetManifestResourceStream("MWallpaperTray.ico");
            if (stream != null)
                return new Drawing.Icon(stream);
        }
        catch
        {
        }
        return Drawing.Icon.ExtractAssociatedIcon(exe);
    }
    void Start(string[] args)
    {
        trace = args.Contains("/trace");
        check = args.Contains("/check");
        w = (Window)System.Windows.Markup.XamlReader.Load(
            System.Reflection.Assembly.GetExecutingAssembly().GetManifestResourceStream("Main.xaml"));
        UI<Button>("Minimize").Click += delegate
        {
            w.WindowState = WindowState.Minimized;
        };
        UI<Button>("Maximize").Click += delegate
        {
            w.WindowState = w.WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;
        };
        UI<Button>("CloseWindow").Click += delegate
        {
            w.Close();
        };
        w.StateChanged += delegate
        {
            bool full = w.WindowState == WindowState.Maximized;
            UI<Grid>("Root").Margin = new Thickness(full ? 7 : 0);
            UI<Button>("Maximize").Content = full ? "\uE923" : "\uE922";
            Accessible(UI<Button>("Maximize"), full ? "Restore" : "Maximize");
        };
        w.SourceInitialized += delegate
        {
            int dark = 1, rounded = 2, background = 0x161414;
            var handle = new System.Windows.Interop.WindowInteropHelper(w).Handle;
            DwmSetWindowAttribute(handle, 20, ref dark, 4);
            DwmSetWindowAttribute(handle, 33, ref rounded, 4);
            DwmSetWindowAttribute(handle, 35, ref background, 4);
        };
        UI<Button>("Collapse").Click += delegate
        {
            ToggleSidebar();
        };
        UI<Button>("Expand").Click += delegate
        {
            ToggleSidebar();
        };
        ids = Desktops();
        current = Active() ?? ids.FirstOrDefault();
        if (!ids.Contains(current))
            throw new Exception("Could not detect Windows virtual desktops.");
        selected = current;
        Detect();
        string legacyFile = Path.Combine(legacyFolder, "Profile.xml");
        if (File.Exists(file))
            using (var f = File.OpenRead(file)) saved = (List<Choice>)xml.Deserialize(f);
        else if (File.Exists(legacyFile))
            using (var f = File.OpenRead(legacyFile)) saved = (List<Choice>)xml.Deserialize(f);
        Reset();
        if (check)
        {
            w.Measure(new Size(w.Width, w.Height));
            w.Arrange(new Rect(0, 0, w.Width, w.Height));
            w.UpdateLayout();
            if (args.Contains("/preview"))
            {
                var samples = new[] { @"ThemeC\img28.jpg", @"ThemeC\img29.jpg", @"ThemeC\img31.jpg" };
                string web =
                    Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows), @"Web\Wallpaper");
                for (int i = 0; i < draft.Count; i++)
                    draft[i].value = Path.Combine(web, samples[i % 3]);
                Render();
                w.Opacity = 0;
                w.ShowActivated = false;
                w.ShowInTaskbar = false;
                Status("All changes saved");
                w.Show();
                foreach (int width in new[] { 980, 730 })
                {
                    w.Width = width;
                    w.Height = width == 730 ? 440 : 600;
                    w.Measure(new Size(width, w.Height));
                    w.Arrange(new Rect(0, 0, width, w.Height));
                    w.UpdateLayout();
                    Resize();
                    w.UpdateLayout();
                    ArrangeMap();
                    w.UpdateLayout();
                    var root = (FrameworkElement)w.Content;
                    var bitmap = new RenderTargetBitmap(width, (int)w.Height, 96, 96, PixelFormats.Pbgra32);
                    bitmap.Render(root);
                    var png = new PngBitmapEncoder();
                    png.Frames.Add(BitmapFrame.Create(bitmap));
                    using (var output = File.Create("preview" + width + ".png")) png.Save(output);
                }
            }
            Reset();
            SelectDisplay(displays.Last());
            string original = FocusedChoice().value;
            Change(FocusedChoice(), "#283144");
            if (!dirty || UI<DockPanel>("Pending").Visibility != Visibility.Visible || !UI<Button>("Save").IsEnabled)
                throw new Exception("Draft");
            Reset();
            if (dirty || FocusedChoice().value != original)
                throw new Exception("Discard");
            string report = ids.Count + " Desktops, " + displays.Count + " displays, " + draft.Count + " choices\n" +
                            String.Join("\n", displays.Select(d => d.name + " " + d.screen.Bounds));
            using (var ms = new MemoryStream())
            {
                xml.Serialize(ms, draft);
                ms.Position = 0;
                if (((List<Choice>)xml.Deserialize(ms)).Count != draft.Count)
                    throw new Exception("XML");
            }
            foreach (var id in ids)
            {
                selected = id;
                Render();
                if (UI<Canvas>("Map").Children.Count != displays.Count)
                    throw new Exception("Cards");
            }
            folder = Path.Combine(Path.GetTempPath(), "MWallpaper-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(folder);
            try
            {
                var actual = new Dictionary<string, string>();
                int index = 0;
                foreach (var c in draft)
                {
                    string hex = "#" + (index++).ToString("X6");
                    c.value = index % 2 == 0 ? Resolve(hex) : hex;
                }
                saved = draft.Select(c => c.Copy()).ToList();
                foreach (var desk in ids)
                {
                    current = selected = desk;
                    Render();
                    ApplyChoices(true, () => true, k => null, (k, v) => actual[k] = v);
                    foreach (var d in displays)
                    {
                        var choice = draft.Single(c => c.desktop == desk && c.monitor == d.id);
                        if (actual[d.id] != Resolve(choice.value))
                            throw new Exception("Mapping");
                        using (var bmp = new Drawing.Bitmap(actual[d.id]))
                        {
                            if ((bmp.GetPixel(0, 0).ToArgb() & 0xffffff) != draft.IndexOf(choice))
                                throw new Exception("Color");
                        }
                    }
                    ApplyChoices(false, () => true, k => actual[k],
                                 (k, v) => { throw new Exception("Unnecessary write"); });
                    ApplyChoices(true, () => false, k => null,
                                 (k, v) => { throw new Exception("Wrong desktop"); });
                }
                if (displays.Count > 1 && displays.Count == Forms.Screen.AllScreens.Length)
                {
                    foreach (var c in saved)
                        c.value = "#000000";
                    int count = 0;
                    check = false;
                    try
                    {
                        ApplyChoices(false, () => true, k => null,
                                     (k, v) =>
                                     {
                                         if (k != null)
                                             throw new Exception("Monitor");
                                         count++;
                                     });
                        if (count != 1)
                            throw new Exception("Batch");
                    }
                    finally
                    {
                        check = true;
                    }
                }
                report += "\nOK: simulated switches, PNG colors, image paths, XML, UI";
            }
            finally
            {
                foreach (string png in Directory.GetFiles(folder, "*.png"))
                    File.Delete(png);
                Directory.Delete(folder);
            }
            File.WriteAllText("check.txt", report);
            return;
        }
        UI<Button>("Image").Click += delegate
        {
            Pick(FocusedChoice());
        };
        UI<Button>("Color").Click += delegate
        {
            ColorFor(FocusedChoice());
        };
        UI<Button>("Identify").Click += delegate
        {
            Identify();
        };
        UI<Button>("Save").Click += delegate
        {
            Commit();
        };
        UI<Button>("Cancel").Click += delegate
        {
            Reset();
            Status("Discarded");
        };
        var startup = UI<CheckBox>("Startup");
        startup.IsChecked = Read(@"HKEY_CURRENT_USER\" + run, appName) == autoCommand;
        startup.Click += delegate
        {
            try
            {
                using (var key = Registry.CurrentUser.CreateSubKey(run))
                {
                    if (startup.IsChecked == true)
                        key.SetValue(appName, autoCommand);
                    else
                        key.DeleteValue(appName, false);
                }
            }
            catch (Exception e)
            {
                startup.IsChecked = !startup.IsChecked;
                Error(e);
            }
        };
        tray = new Forms.NotifyIcon { Icon = LoadTrayIcon(), Text = appName };
        var menu = new Forms.ContextMenuStrip();
        menu.Items.Add("Open " + appName, null, delegate { Show(); });
        menu.Items.Add("Exit", null, delegate {
            if (dirty && MessageBox.Show("Discard unsaved changes?", appName,
                                         MessageBoxButton.YesNo) != MessageBoxResult.Yes)
                return;
            exit = true;
            Application.Current.Shutdown();
        });
        tray.ContextMenuStrip = menu;
        tray.DoubleClick += delegate
        {
            Show();
        };
        tray.Visible = true;
        w.Closing += (s, e) =>
        {
            if (!exit)
            {
                e.Cancel = true;
                w.Hide();
                ReleasePreviewResources();
            }
        };
        w.SizeChanged += delegate
        {
            Resize();
        };
        UI<Canvas>("Map").SizeChanged += delegate
        {
            ArrangeMap();
        };
        UI<ListBox>("Tabs").SelectionChanged += delegate
        {
            int index = UI<ListBox>("Tabs").SelectedIndex;
            if (syncing || index < 0 || index >= ids.Count)
                return;
            selected = ids[index];
            Render();
            if (w.IsVisible && !check)
                Fade(UI<Canvas>("Map"), 0.65, 1, 180);
        };
        w.PreviewKeyDown += (s, e) =>
        {
            if (e.Key == System.Windows.Input.Key.S &&
                System.Windows.Input.Keyboard.Modifiers ==
                    (System.Windows.Input.ModifierKeys.Control | System.Windows.Input.ModifierKeys.Shift))
            {
                ToggleSidebar();
                e.Handled = true;
                return;
            }
            if (System.Windows.Input.Keyboard.Modifiers != System.Windows.Input.ModifierKeys.Control)
                return;
            if (e.Key == System.Windows.Input.Key.S && UI<Button>("Save").IsEnabled)
            {
                e.Handled = true;
                Commit();
            }
            int n = (int)e.Key - (int)System.Windows.Input.Key.D1;
            if (n >= 0 && n < Math.Min(ids.Count, 9))
            {
                e.Handled = true;
                UI<ListBox>("Tabs").SelectedIndex = n;
            }
        };
        Status("");

        verify.Tick += delegate
        {
            Tick(false, 0);
        };
        w.StateChanged += delegate
        {
            if (refresh && w.WindowState != WindowState.Minimized)
                Render();
        };
        EventHandler onDisplayChange = delegate
        {
            w.Dispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() => Tick(true, 0)));
        };
        SystemEvents.DisplaySettingsChanged += onDisplayChange;
        var watcher = new System.Threading.Thread(Watch) { IsBackground = true, Name = "Desktop notifications" };
        watcher.Start();
        BeginApply(false);
        if (!args.Contains("/tray"))
            Show();
        else
            ReleasePreviewResources();
        try
        {
            Application.Current.Run();
        }
        finally
        {
            SystemEvents.DisplaySettingsChanged -= onDisplayChange;
            Disconnect();
            tray.Dispose();
        }
    }
    [STAThread]
    static int Main(string[] args)
    {
        try
        {
            if (!args.Contains("/check"))
            {
                bool first;
                mutex = new System.Threading.Mutex(true, @"Local\MWallpaper_App", out first);
                activate = new System.Threading.EventWaitHandle(false, System.Threading.EventResetMode.AutoReset,
                                                                @"Local\MWallpaper_Show");
                if (!first)
                {
                    activate.Set();
                    return 0;
                }
            }
            new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
            new Program().Start(args);
            GC.KeepAlive(mutex);
            return 0;
        }
        catch (Exception e)
        {
            if (args.Contains("/check"))
                File.WriteAllText("check.txt", e.ToString());
            else
                MessageBox.Show(e.Message, appName);
            return 1;
        }
    }
}
