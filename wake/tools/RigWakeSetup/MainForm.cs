using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;

namespace RigWake.Setup;

/// <summary>The Setup window: 1. find the wake box, 2. Wi-Fi, 3. phone, the screen, and "also".</summary>
internal sealed class MainForm : Form
{
    /// <summary>The pairing window's text for the wake pairing.</summary>
    internal const string WakePairingText = "Scan this with the RigWake app on your phone.\n"
        + "Don't photograph or share it: it lets a phone switch this PC on.";

    private static readonly TimeSpan ShortWait = TimeSpan.FromSeconds(3);
    private static readonly TimeSpan ScanWait = TimeSpan.FromSeconds(15);
    private static readonly TimeSpan JoinWait = TimeSpan.FromSeconds(45);
    private static readonly TimeSpan PairWait = TimeSpan.FromSeconds(10);

    private readonly ComboBox portBox = new() { DropDownStyle = ComboBoxStyle.DropDownList, Width = 100, AccessibleName = "Port" };
    private readonly Button refreshButton = MakeButton("Refresh");
    private readonly Button connectButton = MakeButton("Connect");
    private readonly Label boxStatus = MakeStatus();
    private readonly Button scanButton = MakeButton("Find networks");
    private readonly ComboBox networkBox = new() { Width = 260, AccessibleName = "Network" };
    private readonly TextBox passwordBox = new() { UseSystemPasswordChar = true, Width = 260, MaxLength = 64, AccessibleName = "Password" };
    private readonly Button wifiButton = MakeButton("Connect the box to Wi-Fi");
    private readonly Label wifiStatus = MakeStatus();
    private readonly Button appButton = MakeButton("Get the app…");
    private readonly Button pairButton = MakeButton("Pair phone…");
    private readonly Label phoneStatus = MakeStatus();
    private readonly Button screenPairButton = new ShieldButton { Text = "Pair screen…", AutoSize = true };
    private readonly Button screenUnpairButton = new ShieldButton { Text = "Unpair screen", AutoSize = true };
    private readonly Label screenStatus = MakeStatus();
    private readonly Button pingButton = MakeButton("Reset ping check");
    private readonly Label alsoStatus = MakeStatus();

    private BoxLink? box;
    private IReadOnlyList<WifiNetwork> networks = [];
    private bool busy;

    public MainForm()
    {
        SuspendLayout();
        AutoScaleDimensions = new SizeF(96F, 96F);
        AutoScaleMode = AutoScaleMode.Dpi;
        Font = new Font("Segoe UI", 10F);
        Text = "RigWake Setup";
        FormBorderStyle = FormBorderStyle.FixedSingle;
        MaximizeBox = false;
        StartPosition = FormStartPosition.CenterScreen;
        AutoSize = true;
        AutoSizeMode = AutoSizeMode.GrowAndShrink;

        var page = new FlowLayoutPanel
        {
            FlowDirection = FlowDirection.TopDown,
            WrapContents = false,
            AutoSize = true,
            Padding = new Padding(16),
        };
        page.Controls.AddRange(
        [
            MakeHeading("1. Find the wake box"),
            MakeRow(portBox, refreshButton, connectButton),
            boxStatus,
            MakeHeading("2. Wi-Fi"),
            MakeRow(scanButton),
            MakeRow(MakeCaption("Network"), networkBox),
            MakeRow(MakeCaption("Password"), passwordBox),
            MakeRow(wifiButton),
            wifiStatus,
            MakeHint("Wi-Fi changed? Do this step again."),
            MakeHeading("3. Phone"),
            MakeRow(appButton, pairButton),
            phoneStatus,
            MakeHint("New phone? Get the app, then pair it. Pairing again stops the old phone."),
            MakeHeading("Screen"),
            MakeRow(screenPairButton, screenUnpairButton),
            screenStatus,
            MakeHint("New phone? Pair the screen again: the old phone stops seeing this screen."),
            MakeHeading("Also"),
            MakeRow(pingButton),
            alsoStatus,
            MakeHint("Use this after removing the RigWake ping firewall rule."),
        ]);
        Controls.Add(page);

        refreshButton.Click += (_, _) => RefreshPorts();
        connectButton.Click += async (_, _) => await ConnectAsync();
        scanButton.Click += async (_, _) => await ScanAsync();
        wifiButton.Click += async (_, _) => await JoinWifiAsync();
        appButton.Click += (_, _) => ShowAppLink();
        pairButton.Click += async (_, _) => await PairAsync();
        screenPairButton.Click += async (_, _) => await RunScreenProgramAsync(ScreenPairProgram.Does.Pair);
        screenUnpairButton.Click += async (_, _) => await RunScreenProgramAsync(ScreenPairProgram.Does.Unpair);
        pingButton.Click += async (_, _) => await ResetPingAsync();
        ResumeLayout(false);
        PerformLayout();
    }

