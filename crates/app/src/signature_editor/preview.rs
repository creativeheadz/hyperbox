//! The signature as the window shows it and as mail sends it (no Qt; the window runs this on its
//! worker thread): the preview HTML for the white and the dark paper, with the images as `data:`
//! URLs so nothing is fetched, the mail HTML with the images on the image host, and the HTML
//! mode's code, one block per line.

use std::collections::BTreeMap;

use base64::Engine;
use hyperbox_signature::{
    Design, IMAGE_HOST, Icons, LinkKind, LinkStyle, Paper, Policy, Rgb, Signature, icon_png,
    kind_of, render, sanitize,
};
use sha2::{Digest, Sha256};

/// The link icons drawn so far, by kind and tone (PNG bytes).
#[derive(Default)]
pub struct IconCache {
    drawn: BTreeMap<(LinkKind, [u8; 3]), Option<Vec<u8>>>,
}

impl IconCache {
    pub fn png(&mut self, kind: LinkKind, tone: Rgb) -> Option<Vec<u8>> {
        self.drawn
            .entry((kind, [tone.r, tone.g, tone.b]))
            .or_insert_with(|| icon_png(kind, tone))
            .clone()
    }
}

/// The image host's address of these bytes: the host names an image by its SHA-256.
pub fn hosted_url(bytes: &[u8], ext: &str) -> String {
    let hash = Sha256::digest(bytes);
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    format!("{IMAGE_HOST}{hex}.{ext}")
}

pub fn data_url(bytes: &[u8], mime: &str) -> String {
    format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

/// The link kinds the signature shows an icon for.
fn icon_kinds(sig: &Signature) -> Vec<LinkKind> {
    if sig.link_style == LinkStyle::Words {
        return Vec::new();
    }
    let mut kinds: Vec<LinkKind> = sig
        .fields
        .links
        .iter()
        .filter(|l| !l.url.trim().is_empty())
        .map(|l| kind_of(&l.url))
        .collect();
    kinds.sort();
    kinds.dedup();
    kinds
}

/// The icons of the signature: their PNG bytes and hosted addresses.
pub struct IconSet {
    pub hosted: Icons,
    pub data: Icons,
    pub pngs: Vec<Vec<u8>>,
}

pub fn icons(sig: &Signature, cache: &mut IconCache) -> IconSet {
    let tone = sig.accent.tones().icon;
    let mut set = IconSet {
        hosted: Icons::new(),
        data: Icons::new(),
        pngs: Vec::new(),
    };
    for kind in icon_kinds(sig) {
        if let Some(png) = cache.png(kind, tone) {
            set.hosted.insert(kind, hosted_url(&png, "png"));
            set.data.insert(kind, data_url(&png, "image/png"));
            set.pngs.push(png);
        }
    }
    set
}

/// An image's bytes as the preview shows them (the logo, an AI design's own images), by its
/// hosted address.
#[derive(Clone)]
pub struct LocalLogo {
    pub url: String,
    pub data: String,
}

/// What the window shows for one signature.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rendered {
    pub light: String,
    pub dark: String,
    /// The HTML mode's code.
    pub source: String,
}

fn page(body: &str) -> String {
    format!("<html><body style=\"margin:0\">{body}</body></html>")
}

fn policy_for(sig: &Signature) -> Policy {
    Policy {
        allow_remote_images: sig.design == Design::Custom,
        ..Policy::default()
    }
}

/// The mail HTML: the images on the image host (or HTTPS for custom HTML), through the sanitizer.
pub fn mail_html(sig: &Signature, set: &IconSet) -> Option<String> {
    let html = render(sig, &set.hosted, Paper::Light);
    sanitize(&html, &policy_for(sig)).ok().map(|c| c.html)
}

