using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using System.Text.Json.Nodes;
using Windows.ApplicationModel.DataTransfer;

namespace Camora;

public sealed partial class MainPage
{
    static Button ActionButton(string label, Action action)
    {
        var button = new Button { Content = label, VerticalAlignment = VerticalAlignment.Center };
        button.Click += (_, _) => action();
        return button;
    }

    void Row(string title, string detail, params UIElement[] actions)
    {
        var panel = new Grid { ColumnSpacing = 12, RowSpacing = 8 };
        panel.ColumnDefinitions.Add(new ColumnDefinition());
        panel.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        panel.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        panel.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        var info = Stack(Text(title), Text(detail, true));
        info.VerticalAlignment = VerticalAlignment.Center;
        panel.Children.Add(info);
        var buttons = Stack(actions);
        buttons.Spacing = 8;
        buttons.Orientation = Orientation.Horizontal;
        buttons.VerticalAlignment = VerticalAlignment.Center;
        panel.Children.Add(buttons);
        panel.SizeChanged += (_, e) =>
        {
            var narrow = e.NewSize.Width < 610;
            Grid.SetColumn(buttons, narrow ? 0 : 1);
            Grid.SetRow(buttons, narrow ? 1 : 0);
        };
        Rows.Children.Add(new Border { Style = (Style)Resources["PanelStyle"], Child = panel });
    }

    void RenderPage()
    {
        Overview.Visibility = Show(online && page == "overview");
        Rows.Children.Clear();
        Add.Visibility = Show(online && page is not ("services" or "settings"));
        var key = page == "overview" ? "sources" : page;
        if (Names.TryGetValue(key, out var name)) Add.Label = "Add " + name.ToLowerInvariant();
        if (page == "settings") { Settings(); return; }
        if (!online)
        {
            Row(State.Text, engine.Address, ActionButton("Settings", () => Nav.SelectedItem = Nav.SettingsItem));
            return;
        }
        if (page == "services")
        {
            foreach (var node in status["services"]!.AsArray())
            {
                var pid = node!["pid"] is null ? "" : "  ·  PID " + node["pid"];
                Row($"{node["name"]}  ·  {node["state"]}{pid}", node["detail"]!.ToString());
            }
            return;
        }
        if (page == "overview") key = "routes";
        if (Items(key).Count == 0)
        {
            var hint = key switch
            {
                "sources" => "Connect a camera, file, screen or network stream.",
                "outputs" => "Choose a stream destination or a local recording.",
                "cameras" => "Publish a source to a Windows virtual camera slot.",
                _ => "Connect a source to an output."
            };
            Row("No " + Names[key].ToLowerInvariant() + "s yet", hint, ActionButton("Get started", () => Edit(key)));
        }
        foreach (var pair in Items(key).Take(page == "overview" ? 5 : int.MaxValue))
        {
            var (id, value) = (pair.Key, pair.Value!);
            string title = id, detail;
            var buttons = new List<UIElement>();
            var output = key == "routes" ? Items("outputs")[value["output"]!.ToString()] : key == "outputs" ? value : null;
            if (key is "routes" or "cameras")
            {
                bool active = value["enabled"]?.GetValue<bool>() ?? true;
                var video = value["video"]!;
                var worker = status["workers"]?[key[..^1] + "/" + id];
                string state = worker?["state"]?.ToString() ?? (active ? "Starting" : "Paused");
                title += "  ·  " + state;
                detail = key == "routes" ? $"{value["source"]} → {value["output"]}" :
                    $"{value["source"]} → {value["display_name"]?.ToString() ?? "Camora Virtual Camera"} ({value["device"]})";
                detail += $"  ·  {video["width"]} × {video["height"]}  ·  {video["fps"]} fps";
                if (worker?["error"] != null) detail += "\n" + worker["error"];
                buttons.Add(ActionButton(active ? "Pause" : "Resume", async () => await Sync(() =>
                    engine.Change(new { action = "set_" + key[..^1] + "_enabled", id, enabled = !active }))));
            }
            else
            {
                var target = (value["input"] ?? value["destination"])?.ToString() ?? "";
                if (target.Contains("://")) target = Uri.TryCreate(target, UriKind.Absolute, out var uri)
                    ? $"{uri.Scheme}://{uri.Authority}" : "Network address";
                detail = value["kind"]!.ToString().ToUpperInvariant() + "   " + target;
            }
            if (output != null && Playback(output) is string address)
                buttons.Add(ActionButton("Playback", () => ShowAddress(address)));
            buttons.Add(ActionButton("Edit", () => Edit(key, id)));
            buttons.Add(ActionButton("Remove", async () =>
            {
                if (await Confirm($"Remove {id}?", "This removes the configuration from the local engine.", "Remove"))
                    await Sync(() => engine.Change(new { action = "remove_" + key[..^1], id }));
            }));
            Row(title, detail, buttons.ToArray());
        }
    }

