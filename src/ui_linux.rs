//! GTK window and native controls for the shared Agent Ledger UI.

use super::*;
use gtk::gdk::{self, keys::constants as key};
use gtk::glib::{self, ControlFlow, Propagation};
use gtk::prelude::*;
use std::time::Duration;

pub(super) struct Platform {
    window: gtk::Window,
    area: gtk::DrawingArea,
    fields: gtk::Fixed,
    search: gtk::Entry,
    from: gtk::Entry,
    to: gtk::Entry,
    css: gtk::CssProvider,
    toast_timer: Option<glib::SourceId>,
}

impl App {
    pub(super) fn style_controls(&self) {
        let css = format!(
            ".ledger-entry {{ background: #{:06x}; color: #{:06x}; box-shadow: none; border: 0;               border-radius: 0; padding: 0; min-height: 0; min-width: 0; font: 14px sans-serif; }}",
            th().field & 0xff_ffff,
            th().text & 0xff_ffff,
        );
        if let Err(error) = self.platform.css.load_from_data(css.as_bytes()) {
            eprintln!("Couldn't style the input fields: {error}");
        }
        self.invalidate();
    }

    pub(super) fn invalidate(&self) {
        self.platform.area.queue_draw();
    }

    pub(super) fn layout_edits(&self) {
        let p = &self.platform;
        let hide = self.detail.is_some()
            || self.export_open
            || self
                .menu
                .as_ref()
                .is_some_and(|m| m.anchor.x < self.side_w());
        let custom = self.range == RangeKind::Custom && !hide;
        let scale = p.area.scale_factor().max(1);
        let height = self.p(20);
        let (from, to) = self.date_rects();
        for (entry, rect, inset, visible) in [
            (&p.search, self.search_rect(), self.p(36), !hide),
            (&p.from, from, self.p(12), custom),
            (&p.to, to, self.p(12), custom),
        ] {
            entry.set_visible(visible);
            if visible {
                p.fields.move_(
                    entry,
                    (rect.x + inset) / scale,
                    (rect.y + (rect.h - height) / 2) / scale,
                );
                entry
                    .set_size_request((rect.w - inset - self.p(10)).max(1) / scale, height / scale);
            }
        }
    }

    /// Hand freed heap pages back to the OS. A scan parses gigabytes of agent
    /// logs; glibc otherwise keeps those arenas resident indefinitely.
    fn trim_heap() {
        // SAFETY: `malloc_trim` with pad 0 has no preconditions beyond a live heap.
        unsafe {
            libc::malloc_trim(0);
        }
    }

    pub(super) fn start_scan(&mut self) {
        if self.scanning || self.confirming {
            return;
        }
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let worker = std::thread::Builder::new().name("ledger-scan".into());
        if let Err(error) = worker.spawn(move || {
            // Dropping the receiver during shutdown also drops the scan result.
            drop(sender.send(scan::scan_all()));
        }) {
            self.show_toast(&format!("Couldn't start the scan: {error}"));
            return;
        }
        self.scanning = true;
        self.invalidate();
        glib::timeout_add_local(Duration::from_millis(25), move || {
            match receiver.try_recv() {
                Ok(result) => {
                    with_app(|app| app.apply_scan(result));
                    App::trim_heap();
                    ControlFlow::Break
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => ControlFlow::Continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    with_app(|app| {
                        app.scanning = false;
                        app.show_toast("The scan did not finish");
                    });
                    ControlFlow::Break
                }
            }
        });
    }

    pub(super) fn start_scroll_timer(&self) {
        glib::timeout_add_local(Duration::from_millis(7), || {
            with_app(|app| {
                app.scroll_step();
                if app.scroll_tick.is_some() {
                    ControlFlow::Continue
                } else {
                    ControlFlow::Break
                }
            })
            .unwrap_or(ControlFlow::Break)
        });
    }

