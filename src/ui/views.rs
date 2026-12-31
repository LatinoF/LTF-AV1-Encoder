//! Page layouts. State changes live in the parent module.

use super::icons::{self, Icon};
use super::picker::{ColorPicker, PickerInput};
use super::widgets::*;
use super::*;
use crate::commands::format_time;
use crate::queue::{Status, Vmaf};
use crate::report::format_size;

/// Name, symbol, and text width of the tabs in Settings.
pub(super) const SETTINGS_TABS: [(&str, Icon, f64); 4] = [
    ("General", Icon::Tune, 48.0),
    ("Encoding", Icon::Film, 57.0),
    ("Customization", Icon::Palette, 89.0),
    ("Data", Icon::Database, 29.0),
];
/// Space between the settings of a run.
const COLUMN_SPACE: f64 = 24.0;
/// Height of a file in the list.
const ROW_HEIGHT: f64 = 56.0;
/// Text widths of the numbers of a run: FPS, elapsed, and ETA.
const NUMBERS: [f64; 3] = [54.0, 106.0, 82.0];
/// Height of the accent buttons.
const SWATCH: f64 = 40.0;

impl MainWindow {
    fn content_width(&self) -> f64 {
        layout::content_width(self.window.width, self.pane_open)
    }

    pub(super) fn page_view(&self, ctx: &Ctx) -> View {
        match self.page {
            Page::Encoder => self.encoder_page(ctx),
            Page::Logs => self.logs_page(ctx),
            Page::Settings => self.settings_page(ctx),
        }
    }

    // ----------------------------------------------------------- Encoder

    fn encoder_page(&self, ctx: &Ctx) -> View {
        stack(vec![
            page_header("Encoder", &self.status),
            self.files_card(ctx),
            self.encoding_settings(ctx),
            card(self.progress()),
            self.run_row(ctx),
        ])
    }

    /// Height of the list: what the window leaves for it.
    fn list_height(&self) -> f64 {
        /// Everything else on the page, with both lists beside each other.
        const OTHERS: f64 = 554.0;
        /// Two files.
        const LEAST: f64 = 2.0 * ROW_HEIGHT + 6.0 + 22.0;
        let others = if self.two_columns() { OTHERS } else { OTHERS + 67.0 };
        let others = if self.one_run_row() { others } else { others + 32.0 + CARD_GAP };
        (self.window.height - others).max(LEAST)
    }

    /// The list of files, which takes dropped ones.
    fn files_card(&self, ctx: &Ctx) -> View {
        let free = !self.state.run.is_active();
        let any = !self.items.is_empty();
        let completed = self.items.iter().any(|item| item.status == Status::Completed);
        let count = match self.items.len() {
            1 => "1 file".into(),
            count => format!("{count} files"),
        };
        let height = self.list_height();
        let list = if any {
            let rows = self.items.iter().map(|item| KeyedView::new(item.id, self.file_row(ctx, item, free)));
            ScrollViewer::new()
                .automation_id("scroll-files")
                .height(height - 2.0)
                .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                .content(
                    Border::new()
                        // Room for the scroll bar too.
                        .padding(10.0)
                        .content(StackPanel::new().spacing(6.0).keyed_children(rows)),
                )
        } else {
            Border::new().height(height - 2.0).content(
                middle_dim("Drop MKV and MP4 files here").horizontal_alignment(HorizontalAlignment::Center),
            )
        };
        let over = self.dragging && free;
        let list = well(over, StackPanel::new().keyed_children([KeyedView::new(u64::from(any), list)]));
        // Without room for the names, only the symbols.
        let names = self.content_width() >= 80.0 + 3.0 * 48.0 + layout::text_width(250.0);
        let action = |icon, name, enabled, message| {
            if names {
                command(ctx, icon, name, None, enabled, message)
            } else {
                icon_button(ctx, icon, name, enabled, message)
            }
        };
        let content = stack_spaced(
            CARD_GAP,
            vec![
                split_row(section(Icon::Folder, "Files"), middle_dim(count).into()),
                list,
                split_row(
                    horizontal(
                        8.0,
                        vec![
                            action(Icon::ClearDone, "Remove completed", free && completed, Message::RemoveCompleted),
                            action(Icon::Delete, "Clear list", free && any, Message::ClearFiles),
                        ],
                    ),
                    action(Icon::Add, "Add files", free, Message::ChooseFiles),
                ),
            ],
        );
        let drop = DragDropAction::new(DragDropOperation::Copy).caption("Add files");
        Border::new()
            .background(ThemeBrush::CardBackground)
            .border_brush(ThemeBrush::CardStroke)
            .border_thickness(1.0)
            .corner_radius(8.0)
            .padding(16.0)
            .drop_policy(if free { DragDropPolicy::new().storage_items(drop) } else { DragDropPolicy::new() })
            .on_drag_enter(ctx.callback(|_: DragKind| Message::FilesDragged(true)))
            .on_drag_leave(ctx.message(Message::FilesDragged(false)))
            .on_drop(ctx.callback(Message::FilesDropped))
            .content(content)
    }