pub fn render_all(sig: &Signature, cache: &mut IconCache, images: &[LocalLogo]) -> Rendered {
    let set = icons(sig, cache);
    // The preview: the same HTML with the images as data, so nothing is fetched.
    let mut shown = sig.clone();
    if shown.design == Design::Custom
        && let Ok(clean) = sanitize(&shown.html, &policy_for(&shown))
    {
        shown.html = clean.html;
    }
    if let Some(own) = shown.fields.logo.as_mut()
        && let Some(local) = images.iter().find(|i| i.url == own.url)
    {
        own.url = local.data.clone();
    }
    let swap = |html: String| {
        let mut html = html;
        for (kind, hosted) in &set.hosted {
            if let Some(data) = set.data.get(kind) {
                html = html.replace(hosted.as_str(), data);
            }
        }
        for image in images {
            html = html.replace(image.url.as_str(), &image.data);
        }
        html
    };
    let light = swap(render(&shown, &set.data, Paper::Light));
    let dark = swap(render(&shown, &set.data, Paper::Dark));
    let source = if sig.design == Design::Custom {
        sig.html.clone()
    } else {
        pretty(&render(sig, &set.hosted, Paper::Light))
    };
    Rendered {
        light: page(&light),
        dark: page(&dark),
        source,
    }
}

/// One block per line: each table, row, cell, `div` and image starts a line.
pub fn pretty(html: &str) -> String {
    const STARTS: &[&str] = &[
        "<table", "</table>", "<tr", "</tr>", "<td", "</td>", "<div", "<img",
    ];
    let mut out = String::with_capacity(html.len() + 64);
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        let (head, tail) = rest.split_at(at);
        out.push_str(head);
        let starts = STARTS.iter().any(|s| {
            tail.starts_with(s)
                && tail[s.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_ascii_alphanumeric())
        });
        if starts && !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('<');
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperbox_signature::{Builtin, Fields, Link, Logo, LogoSize};

    fn sig() -> Signature {
        Signature::builtin(
            Builtin::Side,
            Fields {
                name: "Lina Haddad".into(),
                company: "Acme".into(),
                links: vec![Link {
                    url: "linkedin.com/in/lina".into(),
                    label: None,
                }],
                logo: Some(Logo {
                    url: hosted_url(b"logo", "png"),
                    width: 256,
                    height: 256,
                    size: LogoSize::M,
                }),
                ..Fields::default()
            },
        )
    }

    #[test]
    fn the_preview_fetches_nothing_and_the_mail_uses_the_host() {
        let s = sig();
        let logo = LocalLogo {
            url: s.fields.logo.as_ref().unwrap().url.clone(),
            data: data_url(b"logo", "image/png"),
        };
        let mut cache = IconCache::default();
        let r = render_all(&s, &mut cache, &[logo]);
        for html in [&r.light, &r.dark] {
            assert!(!html.contains(IMAGE_HOST), "{html}");
            assert!(html.contains("data:image/png;base64,"));
            assert!(html.contains("data-hb=\"name\""));
        }
        assert!(
            r.source.contains(IMAGE_HOST),
            "the code shows the hosted images"
        );
        let mail = mail_html(&s, &icons(&s, &mut cache)).unwrap();
        assert!(mail.contains(IMAGE_HOST) && !mail.contains("data:"));
    }

    #[test]
    fn hosted_urls_are_the_hosts_names() {
        let url = hosted_url(b"abc", "png");
        assert!(hyperbox_signature::is_hosted_image(&url), "{url}");
    }

    #[test]
    fn custom_html_keeps_https_images_in_preview_and_mail() {
        let url = "https://example.com/assets/logo.png";
        let mut s = sig();
        s.design = Design::Custom;
        s.html = format!("<img data-hb=\"logo\" src=\"{url}\" alt=\"Acme\"><div>Lina</div>");
        let mut cache = IconCache::default();
        let r = render_all(&s, &mut cache, &[]);
        for html in [&r.light, &r.dark, &r.source] {
            assert!(html.contains(url), "{html}");
        }
        let local = LocalLogo {
            url: url.to_owned(),
            data: data_url(b"logo", "image/png"),
        };
        let r_loaded = render_all(&s, &mut cache, &[local]);
        for html in [&r_loaded.light, &r_loaded.dark] {
            assert!(html.contains("data:image/png;base64,"), "{html}");
        }
        let mail = mail_html(&s, &icons(&s, &mut cache)).unwrap();
        assert!(mail.contains(url), "{mail}");
    }

    #[test]
    fn pretty_breaks_at_blocks_only() {
        assert_eq!(
            pretty("<table><tr><td><div>A <span>b</span></div><img src=\"x\"></td></tr></table>"),
            "<table>\n<tr>\n<td>\n<div>A <span>b</span></div>\n<img src=\"x\">\n</td>\n</tr>\n</table>"
        );
    }
}