    protected override void OnLoad(EventArgs e)
    {
        base.OnLoad(e);
        RefreshPorts();
        UpdateButtons();
    }

    protected override void OnFormClosing(FormClosingEventArgs e)
    {
        if (busy && e.CloseReason == CloseReason.UserClosing)
        {
            e.Cancel = true;  // let the box or the pairing program finish; closing now would hide its answer
            return;
        }
        passwordBox.Clear();
        Disconnect();
        base.OnFormClosing(e);
    }

    private void RefreshPorts()
    {
        var names = BoxPortFinder.PortNames();
        var found = BoxPortFinder.FindBoxPort();
        portBox.Items.Clear();
        portBox.Items.AddRange([.. names]);
        if (box is not null) return;  // connected: keep the box's summary
        if (found is not null && names.Contains(found))
        {
            portBox.SelectedItem = found;
            boxStatus.Text = $"Found the wake box on {found}. Press Connect.";
        }
        else
        {
            if (names.Count > 0) portBox.SelectedIndex = 0;
            boxStatus.Text = "Plug the wake box into this PC with its USB cable, then press Refresh.";
        }
    }

    private async Task ConnectAsync()
    {
        if (portBox.SelectedItem is not string name)
        {
            boxStatus.Text = "Pick the wake box's port first.";
            return;
        }
        Disconnect();
        await Run(boxStatus, $"Connecting on {name}…", async () =>
        {
            var link = await Task.Run(() => BoxLink.Open(name));
            try
            {
                BoxInfo info;
                try
                {
                    info = await ReadInfoAsync(link);
                }
                catch (TimeoutException)
                {
                    info = await ReadInfoAsync(link);  // the box may have been restarting
                }
                box = link;
                return BoxProtocol.Describe(info);
            }
            catch
            {
                link.Dispose();
                throw;
            }
        });
    }

    private async Task ScanAsync()
    {
        await Run(wifiStatus, "Looking for networks (about 10 seconds)…", async () =>
        {
            networks = BoxProtocol.ParseScan(await box!.SendAsync(BoxProtocol.WifiScan, BoxProtocol.IsScanEnd, ScanWait));
            networkBox.Items.Clear();
            networkBox.Items.AddRange([.. networks.Select(n => n.Name)]);
            return networks.Count == 0
                ? "The box found no 2.4 GHz networks. Check the router's 2.4 GHz band is on."
                : $"Found {networks.Count} networks, strongest first. Pick yours, type its password, then press Connect.";
        });
    }

    private async Task JoinWifiAsync()
    {
        var name = networkBox.Text;
        var known = networks.FirstOrDefault(n => n.Name == name);
        var ssid = known?.SsidBytes ?? Encoding.UTF8.GetBytes(name);
        var password = passwordBox.Text;
        var problem = name.Length == 0 ? "Pick your network first." : BoxProtocol.CheckSsid(ssid) ?? BoxProtocol.CheckPassword(password);
        if (problem is null && known is { Secured: true } && password.Length == 0) problem = "Type the Wi-Fi password.";
        if (problem is null && known is { Secured: false } && password.Length > 0) problem = "That network is open: leave the password empty.";
        var adapter = ThisPc.DefaultRouteAdapter();
        if (problem is null && adapter is null)
        {
            problem = "Setup can't find this PC's network adapter. Connect this PC to your network (with any VPN off), then try again.";
        }
        if (problem is not null)
        {
            wifiStatus.Text = problem;
            return;
        }
        await Run(wifiStatus, "Connecting the box to Wi-Fi (up to 45 seconds)…", async () =>
        {
            Expect(await box!.SendAsync(BoxProtocol.WifiSetLine(ssid, password), BoxProtocol.IsResultFor("wifi"), JoinWait), "wifi");
            Expect(await box.SendAsync(BoxProtocol.SetPcMacLine(adapter!.Mac), BoxProtocol.IsResultFor("set"), ShortWait), "set");
            passwordBox.Clear();
            boxStatus.Text = BoxProtocol.Describe(await ReadInfoAsync(box));
            return $"Connected. The box uses this network from now on, and looks for this PC on its \"{adapter.Name}\" adapter.";
        });
    }

