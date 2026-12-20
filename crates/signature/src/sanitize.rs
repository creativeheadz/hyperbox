//! The sanitizer for signature HTML: what is stored and what is sent.
//!
//! An allow-list. The input is read into a tree ([`crate::html`]) and written back with only
//! the allowed elements, attributes and style declarations; everything else is dropped. Text
//! is always kept (escaped); the content of an element that can hold no signature content
//! (`script`, `style`, forms, frames, media, SVG) is dropped with it, and an unknown element
//! keeps its content without its tag.

use std::collections::BTreeSet;

use crate::css;
use crate::html::{self, Element, Node};
use crate::links;

/// The largest signature HTML Hyperbox stores or sends.
pub const MAX_BYTES: usize = 64 * 1024;

/// The image host's address for a stored image.
pub const IMAGE_HOST: &str = "https://r2.hyperbox.email/i/";

/// The field marks a signature's HTML may hold (`data-hb`).
pub const MARKS: &[&str] = &["name", "title", "company", "role", "phone", "links", "logo"];

/// What else a caller allows.
#[derive(Debug, Clone, Default)]
pub struct Policy {
    /// `cid:` images the caller attaches to the mail (the Content-IDs, without `cid:`).
    pub cids: BTreeSet<String>,
    /// When set, only these image addresses are allowed (each also on the image host): an AI
    /// design may use only the images Hyperbox gave it.
    pub only_images: Option<BTreeSet<String>>,
    /// When true, `https://` image addresses outside the image host are kept (for the person's
    /// own custom HTML signature).
    pub allow_remote_images: bool,
}

/// Sanitized HTML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clean {
    pub html: String,
    /// How many elements, attributes and style declarations were dropped.
    pub removed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SanitizeError {
    /// Over [`MAX_BYTES`].
    TooLarge,
}

impl std::fmt::Display for SanitizeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The signature is too large: at most 64 KB of HTML.")
    }
}

impl std::error::Error for SanitizeError {}

/// Sanitizes signature HTML.
pub fn sanitize(input: &str, policy: &Policy) -> Result<Clean, SanitizeError> {
    if input.len() > MAX_BYTES {
        return Err(SanitizeError::TooLarge);
    }
    let mut removed = 0;
    let nodes = clean_nodes(html::parse(input), policy, &mut removed);
    let html = html::write(&nodes);
    if html.len() > MAX_BYTES {
        return Err(SanitizeError::TooLarge);
    }
    Ok(Clean { html, removed })
}

/// True for an image on the image host: `https://r2.hyperbox.email/i/<sha256>.<png|jpg|gif>`.
pub fn is_hosted_image(url: &str) -> bool {
    let Some(name) = url.strip_prefix(IMAGE_HOST) else {
        return false;
    };
    let Some((hash, ext)) = name.split_once('.') else {
        return false;
    };
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && matches!(ext, "png" | "jpg" | "gif")
}

/// True for a public `https://` image address with no whitespace, control characters or userinfo.
pub fn is_remote_image(url: &str) -> bool {
    let v = url.trim();
    if v != url || v.chars().any(|c| c.is_whitespace() || c.is_control()) || v.len() <= 8 {
        return false;
    }
    let Some(rest) = v.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !host.contains('@')
}

/// Every distinct `<img src="...">` address in `html` that passes [`is_remote_image`].
pub fn remote_images(html: &str) -> Vec<String> {
    let mut urls = Vec::new();
    html::walk(&html::parse(html), &mut |e| {
        if e.name == "img"
            && let Some(src) = e.attr("src").map(str::trim)
            && is_remote_image(src)
            && !urls.iter().any(|u: &String| u == src)
        {
            urls.push(src.to_owned());
        }
    });
    urls
}

fn allowed_element(name: &str) -> bool {
    matches!(
        name,
        "table"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "td"
            | "th"
            | "div"
            | "span"
            | "p"
            | "br"
            | "b"
            | "strong"
            | "i"
            | "em"
            | "u"
            | "s"
            | "small"
            | "hr"
            | "a"
            | "img"
            // The composer's editor HTML, so a signature of the first form stays whole.
            | "ul"
            | "ol"
            | "li"
            | "blockquote"
            | "code"
    )
}

/// Elements dropped with their content.
fn dropped_whole(name: &str) -> bool {
    matches!(
        name,
        "head"
            | "form"
            | "input"
            | "button"
            | "select"
            | "option"
            | "optgroup"
            | "datalist"
            | "output"
            | "object"
            | "embed"
            | "applet"
            | "frame"
            | "frameset"
            | "video"
            | "audio"
            | "source"
            | "track"
            | "canvas"
            | "svg"
            | "math"
            | "template"
            | "link"
            | "meta"
            | "base"
            | "map"
            | "area"
            | "picture"
            | "dialog"
            | "portal"
    )
}

