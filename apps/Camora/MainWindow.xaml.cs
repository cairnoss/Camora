using Microsoft.UI.Xaml;

// To learn more about WinUI, the WinUI project structure,
// and more about our project templates, see: http://aka.ms/winui-project-info.

namespace Camora;

/// <summary>
/// The application window. This hosts a Frame that displays pages. Add your
/// UI and logic to MainPage.xaml / MainPage.xaml.cs instead of here so you
/// can use Page features such as navigation events and the Loaded lifecycle.
/// </summary>
public sealed partial class MainWindow : Window
{
    readonly TrayIcon tray;
    bool quitting, allowClose;
    MainPage Page => (MainPage)RootFrame.Content;

    public MainWindow()
    {
        InitializeComponent();

        ExtendsContentIntoTitleBar = true;
        SetTitleBar(AppTitleBar);

        var icon = Path.Combine(AppContext.BaseDirectory, "Assets", "AppIcon.ico");
        AppWindow.SetIcon(icon);
        AppWindow.Resize(new Windows.Graphics.SizeInt32(1180, 810));

        // Navigate the root frame to the main page on startup.
        RootFrame.Navigate(typeof(MainPage));
        tray = new TrayIcon(WinRT.Interop.WindowNative.GetWindowHandle(this), icon,
            () => DispatcherQueue.TryEnqueue(Restore), () => DispatcherQueue.TryEnqueue(Quit));
        AppWindow.Closing += (_, args) =>
        {
            if (allowClose) return;
            args.Cancel = true;
            if (quitting) return;
            if (!tray.Registered)
            {
                // Never leave an unreachable hidden process if Explorer is unavailable.
                DispatcherQueue.TryEnqueue(Quit);
                return;
            }
            Page.SetHidden(true);
            AppWindow.Hide();
        };
        Closed += (_, _) => tray.Dispose();
    }

    internal void Restore()
    {
        if (quitting) return;
        AppWindow.Show();
        if (AppWindow.Presenter is Microsoft.UI.Windowing.OverlappedPresenter presenter &&
            presenter.State == Microsoft.UI.Windowing.OverlappedPresenterState.Minimized)
            presenter.Restore();
        Activate();
        TrayIcon.SetForegroundWindow(WinRT.Interop.WindowNative.GetWindowHandle(this));
        Page.SetHidden(false);
    }

    async void Quit()
    {
        if (quitting) return;
        quitting = true;
        if (!await Page.Shutdown())
        {
            quitting = false;
            Restore();
            return;
        }
        allowClose = true;
        Close();
    }
}