    fn file_row(&self, ctx: &Ctx, item: &Item, free: bool) -> View {
        let kind = item.path.extension().unwrap_or_default().to_string_lossy().to_uppercase();
        let resolution = if item.resolution.is_empty() { "Reading…" } else { &item.resolution };
        let mut facts = vec![kind, resolution.to_owned(), format_size(item.size as i64)];
        match item.vmaf {
            Vmaf::None => {}
            Vmaf::Scores(mean, lowest) => facts.push(format!("VMAF {mean:.2} (min {lowest:.2})")),
            Vmaf::Unavailable => facts.push("VMAF unavailable".into()),
        }
        if !item.error.is_empty() {
            facts.push(item.error.replace(['\r', '\n'], " "));
        }
        let (name, tone) = match item.status {
            Status::Queued => ("Queued", Tone::Attention),
            Status::Processing => ("Processing", Tone::Attention),
            Status::Paused => ("Paused", Tone::Caution),
            Status::Comparing => ("VMAF check", Tone::Attention),
            Status::Completed => ("Completed", Tone::Success),
            Status::Failed => ("Failed", Tone::Critical),
            Status::Canceled => ("Canceled", Tone::Caution),
        };
        let at_work = matches!(item.status, Status::Processing | Status::Comparing);
        let facts = facts.join("  ·  ");
        Border::new()
            .background(ThemeBrush::CardBackground)
            .border_brush(ThemeBrush::CardStroke)
            .border_thickness(1.0)
            .corner_radius(6.0)
            .height(ROW_HEIGHT)
            .padding(Thickness::new(14.0, 0.0, 10.0, 0.0))
            .content(
                Grid::new()
                    .columns([
                        GridLength::STAR,
                        GridLength::Pixel(24.0 + layout::text_width(74.0)),
                        GridLength::Pixel(BADGE),
                    ])
                    .column_spacing(10.0)
                    .children((
                        cell(
                            0,
                            stack_spaced(
                                2.0,
                                vec![
                                    middle(item.name())
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .tooltip(item.path.display().to_string()),
                                    middle_dim(&facts).tooltip(facts.clone()),
                                ],
                            ),
                        ),
                        cell(1, badge(name, tone, at_work, self.is_dark)),
                        cell(2, remove_button(ctx, "Remove file", free, self.is_dark, Message::RemoveFile(item.id))),
                    )),
            )
    }

    /// Whether two lists go beside each other, which they do unless the open
    /// navigation leaves too little of a small window.
    fn two_columns(&self) -> bool {
        self.content_width() >= 480.0
    }

