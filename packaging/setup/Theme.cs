using System;
using System.IO;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Media;
using Microsoft.Win32;

namespace Kiln.Setup
{
    // The same roles as kiln-app/src/theme/fluent.rs. Only read the top-level
    // theme setting. Never write a profile or depend on a valid settings file.
    internal static class Theme
    {
        internal static string Read(TextReader reader)
        {
            for (int n = 0; n < 256; n++)
            {
                string line = reader.ReadLine();
                if (line == null || line.TrimStart().StartsWith("[")) break;
                var match = Regex.Match(line, "^\\s*theme\\s*=\\s*[\"']([a-z-]+)[\"']\\s*(?:#.*)?$");
                if (match.Success) return match.Groups[1].Value;
            }
            return "system";
        }

        internal static string Current()
        {
            try
            {
                string path = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
                                           "Kiln", "settings.toml");
                if (File.Exists(path) && new FileInfo(path).Length <= 1024 * 1024)
                    using (var file = File.OpenText(path)) return Read(file);
            }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
            return "system";
        }

        internal static string Palette(string name, bool light)
        {
            switch (name)
            {
                case "dracula": return "21222C 343746 F8F8F2 A4ADCA 50FA7B 21222C";
                case "gruvbox": return "1D2021 3C3836 EBDBB2 BDAE93 8EC07C 1D2021";
                case "monokai": return "1E1F1C 32332B F8F8F2 AAA997 A6E22E 1E1F1C";
                case "nord": return "2B303B 3B4252 ECEFF4 C2C9D6 8FBCBB 2E3440";
                case "solarized-dark": return "00212B 073642 EEE8D5 9AA7A7 2AA198 00212B";
                case "solarized-light": return "EEE8D5 FDF6E3 073642 566C73 217D76 FDF6E3";
                case "light": light = true; break;
                case "dark": light = false; break;
            }
            return light ? "F3F3F3 F9F9F9 1B1B1B 5D5D5D 1F7A5C FAFAFA"
                         : "202020 2C2C2C F5F5F5 C5C5C5 6CCBA8 0B1F18";
        }

        internal static void Apply(FrameworkElement view, string name)
        {
            bool light = !Equals(Registry.GetValue(
                @"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                "AppsUseLightTheme", 1), 0);
            string[] keys = { "Ground", "Panel", "Ink", "Secondary", "Accent", "OnAccent" };
            string[] colors = Palette(name, light).Split(' ');
            Brush[] system = { SystemColors.WindowBrush, SystemColors.WindowBrush,
                SystemColors.WindowTextBrush, SystemColors.WindowTextBrush,
                SystemColors.HighlightBrush, SystemColors.HighlightTextBrush };
            for (int i = 0; i < keys.Length; i++)
                view.Resources[keys[i]] = SystemParameters.HighContrast ? system[i] :
                    new SolidColorBrush((Color)ColorConverter.ConvertFromString("#" + colors[i]));
            view.Resources["Stroke"] = SystemParameters.HighContrast ? SystemColors.WindowTextBrush :
                new SolidColorBrush(Color.FromArgb(40, 128, 128, 128));
        }
    }
}