fn clean_nodes(nodes: Vec<Node>, policy: &Policy, removed: &mut usize) -> Vec<Node> {
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        match node {
            Node::Text(t) => out.push(Node::Text(t)),
            Node::Element(e) => {
                if allowed_element(&e.name) {
                    if let Some(e) = clean_element(e, policy, removed) {
                        out.push(Node::Element(e));
                    } else {
                        *removed += 1;
                    }
                } else {
                    *removed += 1;
                    if !dropped_whole(&e.name) {
                        out.extend(clean_nodes(e.children, policy, removed));
                    }
                }
            }
        }
    }
    out
}

fn clean_element(e: Element, policy: &Policy, removed: &mut usize) -> Option<Element> {
    let name = e.name;
    let mut attrs = Vec::new();
    for (attr, value) in e.attrs {
        match clean_attr(&name, &attr, &value, policy, removed) {
            Some(v) => attrs.push((attr, v)),
            None => *removed += 1,
        }
    }
    // An image with no allowed address shows nothing: it goes.
    if name == "img" && !attrs.iter().any(|(n, _)| n == "src") {
        return None;
    }
    let children = clean_nodes(e.children, policy, removed);
    Some(Element {
        name,
        attrs,
        children,
    })
}

fn digits(v: &str, percent: bool) -> Option<String> {
    let v = v.trim();
    let n = v.strip_suffix('%').filter(|_| percent).unwrap_or(v);
    let n = n.strip_suffix("px").unwrap_or(n);
    (!n.is_empty() && n.len() <= 5 && n.bytes().all(|b| b.is_ascii_digit())).then(|| v.to_owned())
}

/// The value an attribute keeps, or `None` when it goes.
fn clean_attr(
    element: &str,
    attr: &str,
    value: &str,
    policy: &Policy,
    removed: &mut usize,
) -> Option<String> {
    let table_part = matches!(
        element,
        "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th"
    );
    let cell = matches!(element, "td" | "th");
    match attr {
        "style" => {
            let decls = css::parse(value);
            let total = decls.len();
            let kept: Vec<css::Decl> = decls.into_iter().filter(css::allowed).collect();
            *removed += total - kept.len();
            (!kept.is_empty()).then(|| css::write(&kept))
        }
        "data-hb" => MARKS
            .contains(&value.trim())
            .then(|| value.trim().to_owned()),
        "dir" => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "ltr" | "rtl" | "auto"
        )
        .then(|| value.trim().to_ascii_lowercase()),
        "title" if element != "img" => Some(value.chars().take(200).collect()),
        "href" if element == "a" => clean_href(value),
        "src" if element == "img" => clean_src(value, policy),
        "alt" if element == "img" => Some(value.chars().take(200).collect()),
        "width" | "height" if element == "img" || table_part => digits(value, element != "img"),
        "align" if table_part || matches!(element, "div" | "p" | "img") => {
            let v = value.trim().to_ascii_lowercase();
            matches!(v.as_str(), "left" | "center" | "right" | "justify").then_some(v)
        }
        "valign" if table_part => {
            let v = value.trim().to_ascii_lowercase();
            matches!(v.as_str(), "top" | "middle" | "bottom" | "baseline").then_some(v)
        }
        "bgcolor" if table_part => crate::color::parse(value)
            .filter(|c| c.alpha >= 1.0)
            .map(|c| c.rgb.hex()),
        "cellpadding" | "cellspacing" | "border" if element == "table" => digits(value, false),
        "colspan" | "rowspan" if cell => digits(value, false),
        "role" if element == "table" => {
            (value.trim() == "presentation").then(|| "presentation".to_owned())
        }
        _ => None,
    }
}

fn clean_href(value: &str) -> Option<String> {
    let v: String = value
        .trim()
        .chars()
        .filter(|c| !c.is_control() && *c != ' ')
        .collect();
    let lower = v.to_ascii_lowercase();
    let ok = ["https://", "http://", "mailto:", "tel:"]
        .iter()
        .any(|s| lower.starts_with(s) && v.len() > s.len());
    // Only these schemes; the address is the one `links` would make for it.
    (ok && links::href(&v).as_deref() == Some(v.as_str())).then_some(v)
}

