//! Wodget demo presentation, separate from the reusable web backend.
use crate::{artifacts::Artifacts, check::Checked, web};

pub fn emit(checked: &Checked<'_>) -> Artifacts {
    emit_at(checked, &web::ApplicationBase::default())
}

pub fn emit_at(checked: &Checked<'_>, base: &web::ApplicationBase) -> Artifacts {
    let mut chrome = web::Chrome {
        before_app: format!(
            r#"<header class="masthead"><p>Wodget</p><h1>{title}</h1><p>A tiny language. {actor_count} isolated actors. Explicit data and capabilities.</p><p id="lab-status" data-web-status role="status">Starting SES...</p></header>"#,
            title = web::html::escape(&checked.program.title),
            actor_count = checked.program.actors.len(),
        ),
        after_app: r#"<footer class="footer">Exploratory, local-only demo. Synthetic data. No authentication, external backend connection or proof of noninterference.<br>Edit the .wodget source and compile again to explore the language.</footer>"#.into(),
        css: String::new(),
    };
    if checked.features.profile == web::profile::Profile::Uix1 {
        // UIX author anchors must never identify host chrome outside an actor.
        chrome.before_app = chrome
            .before_app
            .replace("class=\"masthead\"", "class=\"lab-masthead\"");
        chrome.after_app = chrome
            .after_app
            .replace("class=\"footer\"", "class=\"lab-footer\"");
    }
    web::emit_with_chrome_at(checked, &chrome, base)
}
