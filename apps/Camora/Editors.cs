using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using System.Text.Json.Nodes;

namespace Camora;

public sealed partial class MainPage
{
    static ComboBox Choice(string title, string[] options, string? selected) => new()
    {
        Header = title,
        ItemsSource = options,
        HorizontalAlignment = HorizontalAlignment.Stretch,
        SelectedItem = options.Contains(selected) ? selected : options.FirstOrDefault()
    };

    async void Edit(string key, string? id = null)
    {
        if (key is "routes" or "cameras" && Items("sources").Count == 0)
        {
            Go("sources");
            Error(new InvalidOperationException("Add a source first."));
            return;
        }
        if (key == "routes" && Items("outputs").Count == 0)
        {
            Go("outputs");
            Error(new InvalidOperationException("Add an output first."));
            return;
        }
        var original = id == null ? new JsonObject() : Items(key)[id]!.AsObject();
        string basis = key switch { "sources" => "test-pattern", "outputs" => "test-output", _ => key[..^1] };
        string suggested = basis;
        for (int i = 2; Items(key).ContainsKey(suggested); i++) suggested = basis + "-" + i;
        var identifier = new TextBox { Header = "ID", Text = id ?? suggested, IsReadOnly = id != null, MaxLength = 64 };
        var fields = Stack(identifier);
        fields.Spacing = 12;
        var error = new InfoBar { Severity = InfoBarSeverity.Error };
        Func<object> read;
        if (key is "sources" or "outputs")
            read = TargetFields(fields, original, key == "sources", error);
        else
        {
            var slots = Enumerable.Range(1, 4).Select(i => "windows-" + i)
                .Except(Items("cameras").Where(p => p.Key != id).Select(p => p.Value!["device"]!.ToString())).ToArray();
            if (key == "cameras" && slots.Length == 0) { Error(new InvalidOperationException("All four camera slots are in use.")); return; }
            var source = Choice("Source", Items("sources").Select(x => x.Key).ToArray(), original["source"]?.ToString());
            var used = Items("routes").Where(p => p.Key != id && p.Value!["enabled"]!.GetValue<bool>())
                .Select(p => p.Value!["output"]!.ToString()).ToHashSet();
            var outputs = Items("outputs").Select(x => x.Key).OrderBy(used.Contains).ToArray();
            var target = key == "routes" ? Choice("Output", outputs, original["output"]?.ToString()) :
                Choice("Windows camera slot", slots, original["device"]?.ToString());
            var display = new TextBox { Header = "Display name", PlaceholderText = "Camora Virtual Camera", Text = original["display_name"]?.ToString() ?? "" };
            fields.Children.Add(source);
            fields.Children.Add(target);
            if (key == "cameras") fields.Children.Add(display);
            else
            {
                var hint = Text("", true);
                void Access()
                {
                    var name = (string)target.SelectedItem;
                    hint.Text = (used.Contains(name) ? "Already in use. Pause the other route first. " : "") + Playback(Items("outputs")[name]!);
                }
                target.SelectionChanged += (_, _) => Access();
                Access();
                fields.Children.Add(hint);
            }
            var video = original["video"];
            NumberBox Number(string name, int fallback) => new()
            {
                Header = name,
                Width = 112,
                Minimum = 1,
                Value = video?[name.ToLowerInvariant()]?.GetValue<int>() ?? fallback
            };
            var width = Number("Width", 1280);
            var height = Number("Height", 720);
            var fps = Number("FPS", 30);
            var sizes = Choice("Resolution", ["640 × 480", "1280 × 720", "1920 × 1080", "2560 × 1440", "3840 × 2160", "Custom"], "Custom");
            sizes.SelectionChanged += (_, _) =>
            {
                var parts = ((string)sizes.SelectedItem).Split(" × ");
                if (parts.Length == 2) { width.Value = int.Parse(parts[0]); height.Value = int.Parse(parts[1]); }
            };
            fields.Children.Add(sizes);
            var numbers = Stack(width, height, fps);
            numbers.Orientation = Orientation.Horizontal;
            fields.Children.Add(numbers);
            var enabled = new ToggleSwitch { Header = "Enabled", IsOn = original["enabled"]?.GetValue<bool>() ?? (key == "cameras" || outputs.Any(x => !used.Contains(x))) };
            fields.Children.Add(enabled);
            read = () =>
            {
                var format = new { width = checked((int)width.Value), height = checked((int)height.Value), fps = checked((int)fps.Value) };
                if (key == "routes") return new { source = (string)source.SelectedItem, output = (string)target.SelectedItem, video = format, enabled = enabled.IsOn };
                return new { source = (string)source.SelectedItem, device = (string)target.SelectedItem, display_name = Optional(display.Text), video = format, enabled = enabled.IsOn };
            };
        }
        fields.Children.Add(error);
        var dialog = new ContentDialog
        {
            XamlRoot = XamlRoot,
            Title = (id == null ? "Add " : "Edit ") + Names[key].ToLowerInvariant(),
            Content = new ScrollViewer { Content = fields, MaxHeight = Math.Max(250, ActualHeight - 240) },
            PrimaryButtonText = "Save",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary
        };
        dialog.PrimaryButtonClick += async (_, args) =>
        {
            var deferral = args.GetDeferral();
            try
            {
                var change = new Dictionary<string, object> { ["action"] = "put_" + key[..^1], ["id"] = identifier.Text.Trim(), [key[..^1]] = read() };
                await engine.Change(change, id == null);
            }
            catch (Exception ex) { args.Cancel = true; error.Message = ex.Message; error.IsOpen = true; error.StartBringIntoView(); }
            finally { deferral.Complete(); }
        };
        if (await Ask(dialog)) await Sync(force: true);
    }

