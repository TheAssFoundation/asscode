//! The tabs of open chats, the "Open chat…" list of every chat, and the open chat's title.
use super::*;

pub(super) struct Tabs {
    strip: gtk::Box,
    title_line: gtk::Label,
    past: gtk::StringList,
    new_chat: gtk::Button,
    open_chat: gtk::DropDown,
}

/// Set once the tab builder exists, so tab buttons can call it.
type Rebuild = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

impl Tabs {
    pub(super) fn new(inner: &gtk::Box) -> Self {
        // Tabs, New chat, Open chat.
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        // min content width 0: the row may be narrower than its tabs; a longer row scrolls instead of pushing the buttons.
        let tab_scroll = gtk::ScrolledWindow::builder()
            .hexpand(true)
            .min_content_width(0)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::External)
            .build();
        let tab_strip = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        tab_strip.set_widget_name("chat-tabs");
        tab_scroll.set_child(Some(&tab_strip));
        // The scrollbar sits in its own row under the tabs and shows only while they overflow, so it never covers a tab.
        let tab_bar = gtk::Scrollbar::new(gtk::Orientation::Horizontal, Some(&tab_scroll.hadjustment()));
        tab_bar.set_widget_name("chat-tabs-bar");
        // A scrolled holder keeps the bar's own width out of the row's size; the holder is hidden with the bar.
        let tab_bar_row = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .build();
        tab_bar_row.set_child(Some(&tab_bar));
        tab_bar_row.set_visible(false);
        {
            let bar = tab_bar.clone();
            let row = tab_bar_row.clone();
            tab_scroll.hadjustment().connect_notify_local(None, move |adj, _| {
                let overflow = adj.upper() > adj.page_size() + 1.0;
                row.set_visible(overflow);
                bar.set_visible(overflow);
            });
        }
        let tab_column = gtk::Box::new(gtk::Orientation::Vertical, 2);
        tab_column.set_hexpand(true);
        tab_column.append(&tab_scroll);
        tab_column.append(&tab_bar_row);
        let new_chat = icon_button("list-add-symbolic", "New chat in a new tab");
        new_chat.set_widget_name("new-chat");
        new_chat.add_css_class("suggested-action");
        let past = gtk::StringList::new(&["Open chat…"]);
        let open_chat = gtk::DropDown::builder().model(&past).build();
        open_chat.set_widget_name("open-chat");
        open_chat.set_tooltip_text(Some("Every chat you have had, newest first; pick one to open it in a tab"));
        // The two buttons take their natural width in their own box; only the tab column gives way when the row is full.
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions.append(&new_chat);
        actions.append(&open_chat);
        top.append(&tab_column);
        inner.append(&top);
        // The active session's full title, on its own line above the chat.
        let title_line = gtk::Label::new(None);
        title_line.set_widget_name("chat-title");
        title_line.set_xalign(0.0);
        title_line.set_ellipsize(pango::EllipsizeMode::End);
        title_line.set_max_width_chars(48);
        let bold = pango::AttrList::new();
        bold.insert(pango::AttrInt::new_weight(pango::Weight::Semibold));
        title_line.set_attributes(Some(&bold));
        // The title row: the session title, and the New chat and Open chat buttons on the right.
        let title_row = crate::fit::row(6);
        title_line.set_hexpand(true);
        title_row.append(&title_line);
        title_row.append(&actions);
        inner.append(&title_row);
        Self { strip: tab_strip, title_line, past, new_chat, open_chat }
    }

    /// Returns what draws the tabs again from the state.
    pub(super) fn connect(
        &self,
        page: &Page,
        root: &gtk::Box,
        setup: &setup::Setup,
        show_models: &Rc<dyn Fn()>,
        tray: &attachments::Tray,
        input: &gtk::TextView,
    ) -> Rc<dyn Fn()> {
        let Self { strip: tab_strip, title_line, past, new_chat, open_chat } = self;
        let Page { state, store, notice } = page;
        let setup::Setup { selection, about, provider_pick, use_tools, .. } = setup;
        // Tabs and the "Open chat" list from the state and the chats on disk.
        let rebuild: Rebuild = Rc::default();
        let rebuild_tabs: Rc<dyn Fn()> = {
            let tray = tray.clone();
            let input = input.clone();
            let notice = notice.clone();
            let state = Rc::clone(state);
            let store = store.clone();
            let tab_strip = tab_strip.clone();
            let title_line = title_line.clone();
            let past = past.clone();
            let open_chat = open_chat.clone();
            let rebuild = Rc::clone(&rebuild);
            let selection = selection.clone();
            let about = about.clone();
            let show_models = show_models.clone();
            Rc::new(move || {
                let switched = state.borrow_mut().switch_input(&store, &input.buffer());
                if let Err(e) = switched {
                    notice.set_text(&format!("Could not change draft: {e}"));
                    let mut s = state.borrow_mut();
                    s.active = s.editing.clone();
                    if let Some(tab) = s.active.clone()
                        && !s.tabs.contains(&tab)
                    {
                        s.tabs.push(tab);
                    }
                }
                input.set_editable(state.borrow().active.is_some());
                tray.render();
                while let Some(child) = tab_strip.first_child() {
                    tab_strip.remove(&child);
                }
                let (tabs, active) = {
                    let state = state.borrow();
                    (state.tabs.clone(), state.active.clone())
                };
                let ids: Vec<String> = tabs
                    .iter()
                    .filter_map(|tab| if let Tab::Chat(id) = tab { Some(id.clone()) } else { None })
                    .collect();
                if let Err(e) = chat::save_tabs(&store, &ids)
                    .and_then(|_| chat::save_focus(&store, active.as_ref().map(|t| t.id().unwrap_or(""))))
                {
                    notice.set_text(&format!("Could not save chat tabs: {e}"));
                }
                for tab in &tabs {
                    let title = match tab {
                        Tab::Draft => "New chat".to_owned(),
                        Tab::Chat(id) => {
                            chat::load(&store, id).map(|chat| chat.title).unwrap_or_else(|_| "Missing chat".into())
                        }
                    };
                    let working = match tab {
                        Tab::Chat(id) => chat::running(&store, id).is_some(),
                        Tab::Draft => false,
                    };
                    tab_strip.append(&tab_button(&state, tab, &title, working, active.as_ref() == Some(tab), &rebuild));
                }
                title_line.set_text(&match &active {
                    Some(Tab::Draft) => "New chat".to_owned(),
                    Some(Tab::Chat(id)) => {
                        chat::load(&store, id).map(|chat| chat.title).unwrap_or_else(|_| "Missing chat".into())
                    }
                    None => String::new(),
                });
                let chats = chat::list(&store);
                let mut items = vec!["Open chat…".to_owned()];
                items.extend(
                    chats.iter().map(|chat| {
                        format!("{} — {} · {}", chat.title, provider_name(chat.provider), date(chat.updated))
                    }),
                );
                let items: Vec<&str> = items.iter().map(String::as_str).collect();
                past.splice(0, past.n_items(), &items);
                open_chat.set_selected(0);
                selection.set_visible(matches!(active, Some(Tab::Draft)));
                let line = about_line(&store, active.as_ref());
                // The line is cut with "…" when it is long; the whole line is in the tooltip.
                about.set_text(&line);
                about.set_tooltip_text(Some(&line));
                if matches!(active, Some(Tab::Draft)) {
                    show_models();
                }
            })
        };
        *rebuild.borrow_mut() = Some(Rc::clone(&rebuild_tabs));

        // Chats made elsewhere (another window, a test) show up whenever the page is shown.
        {
            let rebuild_tabs = Rc::clone(&rebuild_tabs);
            root.connect_map(move |_| rebuild_tabs());
        }
        // A chat that starts or stops answering changes its tab's spinner: the tabs are rebuilt only when that changes.
        {
            let state = Rc::clone(state);
            let store = store.clone();
            let rebuild_tabs = Rc::clone(&rebuild_tabs);
            let last = Rc::new(RefCell::new(String::new()));
            let root_weak = root.downgrade();
            glib::timeout_add_local(Duration::from_millis(500), move || {
                if root_weak.upgrade().is_none() {
                    return glib::ControlFlow::Break;
                }
                let now: String = state
                    .borrow()
                    .tabs
                    .iter()
                    .filter_map(|tab| tab.id())
                    .map(|id| if chat::running(&store, id).is_some() { '1' } else { '0' })
                    .collect();
                if *last.borrow() != now {
                    *last.borrow_mut() = now;
                    rebuild_tabs();
                }
                glib::ControlFlow::Continue
            });
        }
        // Restore the tabs that were open last time.
        {
            let mut state = state.borrow_mut();
            state.tabs = chat::open_tabs(store).into_iter().map(Tab::Chat).collect();
            let focus = chat::focus(store);
            if store.join("chats/new-draft.json").is_file() && focus.as_deref() != Some("closed") {
                state.tabs.push(Tab::Draft);
            }
            state.active = state
                .tabs
                .iter()
                .find(|tab| Some(tab.id().unwrap_or("")) == focus.as_deref())
                .cloned()
                .or_else(|| state.tabs.first().cloned());
        }
        rebuild_tabs();

        {
            let state = Rc::clone(state);
            let rebuild_tabs = Rc::clone(&rebuild_tabs);
            let provider_pick = provider_pick.clone();
            let input = input.clone();
            let use_tools = use_tools.clone();
            new_chat.connect_clicked(move |_| {
                {
                    let mut state = state.borrow_mut();
                    if !state.tabs.contains(&Tab::Draft) {
                        state.tabs.push(Tab::Draft);
                    }
                    state.active = Some(Tab::Draft);
                    state.shown = None;
                }
                provider_pick.set_selected(0);
                rebuild_tabs();
                // Tools on by default whenever a policy is open (show_models has just set what is possible).
                use_tools.set_active(use_tools.is_sensitive());
                input.grab_focus();
            });
        }
        {
            let state = Rc::clone(state);
            let store = store.clone();
            let rebuild_tabs = Rc::clone(&rebuild_tabs);
            open_chat.connect_selected_notify(move |pick| {
                let index = pick.selected();
                if index == 0 {
                    return;
                }
                let Some(chosen) = chat::list(&store).get(index as usize - 1).map(|chat| chat.id.clone()) else {
                    return;
                };
                {
                    let mut state = state.borrow_mut();
                    let tab = Tab::Chat(chosen);
                    if !state.tabs.contains(&tab) {
                        state.tabs.push(tab.clone());
                    }
                    state.active = Some(tab);
                    state.shown = None;
                }
                // Rebuilding resets this list, so do it after the selection signal has finished.
                let rebuild_tabs = Rc::clone(&rebuild_tabs);
                glib::idle_add_local_once(move || rebuild_tabs());
            });
        }
        rebuild_tabs
    }
}

