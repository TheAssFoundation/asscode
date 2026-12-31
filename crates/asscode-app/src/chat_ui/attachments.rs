use super::*;
use chat::attachment::{Attachment, MAX_FILES};
use gtk::gdk;
use std::{cell::Cell, collections::VecDeque};

enum Batch {
    Files(Vec<gio::File>),
    Clipboard(glib::JoinHandle<anyhow::Result<Selection>>),
}
enum Selection {
    Files(Vec<gio::File>),
    Image(Vec<u8>),
}

#[derive(Default)]
struct Pending {
    batches: RefCell<VecDeque<Batch>>,
    running: Cell<bool>,
    failed: Cell<bool>,
    revision: Cell<u64>,
    epoch: Cell<u64>,
}

#[derive(Clone)]
pub(super) struct Tray {
    row: gtk::Box,
    state: Rc<RefCell<State>>,
    notice: gtk::Label,
    pending: Rc<Pending>,
    buffer: gtk::TextBuffer,
    strip: gtk::ScrolledWindow,
    count: gtk::Label,
}

impl Tray {
    pub(super) fn new(
        state: &Rc<RefCell<State>>,
        notice: &gtk::Label,
        parent: &gtk::ApplicationWindow,
        inner: &gtk::Box,
        scroll: &gtk::Box,
        input: &gtk::TextView,
    ) -> Self {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let attach = gtk::Button::builder()
            .label("Attach…")
            .tooltip_text("Attach up to 8 files or drop them here. Files go to the selected model when you send.")
            .build();
        attach.set_widget_name("chat-attach");
        let composer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        attach.set_valign(gtk::Align::Start);
        let buttons = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let paste = gtk::Button::from_icon_name("edit-paste-symbolic");
        paste.set_tooltip_text(Some("Paste a picture or file from the clipboard"));
        paste.set_widget_name("chat-paste");
        paste.set_tooltip_text(Some("Paste text, pictures or copied files (Ctrl+V)"));
        buttons.append(&attach);
        buttons.append(&paste);
        composer.append(&buttons);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 4);
        body.set_hexpand(true);
        let strip = gtk::ScrolledWindow::builder()
            .child(&row)
            .vscrollbar_policy(gtk::PolicyType::External)
            .hscrollbar_policy(gtk::PolicyType::Automatic)
            .overlay_scrolling(false)
            .min_content_height(54)
            .propagate_natural_height(true)
            .build();
        let count = gtk::Label::new(None);
        buttons.append(&count);
        body.append(&strip);
        body.append(scroll);
        composer.append(&body);
        inner.append(&composer);
        row.set_widget_name("attachment-row");
        let tray = Self {
            row,
            state: state.clone(),
            notice: notice.clone(),
            pending: Rc::default(),
            strip,
            count,
            buffer: input.buffer(),
        };
        let weak = input.downgrade();
        paste.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                view.grab_focus();
                view.emit_paste_clipboard();
            }
        });
        // GTK's stock menu disables Paste for non-text formats. Offer an explicit
        // action there too, using the same signal as the button and Ctrl+V.
        let menu = gio::Menu::new();
        menu.append(Some("Paste files or picture"), Some("chat.paste"));
        let actions = gio::SimpleActionGroup::new();
        let action = gio::SimpleAction::new("paste", None);
        let weak = input.downgrade();
        action.connect_activate(move |_, _| {
            if let Some(view) = weak.upgrade() {
                view.emit_paste_clipboard();
            }
        });
        actions.add_action(&action);
        input.insert_action_group("chat", Some(&actions));
        input.set_extra_menu(Some(&menu));
        let target = tray.clone();
        input.connect_paste_clipboard(move |view| {
            let clipboard = view.clipboard();
            let formats = clipboard.formats();
            let files =
                formats.contains_type(gdk::FileList::static_type()) || formats.contain_mime_type("text/uri-list");
            let images = ["image/png", "image/jpeg", "image/webp", "image/gif"];
            if !files
                && !formats.contains_type(gdk::Texture::static_type())
                && !images.iter().any(|m| formats.contain_mime_type(m))
            {
                return;
            }
            view.stop_signal_emission_by_name("paste-clipboard");
            // Start the clipboard transfer now, before a subsequent copy can replace the offer.
            let task = glib::spawn_future_local(async move {
                if files {
                    let value =
                        clipboard.read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT).await?;
                    let list =
                        value.get::<gdk::FileList>().map_err(|_| anyhow::anyhow!("Could not read copied files"))?;
                    anyhow::ensure!(!list.files().is_empty(), "No local files in clipboard");
                    return Ok(Selection::Files(list.files()));
                }
                let (stream, _) = clipboard.read_future(&images, glib::Priority::DEFAULT).await?;
                let mut bytes = Vec::new();
                loop {
                    let chunk = stream.read_bytes_future(65536, glib::Priority::DEFAULT).await?;
                    if chunk.is_empty() {
                        break;
                    }
                    anyhow::ensure!(bytes.len() + chunk.len() <= 16 * 1024 * 1024, "Maximum file size is 16 MiB");
                    bytes.extend_from_slice(&chunk);
                }
                Ok(Selection::Image(bytes))
            });
            target.enqueue(Batch::Clipboard(task));
        });
        let owner = parent.downgrade();
        let pick = tray.clone();
        attach.connect_clicked(move |_| {
            let Some(parent) = owner.upgrade() else { return };
            let Some(tab) = pick.state.borrow().active.clone() else {
                pick.notice.set_text("Open a chat first.");
                return;
            };
            let epoch = pick.state.borrow().epoch;
            let pick = pick.clone();
            gtk::FileDialog::builder().title("Attach text files or pictures").modal(true).build().open_multiple(
                Some(&parent),
                gio::Cancellable::NONE,
                move |result| match result {
                    Ok(items)
                        if pick.state.borrow().epoch == epoch && pick.state.borrow().active.as_ref() == Some(&tab) =>
                    {
                        pick.picked(&items);
                    }
                    Err(e) if !e.matches(gtk::DialogError::Dismissed) => pick.notice.set_text(&e.to_string()),
                    _ => {}
                },
            );
        });
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        drop.set_preload(true);
        drop.set_propagation_phase(gtk::PropagationPhase::Capture);
        let target = tray.clone();
        drop.connect_drop(move |_, value, _, _| {
            value.get::<gdk::FileList>().is_ok_and(|list| target.add(list.files()))
        });
        inner.add_controller(drop);
        tray
    }
    fn picked(&self, items: &gio::ListModel) {
        let files = picker_files(items);
        match files {
            Some(files) => {
                self.add(files);
            }
            None => self.reject("Could not read the selection. Select files again."),
        }
    }
    pub(super) fn loading(&self) -> bool {
        self.pending.running.get()
    }
    pub(super) fn revision(&self) -> u64 {
        self.pending.revision.get()
    }
    pub(super) fn failed(&self) -> bool {
        self.pending.failed.get()
    }
    pub(super) fn ready(&self) -> bool {
        if self.loading() {
            self.notice.set_text("Wait for the attachments to finish loading.");
        }
        !self.loading()
    }
    fn reject(&self, reason: &str) {
        self.pending.failed.set(true);
        self.notice.set_text(reason);
    }
    fn add(&self, files: Vec<gio::File>) -> bool {
        self.enqueue(Batch::Files(files))
    }
    fn enqueue(&self, batch: Batch) -> bool {
        let Some(tab) = self.state.borrow().active.clone() else {
            self.notice.set_text("Open a chat first.");
            return false;
        };
        let epoch = self.state.borrow().epoch;
        if self.pending.epoch.replace(epoch) != epoch {
            self.pending.batches.borrow_mut().clear();
            self.pending.running.set(false);
        }
        self.pending.batches.borrow_mut().push_back(batch);
        self.pending.revision.set(self.revision() + 1);
        if self.pending.running.replace(true) {
            return true;
        }
        self.pending.failed.set(false);
        self.notice.set_text("Reading attachments…");
        let tray = self.clone();
        glib::spawn_future_local(async move {
            tray.drain(tab, epoch).await;
            if tray.pending.epoch.get() == epoch {
                tray.pending.running.set(false);
            }
        });
        true
    }
    async fn drain(&self, tab: Tab, epoch: u64) {
        let mut errors = Vec::new();
        let mut index = 0;
        loop {
            if self.pending.epoch.get() != epoch {
                return;
            }
            let batch = self.pending.batches.borrow_mut().pop_front();
            let Some(batch) = batch else { break };
            let selection = match batch {
                Batch::Files(files) => Ok(Selection::Files(files)),
                Batch::Clipboard(task) => {
                    task.await.unwrap_or_else(|_| Err(anyhow::anyhow!("Clipboard read cancelled")))
                }
            };
            if self.pending.epoch.get() != epoch {
                return;
            }
            let items = match selection {
                Ok(Selection::Files(files)) => files
                    .into_iter()
                    .map(|f| {
                        let name = f.basename().unwrap_or_default().to_string_lossy().into_owned();
                        (name, f.path(), None)
                    })
                    .collect::<Vec<_>>(),
                Ok(Selection::Image(bytes)) => vec![("Clipboard.png".into(), None, Some(bytes))],
                Err(e) => {
                    errors.push(format!("Clipboard: {e}"));
                    continue;
                }
            };
            for (name, path, image) in items {
                index += 1;
                if self.state.borrow().files().len() >= MAX_FILES {
                    errors.push(format!("{name}: limit of {MAX_FILES} files"));
                    continue;
                }
                self.notice.set_text(&format!("Reading attachment {index}…"));
                let result = gio::spawn_blocking(move || match (path, image) {
                    (Some(path), _) => Attachment::read(&path),
                    (_, Some(bytes)) => Attachment::clipboard_image(bytes),
                    _ => anyhow::bail!("Only local files can be attached"),
                })
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Read failed")));
                if self.pending.epoch.get() != epoch {
                    return;
                }
                if self.state.borrow().epoch != epoch || self.state.borrow().active.as_ref() != Some(&tab) {
                    self.pending.batches.borrow_mut().clear();
                    self.reject("Draft changed. Pending attachments cancelled. Review before sending.");
                    return;
                }
                if let Err(e) = result.and_then(|file| self.append(&tab, file)) {
                    errors.push(format!("{name}: {e}"));
                }
            }
        }
        if errors.is_empty() {
            self.notice.set_text("Attached copies go to the selected model on Send. Check for sensitive content.");
        } else {
            self.reject(&format!("Skipped {}. Review and press Send again.", errors.join(" · ")));
        }
    }
    fn append(&self, tab: &Tab, file: Attachment) -> anyhow::Result<()> {
        let text = self.buffer.text(&self.buffer.start_iter(), &self.buffer.end_iter(), false);
        let mut state = self.state.borrow_mut();
        let files = state.files.entry(tab.clone()).or_default();
        files.push(file);
        if let Err(e) = chat::attachment::check_capacity(&text, files) {
            files.pop();
            return Err(e);
        }
        state.files_changed = true;
        drop(state);
        self.render();
        Ok(())
    }
    pub(super) fn render(&self) {
        while let Some(child) = self.row.first_child() {
            self.row.remove(&child);
        }
        let state = self.state.borrow();
        self.strip.set_visible(!state.files().is_empty());
        self.count.set_text(&format!("{} / {MAX_FILES}", state.files().len()));
        for (i, file) in state.files().iter().enumerate() {
            let chip = gtk::Box::new(gtk::Orientation::Horizontal, 4);
            if let Some(png) = file.image()
                && let Ok(texture) = gdk::Texture::from_bytes(&glib::Bytes::from(png))
            {
                let image = gtk::Image::from_paintable(Some(&texture));
                image.set_pixel_size(32);
                chip.append(&image);
            }
            let label = gtk::Label::builder()
                .label(file.name())
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .width_chars(file.name().chars().count().min(14) as i32)
                .max_width_chars(14)
                .build();
            chip.append(&label);
            chip.append(&gtk::Image::from_icon_name("window-close-symbolic"));
            let remove = gtk::Button::builder().child(&chip).tooltip_text(format!("Remove {}", file.name())).build();
            remove.set_widget_name("chat-remove-attachment");
            let weak = self.row.downgrade();
            let (state, notice, pending, buffer, strip, count) = (
                self.state.clone(),
                self.notice.clone(),
                self.pending.clone(),
                self.buffer.clone(),
                self.strip.downgrade(),
                self.count.clone(),
            );
            remove.connect_clicked(move |_| {
                let (Some(row), Some(strip)) = (weak.upgrade(), strip.upgrade()) else { return };
                pending.revision.set(pending.revision.get() + 1);
                let mut s = state.borrow_mut();
                if let Some(tab) = s.active.clone()
                    && let Some(files) = s.files.get_mut(&tab)
                    && i < files.len()
                {
                    files.remove(i);
                    s.files_changed = true;
                }
                drop(s);
                Tray {
                    row,
                    state: state.clone(),
                    notice: notice.clone(),
                    pending: pending.clone(),
                    buffer: buffer.clone(),
                    strip,
                    count: count.clone(),
                }
                .render();
            });
            self.row.append(&remove);
        }
    }
}

fn picker_files(items: &gio::ListModel) -> Option<Vec<gio::File>> {
    let files = items.iter::<gio::File>().collect::<Result<Vec<_>, _>>().ok()?;
    (!files.is_empty()).then_some(files)
}

#[test]
fn picker_preserves_every_item_in_order() {
    let items = gio::ListStore::new::<gio::File>();
    let mut expected = Vec::new();
    for i in 1..=MAX_FILES {
        let f = gio::File::for_path(format!("/tmp/café {i}.webp"));
        items.append(&f);
        expected.push(f);
        assert_eq!(picker_files(items.upcast_ref()).unwrap(), expected);
    }
}
