use serde_json::Value;

use super::local_peer::Notice;

const LOCALES: [(&str, &str); 2] = [
    ("pt-BR", include_str!("../../messages/pt-br.json")),
    ("en", include_str!("../../messages/en.json")),
];

/// Every locale is shown at once: when this page is needed there is no frontend to tell which
/// one the user chose.
pub fn page(notice: Notice) -> String {
    let (title_key, body_key, port) = match notice {
        Notice::PortInUse(port) => ("port_in_use_title", "port_in_use_body", port.to_string()),
        Notice::FrontendUnavailable => (
            "frontend_unavailable_title",
            "frontend_unavailable_body",
            String::new(),
        ),
    };

    let sections: String = LOCALES
        .iter()
        .map(|(lang, raw)| {
            let messages: Value = serde_json::from_str(raw).unwrap_or_default();
            let text = |key: &str| {
                messages["desktop_shell"][key]
                    .as_str()
                    .unwrap_or_default()
                    .replace("{port}", &port)
            };
            format!(
                "<section lang=\"{lang}\"><h1>{}</h1><p>{}</p></section>",
                text(title_key),
                text(body_key)
            )
        })
        .collect();

    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Zeile Notebook</title>\
         <style>:root{{color-scheme:light dark}}\
         body{{font:16px/1.5 system-ui,sans-serif;max-width:36rem;margin:3rem auto;padding:0 1.5rem}}\
         h1{{font-size:1.25rem}}section+section{{margin-top:2rem}}</style></head>\
         <body>{sections}</body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_locale_explains_which_port_is_taken() {
        let html = page(Notice::PortInUse(3099));

        assert_eq!(html.matches("3099").count(), LOCALES.len());
        assert!(!html.contains("{port}"));
        assert!(!html.contains("<h1></h1>") && !html.contains("<p></p>"));
    }

    #[test]
    fn every_locale_explains_that_the_interface_did_not_start() {
        let html = page(Notice::FrontendUnavailable);

        assert_eq!(html.matches("<section").count(), LOCALES.len());
        assert!(!html.contains("<h1></h1>") && !html.contains("<p></p>"));
    }
}
