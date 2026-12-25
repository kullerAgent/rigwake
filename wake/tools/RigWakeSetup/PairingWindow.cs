using System.Runtime.InteropServices;

namespace RigWake.Setup;

/// <summary>
/// Shows the pairing QR code for 2 minutes. Screenshots, screen recorders and
/// Windows Recall see this window as blank; if Windows won't allow that, the
/// code isn't shown at all.
/// </summary>
internal sealed class PairingWindow : Form
{
    private const uint WdaMonitor = 0x1;
    private const uint WdaExcludeFromCapture = 0x11;
    private const int ShowSeconds = 120;

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetWindowDisplayAffinity(IntPtr hWnd, uint dwAffinity);

    private readonly PictureBox picture = new() { SizeMode = PictureBoxSizeMode.AutoSize, Anchor = AnchorStyles.None };
    private readonly Label countdown = new() { AutoSize = true, Anchor = AnchorStyles.None };
    private readonly System.Windows.Forms.Timer tick = new() { Interval = 1000 };
    private readonly Label instructions = new() { AutoSize = true, MaximumSize = new Size(420, 0) };
    private Bitmap? qr;
    private int secondsLeft = ShowSeconds;

    /// <param name="instructions">What to scan the code with, and not to share it: two lines.</param>
    public PairingWindow(string instructions)
    {
        this.instructions.Text = instructions;
        SuspendLayout();
        AutoScaleDimensions = new SizeF(96F, 96F);
        AutoScaleMode = AutoScaleMode.Dpi;
        Font = new Font("Segoe UI", 10F);
        Text = "Pair phone";
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false;
        MinimizeBox = false;
        ShowInTaskbar = false;
        StartPosition = FormStartPosition.CenterParent;
        AutoSize = true;
        AutoSizeMode = AutoSizeMode.GrowAndShrink;

        var done = new Button { Text = "Done", AutoSize = true, Anchor = AnchorStyles.None, DialogResult = DialogResult.OK };
        var layout = new TableLayoutPanel
        {
            AutoSize = true,
            ColumnCount = 1,
            Padding = new Padding(16),
        };
        layout.Controls.Add(this.instructions);
        layout.Controls.Add(picture);
        layout.Controls.Add(countdown);
        layout.Controls.Add(done);
        Controls.Add(layout);
        AcceptButton = done;
        ShowCountdown();
        tick.Tick += (_, _) =>
        {
            if (--secondsLeft <= 0) Close();
            else ShowCountdown();
        };
        ResumeLayout(false);
        PerformLayout();
    }

    /// <summary>True once Windows hides this window from screen capture.</summary>
    public bool IsHiddenFromCapture { get; private set; }

    /// <summary>The text above the code.</summary>
    public string Instructions => instructions.Text;

    /// <summary>
    /// Creates the window (not yet visible) and hides it from capture. False if
    /// Windows refused. Call this before making a pairing.
    /// </summary>
    public bool HideFromCapture()
    {
        CreateHandle();
        return IsHiddenFromCapture;
    }

    /// <summary>Draws the code. It only appears while the window is hidden from capture.</summary>
    public void ShowCode(string code)
    {
        qr?.Dispose();
        qr = QrImage.Make(code, LogicalToDeviceUnits(6));
        picture.Image = IsHiddenFromCapture ? qr : null;
    }

    protected override void OnHandleCreated(EventArgs e)
    {
        base.OnHandleCreated(e);
        IsHiddenFromCapture = SetWindowDisplayAffinity(Handle, WdaExcludeFromCapture)
            || SetWindowDisplayAffinity(Handle, WdaMonitor);
        picture.Image = IsHiddenFromCapture ? qr : null;
    }

    protected override void OnShown(EventArgs e)
    {
        base.OnShown(e);
        tick.Start();
    }

    protected override void OnFormClosed(FormClosedEventArgs e)
    {
        tick.Stop();
        picture.Image = null;
        base.OnFormClosed(e);
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing)
        {
            tick.Dispose();
            qr?.Dispose();
        }
        base.Dispose(disposing);
    }

    private void ShowCountdown() => countdown.Text = $"Closes in {secondsLeft / 60}:{secondsLeft % 60:00}";
}
