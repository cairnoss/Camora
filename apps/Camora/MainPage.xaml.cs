using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using System.Text.Json.Nodes;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage.Streams;

namespace Camora;

public sealed partial class MainPage : Page
{
    readonly Engine engine = new();
    readonly DispatcherTimer timer = new() { Interval = TimeSpan.FromSeconds(3) };
    readonly SemaphoreSlim gate = new(1);
    JsonNode config = new JsonObject(), status = new JsonObject(), capabilities = new JsonObject();
    string page = "overview", signature = "";
    bool started, online, stopping, hidden, exiting;
    readonly Dictionary<string, TextBlock> counts = new();
    static readonly Dictionary<string, string> Names = new()
    {
        ["sources"] = "Source",
        ["routes"] = "Route",
        ["outputs"] = "Output",
        ["cameras"] = "Virtual camera"
    };

    public MainPage()
    {
        InitializeComponent();
        foreach (var (key, name) in Names)
        {
            var number = new TextBlock { Text = "0" };
            number.Style = (Style)Application.Current.Resources["TitleTextBlockStyle"];
            counts[key] = number;
            var label = Text(name + "s");
            label.TextTrimming = TextTrimming.CharacterEllipsis;
            var button = new Button
            {
                Content = Stack(label, number),
                HorizontalAlignment = HorizontalAlignment.Stretch,
                HorizontalContentAlignment = HorizontalAlignment.Left,
                Padding = new Thickness(14, 8, 8, 8)
            };
            button.Click += (_, _) => Go(key);
            Grid.SetColumn(button, Metrics.Children.Count);
            Metrics.Children.Add(button);
        }
        timer.Tick += async (_, _) => { if (gate.CurrentCount > 0) await Sync(); };
        Unloaded += (_, _) => timer.Stop();
    }

    async void Start(object sender, RoutedEventArgs args)
    {
        if (started) return;
        started = true;
        Nav.SelectedItem = Nav.MenuItems[0];
        await Sync(engine.Start);
        if (!hidden && !exiting) timer.Start();
    }

    internal void SetHidden(bool value)
    {
        hidden = value;
        if (hidden) timer.Stop();
        else
        {
            timer.Start();
            if (gate.CurrentCount > 0) _ = Sync();
        }
    }

    internal async Task<bool> Shutdown()
    {
        exiting = true;
        timer.Stop();
        IsEnabled = false;
        await gate.WaitAsync();
        try
        {
            State.Text = "Stopping engine…";
            await engine.Stop();
            return true;
        }
        catch (Exception ex)
        {
            exiting = false;
            IsEnabled = true;
            Error(ex);
            return false;
        }
        finally { gate.Release(); }
    }

    static Visibility Show(bool yes) => yes ? Visibility.Visible : Visibility.Collapsed;
    static TextBlock Text(string value, bool quiet = false) => new()
    {
        Text = value,
        TextWrapping = TextWrapping.Wrap,
        Opacity = quiet ? .72 : 1,
        FontSize = quiet ? 13 : 14
    };
    static StackPanel Stack(params UIElement[] elements)
    {
        var stack = new StackPanel { Spacing = 5 };
        foreach (var element in elements) stack.Children.Add(element);
        return stack;
    }

    void Error(Exception ex)
    {
        Notice.Message = string.IsNullOrWhiteSpace(ex.Message) ? $"Operation failed ({ex.HResult:X8})." : ex.Message;
        Notice.IsOpen = true;
    }

    async Task Sync(Func<Task>? command = null, bool force = false)
    {
        if (exiting) return;
        await gate.WaitAsync();
        try
        {
            if (command != null || force)
            {
                Busy.IsActive = true;
                Health.Visibility = Visibility.Collapsed;
                Notice.IsOpen = false;
                EngineButton.IsEnabled = false;
                if (command != null) await command();
            }
            var next = await engine.Get("status");
            var settings = await engine.Get("config");
            var logs = (await engine.Get("logs")).AsArray();
            if (!online || force) capabilities = await engine.Get("capabilities");
            var key = next.ToJsonString() + settings.ToJsonString() + logs.ToJsonString();
            status = next;
            config = settings;
            if (!online) Notice.IsOpen = false;
            online = true;
            State.Text = "Engine running";
            Health.Glyph = "\uE930";
            if (key != signature || force)
            {
                signature = key;
                Events.Children.Clear();
                foreach (var entry in logs.Reverse().Take(5))
                {
                    var line = entry!.ToString().Split(' ', 2);
                    if (line.Length == 2 && long.TryParse(line[0], out var ts))
                        Events.Children.Add(Stack(Text(line[1]), Text(DateTimeOffset.FromUnixTimeSeconds(ts).LocalDateTime.ToShortTimeString(), true)));
                }
                if (Events.Children.Count == 0) Events.Children.Add(Text("No recent activity", true));
                UpdateOverview();
                if (page != "settings" || force || Rows.Children.Count == 0) RenderPage();
            }
        }
        catch (Exception ex)
        {
            if (ex is System.Net.Http.HttpRequestException or UnauthorizedAccessException or TaskCanceledException)
            {
                online = false;
                signature = "";
                State.Text = ex is UnauthorizedAccessException ? "Token required" : "Engine offline";
                Health.Glyph = "\uE7BA";
                if (page != "settings") RenderPage();
            }
            if (!stopping || online) Error(ex);
        }
        finally
        {
            stopping = false;
            EngineButton.IsEnabled = true;
            EngineButton.Label = online ? "Stop engine" : "Start engine";
            Busy.IsActive = false;
            Health.Visibility = Visibility.Visible;
            gate.Release();
        }
    }

