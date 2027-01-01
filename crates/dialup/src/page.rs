//! Changes in web pages and style sheets on their way to an old browser
//!
//! In safe mode every tag is taken apart and written again, so that a page
//! cannot hide a script behind something that this reads in another way than the
//! browser does. The rules are strict: what is in doubt is left out.
//!
//! # References
//! - HTML 4.01, and the tokenization chapter of the HTML standard

use std::ops::Range;

/// What to leave out
#[derive(Debug, Clone, Copy)]
pub struct Rules {
    /// Everything that a browser could execute
    pub safe: bool,
    /// What only new browsers understand
    pub simple: bool,
    /// Style sheets, for browsers that read those of today wrong
    pub styles: bool,
}

/// Whether the browser with this `User-Agent` reads style sheets wrong. Internet
/// Explorer 3 was the first with them: it takes a line height of 1.6 for 1.6 pixels,
/// and draws the lines on top of each other.
pub fn misreads_styles(browser: &[u8]) -> bool {
    contains(browser, "MSIE 3.")
}

/// Style sheets and scripts above this are left out of simple pages. They are
/// made for new browsers, and take many seconds on a telephone line.
pub const ADDITION_LIMIT: usize = 32 * 1024;

fn find(text: &[u8], from: usize, what: &[u8]) -> Option<usize> {
    let rest = text.get(from..)?;
    let at = rest
        .windows(what.len())
        .position(|window| window.eq_ignore_ascii_case(what))?;
    Some(from + at)
}

fn contains(text: &[u8], what: &str) -> bool {
    find(text, 0, what.as_bytes()).is_some()
}

struct Attribute {
    /// In lower case
    name: String,
    value: Vec<u8>,
    /// Where it is in the page
    place: Range<usize>,
}

struct Tag {
    /// In lower case, with a slash first in an end tag
    name: String,
    attributes: Vec<Attribute>,
    /// Behind the `>`
    end: usize,
}

/// Take the tag apart that begins at `start`. None when it has no end.
fn read_tag(page: &[u8], start: usize) -> Option<Tag> {
    let is_name_end = |b: u8| b.is_ascii_whitespace() || matches!(b, b'>' | b'/');
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).to_ascii_lowercase();
    let mut at = start + 1;
    let mut name = String::new();
    if page.get(at) == Some(&b'/') {
        name.push('/');
        at += 1;
    }
    let length = page[at..].iter().position(|&b| is_name_end(b))?;
    name += &text(&page[at..at + length]);
    at += length;
    let mut attributes = Vec::new();
    loop {
        while page.get(at)?.is_ascii_whitespace() || page[at] == b'/' {
            at += 1;
        }
        if page[at] == b'>' {
            break;
        }
        let length = 1 + page[at + 1..]
            .iter()
            .position(|&b| is_name_end(b) || b == b'=')?;
        let start = at;
        let name = text(&page[at..at + length]);
        at += length;
        let mut next = at;
        while page.get(next)?.is_ascii_whitespace() {
            next += 1;
        }
        let mut value = Vec::new();
        if page[next] == b'=' {
            at = next + 1;
            while page.get(at)?.is_ascii_whitespace() {
                at += 1;
            }
            let first = page[at];
            if matches!(first, b'"' | b'\'') {
                let length = page[at + 1..].iter().position(|&b| b == first)?;
                value = page[at + 1..at + 1 + length].to_vec();
                at += length + 2;
            } else {
                let is_end = |b: u8| b.is_ascii_whitespace() || b == b'>';
                let length = page[at..].iter().position(|&b| is_end(b))?;
                value = page[at..at + length].to_vec();
                at += length;
            }
        }
        attributes.push(Attribute {
            name,
            value,
            place: start..at,
        });
    }
    let end = at + 1;
    Some(Tag {
        name,
        attributes,
        end,
    })
}

impl Tag {
    fn attribute(&self, name: &str) -> &[u8] {
        let found = self.attributes.iter().find(|own| own.name == name);
        found.map_or(&[], |found| &found.value)
    }

