using System;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Security.Principal;
using System.Windows.Interop;
using System.Windows.Threading;
using WixToolset.BootstrapperApplicationApi;

namespace Kiln.Setup
{
    // The first two Kiln releases used only an MSI. Burn registration alone
    // tells us neither the installed version nor who owns maintenance.
    internal sealed class Installation
    {
        internal bool Registered, Newer, Same;
        private Version previous;
        internal string Previous { get { return previous == null ? null : previous.ToString(); } }
        private Version legacyBundle;
        internal string LegacyBundle { get { return legacyBundle == null ? null : legacyBundle.ToString(); } }

        internal void Related(string version, bool bundle = false)
        {
            Version incoming, found;
            if (!Version.TryParse(SetupWindow.Version, out incoming) ||
                !Version.TryParse(version, out found) || found.Build < 0)
            {
                Newer = true; // Unknown version: fail closed.
                return;
            }
            var release = new Version(found.Major, found.Minor, found.Build);
            int order = release.CompareTo(incoming);
            if (order > 0 || (order == 0 && found.Revision > 0)) Newer = true;
            else if (order == 0)
            {
                Same = true;
            }
            else
            {
                // Burn reports bundles and MSIs independently, in either order.
                if (previous == null || release > previous) previous = release;
                // Only these cached bootstrapper versions fail during embedded
                // removal. The standalone MSIs have no such limitation.
                if (bundle && release.Major == 0 && release.Minor == 2 &&
                    (release.Build == 1 || release.Build == 2) &&
                    (legacyBundle == null || release < legacyBundle))
                    legacyBundle = release;
            }
        }

        internal int Check(LaunchAction action)
        {
            if (action == LaunchAction.Uninstall && Registered) return 0;
            if (Newer) return 1638;
            // Don't register a second Installed Apps entry for the same MSI.
            if (!Registered && Same) return 1638;
            // Never let Burn silently chain a known-broken uninstaller. Burn
            // considers that package non-vital and would report success.
            if (action == LaunchAction.Install)
                return !Registered && LegacyBundle != null ? 1638 : 0;
            if (action == LaunchAction.Repair || action == LaunchAction.Modify ||
                action == LaunchAction.Uninstall) return Registered ? 0 : 1605;
            return 87;
        }
    }

    internal sealed class Setup : BootstrapperApplication
    {
        private IBootstrapperCommand command;
        private Installation installed;
        private bool rechecking;
        private Dispatcher ui;
        private SetupWindow window;
        // Burn requires a valid parent HWND even for embedded and quiet maintenance.
        private HwndSource silentOwner;
        private IntPtr handle;
        private LaunchAction action;
        private int result = 1602;
        private bool finished, applying, locked, removingPackage;

        // Burn initializes COM on the main thread. Run() has its own STA for WPF.
        [MTAThread]
        private static void Main() { ManagedBootstrapperApplication.Run(new Setup()); }

        protected override void OnCreate(CreateEventArgs args)
        {
            base.OnCreate(args);
            command = args.Command;
        }