    static string? Optional(string text) => string.IsNullOrWhiteSpace(text) ? null : text.Trim();

    Func<object> TargetFields(StackPanel fields, JsonObject original, bool input, InfoBar error)
    {
        string[] kinds = input ? ["test", "camera", "screen", "file", "rtsp", "rtmp", "http", "udp", "srt"] :
            ["null", "file", "rtsp", "hls", "rtmp", "udp", "srt"];
        var labels = kinds.Select(k => k switch
        {
            "null" => "Discard (test output)",
            "test" => "Test pattern",
            "camera" => "Camera",
            "screen" => "Screen",
            "file" => input ? "Media file" : "Recording file",
            _ => k.ToUpperInvariant()
        }).ToArray();
        var type = Choice("Type", labels, labels[Math.Max(0, Array.IndexOf(kinds, original["kind"]?.ToString()))]);
        var address = new TextBox { Header = input ? "Input" : "Destination" };
        var playback = new TextBox { Header = "Playback URL (optional)", Text = original["playback_url"]?.ToString() ?? "" };
        var loop = new CheckBox { Content = "Loop video", IsChecked = original["play_once"]?.GetValue<bool>() != true };
        var devices = Choice("Detected devices", [], null);
        devices.SelectionChanged += (_, _) => { if (devices.SelectedItem is string value) address.Text = value; };
        var discover = ActionButton("Discover devices", async () =>
        {
            string kind = kinds[type.SelectedIndex];
            try
            {
                var list = (await engine.Get("devices")).AsArray().Where(d => d!["kind"]?.ToString() == kind)
                    .Select(d => d!["input"]!.ToString()).ToArray();
                if (kinds[type.SelectedIndex] != kind) return;
                devices.ItemsSource = list;
                devices.Visibility = Show(list.Length > 0);
                if (list.Length == 0) throw new InvalidOperationException("No matching devices detected. Enter an input manually.");
            }
            catch (Exception ex) { error.Message = ex.Message; error.IsOpen = true; }
        });
        void Update()
        {
            var kind = kinds[type.SelectedIndex];
            devices.Visibility = Visibility.Collapsed;
            discover.Visibility = Show(kind is "camera" or "screen");
            loop.Visibility = Show(input && kind == "file");
            address.Visibility = Show(kind is not ("test" or "null"));
            address.Text = kind == original["kind"]?.ToString() ? (original["input"] ?? original["destination"])?.ToString() ?? "" :
                kind == "screen" ? "desktop" : !input && kind == "udp" ? "udp://127.0.0.1:5000" : "";
            address.PlaceholderText = kind switch
            {
                "file" => input ? "Absolute file path" : "Absolute path ending in .ts",
                "camera" => "DirectShow device name",
                "rtsp" => "rtsp://127.0.0.1:8554/camora",
                "hls" => "http://127.0.0.1:8888/live/index.m3u8",
                _ => kind + "://…"
            };
            playback.Visibility = Show(!input && kind is not ("null" or "file"));
        }
        type.SelectionChanged += (_, _) => Update();
        Update();
        foreach (var control in new UIElement[] { type, address, discover, devices, loop, playback }) fields.Children.Add(control);
        return () =>
        {
            var kind = kinds[type.SelectedIndex];
            if (input) return new { kind, input = Optional(address.Text), play_once = kind == "file" && loop.IsChecked != true };
            return new { kind, destination = Optional(address.Text), playback_url = playback.Visibility == Visibility.Visible ? Optional(playback.Text) : null };
        };
    }
}