    /// The choices for the next run.
    fn encoding_settings(&self, ctx: &Ctx) -> View {
        let settings = &self.settings;
        let mut crf: Vec<(Option<u8>, String)> = Vec::new();
        if settings.show_auto_crf {
            crf.push((None, format!("Auto · VMAF 95 or 90, else CRF {}", settings.crf)));
        }
        crf.extend(settings.crf_values().into_iter().map(|value| (Some(value), crf_name(value))));
        let chosen = (!settings.auto_crf).then_some(settings.crf);
        let presets = settings.presets().into_iter().map(|value| {
            let speed = PRESET_SPEEDS.get(usize::from(value)).copied().unwrap_or_default();
            (value, format!("{} · {speed}", preset_name(value)))
        });
        let above = |name: &str, list: View| stack_spaced(4.0, vec![middle(name).into(), list]);
        let lists = vec![
            above("CRF", list(ctx, "CRF", crf, chosen, Message::SetCrf)),
            above("Preset", list(ctx, "Preset", presets.collect(), settings.preset, Message::SetPreset)),
        ];
        let row = |name: &str, tip: &str, value: bool, enabled: bool, message: fn(bool) -> Message| {
            // A switch is higher than what can be seen of it.
            Border::new().margin(Thickness::new(0.0, -4.0, 0.0, -4.0)).content(horizontal(
                12.0,
                vec![
                    switch_if(enabled, name, value, ctx.callback(message)),
                    middle(name).opacity(if enabled { 1.0 } else { 0.45 }).tooltip(tip),
                ],
            ))
        };
        let switches = vec![
            row(
                "Remove extra tracks",
                "Keeps only Italian, English, and Japanese audio and subtitles",
                settings.filter_tracks,
                true,
                Message::SetFilterTracks,
            ),
            row(
                "Keep UND tracks",
                "Also keeps audio and subtitles without a language",
                settings.keep_undetermined,
                settings.filter_tracks,
                Message::SetKeepUndetermined,
            ),
            row(
                "VMAF check",
                "Compares every tenth frame of the result with the source",
                settings.vmaf,
                true,
                Message::SetVmaf,
            ),
            row(
                "Keep images",
                "Keeps cover images as attachments",
                settings.keep_images,
                true,
                Message::SetKeepImages,
            ),
        ];
        card(stack_spaced(
            CARD_GAP,
            vec![
                section(Icon::Settings, "Encoding settings"),
                grid_of(if self.two_columns() { 2 } else { 1 }, CARD_GAP, lists),
                grid_of(2, 0.0, switches),
            ],
        ))
    }

    /// Bar with what goes on written in it.
    fn progress(&self) -> View {
        const HEIGHT: f64 = 34.0;
        let run = &self.state.run;
        let active = run.is_active();
        let mut place = format!("File {} of {}", run.file.max(1), run.total);
        // Of the whole run, as the bar.
        let done = run.done as f64 + run.part.filter(|_| active).unwrap_or(0.0);
        let share = (done / run.total.max(1) as f64).clamp(0.0, if active { 0.99 } else { 1.0 });
        place += &format!("  ·  {:.0}%", (share * 100.0).floor());
        let failed = self.items.iter().filter(|item| item.status == Status::Failed).count();
        let (text, tone) = match run.phase {
            Phase::Ready => ("Ready".into(), None),
            Phase::Running => (place, None),
            Phase::Paused => (format!("{place}  ·  Paused"), None),
            Phase::Stopping => ("Stopping…".into(), None),
            Phase::Completed => ("Completed".into(), Some(Tone::Success)),
            Phase::Partly => (format!("Finished, {failed} failed"), Some(Tone::Critical)),
            Phase::Canceled => ("Canceled".into(), Some(Tone::Caution)),
        };
        // Inside the card and the frame of the bar.
        let width = self.content_width() - 34.0 - 2.0;
        let filled = (width * share).floor();
        let accent = self.high_contrast_color.unwrap_or_else(|| configured_accent(&self.settings));
        let mut layers = Vec::new();
        if matches!(run.phase, Phase::Running | Phase::Stopping) {
            // The light goes through what is not filled yet, and comes from
            // under the round end of the filled part.
            let left = (filled - 16.0).max(0.0);
            let Color { r, g, b, .. } = accent;
            // An element keeps its color, so another one makes a new element.
            let look = format!("sheen-{:02X}{r:02X}{g:02X}{b:02X}", if self.is_dark { 120 } else { 105 });
            let light = Grid::new()
                .automation_id(look.clone())
                .horizontal_alignment(HorizontalAlignment::Left)
                .margin(Thickness::new(left, 0.0, 0.0, 0.0))
                .width(width - left);
            layers.push(KeyedView::new(look, light));
        }
        if filled > 0.0 {
            // Mixed with the ground, so the text stays readable on every color.
            let (ground, strength) = if self.is_dark { (32.0, 0.7) } else { (243.0, 0.5) };
            let mix = |part: u8| (f64::from(part) * strength + ground * (1.0 - strength)).round() as u8;
            let Color { r, g, b, .. } = tone.map_or(accent, |tone| tone.color(self.is_dark));
            let fill = Border::new()
                .horizontal_alignment(HorizontalAlignment::Left)
                .width(filled)
                .corner_radius(7.0)
                .background(Color::rgb(mix(r), mix(g), mix(b)))
                .content(View::empty());
            layers.push(KeyedView::new("fill", fill));
        }
        layers.push(KeyedView::new(
            "text",
            middle(text).font_weight(FontWeight::SEMI_BOLD).horizontal_alignment(HorizontalAlignment::Center),
        ));
        well(false, Grid::new().height(HEIGHT - 2.0).keyed_children(layers))
    }
    /// Whether the numbers and the buttons have room beside each other.
    fn one_run_row(&self) -> bool {
        let numbers = 3.0 * NUMBER_SPACE + 16.0 + NUMBERS.iter().map(|text| layout::text_width(*text)).sum::<f64>();
        self.content_width() >= numbers + 12.0 + 104.0 + layout::text_width(130.0)
    }