    static string? Playback(JsonNode output)
    {
        if (output["playback_url"] is JsonNode custom) return custom.ToString();
        if (!Uri.TryCreate(output["destination"]?.ToString(), UriKind.Absolute, out var u)) return null;
        string host = u.Host is "0.0.0.0" or "[::]" ? "127.0.0.1" : u.Host;
        string any = u.Host.StartsWith('[') ? "[::]" : "0.0.0.0";
        return output["kind"]?.ToString() switch
        {
            "hls" or "rtsp" => new UriBuilder(u) { Host = host, UserName = "", Password = "" }.Uri.AbsoluteUri,
            "udp" => $"udp://{(Multicast(u.Host) ? u.Host : any)}:{u.Port}",
            "srt" when u.Query.Contains("mode=listener") => $"srt://{host}:{u.Port}?mode=caller",
            "srt" when !u.Query.Contains("mode=rendezvous") => $"srt://{any}:{u.Port}?mode=listener",
            _ => null
        };
    }

    static bool Multicast(string host) => System.Net.IPAddress.TryParse(host, out var ip) &&
        (ip.IsIPv6Multicast || (ip.GetAddressBytes().Length == 4 && ip.GetAddressBytes()[0] is >= 224 and <= 239));

    async void ShowAddress(string address)
    {
        if (!await Confirm("Playback address", address, "Copy")) return;
        try { var data = new DataPackage(); data.SetText(address); Clipboard.SetContent(data); }
        catch (Exception ex) { Error(ex); }
    }

    Task<bool> Confirm(string title, string body, string action) =>
        Ask(new ContentDialog { XamlRoot = XamlRoot, Title = title, Content = Text(body), PrimaryButtonText = action, CloseButtonText = "Cancel" });

    static async Task<bool> Ask(ContentDialog dialog) => await dialog.ShowAsync() == ContentDialogResult.Primary;

    void Settings()
    {
        var token = new PasswordBox { Header = "API token", PlaceholderText = "Used for this session only", MaxWidth = 320, HorizontalAlignment = HorizontalAlignment.Left };
        Rows.Children.Add(token);
        Row("Local engine", engine.Address, ActionButton("Connect", async () => { engine.Token = token.Password.Trim(); await Sync(force: true); }));
        var theme = Choice("Appearance", ["Default", "Light", "Dark"], RequestedTheme.ToString());
        theme.SelectionChanged += (_, _) => RequestedTheme = Enum.Parse<ElementTheme>((string)theme.SelectedItem);
        Rows.Children.Add(theme);
        if (!online) return;
        Row("Host capabilities", $"{capabilities["platform"]}  ·  FFmpeg: {capabilities["ffmpeg"]}\n{capabilities["virtual_camera_detail"]}",
            ActionButton("Discover devices", async () =>
            {
                try
                {
                    var devices = (await engine.Get("devices")).AsArray();
                    var lines = devices.Select(d => $"{d!["name"]}  ·  {d["input"]}");
                    await new ContentDialog
                    {
                        XamlRoot = XamlRoot,
                        Title = "Local devices",
                        CloseButtonText = "Done",
                        Content = Text(devices.Count == 0 ? "No devices detected." : string.Join("\n", lines))
                    }.ShowAsync();
                }
                catch (Exception ex) { Error(ex); }
            }));
    }
}