    private void ShowAppLink()
    {
        using var window = new AppLinkWindow();
        window.ShowDialog(this);
    }

    private async Task PairAsync()
    {
        var answer = MessageBox.Show(this,
            "A new pairing unpairs the phone paired before, if any.\n\nPair a phone now?",
            "Pair phone", MessageBoxButtons.OKCancel, MessageBoxIcon.Question);
        if (answer != DialogResult.OK) return;
        using (var window = new PairingWindow(WakePairingText))
        {
            // Before `pair new`: if Windows won't hide the code, the old phone stays paired.
            if (!window.HideFromCapture())
            {
                phoneStatus.Text = "Windows wouldn't hide the code from screenshots, so Setup didn't make a new pairing.";
                return;
            }
            string? code = null;
            await Run(phoneStatus, "Making a new pairing…", async () =>
            {
                var reply = Expect(await box!.SendAsync(BoxProtocol.PairNew, BoxProtocol.IsResultFor("pair"), PairWait), "pair");
                var problem = PairingCode.Check(reply);
                if (problem is not null) throw new BoxException($"The box sent a pairing code Setup can't read ({problem}). Press Pair phone to try again.");
                code = reply;
                return "Scan the code with the RigWake app.";
            });
            if (code is null) return;
            window.ShowCode(code);
            code = null;
            window.ShowDialog(this);
        }
        await Run(phoneStatus, "Checking the box…", async () =>
        {
            boxStatus.Text = BoxProtocol.Describe(await ReadInfoAsync(box!));
            return "Done. If the phone didn't scan the code in time, press Pair phone again.";
        });
    }

    /// <summary>
    /// Pair screen… and Unpair screen: Setup asks, then starts RigWake Screen's pairing program from
    /// Program Files as administrator, through Windows' prompt, with one word. Pairing, that program
    /// makes the pairing and shows its code in a window of its own. Setup waits for its end and
    /// shows the sentence for its exit code. Setup reads and writes no screen file. No wake box needed.
    /// </summary>
    private async Task RunScreenProgramAsync(ScreenPairProgram.Does does)
    {
        var pair = does == ScreenPairProgram.Does.Pair;
        var answer = MessageBox.Show(this, pair ? ScreenPairProgram.PairQuestion : ScreenPairProgram.UnpairQuestion,
            pair ? "Pair screen" : "Unpair screen", MessageBoxButtons.OKCancel, MessageBoxIcon.Question);
        if (answer != DialogResult.OK) return;
        var program = ScreenPairProgram.ProgramPath;
        var missing = ScreenPairProgram.Missing(program);
        if (missing is not null)
        {
            screenStatus.Text = missing;
            return;
        }
        busy = true;
        UpdateButtons();
        screenStatus.Text = pair
            ? "Windows asks for permission. Then the code shows in a window of its own for 2 minutes, or until you close it."
            : "Windows asks for permission…";
        try
        {
            var start = ScreenPairProgram.StartInfo(does, program!, Environment.GetFolderPath(Environment.SpecialFolder.System));
            using var process = Process.Start(start);
            if (process is null)
            {
                screenStatus.Text = "Windows didn't start RigWake Screen's pairing program, so nothing changed.";
                return;
            }
            await process.WaitForExitAsync();
            screenStatus.Text = ScreenPairProgram.Sentence(does, process.ExitCode);
        }
        catch (Win32Exception e)
        {
            screenStatus.Text = ScreenPairProgram.NotStarted(e);
        }
        catch (InvalidOperationException)
        {
            screenStatus.Text = "Setup couldn't read how the pairing program ended. Press the button again to be sure.";
        }
        finally
        {
            busy = false;
            UpdateButtons();
        }
    }

    private async Task ResetPingAsync()
    {
        await Run(alsoStatus, "Resetting the ping check…", async () =>
        {
            Expect(await box!.SendAsync(BoxProtocol.PingFlagClear, BoxProtocol.IsResultFor("pingflag"), ShortWait), "pingflag");
            return "Done. The box relearns whether this PC answers ping.";
        });
    }