    /// The numbers of the run and the buttons for it.
    fn run_row(&self, ctx: &Ctx) -> View {
        let run = &self.state.run;
        let active = run.is_active();
        let time = |seconds: Option<f64>| seconds.map_or_else(|| "--:--:--".into(), format_time);
        // How long it took stays there after the end.
        let elapsed = (run.phase != Phase::Ready).then(|| run.clock.seconds());
        let fps = run.fps.clone().filter(|_| active).unwrap_or_else(|| "--".into());
        let [first, second, third] = NUMBERS;
        let numbers = horizontal(
            8.0,
            vec![
                number("FPS", &fps, first),
                number("Elapsed", &time(elapsed), second),
                number("ETA", &time(run.left.filter(|_| active)), third),
            ],
        );
        let main = match run.phase {
            Phase::Running | Phase::Stopping => {
                command(ctx, Icon::Pause, "Pause", None, run.phase == Phase::Running, Message::Pause(true))
            }
            Phase::Paused => command(ctx, Icon::Play, "Resume", accent_if(true), true, Message::Pause(false)),
            _ => command(ctx, Icon::Play, "Start processing", accent_if(true), !self.items.is_empty(), Message::Start),
        };
        let can_stop = active && run.phase != Phase::Stopping;
        let buttons = horizontal(
            8.0,
            vec![
                command(ctx, Icon::Cancel, "Stop", None, can_stop, Message::Stop),
                StackPanel::new().keyed_children([KeyedView::new(format!("{:?}", run.phase), main)]),
            ],
        );
        if self.one_run_row() {
            split_row(numbers, buttons)
        } else {
            stack(vec![numbers, Border::new().horizontal_alignment(HorizontalAlignment::Right).content(buttons)])
        }
    }
    // -------------------------------------------------------------- Logs

    /// As high as the window. The lines scroll in their box, the newest at the
    /// bottom.
    fn logs_page(&self, ctx: &Ctx) -> View {
        /// Lines that share one block of text; only the newest block changes.
        const BLOCK: u64 = 100;
        let any = !self.log.is_empty();
        let mut blocks: Vec<(u64, Vec<&str>)> = Vec::new();
        for (index, line) in self.log.iter().enumerate() {
            let block = (self.log_first + index as u64) / BLOCK;
            match blocks.last_mut() {
                Some((last, lines)) if *last == block => lines.push(line),
                _ => blocks.push((block, vec![line])),
            }
        }
        let blocks = blocks.into_iter().map(|(block, lines)| {
            KeyedView::new(
                block,
                TextBlock::new()
                    .text(lines.join("\n"))
                    .font_size(13.0)
                    .is_text_selection_enabled(true)
                    .text_wrapping(TextWrapping::Wrap),
            )
        });
        let content = if any {
            StackPanel::new().keyed_children(blocks)
        } else {
            dim("Logs will appear here when processing starts.")
        };
        let lines = ScrollViewer::new()
            .automation_id("latest-log")
            .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
            .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
            .content(Border::new().padding(Thickness::new(16.0, 12.0, 16.0, 12.0)).content(content));
        let buttons = horizontal(
            8.0,
            vec![
                command(ctx, Icon::Copy, "Copy", None, any, Message::CopyLog),
                command(ctx, Icon::Delete, "Clear", None, any, Message::ClearLog),
            ],
        );
        Grid::new()
            .rows([GridLength::Auto, GridLength::STAR, GridLength::Auto])
            .row_spacing(CARD_GAP)
            .children((
                page_header("Logs", &self.status),
                Border::new().grid_row(1).content(well(false, lines)),
                Border::new().grid_row(2).horizontal_alignment(HorizontalAlignment::Right).content(buttons),
            ))
    }
    // ---------------------------------------------------------- Settings