    pub(super) fn start_toast_timer(&mut self) {
        if let Some(timer) = self.platform.toast_timer.take() {
            timer.remove();
        }
        self.platform.toast_timer =
            Some(glib::timeout_add_local_once(Duration::from_secs(4), || {
                with_app(|app| {
                    app.platform.toast_timer.take();
                    app.toast = None;
                    app.invalidate();
                });
            }));
    }

    pub(super) fn start_update_timer(&self) {
        glib::timeout_add_local(Duration::from_millis(80), || {
            with_app(|app| {
                if app.poll_update() {
                    ControlFlow::Continue
                } else {
                    ControlFlow::Break
                }
            })
            .unwrap_or(ControlFlow::Break)
        });
    }

    pub(super) fn quit_app(&self) {
        self.platform.window.close();
        gtk::main_quit();
    }

    pub(super) fn open_folder(&mut self, path: &str) {
        let uri = gio::File::for_path(path).uri();
        if let Err(error) = gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE)
        {
            self.show_toast(&format!("Couldn't open the folder: {error}"));
        }
    }

    pub(super) fn copy_path(&self, path: &str) {
        gtk::Clipboard::for_display(&self.platform.window.display(), &gdk::SELECTION_CLIPBOARD)
            .set_text(path);
    }

    fn paint(&mut self, context: &gtk::cairo::Context) -> Result<(), gtk::cairo::Error> {
        if self.dirty {
            self.recompute();
        }
        self.layout_edits();
        let (w, h) = self.client;
        if w <= 0 || h <= 0 {
            return Ok(());
        }

        let strip = self.p(96).max(48);
        let mut canvas = self.canvas.take().unwrap_or_else(Canvas::new);
        canvas.ensure(w, strip);
        self.hot_rects.borrow_mut().clear();
        let scale = f64::from(self.scale);
        context.save()?;
        context.scale(1.0 / scale, 1.0 / scale);
        let mut result = Ok(());
        for y in (0..h).step_by(strip as usize) {
            canvas.begin(y, strip.min(h - y));
            let mut frame = Frame::default();
            self.draw(&mut canvas, &mut frame);
            if y == 0 {
                self.hits = frame.hits;
                self.tip_rects = frame.tips.into_iter().map(|(rect, _)| rect).collect();
                let content = frame.bottom + self.scroll + self.p(28);
                self.max_scroll = (content - h).max(0);
                self.scroll_to = self.scroll_to.min(self.max_scroll);
            }
            if let Err(error) = canvas.blit(context) {
                result = Err(error);
                break;
            }
        }
        self.canvas = Some(canvas);
        if self.scroll > self.max_scroll {
            self.scroll = self.max_scroll;
            self.invalidate();
        }
        result.and(context.restore())
    }

    fn resize(&mut self) {
        let area = &self.platform.area;
        let scale = area.scale_factor().max(1);
        self.client = (
            area.allocated_width() * scale,
            area.allocated_height() * scale,
        );
        if self.scale != scale as f32 {
            self.scale = scale as f32;
            self.fonts = Fonts::new(self.scale);
        }
        self.layout_edits();
        self.invalidate();
    }

    fn key(&mut self, event: &gdk::EventKey) -> (Deferred, Propagation) {
        let ctrl = event.state().contains(gdk::ModifierType::CONTROL_MASK);
        let editing = self
            .platform
            .window
            .focused_widget()
            .is_some_and(|widget| widget.is::<gtk::Entry>());
        if self.detail.is_some() {
            if event.keyval() == key::Escape {
                self.detail = None;
                self.invalidate();
            }
            return (Deferred::Nothing, Propagation::Stop);
        }
        match event.keyval() {
            key::F5 => self.start_scan(),
            key::Escape if self.export_open => {
                self.export_open = false;
                self.invalidate();
            }
            key::Return | key::KP_Enter if self.export_open => {
                self.export_open = false;
                self.invalidate();
                return (Deferred::Export, Propagation::Stop);
            }
            key::Escape if !editing => {
                if self.menu.take().is_none() {
                    self.selected.clear();
                }
                self.invalidate();
            }
            key::Delete if !editing && !self.selected.is_empty() => {
                return (
                    Deferred::Confirm(self.selected.iter().copied().collect()),
                    Propagation::Stop,
                );
            }
            key::f | key::F if ctrl => self.platform.search.grab_focus(),
            key::e | key::E if ctrl => {
                self.menu = None;
                self.export_open = true;
                self.invalidate();
            }
            key::Left if !editing && self.range.steppable() => {
                self.range_offset -= 1;
                self.changed();
            }
            key::Right if !editing && self.range.steppable() && self.range_offset < 0 => {
                self.range_offset = (self.range_offset + 1).min(0);
                self.changed();
            }
            k @ (key::Page_Up | key::Page_Down | key::Home | key::End) if !editing => {
                let page = self.client.1 - self.header_h() - self.p(60);
                let target = match k {
                    key::Page_Up => self.scroll_to - page,
                    key::Page_Down => self.scroll_to + page,
                    key::Home => 0,
                    _ => self.max_scroll,
                };
                self.scroll_toward(target);
            }
            _ => return (Deferred::Nothing, Propagation::Proceed),
        }
        (Deferred::Nothing, Propagation::Stop)
    }
}

