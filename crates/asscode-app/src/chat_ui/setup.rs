//! Who a new chat talks to: provider, model and tools. Once the chat has started, a line says what it is fixed to.
use super::*;

pub(super) struct Setup {
    pub(super) selection: gtk::Box,
    pub(super) about: gtk::Label,
    provider_names: gtk::StringList,
    pub(super) provider_pick: gtk::DropDown,
    model_names: gtk::StringList,
    pub(super) model_pick: gtk::DropDown,
    pub(super) use_tools: gtk::CheckButton,
    route_note: gtk::Label,
    pub(super) providers: Rc<RefCell<Vec<Status>>>,
    pub(super) away: Rc<RefCell<Vec<Status>>>,
    pub(super) policy: Rc<dyn Fn() -> Option<PathBuf>>,
}

/// Show the models of the chosen provider; fill in the providers again.
pub(super) struct Lists {
    pub(super) show_models: Rc<dyn Fn()>,
    pub(super) refresh_providers: Rc<dyn Fn()>,
}

/// Whether an entry of a provider list is Claude. Entry 0 is "Choose a provider…".
pub(crate) fn is_claude(providers: &Rc<RefCell<Vec<Status>>>) -> impl Fn(u32) -> bool + 'static {
    let providers = Rc::clone(providers);
    move |index| {
        let index = index.checked_sub(1).map(|index| index as usize);
        index.and_then(|index| providers.borrow().get(index).map(|status| status.provider == "claude")).unwrap_or(false)
    }
}

impl Setup {
    pub(super) fn new(
        inner: &gtk::Box,
        providers: Rc<RefCell<Vec<Status>>>,
        away: Rc<RefCell<Vec<Status>>>,
        policy: Rc<dyn Fn() -> Option<PathBuf>>,
    ) -> Self {
        let setup = crate::fit::row(7);
        let provider_names = gtk::StringList::new(&["Choose a provider…"]);
        let provider_pick = gtk::DropDown::builder().model(&provider_names).build();
        provider_pick.set_widget_name("chat-provider");
        let model_names = gtk::StringList::new(&[]);
        let model_pick = gtk::DropDown::builder().model(&model_names).build();
        model_pick.set_widget_name("chat-model");
        let use_tools = gtk::CheckButton::with_label("Let it use AssCode tools");
        use_tools.set_widget_name("chat-tools");
        for (caption, widget) in [
            ("Provider", provider_pick.clone().upcast::<gtk::Widget>()),
            ("Model", model_pick.clone().upcast::<gtk::Widget>()),
        ] {
            let field = gtk::Box::new(gtk::Orientation::Vertical, 2);
            field.append(&label(caption, "muted"));
            field.append(&widget);
            setup.append(&field);
        }
        use_tools.set_valign(gtk::Align::End);
        let crab = crate::crab::beside(&provider_pick, is_claude(&providers));
        crab.set_widget_name("chat-crab");
        setup.append(&crab);
        setup.append(&use_tools);
        let route_note = label("", "muted");
        route_note.set_widget_name("chat-route");
        route_note.set_wrap(true);
        route_note.set_visible(false);
        let selection = gtk::Box::new(gtk::Orientation::Vertical, 4);
        selection.append(&setup);
        selection.append(&route_note);
        inner.append(&selection);
        let about = label("", "muted");
        about.set_widget_name("chat-about");
        about.set_xalign(0.0);
        about.set_max_width_chars(72);
        about.set_ellipsize(pango::EllipsizeMode::End);
        inner.append(&about);
        Self {
            selection,
            about,
            provider_names,
            provider_pick,
            model_names,
            model_pick,
            use_tools,
            route_note,
            providers,
            away,
            policy,
        }
    }

    pub(super) fn connect(&self) -> Lists {
        let Self { provider_names, provider_pick, model_names, model_pick, use_tools, providers, away, policy, .. } =
            self;
        let route_note = self.route_note.clone();
        let show_models: Rc<dyn Fn()> = {
            let providers = Rc::clone(providers);
            let model_names = model_names.clone();
            let provider_pick = provider_pick.clone();
            let use_tools = use_tools.clone();
            let policy = Rc::clone(policy);
            Rc::new(move || {
                let providers = providers.borrow();
                model_names.splice(0, model_names.n_items(), &[]);
                let status = provider_pick.selected().checked_sub(1).and_then(|index| providers.get(index as usize));
                if let Some(status) = status {
                    for index in 0..status.models.len() {
                        model_names.append(&status.model_label(index));
                    }
                }
                let ollama =
                    status.is_some_and(|status| Provider::parse(&status.provider).ok() == Some(Provider::Ollama));
                let folder = policy();
                use_tools.set_sensitive(folder.is_some());
                // On whenever an open policy has a folder; the owner can untick it.
                use_tools.set_active(folder.is_some());
                use_tools.set_label(Some(&match &folder {
                    None => "Let it use AssCode tools (first add a folder on the Folders page)".to_owned(),
                    Some(path) => {
                        let workspace = asscode_policy::profile::Profile::load(path)
                            .map(|(profile, _)| profile.describe())
                            .unwrap_or_else(|_| path.display().to_string());
                        // Local models get the file, search, shell and memory tools (no web, images or background jobs).
                        let which = if ollama { "file and shell tools" } else { "tools" };
                        format!("Let it use AssCode {which} in {workspace}")
                    }
                }));
            })
        };
        {
            let providers = providers.clone();
            let provider = provider_pick.clone();
            let tools = use_tools.clone();
            let policy = policy.clone();
            model_pick.connect_selected_notify(move |pick| {
            let list=providers.borrow();
            let choice=provider.selected().checked_sub(1).and_then(|n|list.get(n as usize)).filter(|s|s.provider=="ollama").and_then(|s|s.models.get(pick.selected() as usize));
            route_note.set_visible(choice.is_some());
            if let Some(choice)=choice {
                let limited=asscode_providers::local::limited(Some(choice));
                tools.set_sensitive(!limited && policy().is_some());
                if limited {tools.set_active(false)}
                route_note.set_text(if choice.starts_with("web|") {"Local inference. Public searches and fetched URLs leave this PC only when web is enabled and qualified."} else if choice.starts_with("network|") {"Network server. Privacy and cost depend on the configured endpoint."} else if choice.starts_with("launch|") {"Answer only. One guard launch per turn. Internal request count unknown."} else if limited {"Answer only. At most one local request per turn. No tools, retries or automatic review."} else {"Local agent · multiple requests allowed · web and network shell off"});
            }
        });
        }
        let refresh_providers: Rc<dyn Fn()> = {
            let providers = Rc::clone(providers);
            let away = Rc::clone(away);
            let provider_names = provider_names.clone();
            let provider_pick = provider_pick.clone();
            let show_models = show_models.clone();
            Rc::new(move || {
                let mut names: Vec<String> = providers.borrow().iter().map(|status| status.label.clone()).collect();
                // Claude and Codex are offered before they are set up, too: choosing one leads to its sign-in.
                names.extend(away.borrow().iter().map(|status| format!("{} (not signed in yet)", status.label)));
                let previous = provider_pick.selected();
                let mut items = vec![if names.is_empty() { "No provider found" } else { "Choose a provider…" }];
                items.extend(names.iter().map(String::as_str));
                provider_names.splice(0, provider_names.n_items(), &items);
                provider_pick.set_selected(if (previous as usize) <= names.len() { previous } else { 0 });
                show_models();
            })
        };
        let models = show_models.clone();
        provider_pick.connect_selected_notify(move |_| models());
        Lists { show_models, refresh_providers }
    }
}