/// Opens a chat (by id) in a tab and shows it.
pub(super) fn opener(page: &Page, rebuild_tabs: &Rc<dyn Fn()>) -> Rc<dyn Fn(String)> {
    let state = Rc::clone(&page.state);
    let rebuild_tabs = Rc::clone(rebuild_tabs);
    Rc::new(move |id: String| {
        {
            let mut state = state.borrow_mut();
            let tab = Tab::Chat(id);
            if !state.tabs.contains(&tab) {
                state.tabs.push(tab.clone());
            }
            state.active = Some(tab);
            state.shown = None;
        }
        rebuild_tabs();
    })
}

/// A browser-style tab: a small square. A spinner shows while its chat answers, hover reads the title,
/// middle click closes it, right click shows the x and a second right click on it closes the tab.
fn tab_button(
    state: &Rc<RefCell<State>>,
    tab: &Tab,
    title: &str,
    working: bool,
    active: bool,
    rebuild: &Rebuild,
) -> gtk::Box {
    let button = gtk::ToggleButton::new();
    button.add_css_class("browser-tab");
    button.set_size_request(34, 32);
    button.set_tooltip_text(Some(title));
    button.set_active(active);
    button.set_widget_name("chat-tab");
    let face = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let icon = gtk::Image::from_icon_name("chat-message-new-symbolic");
    icon.set_visible(!working);
    let spinner = gtk::Spinner::new();
    spinner.set_spinning(working);
    spinner.set_visible(working);
    face.append(&icon);
    face.append(&spinner);
    button.set_child(Some(&face));
    let close = gtk::Button::from_icon_name("window-close-symbolic");
    close.add_css_class("flat");
    close.set_tooltip_text(Some("Close this tab (the chat is kept; reopen it from Open chat…)"));
    close.set_visible(false);
    let pair = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    pair.append(&button);
    pair.append(&close);
    let pick = tab.clone();
    let chosen_state = Rc::clone(state);
    let again = Rc::clone(rebuild);
    button.connect_clicked(move |_| {
        chosen_state.borrow_mut().active = Some(pick.clone());
        chosen_state.borrow_mut().shown = None;
        if let Some(rebuild) = again.borrow().clone() {
            rebuild();
        }
    });
    let gone = tab.clone();
    let closing_state = Rc::clone(state);
    let again = Rc::clone(rebuild);
    let close_now: Rc<dyn Fn()> = Rc::new(move || {
        {
            let mut state = closing_state.borrow_mut();
            let index = state.tabs.iter().position(|tab| *tab == gone);
            state.tabs.retain(|tab| *tab != gone);
            if state.active.as_ref() == Some(&gone) {
                let next = index
                    .and_then(|index| state.tabs.get(index.saturating_sub(1)).cloned())
                    .or_else(|| state.tabs.first().cloned());
                state.active = next;
            }
            state.shown = None;
        }
        if let Some(rebuild) = again.borrow().clone() {
            rebuild();
        }
    });
    let by_close = Rc::clone(&close_now);
    close.connect_clicked(move |_| by_close());
    let by_middle = Rc::clone(&close_now);
    let middle = gtk::GestureClick::new();
    middle.set_button(2);
    middle.connect_pressed(move |_, _, _, _| by_middle());
    pair.add_controller(middle);
    let by_right = Rc::clone(&close_now);
    let shown_close = close.clone();
    let right = gtk::GestureClick::new();
    right.set_button(3);
    right.connect_pressed(move |_, _, _, _| {
        if shown_close.is_visible() {
            by_right();
        } else {
            shown_close.set_visible(true);
        }
    });
    pair.add_controller(right);
    pair
}