    fn settings_page(&self, ctx: &Ctx) -> View {
        let tabs = SETTINGS_TABS.map(|(id, icon, text)| Tab {
            id,
            label: id.into(),
            name: format!("{id} settings"),
            icon,
            text,
        });
        let tabs = tab_bar(
            ctx,
            &tabs,
            self.settings_tab,
            self.content_width(),
            Message::SettingsTabSelected,
            self.is_dark,
            true,
        );
        let body = match self.settings_tab {
            "Encoding" => self.encoding_tab(ctx),
            "Customization" => self.customization_settings(ctx),
            "Data" => self.data_settings(ctx),
            _ => self.general_settings(ctx),
        };
        stack(vec![
            page_header("Settings", &self.status),
            tabs,
            // Built anew for each tab, so a field never shows the value of
            // another tab's field.
            StackPanel::new().keyed_children([KeyedView::new(self.settings_tab, body)]),
        ])
    }

    fn encoding_tab(&self, ctx: &Ctx) -> View {
        let settings = &self.settings;
        let row = |name: String, tip: &str, shown: bool, enabled: bool, message: Callback<bool>| {
            // A long name may take two lines in a narrow window.
            let text = TextBlock::new()
                .text(&name)
                .text_wrapping(TextWrapping::Wrap)
                .vertical_alignment(VerticalAlignment::Center)
                .tooltip(tip);
            // A switch is higher than what can be seen of it.
            Border::new().margin(Thickness::new(0.0, -4.0, 0.0, -4.0)).content(
                Grid::new()
                    .columns([GridLength::Auto, GridLength::STAR])
                    .column_spacing(12.0)
                    .children((cell(0, switch_if(enabled, &name, shown, message)), cell(1, text))),
            )
        };
        let options = |name: &str, rows: Vec<View>| {
            card(stack_spaced(CARD_GAP, vec![title(name).into(), stack_spaced(0.0, rows)]))
        };
        let shown = settings.crf_values();
        let mut crf = vec![row(
            "Auto".into(),
            "Searches the CRF of each file",
            settings.show_auto_crf,
            true,
            ctx.callback(Message::ShowAutoCrf),
        )];
        crf.extend(settings::CRF_VALUES.map(|value| {
            let is_shown = shown.contains(&value);
            // One has to stay.
            let enabled = !is_shown || shown.len() > 1;
            let message = ctx.callback(move |shown| Message::ShowCrf(value, shown));
            row(crf_name(value), "Show in the CRF list", is_shown, enabled, message)
        }));
        let shown = settings.presets();
        let presets = (0..crate::commands::PRESETS).map(|value| {
            let is_shown = shown.contains(&value);
            let enabled = !is_shown || shown.len() > 1;
            let message = ctx.callback(move |shown| Message::ShowPreset(value, shown));
            row(preset_name(value), "Show in the preset list", is_shown, enabled, message)
        });
        let lists = [options("CRF options", crf), options("Preset options", presets.collect())];
        let lists = if self.two_columns() {
            // The names of the presets are longer.
            Grid::new()
                .columns([GridLength::Star(5.0), GridLength::Star(6.0)])
                .column_spacing(CARD_GAP)
                .keyed_children(lists.into_iter().enumerate().map(|(index, list)| {
                    KeyedView::new(index as u64, Border::new().grid_column(index as i32).content(list))
                }))
        } else {
            stack(lists.into())
        };
        let report = row(
            "Generate report".into(),
            "Creates a Markdown report with a comparison when processing finishes",
            settings.report,
            true,
            ctx.callback(Message::SetReport),
        );
        stack(vec![card(report), lists])
    }
    fn general_settings(&self, ctx: &Ctx) -> View {
        let settings = &self.settings;
        let row = |name: &str, value: bool, message: fn(bool) -> Message| {
            setting(name, switch(name, value, ctx.callback(message)))
        };
        let start = row("Start with Windows", self.start_with_windows, Message::SetStartWithWindows);
        let mut switches = Vec::new();
        let mut cards = Vec::new();
        if settings::TRAY {
            switches.extend([
                start,
                row("Start minimized", settings.start_minimized, Message::SetStartMinimized),
                row("Close to tray", settings.close_to_tray, Message::SetCloseToTray),
                row("Minimize to tray", settings.minimize_to_tray, Message::SetMinimizeToTray),
            ]);
        } else {
            // Alone, so that the others stay in pairs.
            cards.push(start);
        }
        switches.extend([
            row("Check for updates", settings.check_updates, Message::SetCheckUpdates),
            row("Install updates automatically", settings.auto_update, Message::SetAutoUpdate),
        ]);
        cards.extend([columns(self.content_width(), 2, switches), self.update_setting(ctx)]);
        stack(cards)
    }

