using System.Runtime.InteropServices;

namespace Camora;

// Shell notifications go to the WinUI window on its dispatcher thread.
internal sealed class TrayIcon : IDisposable
{
    const uint Callback = 0x8000 + 71; // WM_APP + 71
    const uint Add = 0, Delete = 2, SetVersion = 4;
    const uint Select = 0x400, KeySelect = 0x401, ContextMenu = 0x7B;
    const uint Open = 0x7141, Exit = 0x7142;
    readonly uint taskbarCreated = RegisterWindowMessageW("TaskbarCreated");
    readonly SubclassProc callback;
    readonly Action restore, quit;
    IconData data;
    bool modern;
    public bool Registered { get; private set; }

    internal TrayIcon(nint hwnd, string path, Action restore, Action quit)
    {
        this.restore = restore;
        this.quit = quit;
        callback = OnMessage;
        data = new IconData
        {
            Size = (uint)Marshal.SizeOf<IconData>(),
            Window = hwnd,
            Id = 1,
            Flags = 1 | 2 | 4 | 128, // message, icon, tooltip, standard tooltip
            Message = Callback,
            Icon = LoadImageW(0, path, 1, 0, 0, 0x10 | 0x40),
            Tip = "Camora Desktop",
            Version = 4
        };
        if (data.Icon != 0 && SetWindowSubclass(hwnd, callback, 1, 0)) Register();
    }

    void Register()
    {
        Registered = Shell_NotifyIconW(Add, ref data);
        modern = Registered && Shell_NotifyIconW(SetVersion, ref data);
    }

    nint OnMessage(nint hwnd, uint message, nuint wParam, nint lParam, nuint id, nuint reference)
    {
        if (message == taskbarCreated && taskbarCreated != 0)
        {
            Register();
            if (!Registered) restore();
        }
        // Native menus deliver WM_COMMAND to their owner after the menu closes.
        if (message == 0x111 && lParam == 0 && (wParam == Open || wParam == Exit))
        {
            if (wParam == Open) restore();
            else quit();
            return 0;
        }
        if (message != Callback) return DefSubclassProc(hwnd, message, wParam, lParam);

        switch ((uint)lParam & 0xffff)
        {
            case Select:
            case KeySelect:
            case 0x202 when !modern: // WM_LBUTTONUP on older shells
                restore();
                break;
            case ContextMenu:
            case 0x205 when !modern: // WM_RBUTTONUP on older shells
                if (GetCursorPos(out var point)) Menu(hwnd, point);
                break;
        }
        return 0;
    }

    void Menu(nint hwnd, Point point)
    {
        var menu = CreatePopupMenu();
        if (menu == 0) return;
        try
        {
            AppendMenuW(menu, 0, Open, "&Open Camora");
            AppendMenuW(menu, 0x800, 0, null);
            AppendMenuW(menu, 0, Exit, "E&xit Camora and stop engine");
            SetForegroundWindow(hwnd);
            TrackPopupMenu(menu, 0x2, point.X, point.Y, 0, hwnd, 0);
            PostMessageW(hwnd, 0, 0, 0);
        }
        finally { DestroyMenu(menu); }
    }

    public void Dispose()
    {
        if (Registered) Shell_NotifyIconW(Delete, ref data);
        Registered = false;
        RemoveWindowSubclass(data.Window, callback, 1);
        if (data.Icon != 0) DestroyIcon(data.Icon);
        data.Icon = 0;
    }

    // NOTIFYICONDATAW, including the fixed-size buffers required by Explorer.
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct IconData
    {
        public uint Size;
        public nint Window;
        public uint Id, Flags, Message;
        public nint Icon;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Tip;
        public uint State, StateMask;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string? Info;
        public uint Version;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string? Title;
        public uint InfoFlags;
        public Guid Guid;
        public nint BalloonIcon;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct Point { public int X, Y; }
    delegate nint SubclassProc(nint hwnd, uint message, nuint wp, nint lp, nuint id, nuint reference);
    [DllImport("comctl32")] static extern bool SetWindowSubclass(nint hwnd, SubclassProc proc, nuint id, nuint reference);
    [DllImport("comctl32")] static extern bool RemoveWindowSubclass(nint hwnd, SubclassProc proc, nuint id);
    [DllImport("comctl32")] static extern nint DefSubclassProc(nint hwnd, uint msg, nuint wp, nint lp);
    [DllImport("shell32", ExactSpelling = true)] static extern bool Shell_NotifyIconW(uint operation, ref IconData data);
    [DllImport("user32", CharSet = CharSet.Unicode, ExactSpelling = true)] static extern nint LoadImageW(nint instance, string path, uint type, int cx, int cy, uint flags);
    [DllImport("user32", CharSet = CharSet.Unicode, ExactSpelling = true)] static extern uint RegisterWindowMessageW(string message);
    [DllImport("user32")] static extern bool DestroyIcon(nint icon);
    [DllImport("user32")] static extern bool GetCursorPos(out Point point);
    [DllImport("user32")] static extern nint CreatePopupMenu();
    [DllImport("user32", CharSet = CharSet.Unicode, ExactSpelling = true)] static extern bool AppendMenuW(nint menu, uint flags, nuint id, string? text);
    [DllImport("user32")] static extern uint TrackPopupMenu(nint menu, uint flags, int x, int y, int reserved, nint hwnd, nint rect);
    [DllImport("user32")] static extern bool DestroyMenu(nint menu);
    [DllImport("user32")] internal static extern bool SetForegroundWindow(nint hwnd);
    [DllImport("user32", ExactSpelling = true)] static extern bool PostMessageW(nint hwnd, uint msg, nuint wp, nint lp);
}