    private static async Task<BoxInfo> ReadInfoAsync(BoxLink link)
    {
        var reply = await link.SendAsync(BoxProtocol.Info, BoxProtocol.IsInfoEnd, ShortWait);
        var info = BoxProtocol.ParseInfo(reply);
        return info.Version == "?" ? throw new BoxException("That port doesn't answer like a wake box.") : info;
    }

    /// <summary>The detail of "word ok [detail]"; throws a <see cref="BoxException"/> for "word error reason".</summary>
    private static string Expect(IReadOnlyList<string> reply, string word)
    {
        var result = BoxProtocol.ParseResult(reply[^1], word)!;
        return result.Ok ? result.Detail : throw new BoxException(BoxProtocol.Explain(word, result.Detail));
    }

    /// <summary>Runs one box action with the buttons off, and puts its outcome in <paramref name="status"/>.</summary>
    private async Task Run(Label status, string working, Func<Task<string>> action)
    {
        busy = true;
        UpdateButtons();
        status.Text = working;
        try
        {
            status.Text = await action();
        }
        catch (BoxException e)
        {
            status.Text = e.Message;
        }
        catch (TimeoutException)
        {
            status.Text = "The box didn't answer in time. Check the USB cable, then try again.";
        }
        catch (Exception e) when (e is IOException or InvalidOperationException or UnauthorizedAccessException)
        {
            var wasConnected = box is not null;
            Disconnect();
            status.Text = "";
            boxStatus.Text = wasConnected
                ? "Lost the wake box. Check the USB cable, then press Connect."
                : "Couldn't open that port. If another program is using it (like a serial monitor), close it, then press Connect.";
        }
        finally
        {
            busy = false;
            UpdateButtons();
        }
    }

    private void Disconnect()
    {
        var old = box;
        box = null;
        old?.Dispose();
        networks = [];
        networkBox.Items.Clear();
        networkBox.Text = "";
        UpdateButtons();
    }

    private void UpdateButtons()
    {
        // "Get the app…" works without the box: it only shows the address. The screen's
        // pairing is kept on this PC, so its buttons don't need the box either.
        portBox.Enabled = refreshButton.Enabled = connectButton.Enabled = appButton.Enabled = !busy;
        screenPairButton.Enabled = screenUnpairButton.Enabled = !busy;
        foreach (var button in new[] { scanButton, wifiButton, pairButton, pingButton })
        {
            button.Enabled = !busy && box is not null;
        }
        networkBox.Enabled = passwordBox.Enabled = box is not null;
    }

    private static Button MakeButton(string text) => new() { Text = text, AutoSize = true };

    private static Label MakeStatus() => new() { AutoSize = true, MaximumSize = new Size(460, 0) };

    private static Label MakeHeading(string text) => new()
    {
        Text = text,
        AutoSize = true,
        Font = new Font("Segoe UI", 10F, FontStyle.Bold),
        Margin = new Padding(3, 14, 3, 3),
    };

    private static Label MakeCaption(string text) => new()
    {
        Text = text,
        AutoSize = false,
        Size = new Size(80, 23),
        TextAlign = ContentAlignment.MiddleLeft,
        Anchor = AnchorStyles.Left,
    };

    private static Label MakeHint(string text) => new()
    {
        Text = text,
        AutoSize = true,
        MaximumSize = new Size(460, 0),
        ForeColor = SystemColors.GrayText,
    };

    private static FlowLayoutPanel MakeRow(params Control[] controls)
    {
        var row = new FlowLayoutPanel { AutoSize = true, WrapContents = false, Margin = Padding.Empty };
        row.Controls.AddRange(controls);
        return row;
    }

    /// <summary>A button with Windows' shield: what it starts asks for an administrator.</summary>
    private sealed class ShieldButton : Button
    {
        private const int BcmSetShield = 0x160C;

        [DllImport("user32.dll")]
        private static extern IntPtr SendMessageW(IntPtr hWnd, int msg, IntPtr wParam, IntPtr lParam);

        public ShieldButton() => FlatStyle = FlatStyle.System;  // Windows draws the shield only on its own style

        protected override void OnHandleCreated(EventArgs e)
        {
            base.OnHandleCreated(e);
            SendMessageW(Handle, BcmSetShield, IntPtr.Zero, 1);
        }
    }
}