    fn update_setting(&self, ctx: &Ctx) -> View {
        let current = env!("CARGO_PKG_VERSION");
        let note = if self.state.update_note.is_empty() {
            format!("Version {current}")
        } else {
            format!("Version {current} · {}", self.state.update_note)
        };
        let action = match &self.state.update {
            Some(version) => command(
                ctx,
                Icon::Download,
                &format!("Install {version}"),
                Some(ButtonStyle::Accent),
                !self.state.update_busy,
                Message::InstallUpdate,
            ),
            None => command(ctx, Icon::Refresh, "Check now", None, !self.state.update_busy, Message::CheckUpdates),
        };
        setting_with_note("Updates", &note, action)
    }

    fn customization_settings(&self, ctx: &Ctx) -> View {
        let modes = [
            ("light", "Light", Icon::Light, 30.0),
            ("system", "System", Icon::System, 46.0),
            ("dark", "Dark", Icon::Dark, 29.0),
        ]
        .map(|(id, label, icon, text)| Tab {
            id,
            label: label.into(),
            name: format!("{label} mode"),
            icon,
            text,
        });
        // As wide as its names need in the chosen font.
        let bar = 104.0 + layout::text_width(105.0) + 32.0;
        let appearance = Border::new().width(bar).content(tab_bar(
            ctx,
            &modes,
            &self.settings.theme,
            bar,
            Message::SetTheme,
            self.is_dark,
            false,
        ));
        let fonts = &crate::fonts::FONTS;
        let selected = fonts.iter().position(|font| font.id == self.settings.font).unwrap_or_default();
        // Filled by the framework, so every name is shown in its own font. The
        // box hides its own text, see windows-reactor; the app's font is the
        // chosen one.
        let font = Grid::new().width(CONTROL_WIDTH).children((
            ComboBox::new()
                .automation_id(format!("fonts-{selected}"))
                .automation_name("Font")
                .width(CONTROL_WIDTH)
                .on_selection_changed(ctx.callback(move |index: Option<usize>| {
                    index
                        .and_then(|index| fonts.get(index))
                        .map_or(Message::Nothing, |font| Message::SetFont(font.id))
                })),
            Border::new()
                .automation_id("overlay")
                .margin(Thickness::new(12.0, 0.0, 36.0, 0.0))
                .horizontal_alignment(HorizontalAlignment::Left)
                .vertical_alignment(VerticalAlignment::Center)
                .content(middle(fonts.get(selected).map_or("", |font| font.name))),
        ));
        let library = self.settings.icon_pack.as_str();
        let both = icons::has_both_types(library);
        // One column before the longest name would be cut: the bar, the name, and
        // the padding of a card and its columns, twice.
        let needed = (bar + layout::text_width(76.0) + 48.0) * 2.0 + CARD_GAP;
        let most = if self.content_width() < needed { 1 } else { 2 };
        stack(vec![
            columns(
                self.content_width(),
                most,
                vec![
                    setting("Appearance", appearance),
                    setting("Font", font),
                    setting(
                        "Icon library",
                        choice(ctx, "Icon library", &icons::LIBRARIES, library, true, Message::SetIconLibrary),
                    ),
                    setting(
                        "Icon type",
                        choice(
                            ctx,
                            "Icon type",
                            &icons::TYPES,
                            if both { &self.settings.icon_type } else { "outline" },
                            both,
                            Message::SetIconType,
                        ),
                    ),
                ],
            ),
            self.accent_colors(ctx),
        ])
    }

