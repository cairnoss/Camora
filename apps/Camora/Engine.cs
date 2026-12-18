using System.Diagnostics;
using System.Net.Http;
using System.Net.Http.Json;
using System.Text.Json.Nodes;

namespace Camora;

internal sealed class Engine
{
    readonly HttpClient client = new(new HttpClientHandler { AllowAutoRedirect = false, UseProxy = false })
    {
        BaseAddress = new Uri($"http://127.0.0.1:{Port()}/api/v1/"),
        Timeout = TimeSpan.FromSeconds(18)
    };

    internal static int Port() => ushort.TryParse(Environment.GetEnvironmentVariable("CAMORA_PORT"), out var port) && port > 0 ? port : 8765;
    public string Address => client.BaseAddress!.GetLeftPart(UriPartial.Authority);
    public string? Token { private get; set; } = Environment.GetEnvironmentVariable("CAMORA_API_TOKEN");

    async Task<byte[]> Send(string path, object? change = null, bool create = false)
    {
        using var request = new HttpRequestMessage(change == null ? HttpMethod.Get : HttpMethod.Post, path);
        if (!string.IsNullOrWhiteSpace(Token)) request.Headers.Authorization = new("Bearer", Token);
        if (change != null) request.Content = JsonContent.Create(change);
        if (create) request.Headers.Add("Camora-Create-Only", "true");
        using var response = await client.SendAsync(request);
        var bytes = await response.Content.ReadAsByteArrayAsync();
        if (!response.IsSuccessStatusCode)
        {
            if ((int)response.StatusCode == 401)
                throw new UnauthorizedAccessException("Enter your API token in Settings to connect.");
            throw new InvalidOperationException(JsonNode.Parse(bytes)?["error"]?.ToString() ?? response.ReasonPhrase);
        }
        return bytes;
    }

    public async Task<JsonNode> Get(string path) => JsonNode.Parse(await Send(path))!;
    public Task Change(object change, bool create = false) => Send("changes", change, create);
    public Task<byte[]> Snapshot(string id) => Send($"sources/{Uri.EscapeDataString(id)}/snapshot");

    public async Task Start()
    {
        try
        {
            var health = await Get("health");
            if (health["name"]?.ToString() != "Camora") throw new InvalidOperationException("The local port is in use.");
            return;
        }
        catch (HttpRequestException ex) when (ex.InnerException is System.Net.Sockets.SocketException
            { SocketErrorCode: System.Net.Sockets.SocketError.ConnectionRefused }) { }
        var directory = AppContext.BaseDirectory;
        var cli = Path.Combine(directory, "camora.exe");
        if (!File.Exists(cli)) cli = Path.GetFullPath(Path.Combine(directory, "..", "camora.exe"));
        if (!File.Exists(cli)) throw new FileNotFoundException("Camora engine missing. Run cargo dev or reinstall Camora.");
        var options = new ProcessStartInfo(cli, "daemon start") { UseShellExecute = false, CreateNoWindow = true };
        options.Environment.Remove("CAMORA_SERVER_URL");
        options.Environment["CAMORA_HOST"] = "127.0.0.1";
        using var child = Process.Start(options)!;
        await child.WaitForExitAsync();
        if (child.ExitCode != 0) throw new InvalidOperationException("Engine startup failed. Check camora.log.");
    }

    public async Task Stop()
    {
        // The listener closes before the daemon finishes draining its media workers.
        JsonNode status;
        try { status = await Get("status"); }
        catch (HttpRequestException ex) when (ex.InnerException is System.Net.Sockets.SocketException
            { SocketErrorCode: System.Net.Sockets.SocketError.ConnectionRefused }) { return; }
        var daemon = status["services"]?.AsArray().FirstOrDefault(s => s?["name"]?.ToString() == "Camora daemon");
        if (daemon == null) throw new InvalidOperationException("Could not identify the local Camora engine.");
        using var process = daemon["pid"] is JsonNode pid ? Process.GetProcessById(pid.GetValue<int>()) : null;
        await Send("shutdown", new { });
        if (process != null)
        {
            await process.WaitForExitAsync().WaitAsync(TimeSpan.FromSeconds(30));
            return;
        }
        for (var i = 0; i < 50; i++)
        {
            await Task.Delay(200);
            try { await Get("health"); }
            catch (HttpRequestException) { return; }
        }
        throw new TimeoutException("Engine is still shutting down.");
    }
}
