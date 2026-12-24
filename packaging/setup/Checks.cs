using System;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using WixToolset.BootstrapperApplicationApi;

namespace Kiln.Setup
{
    // Test build only. No Burn engine or installer is started.
    internal static class Checks
    {
        private static void Require(bool ok, string test)
        {
            if (!ok) throw new InvalidOperationException(test);
        }

        private static void Capture(SetupWindow page, string directory, string name)
        {
            var content = (FrameworkElement)page.View.Content;
            content.Measure(new Size(page.View.Width, Double.PositiveInfinity));
            content.Arrange(new Rect(0, 0, page.View.Width, content.DesiredSize.Height));
            content.UpdateLayout();
            var image = new RenderTargetBitmap((int)page.View.Width, (int)Math.Ceiling(content.ActualHeight),
                                               96, 96, PixelFormats.Pbgra32);
            var ground = new DrawingVisual();
            using (var dc = ground.RenderOpen())
                dc.DrawRectangle((Brush)page.View.Resources["Ground"], null, new Rect(0,0,image.Width,image.Height));
            image.Render(ground);
            image.Render(content);
            var encoder = new PngBitmapEncoder();
            encoder.Frames.Add(BitmapFrame.Create(image));
            using (var file = File.Create(Path.Combine(directory, name + ".png"))) encoder.Save(file);
        }

        [STAThread]
        private static void Main(string[] args)
        {
            string directory = args[0];
            Directory.CreateDirectory(directory);
            Require(Theme.Read(new StringReader("theme = \"nord\" # test")) == "nord", "saved theme");
            Require(Theme.Read(new StringReader("[other]\ntheme = 'dark'")) == "system", "scope");
            Require(SetupWindow.Text("License").Contains("GNU GENERAL PUBLIC LICENSE"), "license");
            Require(SetupWindow.Text("Notice").Contains("MS-RL"), "notice");
            var state = new Installation();
            Require(state.Check(LaunchAction.Install) == 0, "fresh install");
            Require(state.Check(LaunchAction.Uninstall) == 1605, "absent uninstall");
            state.Related("0.1.0");
            Require(state.Previous == "0.1.0" && state.Check(LaunchAction.Install) == 0, "old MSI");
            state.Related("0.2.1.0");
            state.Related("0.2.0");
            Require(state.Previous == "0.2.1", "most recent previous version regardless of detection order");
            state.Related(SetupWindow.Version + ".0");
            Require(state.Check(LaunchAction.Install) == 1638, "same MSI");
            Require(state.Check(LaunchAction.Repair) == 1638, "unowned repair");
            state.Registered = true;
            Require(state.Check(LaunchAction.Repair) == 0, "repair");
            state.Related("99.0.0");
            Require(state.Check(LaunchAction.Install) == 1638, "newer MSI");
            Require(state.Check(LaunchAction.Uninstall) == 0, "stale registration");
            var newer = new Installation();
            newer.Related("100.0.0");
            Require(newer.Check(LaunchAction.Install) == 1638, "newer bundle");
            var page = new SetupWindow("dark");
            var chosen = LaunchAction.Unknown;
            page.Start = a => chosen = a;
            page.Ready(state.Previous, false);
            Require(page.Get<TextBlock>("Heading").Text == "Update Kiln 0.2.1 to " + SetupWindow.Version,
                    "upgrade heading");
            Capture(page, directory, "update");
            page.Get<Button>("Primary").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Require(chosen == LaunchAction.Install, "update button");
            page.Ready(null, true);
            Capture(page, directory, "maintenance");
            page.Get<Button>("Remove").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Require(chosen == LaunchAction.Install, "uninstall needs confirmation");
            page.Get<Button>("Primary").RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
            Require(chosen == LaunchAction.Uninstall, "uninstall confirmed");
            page.Working(LaunchAction.Install, true);
            var percent = page.Get<TextBlock>("Percent");
            var stage = page.Get<TextBlock>("Stage");
            var bar = page.Get<ProgressBar>("Progress");
            page.Progress(50);
            Require(!percent.Text.Contains("%"), "no percentage for cached files");
            page.PackageBegin(true, ActionState.Install);
            page.Progress(0);
            page.RefreshProgress(TimeSpan.FromSeconds(120), false);
            Require(!bar.IsIndeterminate && bar.Visibility == Visibility.Hidden && percent.Text == "2:00 elapsed",
                    "reduced motion still shows the clock");
            page.RefreshProgress(TimeSpan.FromSeconds(121), true);
            Require(stage.Text.Contains("check the installer") && percent.Text == "2:01 elapsed", "long MSI check");
            Require(bar.IsIndeterminate && bar.Visibility == Visibility.Visible, "no static waiting bar");
            Capture(page, directory, "checking");
            page.Progress(63);
            Require(!bar.IsIndeterminate && bar.Value == 63 && percent.Text == "63%", "measured progress");
            Capture(page, directory, "progress");
            page.Progress(63);
            page.RefreshProgress(TimeSpan.FromSeconds(130));
            Require(!percent.Text.Contains("%") && !stage.Text.Contains("check the installer"), "stalled progress");
            page.Progress(64);
            Require(percent.Text == "64%", "progress resumes");
            page.Progress(100);
            Require(stage.Text.Contains("Finishing") && !percent.Text.Contains("%"), "await apply result");
            page.PackageBegin(false, ActionState.Uninstall);
            page.Progress(85);
            Require(stage.Text.Contains("Undoing") && !percent.Text.Contains("%"), "rollback");
            page.PackageComplete(-1);
            page.InUse(LaunchAction.Install);
            Require(!bar.IsIndeterminate && page.Get<StackPanel>("Meter").Visibility == Visibility.Collapsed,
                    "stop activity on exit");
            page.Working(LaunchAction.Uninstall, false);
            page.PackageBegin(true, ActionState.Uninstall);
            page.RefreshProgress(TimeSpan.FromSeconds(10));
            Require(!stage.Text.Contains("check the installer"), "uninstall status");
            page.InUse(LaunchAction.Install);
            Capture(page, directory, "in-use");
            page.Success(delegate { });
            Capture(page, directory, "ready");
            foreach (var theme in new[] { "light", "dark", "dracula", "gruvbox", "monokai", "nord",
                                         "solarized-dark", "solarized-light", "system" })
            {
                page = new SetupWindow(theme);
                page.Ready(null, false);
                Capture(page, directory, theme);
            }
            Console.WriteLine("Passed: setup detection, routing, consent, themes and embedded resources.");
        }
    }
}
