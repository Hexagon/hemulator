//! The answers to clients: a flat list of values

/// `<root status_code="200">` with a value for each name
pub fn ok(values: &[(&str, &str)]) -> String {
    let mut body = String::new();
    for (name, value) in values {
        body += &format!("<{name}>{}</{name}>", escape(value));
    }
    root(200, "OK", &body)
}

/// A refusal, with the reason that the client shows
pub fn error(code: u16, message: &str) -> String {
    root(code, message, "")
}

pub fn root(code: u16, message: &str, body: &str) -> String {
    let message = escape(message);
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <root status_code=\"{code}\" status_message=\"{message}\">{body}</root>"
    )
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&quot;",
            // XML has no way to write these
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_cannot_end_its_element() {
        let xml = ok(&[("AppTitle", "Q*bert </AppTitle> & \"co\"\n")]);
        assert!(xml.ends_with(
            "<AppTitle>Q*bert &lt;/AppTitle&gt; &amp; &quot;co&quot; </AppTitle></root>"
        ));
    }
}