    /// A script of a kind that old browsers would take for their own: data in
    /// JSON, and modules
    fn is_new_script(&self) -> bool {
        let kind = self.attribute("type");
        ["json", "module", "importmap", "speculationrules"]
            .iter()
            .any(|new| contains(kind, new))
    }

    /// Whether the browser fetches it for later only
    fn is_hint(&self) -> bool {
        let hints = ["preload", "prefetch", "preconnect", "modulepreload"];
        let relation = self.attribute("rel");
        self.name == "link" && hints.iter().any(|hint| contains(relation, hint))
    }

    fn is_style_sheet(&self) -> bool {
        self.name == "link" && contains(self.attribute("rel"), "stylesheet")
    }

    /// Leave out the attributes that the browser has no use for. Those for scripts,
    /// screen readers and search engines can be more than half of a page.
    fn simplify(&mut self, rules: Rules) {
        self.attributes.retain(|Attribute { name, .. }| {
            let is_new = name.starts_with("data-")
                || name.starts_with("aria-")
                || name.starts_with("item")
                || matches!(
                    name.as_str(),
                    "crossorigin"
                        | "decoding"
                        | "fetchpriority"
                        | "integrity"
                        | "loading"
                        | "role"
                        | "sizes"
                        | "srcset"
                        | "typeof"
                );
            let is_style = matches!(name.as_str(), "class" | "style");
            !(rules.simple && is_new || rules.styles && is_style)
        });
    }

    fn write(&self, page: &[u8], rules: Rules, result: &mut Vec<u8>) {
        if rules.safe {
            self.write_safely(result);
            return;
        }
        result.push(b'<');
        result.extend(self.name.bytes());
        for attribute in &self.attributes {
            result.push(b' ');
            result.extend(&page[attribute.place.clone()]);
        }
        result.push(b'>');
    }

    /// Write the tag with what cannot be executed
    fn write_safely(&self, result: &mut Vec<u8>) {
        let is_plain = |name: &str| {
            let mut characters = name.trim_start_matches('/').bytes();
            characters.len() > 0
                && characters.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        };
        // Others belong to extensions, such as HTML+TIME
        if !is_plain(&self.name) {
            return;
        }
        result.push(b'<');
        result.extend(self.name.bytes());
        for Attribute { name, value, .. } in &self.attributes {
            let is_data = matches!(name.as_str(), "datasrc" | "datafld" | "srcdoc" | "dynsrc");
            if !is_plain(name) || name.starts_with("on") || is_data {
                continue;
            }
            let mut value = value.clone();
            if name == "style" {
                value = safe_style(&without_entities(&value));
            } else if is_risky(&value) {
                continue;
            }
            result.push(b' ');
            result.extend(name.bytes());
            result.extend(b"=\"");
            for byte in value {
                match byte {
                    b'"' => result.extend(b"&quot;"),
                    b'<' => result.extend(b"&lt;"),
                    b'>' => result.extend(b"&gt;"),
                    byte => result.push(byte),
                }
            }
            result.push(b'"');
        }
        result.push(b'>');
    }
}

/// Replace the characters that are written as numbers
fn without_entities(value: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(value.len());
    let mut at = 0;
    while at < value.len() {
        if !value[at..].starts_with(b"&#") {
            result.push(value[at]);
            at += 1;
            continue;
        }
        at += 2;
        let is_hex = value.get(at).is_some_and(|b| b.eq_ignore_ascii_case(&b'x'));
        let radix = if is_hex { 16 } else { 10 };
        at += usize::from(is_hex);
        let mut code = 0u32;
        while let Some(digit) = value.get(at).and_then(|&b| char::from(b).to_digit(radix)) {
            code = code.saturating_mul(radix).saturating_add(digit);
            at += 1;
        }
        at += usize::from(value.get(at) == Some(&b';'));
        result.push(u8::try_from(code).unwrap_or(b'?'));
    }
    result
}

