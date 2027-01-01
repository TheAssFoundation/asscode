//! The web tools.
use super::*;

/// web_search / web_fetch (only when SearXNG is installed; they need the internet for the live cases).
pub(super) async fn search_and_fetch(run: Run<'_>, suite: &mut Suite<'_>) -> Result<()> {
    let Run { client, fixture, live_web, .. } = run;
    if live_web && crate::web_helper().is_some() {
        let decline = {
            let store = fixture.store.clone();
            std::thread::spawn(move || {
                for _ in 0..200 {
                    if let Some(request) =
                        asscode_store::settings::pending(&store).into_iter().find(|request| request.setting == "web")
                    {
                        let _ = asscode_store::settings::answer(&store, &request.id);
                        return true;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                false
            })
        };
        let result = call(client, "web_search", json!({"query": "example domain"})).await?;
        let asked = decline.join().unwrap_or(false);
        suite.check(
            "web_search",
            "with web access off it asks the owner and, declined, does nothing",
            asked && result.is_error == Some(true) && text(&result).contains("web access is off"),
            text(&result),
        );
        let mut settings = asscode_store::settings::load(&fixture.store);
        settings.web = true;
        asscode_store::settings::save(&fixture.store, &settings)?;
        for (name, url) in [
            ("refuses file addresses", "file:///etc/passwd"),
            ("refuses this machine (127.0.0.1)", "http://127.0.0.1:11434/"),
            ("refuses this machine by name (localhost)", "http://localhost:11434/api/tags"),
            ("refuses this machine over IPv6", "http://[::1]:11434/"),
            ("refuses the home network", "http://192.168.1.1/"),
            ("refuses cloud metadata addresses", "http://169.254.169.254/latest/meta-data/"),
            ("refuses addresses with a password", "http://user:pass@example.com/"),
        ] {
            let result = call(client, "web_fetch", json!({"url": url})).await?;
            suite.check("web_fetch", name, result.is_error == Some(true), text(&result));
        }
        let result = call(client, "web_fetch", json!({"url": "https://example.com/"})).await?;
        suite.check(
            "web_fetch",
            "reads a public page as text, marked as untrusted",
            text(&result).contains("Example Domain") && text(&result).contains("UNTRUSTED WEB CONTENT"),
            text(&result),
        );
        let result = call(client, "web_search", json!({"query": "example domain iana", "count": 5})).await?;
        suite.check(
            "web_search",
            "finds results on the web, marked as untrusted",
            text(&result).contains("http")
                && text(&result).contains("UNTRUSTED WEB CONTENT")
                && result.is_error != Some(true),
            text(&result),
        );
        settings.web = false;
        asscode_store::settings::save(&fixture.store, &settings)?;
    }
    Ok(())
}
