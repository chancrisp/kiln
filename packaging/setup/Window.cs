using System;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Threading;
using WixToolset.BootstrapperApplicationApi;

namespace Kiln.Setup
{
    internal sealed class SetupWindow
    {
        internal readonly Window View;
        internal static readonly string Version = Assembly.GetExecutingAssembly().GetName().Version.ToString(3);
        internal static readonly string Folder = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "Kiln");
        internal static readonly string Program = Path.Combine(Folder, "kiln-app.exe");
        internal Action Close;
        internal Action<LaunchAction> Start;
        private Action primary, back;
        private bool busy;
        private readonly Stopwatch elapsed = new Stopwatch();
        private readonly DispatcherTimer timer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1) };
        private bool executing, checking;
        private int reported;
        private TimeSpan lastChange;

        internal T Get<T>(string name) where T : FrameworkElement { return (T)View.FindName(name); }
        private Button Button(string name) { return Get<Button>(name); }
        private void Visible(string name, bool show)
        {
            Get<FrameworkElement>(name).Visibility = show ? Visibility.Visible : Visibility.Collapsed;
        }

        internal SetupWindow(string theme)
        {
            using (var file = Assembly.GetExecutingAssembly().GetManifestResourceStream("Window"))
                View = (Window)XamlReader.Load(file);
            Theme.Apply(View, theme);
            timer.Tick += delegate { RefreshProgress(elapsed.Elapsed); };
            Get<TextBlock>("Version").Text = Version;
            Get<TextBlock>("Path").Text = Folder;
            Button("Terms").Click += delegate { Notices(theme); };
            Button("Primary").Click += delegate { if (primary != null) primary(); };
            Button("Back").Click += delegate { back(); };
            Button("Dismiss").Click += delegate { Close(); };
            Button("Remove").Click += delegate { Remove(true); };
            Button("Apps").Click += delegate {
                try
                {
                    Process.Start(new ProcessStartInfo("ms-settings:appsfeatures") { UseShellExecute = true });
                    Button("Primary").Focus();
                }
                catch (System.ComponentModel.Win32Exception)
                {
                    Get<TextBlock>("Heading").Text = "Open Windows Settings > Apps manually";
                }
            };
            View.Closing += (s, e) => { e.Cancel = busy; };
            View.Closed += delegate { Close(); };
            View.PreviewKeyDown += (s, e) => {
                if (e.Key != Key.Escape || busy) return;
                e.Handled = true;
                back();
            };
            Page("Checking for Kiln…", "", null, null);
        }

        internal IntPtr Show()
        {
            View.Show();
            return new WindowInteropHelper(View).Handle;
        }

        private void Page(string heading, string detail, string label, Action next,
                          bool location = false, bool maintenance = false, bool progress = false,
                          bool migration = false)
        {
            busy = progress;
            if (!busy)
            {
                timer.Stop();
                elapsed.Stop();
                Get<ProgressBar>("Progress").IsIndeterminate = false;
            }
            Get<TextBlock>("Heading").Text = heading;
            Get<TextBlock>("Detail").Text = detail;
            Visible("Detail", detail.Length > 0);
            Visible("Location", location);
            Visible("Meter", progress);
            Visible("Terms", !progress);
            Visible("Remove", maintenance);
            Visible("Apps", migration);
            Visible("Primary", label != null);
            Visible("Back", !progress && label != "_Close");
            Button("Dismiss").IsEnabled = !busy;
            Button("Back").Content = "_Cancel";
            Button("Primary").Content = label;
            primary = next;
            back = () => Close();
            if (label != null) Button("Primary").Focus();
        }

        internal void Migrate(string version, bool rechecking, Action detect)
        {
            string name = "Kiln " + version;
            Page(rechecking ? name + " is still installed" : "Uninstall " + name + " first",
                 "Finish any conversions and quit Kiln.\n" +
                 "In Windows Settings > Apps, uninstall " + name + ".\n" +
                 "When it finishes, return here and select Check again.\n\n" +
                 "Your settings and saved workflows will stay in place.",
                 "Check _again", () => {
                     Page("Checking for Kiln…", "", null, null);
                     detect();
                 }, migration: true);
            if (!rechecking) Button("Apps").Focus();
        }

        internal void Ready(string previous, bool maintenance)
        {
            if (maintenance)
                Page("Manage Kiln", "Repair the installed files or remove Kiln from this PC.",
                     "_Repair", () => Start(LaunchAction.Repair), true, true);
            else if (previous != null)
                Page("Update Kiln " + previous + " to " + Version,
                     "Your settings and saved workflows will stay in place.",
                     "_Update Kiln", () => Start(LaunchAction.Install), true);
            else
                Page("Install Kiln", "Install for everyone on this PC and add Kiln to the Start menu and Open with.",
                     "_Install Kiln", () => Start(LaunchAction.Install), true);
        }

        internal void Remove(bool canGoBack)
        {
            Page("Uninstall Kiln?", "Your files, settings and saved workflows will stay on this PC.",
                 "_Uninstall Kiln", () => Start(LaunchAction.Uninstall));
            if (canGoBack)
            {
                Button("Back").Content = "_Back";
                back = () => Ready(null, true);
            }
            Button("Back").Focus();
        }

        internal void InUse(LaunchAction action)
        {
            Page("Kiln is still running",
                 "Finish any conversions, then quit Kiln. If it’s in the system tray, right-click its icon and choose Quit Kiln.",
                 "_Try again", () => Start(action));
        }

        internal void Working(LaunchAction action, bool upgrade)
        {
            string title = action == LaunchAction.Uninstall ? "Removing Kiln…" :
                action == LaunchAction.Repair ? "Repairing Kiln…" : upgrade ? "Updating Kiln…" : "Installing Kiln…";
            Page(title, "", null, null, progress: true);
            elapsed.Restart();
            Wait("Preparing setup…");
            timer.Start();
        }

        private void Wait(string stage)
        {
            executing = checking = false;
            reported = 0;
            lastChange = elapsed.Elapsed;
            Get<TextBlock>("Stage").Text = stage;
            RefreshProgress(elapsed.Elapsed);
        }

        internal void PackageBegin(bool forward, ActionState action)
        {
            if (!busy) return;
            Wait(forward ? "Waiting for Windows Installer…" : "Undoing changes…");
            executing = forward;
            checking = forward && action == ActionState.Install;
        }

        internal void PackageComplete(int status)
        {
            if (busy) Wait(status < 0 ? "Checking setup status…" : "Finishing setup…");
        }

        internal void Progress(int percent)
        {
            if (!busy || !executing || percent <= reported || percent > 100) return;
            if (percent == 100) { Wait("Finishing setup…"); return; }
            reported = percent;
            lastChange = elapsed.Elapsed;
            RefreshProgress(lastChange);
        }

        // Never invent a percentage from time. A repeated MSI tick does not
        // count as progress. Keep the clock live even with animations off.
        internal void RefreshProgress(TimeSpan now, bool? animate = null)
        {
            if (!busy) return;
            bool waiting = now - lastChange >= TimeSpan.FromSeconds(5);
            bool measured = reported > 0 && !waiting;
            var bar = Get<ProgressBar>("Progress");
            var stage = Get<TextBlock>("Stage");
            var label = Get<TextBlock>("Percent");
            bar.IsIndeterminate = !measured && (animate ?? SystemParameters.ClientAreaAnimation);
            bar.Visibility = measured || bar.IsIndeterminate ? Visibility.Visible : Visibility.Hidden;
            if (measured)
            {
                stage.Text = "Windows Installer";
                bar.Value = reported;
                label.Text = reported + "%";
            }
            else
            {
                if (executing && waiting)
                    stage.Text = checking && reported == 0
                        ? "Windows may take a few minutes to check the installer."
                        : "Waiting for Windows Installer…";
                label.Text = String.Format("{0}:{1:00} elapsed", (int)now.TotalMinutes, now.Seconds);
            }
        }

        internal void Message(string title, string detail)
        {
            Page(title, detail, "_Close", () => Close());
        }

        internal void Success(Action launch)
        {
            Page("Kiln is ready", "You can also open Kiln from the Start menu.", "_Open Kiln", launch);
            Button("Back").Content = "_Close";
        }

        internal static string Text(string resource)
        {
            using (var reader = new StreamReader(Assembly.GetExecutingAssembly().GetManifestResourceStream(resource)))
                return reader.ReadToEnd();
        }

        private void Notices(string theme)
        {
            var pane = new Window { Title = "Kiln • License and notices", Owner = View,
                Width = Math.Min(690, SystemParameters.WorkArea.Width),
                Height = Math.Min(620, SystemParameters.WorkArea.Height),
                WindowStartupLocation = WindowStartupLocation.CenterOwner };
            Theme.Apply(pane, theme);
            var text = new TextBox { IsReadOnly = true, Padding = new Thickness(20),
                TextWrapping = TextWrapping.Wrap, VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
                FontFamily = new FontFamily("Consolas"), FontSize = 14,
                Text = Text("Notice") + "\r\n\r\n" + Text("License"),
                Background = (Brush)pane.Resources["Ground"], Foreground = (Brush)pane.Resources["Ink"] };
            pane.Content = text;
            pane.KeyDown += (s, e) => { if (e.Key == Key.Escape) pane.Close(); };
            pane.Loaded += delegate { text.Focus(); };
            pane.ShowDialog();
        }
    }
}