    /// Card with a name and one button per choice, spread over the width;
    /// `most` is the number of them in a row that has the room.
    fn swatches(&self, ctx: &Ctx, title: &str, most: usize, choices: Vec<Swatch>) -> View {
        const NARROWEST: f64 = 44.0;
        let name_width = layout::text_width(66.0);
        let width = self.content_width() - 42.0 - name_width - 24.0;
        let per_row = if width >= NARROWEST * most as f64 { most } else { most.div_ceil(2) };
        card(
            Grid::new()
                .columns([GridLength::Pixel(name_width), GridLength::STAR])
                .column_spacing(24.0)
                .children((
                    cell(0, middle(title)),
                    Border::new().grid_column(1).content(swatch_grid(ctx, per_row, true, choices)),
                )),
        )
    }

    /// All accent colors and the custom one.
    fn accent_colors(&self, ctx: &Ctx) -> View {
        let current = configured_accent(&self.settings);
        let mut custom = true;
        let mut choices = Vec::new();
        for (name, value) in settings::ACCENT_PRESETS {
            let (r, g, b) = AppSettings::parse_accent(value).unwrap_or_default();
            let color = Color::rgb(r, g, b);
            let active = color == current;
            custom &= !active;
            choices.push(Swatch {
                name: name.to_owned(),
                active,
                message: Message::SetAccent(color),
                look: color_look(color, self.is_dark),
            });
        }
        choices.push(Swatch {
            name: "Custom color".into(),
            active: custom,
            message: Message::OpenColorPicker,
            look: rainbow_look(),
        });
        self.swatches(ctx, "Accent", choices.len(), choices)
    }

    fn data_settings(&self, ctx: &Ctx) -> View {
        stack(vec![
            setting(
                "App data folder",
                button(ctx, Icon::Folder, "Open folder", Message::OpenDataFolder),
            ),
            setting(
                "Reset settings",
                button(ctx, Icon::Refresh, "Reset", Message::ResetPreferences),
            ),
        ])
    }

    // ----------------------------------------------------------- Dialogs

    pub(super) fn dialogs(&self, ctx: &Ctx) -> Vec<View> {
        vec![
            dialog(Dialog {
                open: self.confirm_exit,
                title: "Stop processing?",
                width: 400.0,
                content: label(
                    "Files are still being processed. Exiting stops that and discards the unfinished output.",
                ),
                primary: Some((Icon::Power, "Exit", true)),
                close: "Cancel",
                closed: ctx.callback(Message::ExitDialogClosed),
            }),
            dialog(Dialog {
                open: self.confirm_reset,
                title: "Reset settings?",
                width: 400.0,
                content: label("All preferences will be restored to their defaults. This cannot be undone."),
                primary: Some((Icon::Refresh, "Reset", true)),
                close: "Cancel",
                closed: ctx.callback(Message::ResetDialogClosed),
            }),
            View::component::<ColorPicker>(PickerInput {
                color: self.color_pick,
                closed: ctx.callback(Message::ColorPicked),
            }),
        ]
    }
}

const CRF_QUALITY: [&str; 8] = [
    "Maximum quality",
    "Highest quality",
    "Very high quality",
    "High quality",
    "Moderately high quality",
    "Medium quality",
    "Low quality",
    "Lowest quality",
];
const PRESET_NAMES: [&str; 14] = [
    "Research quality",
    "Premium VOD, near-research",
    "Premium VOD, quality margin",
    "High-end VOD",
    "Premium VOD baseline",
    "Quality-tuned VOD",
    "VOD baseline (default)",
    "Throughput-bound VOD",
    "Live with quality budget",
    "Live",
    "Standard live",
    "Low-latency live",
    "Low-latency live with margin",
    "Real-time, lowest quality",
];
/// Compared with preset 6.
const PRESET_SPEEDS: [&str; 14] = [
    "~0.05x", "~0.1x", "~0.2x", "~0.4x", "~0.6x", "~0.8x", "1.0x", "~1.5x", "~2-3x", "~3-4x", "~5x", "~6-7x", "~8x",
    "~10x",
];

fn crf_name(crf: u8) -> String {
    let place = settings::CRF_VALUES.iter().position(|value| *value == crf);
    format!("{crf} · {}", place.map_or("", |place| CRF_QUALITY[place]))
}

fn preset_name(preset: u8) -> String {
    format!("{preset} · {}", PRESET_NAMES.get(usize::from(preset)).copied().unwrap_or_default())
}