    void Go(string key) => Nav.SelectedItem = Nav.MenuItems.OfType<NavigationViewItem>().First(x => (string)x.Tag == key);

    void Navigate(NavigationView sender, NavigationViewSelectionChangedEventArgs args)
    {
        if (args.SelectedItem is not NavigationViewItem item) return;
        page = args.IsSettingsSelected ? "settings" : (string)item.Tag;
        Heading.Text = args.IsSettingsSelected ? "Settings" : item.Content.ToString();
        Scroll.ChangeView(null, 0, null);
        RenderPage();
    }

    async void Refresh(object sender, RoutedEventArgs e) => await Sync(force: true);
    async void ToggleEngine(object sender, RoutedEventArgs e)
    {
        if (online)
        {
            if (!await Confirm("Stop the engine?", "All active streams and recordings will stop.", "Stop")) return;
            stopping = true;
            await Sync(engine.Stop);
        }
        else await Sync(engine.Start);
    }

    void ArrangePreview(object sender, SizeChangedEventArgs e)
    {
        bool wide = e.NewSize.Width >= 730;
        Grid.SetColumn(Activity, wide ? 1 : 0);
        Grid.SetRow(Activity, wide ? 0 : 1);
        Activity.Width = wide ? Math.Clamp(e.NewSize.Width * .34, 260, 380) : double.NaN;
    }

    JsonObject Items(string key) => config[key]?.AsObject() ?? new JsonObject();
    void UpdateOverview()
    {
        foreach (var (key, label) in counts) label.Text = Items(key).Count.ToString();
        var ids = Items("sources").Select(pair => pair.Key).ToArray();
        if (!ids.SequenceEqual(Sources.Items.Cast<string>()))
        {
            var last = Sources.SelectedItem as string;
            Sources.ItemsSource = ids;
            Sources.SelectedItem = ids.Contains(last) ? last : ids.FirstOrDefault();
        }
        Snapshot.IsEnabled = ids.Length > 0;
        Test.Visibility = Show(ids.Length == 0);
        Hint.Text = ids.Length == 0 ? "Connect a camera or try a test pattern" : "Take a snapshot to preview this source";
    }

    void Selection(object sender, SelectionChangedEventArgs args)
    {
        Preview.Source = null;
        Placeholder.Visibility = Visibility.Visible;
    }

    async void Capture(object sender, RoutedEventArgs args)
    {
        if (Sources.SelectedItem is not string id) return;
        Snapshot.IsEnabled = false;
        try
        {
            var bytes = await engine.Snapshot(id);
            using var stream = new InMemoryRandomAccessStream();
            using (var writer = new DataWriter(stream))
            {
                writer.WriteBytes(bytes);
                await writer.StoreAsync();
                writer.DetachStream();
            }
            stream.Seek(0);
            var image = new BitmapImage();
            await image.SetSourceAsync(stream);
            if (id != Sources.SelectedItem as string) return;
            Preview.Source = image;
            Placeholder.Visibility = Visibility.Collapsed;
            Notice.IsOpen = false;
        }
        catch (Exception ex) { Error(ex); }
        finally { Snapshot.IsEnabled = Sources.SelectedItem != null; }
    }

    async void TestPattern(object sender, RoutedEventArgs e) =>
        await Sync(() => engine.Change(new { action = "put_source", id = "test-pattern", source = new { kind = "test" } }, true));

    void Create(object sender, RoutedEventArgs e) => Edit(page == "overview" ? "sources" : page);
}
