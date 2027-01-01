use super::*;
use asscode_providers::{admission, review_support};
pub(super) fn title(p: Provider) -> &'static str {
    match p {
        Provider::OpenAi => "◈ Codex",
        Provider::Claude => "✳ Claude",
        Provider::Ollama => "● Ollama",
    }
}
pub(super) fn choose(
    parent: &gtk::ApplicationWindow,
    store: &Path,
    state: &Rc<RefCell<State>>,
    notice: &gtk::Label,
    report: chat::review::Report,
    chat: chat::Chat,
) {
    let window =
        gtk::Window::builder().title("Next agent").modal(true).transient_for(parent).default_width(420).build();
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 12);
    for side in ["margin-start", "margin-end", "margin-top", "margin-bottom"] {
        panel.set_property(side, 18i32);
    }
    let heading = gtk::Label::new(Some(&format!(
        "Turn {}  ·  {}  ·  {}",
        report.turn,
        title(chat.provider),
        chat.model.as_deref().unwrap_or("default")
    )));
    heading.add_css_class("title-3");
    panel.append(&heading);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let count = gtk::SpinButton::with_range(1., 4., 1.);
    count.set_value(1.);
    row.append(&gtk::Label::new(Some("Additional turns (up to 4)")));
    row.append(&count);
    panel.append(&row);
    let mut routes =
        [chat.provider, if chat.provider == Provider::Claude { Provider::OpenAi } else { Provider::Claude }];
    if chat.agents.iter().find(|a| a.role != chat.active).is_some_and(|a| a.provider == routes[1]) {
        routes.reverse();
    }
    if chat.provider == Provider::Ollama {
        row.set_visible(false);
    }
    for provider in routes {
        if chat.provider == Provider::Ollama && provider != chat.provider {
            continue;
        }
        let target = chat.destination(provider);
        let model = target.as_ref().ok().and_then(|a| a.model.as_deref());
        let route = if provider == chat.provider { "vs" } else { "→" };
        let op = match &target {
            Ok(a) if a.session.fork => "Fork",
            Ok(a) if a.session.started => "Resume",
            _ => "Context transfer",
        };
        let button = gtk::Button::with_label(&format!(
            "{} {route} {}  ·  {}  ·  {op}",
            title(chat.provider),
            title(provider),
            model.unwrap_or("default")
        ));
        button.set_widget_name(if provider == chat.provider { "review-same" } else { "review-transfer" });
        let detail = gtk::Label::new(None);
        detail.set_wrap(true);
        detail.set_max_width_chars(58);
        detail.add_css_class("dim-label");
        panel.append(&button);
        panel.append(&detail);
        let available = target.and_then(|a| {
            review_support(provider, a.session.fork)?;
            admission::may_run(provider, a.model.as_deref())?;
            Ok(admission::usage(provider, a.model.as_deref()))
        });
        match available {
            Err(e) => {
                button.set_sensitive(false);
                detail.set_text(&format!("{e:#}"));
                continue;
            }
            Ok(text) => detail.set_text(&text),
        }
        let (window, state, store, notice, count, r) = (
            window.downgrade(),
            state.clone(),
            store.to_owned(),
            notice.clone(),
            count.clone(),
            report.reference.clone(),
        );
        button.connect_clicked(move |button| {
            button.set_sensitive(false);
            let result = chat::review::enqueue(&store, &r, provider, count.value_as_int() as u8).and_then(|(id, n)| {
                let child = sending::spawn_worker(&store, &id, n)?;
                state.borrow_mut().workers.insert(id, child);
                Ok(())
            });
            match result {
                Ok(()) => {
                    notice.set_text("Review started");
                    if let Some(w) = window.upgrade() {
                        w.close();
                    }
                }
                Err(e) => detail.set_text(&format!("Review stopped: {e:#}")),
            }
        });
    }
    panel.append(&gtk::Label::new(Some("Selecting an agent starts the review immediately.")));
    window.set_child(Some(&panel));
    window.present();
}