/// Whether the value is an address that executes something, or a character set
/// that hides tags
fn is_risky(value: &[u8]) -> bool {
    let mut value = without_entities(value);
    // Browsers ignore these in addresses
    value.retain(|&b| b > b' ');
    let begins = |what: &str| {
        let start = value.get(..what.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(what.as_bytes()))
    };
    [
        "script:", "&{", "mocha:", "mhtml:", "ms-its:", "mk:@", "utf-7",
    ]
    .iter()
    .any(|what| contains(&value, what))
        || begins("data:text")
        || begins("data:app")
        || begins("file:")
}

/// A style sheet without the parts that execute scripts
pub fn safe_style(style: &[u8]) -> Vec<u8> {
    let mut plain = Vec::with_capacity(style.len());
    let mut at = 0;
    while at < style.len() {
        if style[at..].starts_with(b"/*") {
            at = find(style, at + 2, b"*/").map_or(style.len(), |end| end + 2);
        } else if style[at] == b'\\' {
            // Characters can be written as numbers
            at += 1;
            let digits = style[at..].iter().take(6);
            at += digits.take_while(|b| b.is_ascii_hexdigit()).count();
        } else {
            // This could end the style
            if style[at] != b'<' {
                plain.push(style[at]);
            }
            at += 1;
        }
    }
    let mut result = plain;
    for word in ["expression", "behavior", "-moz-binding", "script:", "&{"] {
        while let Some(at) = find(&result, 0, word.as_bytes()) {
            result[at] = b'?';
        }
    }
    result
}

/// The page without what `rules` leave out
pub fn rewrite(page: &[u8], rules: Rules) -> Vec<u8> {
    let Rules {
        safe,
        simple,
        styles,
    } = rules;
    let without_zeros: Vec<u8>;
    let page = if safe {
        // Some browsers read over them, also in the middle of a word
        without_zeros = page.iter().copied().filter(|&b| b != 0).collect();
        &without_zeros
    } else {
        page
    };
    let mut result = Vec::with_capacity(page.len());
    let mut at = 0;
    while at < page.len() {
        if page[at] != b'<' {
            result.push(page[at]);
            at += 1;
            continue;
        }
        let rest = &page[at..];
        if rest.starts_with(b"<!--") {
            let end = find(page, at + 4, b"-->").map_or(page.len(), |end| end + 3);
            // Internet Explorer reads some of them
            if !safe && (!simple || rest.starts_with(b"<!--[if")) {
                result.extend(&page[at..end]);
            }
            at = end;
            continue;
        }
        match rest.get(1) {
            Some(b'!' | b'?') => {
                let end = find(page, at, b">").map_or(page.len(), |end| end + 1);
                let is_type = rest.len() > 9 && rest[..9].eq_ignore_ascii_case(b"<!doctype");
                if !safe || is_type && !page[at + 1..end].contains(&b'<') {
                    result.extend(&page[at..end]);
                }
                at = end;
                continue;
            }
            Some(b'/') if rest.get(2).is_some_and(u8::is_ascii_alphabetic) => {}
            Some(b) if b.is_ascii_alphabetic() => {}
            _ => {
                result.extend(if safe { b"&lt;".as_slice() } else { b"<" });
                at += 1;
                continue;
            }
        }
        let Some(mut tag) = read_tag(page, at) else {
            if !safe {
                result.extend(rest);
            }
            break;
        };
        let attributes = tag.attributes.len();
        tag.simplify(rules);
        let is_changed = tag.attributes.len() < attributes;
        // Behind the end tag of this element
        let element_end = || {
            let name = format!("</{}", tag.name);
            let close = find(page, tag.end, name.as_bytes());
            let end = close.and_then(|close| find(page, close, b">"));
            end.map_or(page.len(), |end| end + 1)
        };
        match tag.name.as_str() {
            "script" => {
                let end = element_end();
                let is_long = end - tag.end > ADDITION_LIMIT;
                if !(safe || simple && (tag.is_new_script() || is_long)) {
                    result.extend(&page[at..end]);
                }
                at = end;
            }
            "style" => {
                let end = element_end();
                let content = find(page, tag.end, b"</style").unwrap_or(page.len());
                let is_script = safe && contains(tag.attribute("type"), "script");
                if styles || is_script || simple && end - tag.end > ADDITION_LIMIT {
                    // Nothing of it
                } else if safe {
                    tag.write_safely(&mut result);
                    result.extend(safe_style(&page[tag.end..content]));
                    result.extend(b"</style>");
                } else {
                    result.extend(&page[at..end]);
                }
                at = end;
            }
            "applet" | "object" | "xml" if safe => at = element_end(),
            "svg" if safe || simple => at = element_end(),
            // The scripts are gone, so what stands in for them is needed
            "noscript" | "/noscript" | "embed" if safe => at = tag.end,
            _ if simple && tag.is_hint() || styles && tag.is_style_sheet() => at = tag.end,
            _ if safe || is_changed => {
                tag.write(page, rules, &mut result);
                at = tag.end;
            }
            _ => {
                result.extend(&page[at..tag.end]);
                at = tag.end;
            }
        }
    }
    result
}