/// The setup row is for a chat that has not started; a started chat shows what it is fixed to.
fn about_line(store: &Path, active: Option<&Tab>) -> String {
    let started = match active {
        Some(Tab::Chat(id)) => chat::load(store, id).ok(),
        _ => None,
    };
    match (active, &started) {
        (None, _) => "No chat open. Press + New chat, or pick an earlier one from Open chat….".to_owned(),
        (Some(Tab::Draft), _) => {
            "Pick who to talk to, then write your first message. The provider and tools stay fixed for this chat; \
            older messages may be shortened to fit."
                .to_owned()
        }
        (Some(Tab::Chat(_)), Some(chat)) => {
            let model = chat.model.as_deref().unwrap_or("default model");
            let tools = match &chat.policy {
                Some(path) => asscode_policy::profile::Profile::load(path)
                    .map(|(profile, _)| format!("AssCode tools in {}", profile.describe()))
                    .unwrap_or_else(|_| "AssCode tools (its policy can no longer be read)".into()),
                None => "no tools".into(),
            };
            // The exact model the CLI reported on the latest answer, when it says.
            let used = std::fs::read_dir(store.join("chats").join(&chat.id).join("turns"))
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| Some((entry.file_name().to_str()?.parse::<u32>().ok()?, entry.path())))
                .max()
                .and_then(|(_, turn)| std::fs::read(turn.join("result.json")).ok())
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .and_then(|result| result["model_used"].as_str().map(String::from));
            let model = match used {
                Some(used) => format!("{model} ({used})"),
                None => model.to_owned(),
            };
            format!("{} · {model} · {tools} · started {}", provider_name(chat.provider), date(chat.created))
        }
        (Some(Tab::Chat(_)), None) => "This chat can no longer be read.".to_owned(),
    }
}