        protected override void Run()
        {
            ui = Dispatcher.CurrentDispatcher;
            // A recheck must forget both the old bundle and its MSI.
            DetectBegin += (s, e) => installed = new Installation {
                Registered = e.RegistrationType != RegistrationType.None
            };
            DetectRelatedMsiPackage += (s, e) => {
                if (e.PackageId != "KilnMsi") return;
                installed.Newer |= e.Operation == RelatedOperation.Downgrade;
                installed.Related(e.Version);
            };
            DetectRelatedBundle += (s, e) => {
                if (e.RelationType == RelationType.Upgrade) installed.Related(e.Version, bundle: true);
            };
            DetectPackageComplete += (s, e) => {
                if (e.PackageId != "KilnMsi") return;
                installed.Same |= e.State == PackageState.Present;
                installed.Newer |= e.State == PackageState.Superseded || e.State == PackageState.Obsolete;
            };
            DetectComplete += (s, e) => Post(() => Detected(e.Status));
            PlannedPackage += (s, e) => {
                removingPackage = e.Execute == ActionState.Uninstall;
            };
            PlanComplete += (s, e) => Post(() => {
                if (e.Status < 0) { Failure(e.Status); return; }
                if (installed.Newer && removingPackage) { Failure(1638); return; }
                if (Running()) { locked = true; Failure(1618); return; }
                engine.Apply(handle);
            });
            // Burn's overall ticks count caching the MSI as half the job.
            // Only Windows Installer's execution events describe work on Kiln.
            ExecutePackageBegin += (s, e) => {
                if (window != null && e.PackageId == "KilnMsi")
                    Post(() => window.PackageBegin(e.ShouldExecute, e.Action));
            };
            ExecuteProgress += (s, e) => {
                if (window != null && e.PackageId == "KilnMsi")
                    Post(() => window.Progress(e.ProgressPercentage));
            };
            ExecutePackageComplete += (s, e) => {
                if (window != null && e.PackageId == "KilnMsi")
                    Post(() => window.PackageComplete(e.Status));
            };
            ExecuteFilesInUse += (s, e) => {
                // Never approve Restart Manager closing a conversion or a save.
                locked = true;
                e.Result = Result.Cancel;
            };
            ApplyComplete += (s, e) => {
                e.Action = BOOTSTRAPPER_APPLYCOMPLETE_ACTION.None;
                Post(() => Complete(e.Status, e.Restart));
            };
            Post(Begin);
            Dispatcher.Run();
            engine.Quit(result);
        }

        private void Post(Action callback)
        {
            ui.BeginInvoke(new Action(() => {
                if (finished) return;
                try { callback(); }
                catch (Exception ex)
                {
                    engine.Log(LogLevel.Error, "Kiln Setup: " + ex.Message);
                    result = 1603;
                    Exit();
                }
            }));
        }

        internal static HwndSource CreateSilentOwner()
        {
            return new HwndSource(new HwndSourceParameters("Kiln Setup")
            {
                WindowStyle = unchecked((int)0x80000000), // WS_POPUP, never shown
                Width = 1, Height = 1
            });
        }

        private void Begin()
        {
            if (command.Display == Display.Full)
            {
                window = new SetupWindow(Theme.Current()) { Close = Exit, Start = Start };
                handle = window.Show();
            }
            else
            {
                silentOwner = CreateSilentOwner();
                handle = silentOwner.Handle;
            }
            engine.CloseSplashScreen();
            if (command.Action == LaunchAction.Help)
                End(0, "Kiln Setup", "Run Setup to install or update Kiln. Use /repair or /uninstall for maintenance. Add /quiet for unattended setup.");
            else engine.Detect(handle);
        }

        private void Detected(int status)
        {
            if (status < 0) { Failure(status); return; }
            int code = installed.Check(command.Action);
            engine.Log(LogLevel.Standard, String.Format(
                "Kiln detection: registered={0}, previous={1}, same={2}, newer={3}, action={4}, check={5}",
                installed.Registered, installed.Previous, installed.Same, installed.Newer, command.Action, code));
            if (code == 1638 && !installed.Newer)
            {
                if (installed.LegacyBundle != null && !installed.Same)
                {
                    engine.Log(LogLevel.Standard, "Uninstall Kiln " + installed.LegacyBundle +
                        " in Windows Settings > Apps before installing this version.");
                    if (window == null) { result = code; Exit(); return; }
                    window.Migrate(installed.LegacyBundle, rechecking, () => {
                        rechecking = true;
                        Post(() => engine.Detect(handle));
                    });
                    return;
                }
                End(code, "Kiln " + SetupWindow.Version + " is already installed",
                    "Use the original installer or Windows Settings > Apps to manage this copy.");
                return;
            }
            if (code != 0) { Failure(code); return; }
            if (window == null)
            {
                if (command.Action == LaunchAction.Modify) { Failure(87); return; }
                Start(command.Action);
            }
            else if (command.Action == LaunchAction.Uninstall) window.Remove(false);
            else window.Ready(installed.Previous, installed.Registered);
        }