fn clean_src(value: &str, policy: &Policy) -> Option<String> {
    let v = value.trim();
    if let Some(cid) = v.strip_prefix("cid:") {
        return policy.cids.contains(cid).then(|| v.to_owned());
    }
    if let Some(only) = &policy.only_images {
        return (is_hosted_image(v) && only.contains(v)).then(|| v.to_owned());
    }
    let allowed = is_hosted_image(v) || (policy.allow_remote_images && is_remote_image(v));
    allowed.then(|| v.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(n: char) -> String {
        format!("{IMAGE_HOST}{}.png", n.to_string().repeat(64))
    }

    fn clean(s: &str) -> String {
        sanitize(s, &Policy::default()).unwrap().html
    }

    #[test]
    fn keeps_a_mail_signature() {
        let html = format!(
            "<table cellpadding=\"0\" cellspacing=\"0\" role=\"presentation\" style=\"font-size:13px;border-collapse:collapse\">\
             <tr><td valign=\"top\" style=\"padding:2px 14px 0 0\"><img data-hb=\"logo\" src=\"{}\" width=\"44\" height=\"44\" alt=\"Acme\" style=\"display:block;border-radius:10px\"></td>\
             <td style=\"width:2px;background:#4f46e5;font-size:1px;line-height:1px\">&nbsp;</td>\
             <td><div data-hb=\"name\" style=\"font-weight:600;color:#1f1f23\">Lina</div>\
             <div data-hb=\"links\"><a href=\"https://acme.example.com\" style=\"color:#4f46e5;text-decoration:none\">acme</a></div></td></tr></table>",
            img('a')
        );
        let out = sanitize(&html, &Policy::default()).unwrap();
        assert_eq!(out.html, html);
        assert_eq!(out.removed, 0);
    }

    #[test]
    fn drops_what_is_not_allowed() {
        assert_eq!(clean("a<script>alert(1)</script>b"), "ab");
        assert_eq!(clean("<style>*{}</style>x"), "x");
        assert_eq!(clean("<form action=x><input name=a>t</form>x"), "x");
        assert_eq!(clean("<iframe src=x>y</iframe>x"), "x");
        assert_eq!(clean("<svg><text>t</text></svg>x"), "x");
        assert_eq!(clean("<b onclick=\"x()\" class=c id=i>t</b>"), "<b>t</b>");
        assert_eq!(clean("<font color=red><center>t</center></font>"), "t");
        assert_eq!(clean("<a href=\"javascript:alert(1)\">t</a>"), "<a>t</a>");
        assert_eq!(clean("<a href=\" java\tscript:x\">t</a>"), "<a>t</a>");
        assert_eq!(clean("<a href=\"data:text/html,x\">t</a>"), "<a>t</a>");
        assert_eq!(clean("<a href=\"/relative\">t</a>"), "<a>t</a>");
        assert_eq!(
            clean("<a href=\"mailto:lina@example.com\" target=_blank>t</a>"),
            "<a href=\"mailto:lina@example.com\">t</a>"
        );
        assert_eq!(clean("<img src=\"https://example.com/x.png\">x"), "x");
        assert_eq!(clean("<img src=\"data:image/png;base64,AAAA\">x"), "x");
        assert_eq!(clean(&format!("<img src=\"{IMAGE_HOST}abc.png\">x")), "x");
        assert_eq!(clean("<img src=\"cid:logo\">x"), "x");
        assert_eq!(
            clean(
                "<div style=\"color:red;background:url(https://example.com/t.gif);position:fixed\">t</div>"
            ),
            "<div style=\"color:red\">t</div>"
        );
        assert_eq!(
            clean("<div data-hb=\"password\" data-x=1>t</div>"),
            "<div>t</div>"
        );
        assert_eq!(
            clean(
                "<table><tr><td width=\"100%\" bgcolor=\"#FFF\" onmouseover=x>t</td></tr></table>"
            ),
            "<table><tr><td width=\"100%\" bgcolor=\"#ffffff\">t</td></tr></table>"
        );
        assert_eq!(clean("<!-- hi --><p>t</p>"), "<p>t</p>");
    }

    #[test]
    fn cids_and_image_lists() {
        let policy = Policy {
            cids: ["logo@x".to_owned()].into(),
            only_images: Some([img('a')].into()),
            ..Policy::default()
        };
        let html = format!(
            "<img src=\"cid:logo@x\"><img src=\"{}\"><img src=\"{}\"><img src=\"cid:other\">",
            img('a'),
            img('b')
        );
        let out = sanitize(&html, &policy).unwrap();
        assert_eq!(
            out.html,
            format!("<img src=\"cid:logo@x\"><img src=\"{}\">", img('a'))
        );
        assert_eq!(out.removed, 4);
    }

    #[test]
    fn has_a_size_cap() {
        let big = "x".repeat(MAX_BYTES + 1);
        assert_eq!(
            sanitize(&big, &Policy::default()),
            Err(SanitizeError::TooLarge)
        );
        // Escaping can make the output larger than the input.
        let grows = "<".repeat(MAX_BYTES / 2);
        assert_eq!(
            sanitize(&grows, &Policy::default()),
            Err(SanitizeError::TooLarge)
        );
    }

    #[test]
    fn remote_images_only_when_policy_allows() {
        let policy = Policy {
            allow_remote_images: true,
            ..Policy::default()
        };
        let html = "<img src=\"https://example.com/logo.png\" alt=\"Acme\">\
                    <img src=\"http://example.com/plain.png\">\
                    <img src=\"https://user:pass@example.com/a.png\">\
                    <img src=\"data:image/png;base64,AAAA\">";
        let out = sanitize(html, &policy).unwrap();
        assert_eq!(
            out.html,
            "<img src=\"https://example.com/logo.png\" alt=\"Acme\">"
        );
        assert_eq!(
            remote_images(html),
            vec!["https://example.com/logo.png".to_owned()]
        );
        // `only_images` still restricts AI designs even if `allow_remote_images` is true.
        let strict = Policy {
            only_images: Some([img('a')].into()),
            allow_remote_images: true,
            ..Policy::default()
        };
        assert_eq!(
            sanitize("<img src=\"https://example.com/logo.png\">", &strict)
                .unwrap()
                .html,
            ""
        );
    }

    #[test]
    fn hosted_images() {
        assert!(is_hosted_image(&img('0')));
        assert!(is_hosted_image(&format!(
            "{IMAGE_HOST}{}.gif",
            "f".repeat(64)
        )));
        assert!(!is_hosted_image(&format!(
            "{IMAGE_HOST}{}.svg",
            "f".repeat(64)
        )));
        assert!(!is_hosted_image(&format!(
            "{IMAGE_HOST}{}.png",
            "F".repeat(64)
        )));
        assert!(!is_hosted_image(&format!(
            "{IMAGE_HOST}{}.png?x",
            "f".repeat(64)
        )));
        assert!(!is_hosted_image(&format!(
            "https://r2.hyperbox.email.example.com/i/{}.png",
            "f".repeat(64)
        )));
    }

    /// Whatever the input, the output parses back to itself, holds no forbidden tag or
    /// attribute, and nothing panics.
    #[test]
    fn fuzz() {
        const PIECES: &[&str] = &[
            "<",
            ">",
            "/",
            "\"",
            "'",
            "=",
            " ",
            "&",
            ";",
            "#",
            "x",
            "<!--",
            "-->",
            "<script>",
            "</script>",
            "<style>",
            "<img",
            " src=",
            "javascript:",
            "cid:",
            "<a",
            " href=",
            " onerror=",
            " style=",
            "url(",
            "<table>",
            "<tr>",
            "<td>",
            "</td>",
            "<div>",
            "</div>",
            "<svg>",
            "<b>",
            "</b>",
            "&amp",
            "&#x",
            "&#",
            "é",
            "\u{0}",
            "\n",
            "<!",
            "<?",
            "</",
            "data-hb=name",
            "<p>",
            "<iframe>",
            "expression(",
            "https://r2.hyperbox.email/i/",
            "<textarea>",
            "</textarea >",
            "<math>",
            "\\",
            "&nbsp;",
            "😀",
        ];
        let mut seed: u64 = 0x9e3779b97f4a7c15;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..4000 {
            let n = (next() % 40) as usize;
            let input: String = (0..n)
                .map(|_| PIECES[(next() % PIECES.len() as u64) as usize])
                .collect();
            let out = sanitize(&input, &Policy::default()).unwrap().html;
            // The other readers of untrusted HTML and text never panic either.
            crate::dark::darken(&input);
            crate::sent::find(&[input.as_str(), input.as_str(), "x"]);
            crate::color::parse(&input);
            let again = sanitize(&out, &Policy::default()).unwrap();
            assert_eq!(again.html, out, "not stable for {input:?}");
            let lower = out.to_ascii_lowercase();
            for bad in [
                "<script",
                "<style",
                "<iframe",
                "<svg",
                "<textarea",
                "<math",
                " on",
                "javascript:",
                "url(",
            ] {
                if bad == " on" {
                    // Text may say " on"; an attribute may not.
                    html::walk(&html::parse(&out), &mut |e| {
                        assert!(
                            e.attrs.iter().all(|(n, _)| !n.starts_with("on")),
                            "{input:?}"
                        );
                    });
                    continue;
                }
                if bad == "javascript:" || bad == "url(" {
                    html::walk(&html::parse(&out), &mut |e| {
                        for (_, v) in &e.attrs {
                            let v = v.to_ascii_lowercase();
                            assert!(!v.contains(bad), "{input:?} -> {out:?}");
                        }
                    });
                    continue;
                }
                assert!(!lower.contains(bad), "{input:?} -> {out:?}");
            }
        }
    }
}
