using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage.Streams;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly DispatcherTimer portalTimer = new() { Interval = TimeSpan.FromMilliseconds(450) };

    partial void OnPreviewClosed() => portalTimer.Stop();

    private static StackPanel PortalStack(params UIElement[] children)
    {
        var stack = new StackPanel { Spacing = 10 };
        foreach (var child in children) stack.Children.Add(child);
        return stack;
    }

    private static TextBlock PortalNote(string text = "")
    {
        var note = Caption(text);
        note.TextWrapping = TextWrapping.Wrap;
        note.TextTrimming = TextTrimming.None;
        return note;
    }

    private static TextBlock PortalText(string text = "") => new()
    {
        Text = text, IsTextSelectionEnabled = true, TextWrapping = TextWrapping.Wrap,
    };

    private static string Field(JsonElement item, string key) => item.GetProperty(key).GetString() ?? "";

    private Task CopyPortalText(string text)
    {
        var data = new DataPackage();
        data.SetText(text);
        if (!Clipboard.SetContentWithOptions(data, new ClipboardContentOptions { IsAllowedInHistory = false, IsRoamable = false }))
            throw new InvalidOperationException("Clipboard busy. Try again.");
        Notify("Copied locally.");
        return Task.CompletedTask;
    }

    private static async Task<BitmapImage> PictureAsync(JsonElement encoded)
    {
        using var stream = new InMemoryRandomAccessStream();
        using (var writer = new DataWriter(stream))
        {
            writer.WriteBytes(encoded.GetBytesFromBase64());
            await writer.StoreAsync();
            writer.DetachStream();
        }
        stream.Seek(0);
        var source = new BitmapImage();
        await source.SetSourceAsync(stream);
        return source;
    }

    private sealed class PortalImage(bool live)
    {
        internal readonly Image Image = new() { Stretch = Stretch.Uniform };
        internal readonly Border Frame = new() { CornerRadius = new CornerRadius(6) };
        internal readonly TextBlock Title = Heading("");
        internal readonly Border Empty = live
            ? RustyUi.Empty("\uE70F", "Waiting for ink", "Draw on the paired phone. Keep a snapshot to preserve a frame in Captures as you continue drawing.")
            : RustyUi.Empty("\uE91B", "No captures yet", "Send a photo, scan or drawing from the paired phone. Up to six captures stay in memory.");
        internal readonly TextBlock Hint = PortalNote(live
            ? "Keep a snapshot to preserve this frame in Captures, even as you continue drawing." : "");
        internal readonly TextBox Name = new() { Header = "New file name after Portal-", MaxLength = 128 };
        internal readonly ComboBox Format = new() { Header = "File type", HorizontalAlignment = HorizontalAlignment.Stretch };
        internal readonly ScrollViewer Page = new();
        internal readonly StackPanel Workspace = PortalStack();
        internal Button? UseLast;
        internal readonly TextBlock LastExport = PortalText();
        internal readonly Dictionary<long, (string Name, int Format)> Edits = [];
        internal readonly ProgressBar Busy = new() { IsIndeterminate = true, Visibility = Visibility.Collapsed };
        internal long Id;
        internal long Loading;
        internal bool Saving;

        internal async Task Render(MainWindow host, JsonElement picture)
        {
            if (Saving) return;
            if (!live && Id != 0) Edits[Id] = (Name.Text, Math.Max(0, Format.SelectedIndex));
            if (picture.ValueKind != JsonValueKind.Object)
            {
                Image.Source = null;
                Id = Loading = 0;
                Workspace.Visibility = Busy.Visibility = Visibility.Collapsed;
                Empty.Visibility = Visibility.Visible;
                Title.Text = "";
                return;
            }
            long id = picture.GetProperty("id").GetInt64();
            if (id == Id || id == Loading) return;
            Loading = id;
            if (!live || Id == 0)
            {
                Empty.Visibility = Workspace.Visibility = Visibility.Collapsed;
                Busy.Visibility = Visibility.Visible;
                Image.Source = null;
                Id = 0;
            }
            try
            {
                var preview = await PictureAsync(await host.CallAsync(new { op = "preview", id }));
                if (Loading != id || Saving) return;
                string title = Field(picture, "title");
                if (!live && title == "Live tablet") title = "Drawing";
                Title.Text = $"{(live ? "Drawing" : title)}   ·   {Field(picture, "dimensions")}";
                Image.Source = preview;
                bool ink = picture.GetProperty("ink").GetBoolean();
                // The drawing surface mirrors the phone's paper; exported ink stays transparent.
                Frame.Background = ink ? new SolidColorBrush(Microsoft.UI.Colors.White) : null;
                if (!live || Id == 0)
                {
                    var edit = Edits.GetValueOrDefault(id, ($"{title.Replace(' ', '-')}-{DateTime.Now:yyyyMMdd-HHmmss}-{id}", 0));
                    Name.Text = edit.Item1;
                    Format.ItemsSource = ink ? new[] { "PNG" } : new[] { "PNG", "JPEG", "PDF" };
                    Format.SelectedIndex = edit.Item2;
                }
                Id = id;
                Empty.Visibility = Visibility.Collapsed;
                Workspace.Visibility = Visibility.Visible;
            }
            finally
            {
                if (Loading == id)
                {
                    Loading = 0;
                    Busy.Visibility = Visibility.Collapsed;
                    Empty.Visibility = ShowIf(Id == 0);
                }
            }
        }
    }

    private void BuildPages()
    {
        var adapter = new ComboBox { Header = "Private IPv4 adapter", PlaceholderText = "Choose the network used by your phone", HorizontalAlignment = HorizontalAlignment.Stretch };
        var adapterNote = PortalNote("List local adapters, then choose Wi-Fi or Ethernet. Only the selected address will listen.");
        var status = Heading("Offline");
        status.TextWrapping = TextWrapping.Wrap;
        var explanation = PortalText("No listening port. Start only on a trusted private network.");
        var duration = PortalNote();
        duration.Visibility = Visibility.Collapsed;
        var upload = new ProgressBar { IsIndeterminate = true, Visibility = Visibility.Collapsed };
        var countdown = new ProgressBar { Maximum = 120, Visibility = Visibility.Collapsed };
        AutomationProperties.SetName(upload, "Receiving from phone");
        AutomationProperties.SetName(countdown, "Time left to pair");
        var qr = new Image { MaxWidth = 282, MaxHeight = 282, Stretch = Stretch.Uniform, Visibility = Visibility.Collapsed };
        AutomationProperties.SetName(qr, "Private pairing QR code");
        var digits = PortalText();
        digits.FontSize = 26;
        digits.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
        digits.CharacterSpacing = 100;
        digits.TextAlignment = TextAlignment.Center;
        var offline = PortalStack();
        var review = PortalStack();
        var linkedTools = PortalStack();
        var inbox = PortalText();
        var disconnect = new List<Button>();
        var photos = new PortalImage(false);
        var tablet = new PortalImage(true);
        var picker = new ComboBox { Header = "Captures", HorizontalAlignment = HorizontalAlignment.Stretch };
        var prevCapture = IconButton("\uE76B", "Previous capture");
        var nextCapture = IconButton("\uE76C", "Next capture");
        prevCapture.VerticalAlignment = nextCapture.VerticalAlignment = VerticalAlignment.Bottom;
        var navigation = Row(prevCapture, picker, nextCapture);
        var liveLayout = PortalText();
        var exportList = PortalStack();
        var exportRows = new List<(long Id, string Path, string Time)>();
        var exportPanel = new Expander
        {
            Header = "Exports this session", Content = new ScrollViewer { Content = exportList, MaxHeight = 330 },
            HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch
        };
        var code = new TextBox { IsReadOnly = true, AcceptsReturn = true, TextWrapping = TextWrapping.Wrap, MinHeight = 165, MaxHeight = 440 };
        AutomationProperties.SetName(code, "Latest code text");
        var codeTitle = Heading("");
        var codeEmpty = RustyUi.Empty("\uE8C8", "Waiting for a code",
            "On the paired phone, photograph one QR or linear barcode with a clear border.");
        var codeActions = PortalStack();
        var codePage = new ScrollViewer();
        var permissions = Heading("Remote controls locked");
        permissions.TextWrapping = TextWrapping.Wrap;
        var detail = PortalText();
        var lastKey = RustyUi.Cell("");
        var keyCount = RustyUi.Cell("", numeric: true);
        var keys = PortalStack();
        var deck = new ComboBox[6];
        var layoutState = PortalNote("Reading saved assignments…");
        var controlsPage = new ScrollViewer();
        JsonElement[] networks = [], captures = [];
        JsonElement ink = default, displayedCode = default;
        string[] slotIds = [], defaults = [], saved = [];
        long revision = -1, session = 0;
        string stage = "offline", check = "", peer = "";
        bool selecting = false, hasCode = false, polling = false, repeat = false, slides = false, media = false, pairing = false, savingLayout = false;

        bool LayoutChanged() => slotIds.Length > 0 && deck.Where((item, index) =>
            item.SelectedIndex >= 0 && slotIds[item.SelectedIndex] != saved[index]).Any();

        void DescribeLayout()
        {
            if (savingLayout || slotIds.Length == 0 || deck.Any(item => item.SelectedIndex < 0)) return;
            layoutState.Text = LayoutChanged()
                ? "Unsaved changes. Apply for this session or save the assignments."
                : "Showing saved assignments. Permissions are never saved.";
        }

        Button PageLink(string label, int page) => ActionButton(label, () =>
        {
            GoTo(page);
            return Task.CompletedTask;
        });

        CanClosePreviewAsync = async () =>
        {
            if (photos.Saving || tablet.Saving || pairing || savingLayout)
            {
                Notify("Wait for the current operation to finish.", InfoBarSeverity.Warning);
                return false;
            }
            return (stage == "offline" && captures.Length == 0 && ink.ValueKind != JsonValueKind.Object && !hasCode && !LayoutChanged()) ||
                await ConfirmAsync("Close Portal?", "Disconnect the phone and clear in-memory captures, ink, code text and unsaved layout edits. Save what you need first.", "Close Portal");
        };

        async Task LoadCode()
        {
            codeActions.Visibility = ShowIf(hasCode);
            codeEmpty.Visibility = ShowIf(!hasCode);
            if (!hasCode)
            {
                codeTitle.Text = "";
                code.Text = "";
                displayedCode = default;
                return;
            }
            if (codePage.Visibility != Visibility.Visible) return;
            var reading = await CallAsync(new { op = "code" });
            if (reading.ValueKind != JsonValueKind.Object) return;
            displayedCode = reading;
            codeTitle.Text = Field(reading, "format");
            if (code.Text != Field(reading, "text")) code.Text = Field(reading, "text");
        }

        void ShowExport(PortalImage pane)
        {
            string? lastPath = exportRows.FirstOrDefault(row => row.Id == pane.Id).Path;
            pane.LastExport.Text = lastPath == null ? "No saved copy of this frame in session history." : $"Last saved: {lastPath}";
            if (pane.UseLast is { } useLast) useLast.Visibility = ShowIf(exportRows.Count > 0);
        }

        async Task LoadCapture()
        {
            prevCapture.IsEnabled = picker.SelectedIndex > 0;
            nextCapture.IsEnabled = picker.SelectedIndex >= 0 && picker.SelectedIndex < captures.Length - 1;
            await photos.Render(this, picker.SelectedIndex >= 0 && picker.SelectedIndex < captures.Length ? captures[picker.SelectedIndex] : default);
            ShowExport(photos);
            foreach (var id in photos.Edits.Keys.ToArray())
                if (!captures.Any(c => c.GetProperty("id").GetInt64() == id)) photos.Edits.Remove(id);
        }

        async Task LoadTablet()
        {
            await tablet.Render(this, ink);
            ShowExport(tablet);
        }

        async Task RefreshGallery(JsonElement gallery)
        {
            var items = gallery.GetProperty("captures").EnumerateArray().ToArray();
            if (!captures.Select(c => c.GetProperty("id").GetInt64()).SequenceEqual(items.Select(c => c.GetProperty("id").GetInt64())))
            {
                long selected = picker.SelectedIndex >= 0 && picker.SelectedIndex < captures.Length
                    ? captures[picker.SelectedIndex].GetProperty("id").GetInt64() : 0;
                bool added = items.Length > captures.Length;
                selecting = true;
                captures = items;
                picker.Header = $"Captures   ·   {captures.Length}/6";
                picker.ItemsSource = captures.Select((item, index) =>
                    $"{index + 1}   ·   {(Field(item, "title") == "Live tablet" ? "Drawing" : Field(item, "title"))}   ·   {Field(item, "dimensions")}").ToArray();
                int keep = Array.FindIndex(captures, item => item.GetProperty("id").GetInt64() == selected);
                picker.SelectedIndex = keep < 0 ? captures.Length - 1 : keep;
                navigation.Visibility = ShowIf(captures.Length > 0);
                photos.Hint.Text = captures.Length == 6 ? "Captures full. Save and remove one before receiving another." :
                    "Use ← / → to browse. Delete requests removal.";
                selecting = false;
                if (added) Notify($"New capture · {captures.Length} of 6 in memory.", InfoBarSeverity.Success);
                if (photos.Page.Visibility == Visibility.Visible || captures.Length == 0) await LoadCapture();
            }
            ink = gallery.GetProperty("tablet");
            hasCode = gallery.GetProperty("hasCode").GetBoolean();
            inbox.Text = $"{captures.Length} of 6 captures in memory" +
                (ink.ValueKind == JsonValueKind.Object ? "   ·   Drawing ready" : "") +
                (hasCode ? "   ·   Code ready" : "");
            string notice = Field(gallery, "notice");
            if (notice == "Code") Notify("Code received. Open Code reader for plain text.");
            if (tablet.Page.Visibility == Visibility.Visible) await LoadTablet();
            await LoadCode();
        }

        var presentation = new Button();
        var mediaDeck = new Button();
        void DisplayStatus(JsonElement state)
        {
            string previous = stage;
            stage = Field(state, "stage");
            bool linked = stage == "linked", waiting = stage == "waiting", off = stage == "offline";
            foreach (var button in disconnect) button.Visibility = ShowIf(!off);
            offline.Visibility = ShowIf(off);
            review.Visibility = ShowIf(waiting);
            linkedTools.Visibility = ShowIf(linked);
            duration.Visibility = ShowIf(!off);
            qr.Visibility = ShowIf(stage == "inviting");
            if (stage != "inviting") qr.Source = null;
            countdown.Visibility = ShowIf(stage is "inviting" or "waiting");
            upload.Visibility = ShowIf(!off && state.GetProperty("receiving").GetBoolean());
            peer = waiting || linked ? Field(state, "peer") : "";
            check = waiting ? Field(state, "check") : "";
            digits.Text = check;
            slides = linked && state.GetProperty("slides").GetBoolean();
            media = linked && state.GetProperty("media").GetBoolean();
            keys.Visibility = ShowIf(linked);
            liveLayout.Text = linked ? "Phone layout: " + string.Join(" · ", state.GetProperty("deck").EnumerateArray().Select(item => item.GetString())) : "";
            presentation.Content = slides ? "Lock presentation" : "Enable presentation";
            mediaDeck.Content = media ? "Lock media deck" : "Enable media deck";
            permissions.Text = !linked ? "Remote controls locked" :
                $"Presentation {(slides ? "on" : "off")}   ·   Media {(media ? "on" : "off")}";
            detail.Text = linked ? $"Phone: {peer}" :
                "Approve a phone to enable controls. Both permissions reset on every disconnect.";
            if (linked)
            {
                keyCount.Text = $"{state.GetProperty("actions").GetInt32():N0}";
                lastKey.Text = Field(state, "last") is { Length: > 0 } key ? key : "None yet";
            }
            if (off)
            {
                session = 0;
                portalTimer.Stop();
                status.Text = "Offline";
                duration.Text = "";
                explanation.Text = Field(state, "reason");
                if (explanation.Text.Length == 0) explanation.Text = "No listening port. Start only on a trusted private network.";
                if (previous != "offline") Notify(explanation.Text);
                return;
            }
            session = state.GetProperty("session").GetInt64();
            int left = state.GetProperty("seconds").GetInt32();
            countdown.Value = left;
            duration.Text = $"HTTP · {Field(state, "address")}   ·   {left / 60}:{left % 60:00} remaining";
            status.Text = linked ? $"Connected to {peer}" : waiting ? $"Check phone {peer}" : "Scan this private QR with your phone";
            explanation.Text = linked ?
                $"Keep the phone page open. Last contact: {state.GetProperty("silence").GetInt32()}s ago. Access ends after 150s without contact." :
                waiting ? "Compare all six digits. Approve only the expected phone. This allows image uploads, ink and code reading for up to 30 minutes." :
                "Open the local link, then compare the six digits here. One phone only. Never share the QR.";
            if (waiting && previous != "waiting") GoTo(0);
        }

        async Task Refresh()
        {
            if (polling) { repeat = true; return; }
            polling = true;
            try
            {
                do
                {
                    repeat = false;
                    var state = await CallAsync(new { op = "poll", revision });
                    DisplayStatus(state);
                    if (state.TryGetProperty("gallery", out var gallery))
                    {
                        await RefreshGallery(gallery);
                        revision = state.GetProperty("revision").GetInt64();
                    }
                } while (repeat);
            }
            finally { polling = false; }
        }

        async Task Stop()
        {
            if (session == 0) return;
            await CallAsync(new { op = "stop", session });
            await Refresh();
        }

        async Task Adapters()
        {
            adapterNote.Text = "Reading available private adapters…";
            var result = await CallAsync(new { op = "adapters" });
            networks = result.EnumerateArray().ToArray();
            adapter.ItemsSource = networks.Select(n => $"{Field(n, "ip")}   ·   {Field(n, "name")}").ToArray();
            adapter.SelectedIndex = -1;
            adapterNote.Text = networks.Length == 0 ? "No active private IPv4 adapter. Connect to a trusted LAN, then try again." :
                "Choose the adapter on the same subnet as the phone.";
        }

        async Task Pair()
        {
            if (adapter.SelectedIndex < 0) throw new InvalidOperationException("List adapters, then choose this PC’s address.");
            string ip = Field(networks[adapter.SelectedIndex], "ip");
            if (!await ConfirmAsync($"Listen on {ip}?", "HTTP is not encrypted. Someone on this network could see or alter data. Use only trusted networks. The invitation expires in two minutes.", "Show pairing QR")) return;
            pairing = true;
            try
            {
                var result = await CallAsync(new { op = "start", ip, pid = Environment.ProcessId, confirmed = true });
                session = result.GetProperty("session").GetInt64();
                try { qr.Source = await PictureAsync(result.GetProperty("qr")); }
                catch { await Stop(); throw; }
                portalTimer.Start();
                await Refresh();
            }
            finally { pairing = false; }
        }

        async Task Approve()
        {
            var request = new { op = "approve", session, check, peer, confirmed = true };
            if (!await ConfirmAsync($"Approve phone {peer}?", $"Verify {check} on the other screen. Remote keys stay locked until you enable them.", "Digits match — approve")) return;
            await CallAsync(request);
            await Refresh();
        }

        void ShowExportHistory()
        {
            exportList.Children.Clear();
            exportPanel.Visibility = ShowIf(exportRows.Count > 0);
            exportPanel.Header = $"Exports this session · {exportRows.Count}";
            exportList.Children.Add(ActionButton("Clear export history", async () =>
            {
                if (!await ConfirmAsync("Clear export history?", "Remove session paths and forget the last folder. Saved files and captures will not change.", "Clear")) return;
                exportRows.Clear();
                ShowExportHistory();
            }));
            foreach (var row in exportRows)
            {
                var time = RustyUi.Cell(row.Time, numeric: true, muted: true);
                time.Width = 80;
                exportList.Children.Add(Row(time, PortalText(row.Path), ActionButton("Copy path", () => CopyPortalText(row.Path))));
            }
            ShowExport(photos);
            ShowExport(tablet);
        }

        async Task Export(PortalImage pane, bool png = false, bool useLast = false)
        {
            if (photos.Saving || tablet.Saving || pane.Id == 0 || pane.Loading != 0) return;
            long id = pane.Id;
            string name = pane.Name.Text;
            string format = png ? "png" : pane.Format.SelectedIndex switch { 1 => "jpg", 2 => "pdf", _ => "png" };
            pane.Saving = true;
            pane.Busy.Visibility = Visibility.Visible;
            picker.IsEnabled = false;
            try
            {
                string? folder;
                if (useLast)
                {
                    if (exportRows.Count == 0) throw new InvalidOperationException("Use Save to folder to choose your first destination.");
                    folder = Path.GetDirectoryName(exportRows[0].Path);
                    if (!await ConfirmAsync("Save another copy?", $"Create Portal-{name.Trim()}.{format} in:\n{folder}\n\nExisting files are never replaced.", "Save copy")) return;
                }
                else folder = await OpenFolderAsync();
                if (folder == null) return;
                var result = await CallAsync(new { op = "export", id, folder, name, format });
                string path = result.GetString() ?? throw new InvalidOperationException("Check the destination for the exported copy.");
                exportRows.Insert(0, (id, path, DateTime.Now.ToString("t")));
                if (exportRows.Count > 30) exportRows.RemoveAt(30);
                ShowExportHistory();
                Notify($"Saved {path}", InfoBarSeverity.Success);
            }
            finally
            {
                pane.Saving = false;
                picker.IsEnabled = true;
                pane.Busy.Visibility = Visibility.Collapsed;
                if (tablet.Page.Visibility == Visibility.Visible) await LoadTablet();
            }
        }

        async Task Remove()
        {
            long id = photos.Id;
            if (photos.Saving || photos.Loading != 0 || id == 0 || !await ConfirmAsync("Remove this capture?",
                $"{photos.Title.Text}\n{photos.LastExport.Text}\nOnly the in-memory image will be removed. Saved files are unaffected.", "Remove")) return;
            await CallAsync(new { op = "remove", id, confirmed = true });
            await Refresh();
        }

        async Task Snapshot()
        {
            if (tablet.Saving || tablet.Loading != 0 || tablet.Id == 0) return;
            await CallAsync(new { op = "snapshot", id = tablet.Id });
            await Refresh();
        }

        void Shortcut(FrameworkElement page, VirtualKey key, VirtualKeyModifiers mods, Func<Task> action)
        {
            var shortcut = new KeyboardAccelerator { Key = key, Modifiers = mods };
            shortcut.Invoked += async (_, args) =>
            {
                if (page.Visibility != Visibility.Visible) return;
                if (mods == VirtualKeyModifiers.None && FocusManager.GetFocusedElement(Root.XamlRoot) is TextBox or ComboBox) return;
                args.Handled = true;
                await GuardAsync(action);
            };
            page.KeyboardAccelerators.Add(shortcut);
        }

        Task BrowseCapture(int delta)
        {
            int index = picker.SelectedIndex + delta;
            if (picker.IsEnabled && index >= 0 && index < captures.Length) picker.SelectedIndex = index;
            return Task.CompletedTask;
        }

        void SetUpImage(PortalImage pane, bool live)
        {
            AutomationProperties.SetName(pane.Image, live ? "Latest tablet drawing" : "Selected capture");
            AutomationProperties.SetName(pane.Busy, "Loading or saving image");
            pane.Frame.Child = pane.Image;
            var fit = new CheckBox { Content = "Fit width" };
            void FitImage() => pane.Image.MaxHeight = fit.IsChecked == true
                ? double.PositiveInfinity : Math.Clamp(pane.Page.ActualHeight - (live ? 155 : 195), 250, 1200);
            fit.Click += (_, _) => FitImage();
            pane.Page.SizeChanged += (_, _) => FitImage();
            FitImage();
            var useLast = ActionButton("Use last folder", () => Export(pane, useLast: true));
            useLast.Visibility = Visibility.Collapsed;
            pane.UseLast = useLast;
            var buttons = RustyUi.Toolbar(ActionButton("Save to folder", () => Export(pane), true), useLast);
            var frameAction = ActionButton(live ? "Keep snapshot" : "Remove capture", live ? Snapshot : Remove);
            var menu = new MenuFlyout();
            void MenuEntry(string label, Func<Task> action)
            {
                var item = new MenuFlyoutItem { Text = label };
                item.Click += async (_, _) => await GuardAsync(action);
                menu.Items.Add(item);
            }
            MenuEntry("Save PNG", () => Export(pane, png: true));
            MenuEntry(live ? "Keep snapshot" : "Remove capture", live ? Snapshot : Remove);
            pane.Image.ContextFlyout = menu;
            Shortcut(pane.Page, VirtualKey.S, VirtualKeyModifiers.Control, () => Export(pane, png: true));
            var preview = PortalStack();
            if (live) preview.Children.Add(pane.Title);
            preview.Children.Add(RustyUi.Toolbar(fit, frameAction));
            preview.Children.Add(pane.Frame);
            preview.Children.Add(pane.Hint);
            var imageCard = Card(preview);
            var saveCard = Card(PortalStack(Heading("Save a copy"),
                RustyUi.Pair(pane.Name, pane.Format, 380, 2.3), buttons,
                PortalNote("Ctrl+S saves a new PNG. Ink keeps its transparency."),
                RustyUi.Inset(pane.LastExport),
                PortalNote("Choose a local disk folder. Existing files are never replaced. Save before closing.")));
            imageCard.VerticalAlignment = saveCard.VerticalAlignment = VerticalAlignment.Top;
            pane.Workspace.Children.Add(RustyUi.Pair(imageCard, saveCard, 760, 1.65));
            pane.Workspace.Visibility = Visibility.Collapsed;
            var content = PortalStack();
            if (!live) content.Children.Add(navigation);
            content.Children.Add(pane.Busy);
            content.Children.Add(pane.Empty);
            content.Children.Add(pane.Workspace);
            if (!live) content.Children.Add(exportPanel);
            pane.Page.Content = content;
        }

        async Task Permissions(bool toggleSlides)
        {
            bool enabled = toggleSlides ? !slides : !media;
            var request = new { op = "permissions", session, peer, control = toggleSlides ? "slides" : "media", enabled, confirmed = enabled };
            if (enabled && !await ConfirmAsync($"Allow remote keys from {peer}?",
                toggleSlides ? "Page Up and Page Down go to the foreground app. Bring your presentation to the front." :
                $"The approved phone may send only the assigned media keys.\n{liveLayout.Text}", "Enable for this session")) return;
            await CallAsync(request);
            await Refresh();
        }

        void SelectLayout(string[] ids)
        {
            for (int i = 0; i < deck.Length; i++) deck[i].SelectedIndex = Array.IndexOf(slotIds, ids[i]);
        }

        async Task LoadLayout(bool reload = false)
        {
            if (savingLayout || (!reload && slotIds.Length != 0)) return;
            if (reload && LayoutChanged() && !await ConfirmAsync("Reload saved layout?",
                "Replace unsaved layout edits with the saved assignments. The current phone’s access and active layout will not change.", "Reload")) return;
            savingLayout = true;
            try
            {
                var layout = await CallAsync(new { op = "layout", reload });
                var choices = layout.GetProperty("choices").EnumerateArray().ToArray();
                var labels = choices.Select(c => Field(c, "label")).ToArray();
                saved = layout.GetProperty("deck").Deserialize<string[]>() ?? [];
                defaults = layout.GetProperty("defaults").Deserialize<string[]>() ?? [];
                slotIds = choices.Select(c => Field(c, "id")).ToArray();
                foreach (var combo in deck) combo.ItemsSource = labels;
                SelectLayout(saved);
                if (reload) Notify("Saved assignments reloaded. An active phone layout is unchanged.");
            }
            finally { savingLayout = false; DescribeLayout(); }
        }

        async Task SaveLayout()
        {
            if (savingLayout || deck.Any(slot => slot.SelectedIndex < 0))
                throw new InvalidOperationException("Wait for the layout, then choose all six assignments.");
            if (!LayoutChanged()) { Notify("The layout is already saved."); return; }
            var choices = deck.Select(slot => slotIds[slot.SelectedIndex]).ToArray();
            var request = new { op = "saveLayout", session, deck = choices, previous = saved, confirmed = media };
            if (request.confirmed && !await ConfirmAsync("Change the live deck?", "The approved phone can use the new assignments immediately.", "Save layout")) return;
            savingLayout = true;
            try
            {
                await CallAsync(request);
                saved = choices;
                Notify("Saved the six assignments, not the permissions.", InfoBarSeverity.Success);
            }
            finally { savingLayout = false; DescribeLayout(); }
        }

        async Task UseLayout()
        {
            if (stage != "linked" || savingLayout) throw new InvalidOperationException("Approve a phone first.");
            if (deck.Any(slot => slot.SelectedIndex < 0)) throw new InvalidOperationException("Choose all six assignments.");
            var request = new { op = "useLayout", session, peer, deck = deck.Select(slot => slotIds[slot.SelectedIndex]).ToArray(), confirmed = true };
            if (!await ConfirmAsync("Apply this layout for now?",
                $"Phone: {peer}\n{string.Join(" · ", deck.Select(slot => slot.SelectedItem as string))}\nAccess permissions remain unchanged. Disconnect to end temporary use.", "Apply layout")) return;
            await CallAsync(request);
            await Refresh();
        }

        Button DisconnectButton()
        {
            var button = ActionButton("Disconnect", Stop);
            ToolTipService.SetToolTip(button, "Disconnect immediately (Ctrl+D)");
            button.Visibility = Visibility.Collapsed;
            disconnect.Add(button);
            return button;
        }

        portalTimer.Tick += async (_, _) => await GuardAsync(Refresh);
        var disconnectKey = new KeyboardAccelerator { Key = VirtualKey.D, Modifiers = VirtualKeyModifiers.Control };
        disconnectKey.Invoked += async (_, args) => { args.Handled = true; await GuardAsync(Stop); };
        Root.KeyboardAccelerators.Add(disconnectKey);
        var listAdapters = ActionButton("List adapters", Adapters);
        ToolTipService.SetToolTip(listAdapters, "Refresh local adapters (Ctrl+R)");
        var showQr = ActionButton("Show pairing QR", Pair, true);
        showQr.IsEnabled = false;
        adapter.SelectionChanged += (_, _) => showQr.IsEnabled = adapter.SelectedIndex >= 0;
        offline.Children.Add(adapterNote);
        offline.Children.Add(adapter);
        offline.Children.Add(RustyUi.Toolbar(listAdapters, showQr));
        review.Visibility = Visibility.Collapsed;
        review.Children.Add(RustyUi.Inset(digits));
        review.Children.Add(RustyUi.Toolbar(ActionButton("Digits match", Approve, true), ActionButton("Decline and stop", Stop)));
        linkedTools.Visibility = Visibility.Collapsed;
        linkedTools.Children.Add(RustyUi.Inset(inbox));
        linkedTools.Children.Add(RustyUi.Toolbar(PageLink("Review captures", 1), PageLink("Review controls", 4)));
        var pairingCard = Card(PortalStack(status, explanation, offline, qr, review, duration, countdown, upload, linkedTools));
        var networkCard = Card(PortalStack(Heading("Trusted private networks only"),
            PortalText("Pairing uses HTTP, not encryption. Keep the QR private and never forward the port."),
            PortalText("The phone can send still photos, scans, tablet drawings and codes. Review locally before saving. Remote controls start locked."),
            RustyUi.Inset(PortalNote("Keep the phone page open. Ctrl+D disconnects immediately without deleting your local work."))));
        pairingCard.VerticalAlignment = networkCard.VerticalAlignment = VerticalAlignment.Top;
        var connection = new ScrollViewer
        {
            Content = RustyUi.Pair(pairingCard, networkCard, 700, 1.35)
        };
        SetUpImage(photos, false);
        SetUpImage(tablet, true);
        navigation.Visibility = exportPanel.Visibility = Visibility.Collapsed;
        picker.SelectionChanged += async (_, _) => { if (!selecting) await GuardAsync(LoadCapture); };
        prevCapture.Click += async (_, _) => await GuardAsync(() => BrowseCapture(-1));
        nextCapture.Click += async (_, _) => await GuardAsync(() => BrowseCapture(1));
        Shortcut(photos.Page, VirtualKey.Left, VirtualKeyModifiers.None, () => BrowseCapture(-1));
        Shortcut(photos.Page, VirtualKey.Right, VirtualKeyModifiers.None, () => BrowseCapture(1));
        Shortcut(photos.Page, VirtualKey.Delete, VirtualKeyModifiers.None, Remove);
        Shortcut(connection, VirtualKey.R, VirtualKeyModifiers.Control, () => stage == "offline" ? Adapters() : Task.CompletedTask);
        Task CopyCode() => displayedCode.ValueKind == JsonValueKind.Object ? CopyPortalText(Field(displayedCode, "text")) : Task.CompletedTask;
        Shortcut(codePage, VirtualKey.C, VirtualKeyModifiers.Control, CopyCode);
        var codeButtons = RustyUi.Toolbar(ActionButton("Copy text", CopyCode, true), ActionButton("Clear result", async () =>
        {
            if (displayedCode.ValueKind != JsonValueKind.Object) return;
            var reading = displayedCode;
            if (!await ConfirmAsync("Clear this reading?", "The current plain-text result will be removed from Portal. The clipboard will not be changed.", "Clear")) return;
            await CallAsync(new { op = "clearCode", reading });
            await Refresh();
        }));
        codeActions.Children.Add(Card(PortalStack(codeTitle, code, codeButtons)));
        codeActions.Visibility = Visibility.Collapsed;
        var codeHelp = Card(PortalStack(Heading("Plain text only"),
            PortalText("Treat the result as untrusted. Portal never follows links or runs scanned content."),
            PortalNote("Each new scan replaces the previous result. Ctrl+C copies the current text.")));
        codeHelp.VerticalAlignment = VerticalAlignment.Top;
        codePage.Content = RustyUi.Pair(PortalStack(codeEmpty, codeActions), codeHelp, 700, 1.65);

        presentation.Click += async (_, _) => await GuardAsync(() => Permissions(true));
        mediaDeck.Click += async (_, _) => await GuardAsync(() => Permissions(false));
        keys.Visibility = Visibility.Collapsed;
        keys.Children.Add(RustyUi.Toolbar(presentation, mediaDeck));
        var recentKeys = PortalStack(
            RustyUi.Cells((RustyUi.Cell("Last key", muted: true), 1.5), (RustyUi.Cell("Keys sent", true, true), 1)),
            RustyUi.Cells((lastKey, 1.5), (keyCount, 1)));
        recentKeys.Spacing = 3;
        keys.Children.Add(RustyUi.Inset(recentKeys));
        keys.Children.Add(liveLayout);
        keys.Children.Add(ActionButton("Apply layout this session", UseLayout));
        for (int i = 0; i < deck.Length; i++)
        {
            var slot = new ComboBox { Header = $"Slot {i + 1}", HorizontalAlignment = HorizontalAlignment.Stretch };
            slot.SelectionChanged += (_, _) => DescribeLayout();
            deck[i] = slot;
        }
        var accessCard = Card(PortalStack(permissions, detail, keys,
            PortalNote("Presentation keys go to the foreground application. Focus your slideshow first. Media keys affect Windows and your active player.")));
        var deckCard = Card(PortalStack(Heading("Media deck"), layoutState, RustyUi.Tiles(deck, 165, 2),
            RustyUi.Toolbar(ActionButton("Save layout", SaveLayout, true), ActionButton("Revert edits", () =>
            {
                if (saved.Length == deck.Length) SelectLayout(saved);
                return Task.CompletedTask;
            }), ActionButton("Use defaults", () =>
            {
                if (defaults.Length == deck.Length) SelectLayout(defaults);
                return Task.CompletedTask;
            }), ActionButton("Reload saved layout", () => LoadLayout(true)))));
        deckCard.VerticalAlignment = accessCard.VerticalAlignment = VerticalAlignment.Top;
        controlsPage.Content = RustyUi.Pair(deckCard, accessCard, 730, 1.15);
        AddPage("Connection", "\uE701", connection, Refresh, DisconnectButton());
        AddPage("Captures", "\uE91B", photos.Page, LoadCapture, DisconnectButton());
        AddPage("Live tablet", "\uE70F", tablet.Page, LoadTablet, DisconnectButton());
        AddPage("Code reader", "\uE8C8", codePage, LoadCode, DisconnectButton());
        AddPage("Controls", "\uE9E9", controlsPage, () => LoadLayout(), DisconnectButton());
    }
}