        private static bool Running()
        {
            foreach (string name in new[] { "kiln-app", "kiln", "ffmpeg", "ffprobe" })
            {
                foreach (var process in Process.GetProcessesByName(name))
                using (process)
                {
                    try
                    {
                        if (process.MainModule.FileName.StartsWith(SetupWindow.Folder + @"\", StringComparison.OrdinalIgnoreCase))
                            return true;
                    }
                    catch (InvalidOperationException) { } // Process just exited.
                    catch (Win32Exception) { if (name.StartsWith("kiln")) return true; }
                }
            }
            return false;
        }

        private void Start(LaunchAction requested)
        {
            if (finished || applying) return;
            int code = installed.Check(requested);
            if (code != 0) { Failure(code); return; }
            if (Running())
            {
                if (window != null) window.InUse(requested);
                else { locked = true; Failure(1618); }
                return;
            }
            action = requested;
            applying = true;
            if (window != null) window.Working(action, installed.Previous != null);
            Post(() => engine.Plan(action));
        }

        private void Complete(int status, ApplyRestart restart)
        {
            applying = false;
            if (status < 0) { Failure(status); return; }
            if (restart != ApplyRestart.None)
                End(restart == ApplyRestart.RestartInitiated ? 1641 : 3010, "Restart required",
                    "Restart Windows to finish setup.");
            else if (action == LaunchAction.Uninstall)
                End(0, removingPackage ? "Kiln was uninstalled" : "Setup removed",
                    removingPackage ? "Your files and settings are still on this PC." :
                    "The Kiln application was not removed by this installer.");
            else if (action == LaunchAction.Repair)
                End(0, "Kiln was repaired", "Open Kiln from the Start menu.");
            else if (window == null || !File.Exists(SetupWindow.Program) ||
                     new WindowsPrincipal(WindowsIdentity.GetCurrent()).IsInRole(WindowsBuiltInRole.Administrator))
                End(0, "Kiln is ready", "Open Kiln from the Start menu.");
            else
            {
                result = 0;
                window.Success(() => {
                    try
                    {
                        Process.Start(new ProcessStartInfo(SetupWindow.Program) {
                            UseShellExecute = false, WorkingDirectory = SetupWindow.Folder });
                        Exit();
                    }
                    catch (Win32Exception) { End(0, "Kiln is installed", "Open Kiln from the Start menu."); }
                });
            }
        }

        private void Failure(int status)
        {
            int code = (status & 0xffff0000) == 0x80070000 ? status & 0xffff : status;
            if (code == 1638) End(code, "A newer Kiln is installed", "Keep the installed version or get a newer installer.");
            else if (code == 1605) End(code, "Kiln isn’t installed", "Run Setup without maintenance options to install Kiln.");
            else if (locked) End(code, "Kiln files are in use", "Finish any conversions, quit Kiln and run Setup again.");
            else if (code == 1618) End(code, "Another installation is running", "Wait for it to finish, then run Setup again.");
            else if (code == 1602 || code == 1223) End(code, "Setup canceled", "Run Setup again when you’re ready.");
            else End(code, "Setup couldn’t finish", "Run Setup again. Error 0x" + status.ToString("X8") + ".");
        }

        private void End(int status, string heading, string detail)
        {
            result = status;
            if (window == null) Exit();
            else window.Message(heading, detail);
        }

        private void Exit()
        {
            if (finished) return;
            finished = true;
            if (window != null && window.View.IsVisible) window.View.Hide();
            if (silentOwner != null) silentOwner.Dispose();
            ui.BeginInvokeShutdown(DispatcherPriority.Normal);
        }
    }
}