fn run_deferred(window: &gtk::Window, deferred: Deferred) {
    match deferred {
        Deferred::Nothing => {}
        Deferred::Confirm(ids) => {
            // A scan can replace the session indices while the modal dialog is open.
            if with_app(|app| app.scanning).unwrap_or_default() {
                with_app(|app| {
                    app.show_toast("Wait for the current scan to finish before deleting sessions")
                });
                return;
            }
            let Some(Some((text, ids))) = with_app(|app| app.confirm_text(&ids)) else {
                with_app(|app| {
                    app.show_toast(
                        "Nothing to delete: those sessions are live or managed by their app",
                    )
                });
                return;
            };
            let dialog = gtk::MessageDialog::new(
                Some(window),
                gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
                gtk::MessageType::Warning,
                gtk::ButtonsType::OkCancel,
                &text,
            );
            dialog.set_default_response(gtk::ResponseType::Cancel);
            let response = dialog.run();
            dialog.close();
            with_app(|app| app.finish_confirmation(ids, response == gtk::ResponseType::Ok));
        }
        Deferred::CustomAccent => {
            let dialog = gtk::ColorChooserDialog::new(Some("Custom accent"), Some(window));
            dialog.set_use_alpha(false);
            let current = th().accent;
            let channel = |shift| f64::from((current >> shift) & 255u32) / 255.0;
            dialog.set_rgba(&gdk::RGBA::new(channel(16), channel(8), channel(0), 1.0));
            let response = dialog.run();
            let color = dialog.rgba();
            dialog.close();
            if response == gtk::ResponseType::Ok {
                let rgb = |v: f64| (v * 255.0).round() as u32;
                with_app(|app| {
                    app.accent = Some(
                        0xff00_0000
                            | (rgb(color.red()) << 16)
                            | (rgb(color.green()) << 8)
                            | rgb(color.blue()),
                    );
                    app.apply_theme();
                });
            }
        }
        Deferred::Csv => {
            let dialog = gtk::FileChooserDialog::new(
                Some("Export filtered sessions"),
                Some(window),
                gtk::FileChooserAction::Save,
            );
            dialog.add_buttons(&[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Save", gtk::ResponseType::Accept),
            ]);
            dialog.set_current_name("agent-sessions.csv");
            dialog.set_do_overwrite_confirmation(true);
            let path = if dialog.run() == gtk::ResponseType::Accept {
                dialog.filename()
            } else {
                None
            };
            dialog.close();
            if let Some(path) = path {
                with_app(|app| app.save_csv(&path));
            }
        }
        Deferred::Export => {
            let dialog = gtk::FileChooserDialog::new(
                Some("Save usage card"),
                Some(window),
                gtk::FileChooserAction::Save,
            );
            dialog.add_buttons(&[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Save", gtk::ResponseType::Accept),
            ]);
            dialog.set_current_name(&format!("agent-usage-{}.png", time::fmt_ymd(time::today())));
            dialog.set_do_overwrite_confirmation(true);
            let path = if dialog.run() == gtk::ResponseType::Accept {
                dialog.filename()
            } else {
                None
            };
            dialog.close();
            let (Some(path), Some(card)) = (path, with_app(|app| app.card_data())) else {
                return;
            };
            let result = export::save(&path, &card, Some(&window.display()));
            App::trim_heap();
            with_app(|app| match result {
                Ok(()) => app.show_toast("Saved the image and copied it to the clipboard"),
                Err(error) => app.show_toast(&format!("Couldn't export the image: {error}")),
            });
        }
    }
}