/// List of values with their names. The mouse wheel goes through them too.
fn list<T: Copy + PartialEq + 'static>(
    ctx: &Ctx,
    name: &str,
    options: Vec<(T, String)>,
    selected: T,
    message: fn(T) -> Message,
) -> View {
    let values: Vec<T> = options.iter().map(|(value, _)| *value).collect();
    let names: Vec<String> = options.into_iter().map(|(_, name)| name).collect();
    // Built anew when its entries change, or its old choice would point to
    // another one.
    let key = names.join("\n");
    let place = values.iter().position(|value| *value == selected);
    let combo = ComboBox::new()
        .automation_id(format!("wheel-{}", values.len()))
        .automation_name(name)
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .items_source(names)
        .selected_index(place)
        .on_selection_changed(ctx.callback(move |index: Option<usize>| {
            index.and_then(|index| values.get(index).copied()).map_or(Message::Nothing, message)
        }));
    StackPanel::new().keyed_children([KeyedView::new(key, combo)])
}

/// Items of equal width, `per_row` in each row.
fn grid_of(per_row: usize, space: f64, items: Vec<View>) -> View {
    let rows = items.len().div_ceil(per_row);
    let cells = items.into_iter().enumerate().map(|(index, item)| {
        KeyedView::new(
            index as u64,
            Border::new()
                .grid_column((index % per_row) as i32)
                .grid_row((index / per_row) as i32)
                .content(item),
        )
    });
    Grid::new()
        .columns(vec![GridLength::STAR; per_row])
        .rows(vec![GridLength::Auto; rows])
        .column_spacing(COLUMN_SPACE)
        .row_spacing(space)
        .keyed_children(cells.collect::<Vec<_>>())
}

/// One of several looks to choose from.
struct Swatch {
    name: String,
    active: bool,
    message: Message,
    look: View,
}
fn color_look(color: Color, dark: bool) -> View {
    let look = Border::new().corner_radius(6.0).background(color);
    if crate::color::blends_in((color.r, color.g, color.b), dark) {
        look.border_brush(Color::rgb(128, 128, 128)).border_thickness(1.0).content(View::empty())
    } else {
        look.content(View::empty())
    }
}

/// Every color at once, for the custom one.
fn rainbow_look() -> View {
    Border::new().corner_radius(6.0).content(
        Image::new()
            .source_data(EncodedImage::from_static(include_bytes!("../../assets/images/rainbow.png")))
            .height(SWATCH)
            .stretch(Stretch::Fill),
    )
}

/// `tips` shows the names under the pointer; not in a dialog, where the
/// framework fails on them.
fn swatch_grid(ctx: &Ctx, per_row: usize, tips: bool, choices: Vec<Swatch>) -> View {
    let rows = choices.len().div_ceil(per_row);
    let swatches = choices
        .into_iter()
        .enumerate()
        .map(|(index, Swatch { name, active, message, look })| {
            // The ring lies on top, so the picture keeps its size.
            let ring = Border::new()
                .automation_id("overlay")
                .corner_radius(6.0)
                .border_brush(ThemeBrush::PrimaryText)
                .border_thickness(if active { 2.0 } else { 0.0 })
                .content(
                    // Keeps the ring apart from a color like its own.
                    Border::new()
                        .automation_id("overlay")
                        .corner_radius(4.0)
                        .border_brush(ThemeBrush::SolidBackground)
                        .border_thickness(if active { 2.0 } else { 0.0 })
                        .content(View::empty()),
                );
            let button = Button::new()
                .style(ButtonStyle::Subtle)
                .automation_name(if active { format!("{name}, selected") } else { name.clone() })
                .min_width(0.0)
                .height(SWATCH)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                .horizontal_content_alignment(HorizontalAlignment::Stretch)
                .on_click(ctx.message(message))
                .content(
                    Border::new()
                        // Covers the padding and border of the button.
                        .margin(Thickness::new(-12.0, -6.0, -12.0, -7.0))
                        .height(SWATCH)
                        .content(Grid::new().children((look, ring))),
                );
            let button = if tips { button.tooltip(name) } else { button };
            KeyedView::new(
                index as u64,
                Border::new()
                    .grid_column((index % per_row) as i32)
                    .grid_row((index / per_row) as i32)
                    .content(button),
            )
        })
        .collect::<Vec<_>>();
    Grid::new()
        .columns(vec![GridLength::STAR; per_row])
        .rows(vec![GridLength::Auto; rows])
        .column_spacing(8.0)
        .row_spacing(8.0)
        .keyed_children(swatches)
}