/// Text as a page. Some browsers look for tags in text files too.
pub fn text_as_page(text: &[u8]) -> Vec<u8> {
    let mut page = b"<html><body><pre>".to_vec();
    for &byte in text {
        match byte {
            0 => {}
            b'<' => page.extend(b"&lt;"),
            b'&' => page.extend(b"&amp;"),
            byte => page.push(byte),
        }
    }
    page.extend(b"</pre></body></html>");
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rewritten(page: &str, safe: bool, simple: bool) -> String {
        let rules = Rules {
            safe,
            simple,
            styles: false,
        };
        String::from_utf8(rewrite(page.as_bytes(), rules)).unwrap()
    }

    #[test]
    fn attributes_for_new_browsers_are_left_out() {
        let page = "<a data-x='1' HREF=b class=c aria-label=\"d\" onclick='e(\"f\")'>g</a>\
                    <img src=h srcset=\"i 2x\" loading=lazy ismap><td DATA=1>";
        assert_eq!(
            rewritten(page, false, true),
            "<a HREF=b class=c onclick='e(\"f\")'>g</a><img src=h ismap><td DATA=1>"
        );
        assert_eq!(rewritten(page, false, false), page);
        assert_eq!(
            rewritten(page, true, true),
            "<a href=\"b\" class=\"c\">g</a><img src=\"h\" ismap=\"\"><td data=\"1\">"
        );
    }

    #[test]
    fn internet_explorer_3_gets_no_styles() {
        let browser = |name: &str| misreads_styles(name.as_bytes());
        assert!(browser("Mozilla/2.0 (compatible; MSIE 3.02; Windows 95)"));
        assert!(!browser("Mozilla/4.0 (compatible; MSIE 5.0; Windows 3.1)"));
        assert!(!browser("Opera/9.64 (Windows 95; U; en) Presto/2.1.1"));
        let page = "<link rel=stylesheet href=a><link rel=next href=b><style>p{}</style>\
                    <p class=c style=\"line-height:1.6\" align=left>d";
        for (safe, expected) in [
            (false, "<link rel=next href=b><p align=left>d"),
            (true, "<link rel=\"next\" href=\"b\"><p align=\"left\">d"),
        ] {
            let rules = Rules {
                safe,
                simple: true,
                styles: true,
            };
            assert_eq!(rewrite(page.as_bytes(), rules), expected.as_bytes());
        }
    }

    #[test]
    fn scripts_that_are_too_new() {
        let page = "a<script>1</script>b<SCRIPT type=\"application/ld+json\">{}</SCRIPT>c\
                    <script src=x type=module></script>d<script type=text/javascript>2</script>";
        assert_eq!(
            rewritten(page, false, true),
            "a<script>1</script>bcd<script type=text/javascript>2</script>"
        );
        assert_eq!(rewritten("a<script type=module>x", false, true), "a");
        assert_eq!(rewritten("a<script", false, true), "a<script");
        assert_eq!(rewritten(page, false, false), page);
    }

    #[test]
    fn simple_pages_are_shorter() {
        let page = "a<!-- x --><link rel=preload href=a><link rel=stylesheet href=b>\
                    <svg><path/></svg><!--[if IE]>c<![endif]-->1 < 2";
        assert_eq!(
            rewritten(page, false, true),
            "a<link rel=stylesheet href=b><!--[if IE]>c<![endif]-->1 < 2"
        );
        let long = format!("a<style>{}</style>b", "p{}".repeat(20_000));
        assert_eq!(rewritten(&long, false, true), "ab");
    }

    #[test]
    fn ordinary_pages_stay_in_safe_mode() {
        let page = "<!DOCTYPE html><html><body bgcolor=\"#ffffff\"><a href=\"/x?a=1&amp;b=2\">\
                    x &amp; y</a><form action=\"/f\" method=\"post\"><input name=\"q\"></form>";
        let page = page.replace("<html>", "<html lang=\"en\">");
        assert_eq!(rewritten(&page, true, true), page);
        assert_eq!(
            rewritten("<IMG SRC=a.gif ISMAP>1 < 2<br/>", true, false),
            "<img src=\"a.gif\" ismap=\"\">1 &lt; 2<br>"
        );
        assert_eq!(rewritten("<noscript>a</noscript>", true, false), "a");
    }

    #[test]
    fn nothing_can_be_executed_in_safe_mode() {
        for (page, safe) in [
            ("a<script>x</script >b", "ab"),
            ("a<scr\0ipt>x</script>b", "ab"),
            ("a<script>x", "a"),
            ("a<object classid=x><param name=y></object>b", "ab"),
            ("a<applet code=x>b</applet><embed src=x>c", "ac"),
            ("<p onclick=x OnLoad='y'>", "<p>"),
            ("<p/onclick=x>", "<p>"),
            ("<a href=javascript:x>", "<a>"),
            ("<a href=\" java\nscript:x\">", "<a>"),
            ("<a href='&#106;ava&#x73;cript&#58x'>", "<a>"),
            ("<a href=vbscript:x>", "<a>"),
            ("<meta content='0;url=javascript:x'>", "<meta>"),
            ("<meta content='text/html; charset=utf-7'>", "<meta>"),
            ("<!--[if IE]><script>x</script><![endif]-->a", "a"),
            ("<t:set onbegin=x>a", "a"),
            (
                "<p style='width:expression(x)'>",
                "<p style=\"width:?xpression(x)\">",
            ),
            (
                "<p style='width:e/**/xpr\\65ssion(x)'>",
                "<p style=\"width:exprssion(x)\">",
            ),
            (
                "<p style='width:&#101;xpression(x)'>",
                "<p style=\"width:?xpression(x)\">",
            ),
            (
                "<a title='&{x};'><style type=text/javascript>x</style>",
                "<a>",
            ),
            (
                "<style>a{behavior:url(x)}</style>",
                "<style>a{?ehavior:url(x)}</style>",
            ),
            // Tags inside of something that the browser may read in another way
            (
                "<textarea><b title='</textarea><script>x</script>'>",
                "<textarea><b title=\"&lt;/textarea&gt;&lt;script&gt;x&lt;/script&gt;\">",
            ),
            (
                "<title><style></title><script>x</script></style>",
                "<title><style>/title>script>x/script></style>",
            ),
            ("<<script>x</script>", "&lt;"),
            ("<p title=\"a", ""),
            ("<!doctype <script>x</script>a", "x</script>a"),
        ] {
            assert_eq!(rewritten(page, true, false), safe, "{page}");
        }
    }

    #[test]
    fn text_files_have_no_tags() {
        let page = text_as_page(b"a<script>&");
        assert_eq!(
            page,
            b"<html><body><pre>a&lt;script>&amp;</pre></body></html>"
        );
    }
}