fn entry(fields: &gtk::Fixed, css: &gtk::CssProvider, placeholder: &str) -> gtk::Entry {
    let entry = gtk::Entry::new();
    entry.set_placeholder_text(Some(placeholder));
    entry.set_has_frame(false);
    entry.set_no_show_all(true);
    let style = entry.style_context();
    style.add_class("ledger-entry");
    style.add_provider(css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    fields.put(&entry, 0, 0);
    entry
}

fn connect_input(window: &gtk::Window, area: &gtk::DrawingArea) {
    use gdk::EventMask;
    area.set_can_focus(true);
    area.add_events(
        EventMask::BUTTON_PRESS_MASK
            | EventMask::POINTER_MOTION_MASK
            | EventMask::LEAVE_NOTIFY_MASK
            | EventMask::SCROLL_MASK
            | EventMask::SMOOTH_SCROLL_MASK,
    );

    area.connect_motion_notify_event(|area, event| {
        let (x, y) = event.position();
        let scale = f64::from(area.scale_factor());
        let hand = with_app(|app| {
            app.mouse_move((x * scale) as i32, (y * scale) as i32);
            app.hover.as_ref().is_some_and(Hit::clickable)
        })
        .unwrap_or_default();
        if let Some(window) = area.window() {
            let cursor = hand
                .then(|| gdk::Cursor::from_name(&window.display(), "pointer"))
                .flatten();
            window.set_cursor(cursor.as_ref());
        }
        Propagation::Proceed
    });
    area.connect_leave_notify_event(|_, _| {
        with_app(|app| app.mouse_move(-1, -1));
        Propagation::Proceed
    });
    area.connect_button_press_event({
        let window = window.clone();
        move |area, event| {
            if event.button() != 1 || event.event_type() != gdk::EventType::ButtonPress {
                return Propagation::Proceed;
            }
            area.grab_focus();
            let (x, y) = event.position();
            let scale = f64::from(area.scale_factor());
            let action = with_app(|app| app.click((x * scale) as i32, (y * scale) as i32))
                .unwrap_or(Deferred::Nothing);
            run_deferred(&window, action);
            Propagation::Stop
        }
    });
    area.connect_scroll_event(|_, event| {
        let dy = match event.direction() {
            gdk::ScrollDirection::Up => -1.0,
            gdk::ScrollDirection::Down => 1.0,
            gdk::ScrollDirection::Smooth => event.delta().1,
            _ => return Propagation::Proceed,
        };
        with_app(|app| {
            if !app.export_open && app.detail.is_none() {
                if app.menu.take().is_some() {
                    app.invalidate();
                }
                app.scroll_toward(
                    app.scroll_to
                        .saturating_add((f64::from(app.p(96)) * dy) as i32),
                );
            }
        });
        Propagation::Stop
    });
    window.connect_key_press_event(|window, event| {
        let (action, handled) =
            with_app(|app| app.key(event)).unwrap_or((Deferred::Nothing, Propagation::Proceed));
        run_deferred(window, action);
        handled
    });
}

pub fn run() {
    // One heap arena: the scan pool's threads otherwise each keep a glibc arena
    // of freed blocks resident, and `malloc_trim` cannot reclaim them.
    // SAFETY: `mallopt` takes plain ints; value 1 is a valid arena limit.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
    }
    const APP_ID: &str = "io.github.AdityaKrishnamurthy.AgentLedger";
    glib::set_prgname(Some(APP_ID));
    if let Err(error) = gtk::init() {
        eprintln!("Couldn't open Agent Ledger: {error}");
        std::process::exit(1);
    }

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title("Agent Ledger");
    window.set_icon_name(Some(APP_ID));
    let icon = crate::icon::pixels(64)
        .into_iter()
        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8])
        .collect::<Vec<_>>();
    let bytes = glib::Bytes::from_owned(icon);
    let icon = gtk::gdk_pixbuf::Pixbuf::from_bytes(
        &bytes,
        gtk::gdk_pixbuf::Colorspace::Rgb,
        true,
        8,
        64,
        64,
        256,
    );
    window.set_icon(Some(&icon));

    let display = window.display();
    let (w, h) = display
        .primary_monitor()
        .or_else(|| display.monitor(0))
        .map(|monitor| {
            let area = monitor.workarea();
            (area.width() - 24, area.height() - 56)
        })
        .unwrap_or((1360, 880));
    window.set_default_size(w.clamp(1, 1360), h.clamp(1, 880));
    window.set_size_request(w.clamp(1, 1080), h.clamp(1, 640));

    let overlay = gtk::Overlay::new();
    let area = gtk::DrawingArea::new();
    let fields = gtk::Fixed::new();
    overlay.add(&area);
    overlay.add_overlay(&fields);
    overlay.set_overlay_pass_through(&fields, true);
    window.add(&overlay);

    let css = gtk::CssProvider::new();
    let search = entry(&fields, &css, "Search sessions and folders   Ctrl+F");
    let from = entry(&fields, &css, "YYYY-MM-DD");
    let to = entry(&fields, &css, "YYYY-MM-DD");

    let settings = store::read_json::<Settings>("settings.json");
    let (base, accent) = settings
        .as_ref()
        .map_or((theme::Base::Midnight, None), |s| (s.theme, s.accent));
    theme::set(theme::build(base, accent));
    let platform = Platform {
        window: window.clone(),
        area: area.clone(),
        fields,
        css,
        search: search.clone(),
        from: from.clone(),
        to: to.clone(),
        toast_timer: None,
    };
    let app = App::new(
        settings.as_ref(),
        base,
        accent,
        area.scale_factor() as f32,
        platform,
    );
    from.set_text(&time::fmt_ymd(app.custom.0));
    to.set_text(&time::fmt_ymd(app.custom.1));
    app.style_controls();
    APP.with(|slot| *slot.borrow_mut() = Some(app));

    for (entry, id) in [(search, ID_SEARCH), (from, ID_FROM), (to, ID_TO)] {
        entry.connect_changed(move |entry| {
            with_app(|app| app.update_edit(id, entry.text().into()));
        });
    }
    area.connect_size_allocate(|_, _| {
        with_app(App::resize);
    });
    area.connect_scale_factor_notify(|_| {
        with_app(App::resize);
    });
    area.connect_draw(|_, ctx| {
        if let Some(Err(error)) = with_app(|app| app.paint(ctx)) {
            eprintln!("Couldn't draw Agent Ledger: {error}");
        }
        Propagation::Proceed
    });
    connect_input(&window, &area);
    window.connect_delete_event(|_, _| {
        gtk::main_quit();
        Propagation::Proceed
    });
    window.show_all();
    area.grab_focus();
    with_app(App::start_scan);
    glib::timeout_add_local(Duration::from_secs(60), || {
        with_app(App::auto_scan);
        ControlFlow::Continue
    });
    gtk::main();
    APP.with(|slot| slot.borrow_mut().take());
}
