namespace RigWake.Setup;

/// <summary>
/// Shows the RigWake app's address as a QR code, so the phone's camera can open it
/// in Chrome. The address isn't secret, so unlike the pairing window this one can
/// be captured.
/// </summary>
internal sealed class AppLinkWindow : Form
{
    private readonly Bitmap qr;

    public AppLinkWindow()
    {
        SuspendLayout();
        AutoScaleDimensions = new SizeF(96F, 96F);
        AutoScaleMode = AutoScaleMode.Dpi;
        Font = new Font("Segoe UI", 10F);
        Text = "Get the app";
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false;
        MinimizeBox = false;
        ShowInTaskbar = false;
        StartPosition = FormStartPosition.CenterParent;
        AutoSize = true;
        AutoSizeMode = AutoSizeMode.GrowAndShrink;

        qr = QrImage.Make(AppAddress.Url, LogicalToDeviceUnits(6));
        var close = new Button { Text = "Close", AutoSize = true, Anchor = AnchorStyles.None, DialogResult = DialogResult.OK };
        var layout = new TableLayoutPanel
        {
            AutoSize = true,
            ColumnCount = 1,
            Padding = new Padding(16),
        };
        layout.Controls.Add(new Label
        {
            AutoSize = true,
            MaximumSize = new Size(420, 0),
            Text = "Scan this with the phone's camera to open RigWake in Chrome.\n"
                + "Then, in Chrome's ⋮ menu, tap Add to Home screen, then Install.",
        });
        layout.Controls.Add(new PictureBox { Image = qr, SizeMode = PictureBoxSizeMode.AutoSize, Anchor = AnchorStyles.None });
        layout.Controls.Add(new Label { AutoSize = true, Anchor = AnchorStyles.None, Text = AppAddress.Url });
        layout.Controls.Add(close);
        Controls.Add(layout);
        AcceptButton = close;
        ResumeLayout(false);
        PerformLayout();
    }

    protected override void Dispose(bool disposing)
    {
        if (disposing) qr.Dispose();
        base.Dispose(disposing);
    }
}
