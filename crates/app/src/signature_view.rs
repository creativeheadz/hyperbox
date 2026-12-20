//! `SignatureView`: one stored signature drawn as the app shows it outside the signature window
//! (docs/adr/0025): the card on the account page and the block in the composer. It gives the
//! preview page for the light or the dark paper (the link icons as `data:` URLs, drawn on a worker
//! thread), fetches the logo from the image host when the page asks for it, and looks in the sent
//! mail for a signature to start from ("No signature yet").

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qurl.h");
        type QUrl = cxx_qt_lib::QUrl;
        include!("cxx-qt-lib/qbytearray.h");
        type QByteArray = cxx_qt_lib::QByteArray;
    }
    extern "RustQt" {
        #[qobject]
        #[qml_element]
        /// The stored signature as JSON, of either form (`signature.stored` of an address in
        /// `accountsJson`); empty for none.
        #[qproperty(QString, stored, READ, WRITE = set_stored, NOTIFY)]
        /// The dark paper (the dark-mail preview), else the light one.
        #[qproperty(bool, dark, READ, WRITE = set_dark, NOTIFY)]
        /// The preview page for MailDocument; empty until it is drawn, or for no signature.
        #[qproperty(QString, html)]
        /// The sent-mail search of `lookForSent`: `""`, `looking`, `found` or `none`.
        #[qproperty(QString, sent)]
        /// For tests and captures: the sent messages' text as a JSON array, in place of the
        /// store.
        #[qproperty(QString, sent_fixture, cxx_name = "sentFixture")]
        type SignatureView = super::SignatureViewRust;

        #[cxx_name = "setStored"]
        fn set_stored(self: Pin<&mut SignatureView>, stored: QString);
        #[cxx_name = "setDark"]
        fn set_dark(self: Pin<&mut SignatureView>, dark: bool);
        /// The bytes of an image the page asks for (`MailDocument.imageRequested`): only an
        /// image on Hyperbox's image host is fetched.
        #[qinvokable]
        #[cxx_name = "fetchImage"]
        fn fetch_image(self: Pin<&mut SignatureView>, url: &QUrl);
        #[qsignal]
        #[cxx_name = "imageReady"]
        fn image_ready(self: Pin<&mut SignatureView>, url: QUrl, bytes: QByteArray);
        /// Looks for the signature the person uses in the mail `address` sent.
        #[qinvokable]
        #[cxx_name = "lookForSent"]
        fn look_for_sent(self: Pin<&mut SignatureView>, account: f64, address: &QString);
    }
    impl cxx_qt::Threading for SignatureView {}
}

use std::pin::Pin;
use std::sync::{Mutex, OnceLock, mpsc};

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QByteArray, QString, QUrl};
use hyperbox_core::contract::model::AccountId;
use hyperbox_signature::Signature;

use crate::service::service;
use crate::signature_editor::preview::{self, IconCache};

/// How many sent messages the search reads (as the signature window).
const SENT_MESSAGES: usize = 30;

#[derive(Default)]
pub struct SignatureViewRust {
    stored: QString,
    dark: bool,
    html: QString,
    sent: QString,
    sent_fixture: QString,
    generation: u64,
    search: u64,
}

type Work = Box<dyn FnOnce(&mut IconCache) + Send>;

/// One thread draws every view's preview (the icons are PNG files drawn with resvg), with one
/// icon cache.
fn worker() -> &'static Mutex<mpsc::Sender<Work>> {
    static WORKER: OnceLock<Mutex<mpsc::Sender<Work>>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Work>();
        let spawned = std::thread::Builder::new()
            .name("signature-view".into())
            .spawn(move || {
                let mut cache = IconCache::default();
                while let Ok(work) = rx.recv() {
                    work(&mut cache);
                }
            });
        if spawned.is_err() {
            log::warn!("signature: the preview thread did not start");
        }
        Mutex::new(tx)
    })
}

/// The preview page of `stored` on its paper. The text colour is the paper's ink, for a
/// signature that sets none (the first form).
pub(crate) fn preview_page(stored: &str, dark: bool, cache: &mut IconCache) -> String {
    let Some(sig) = serde_json::from_str(stored)
        .ok()
        .and_then(|v| Signature::from_stored(&v).ok())
    else {
        return String::new();
    };
    let shown = preview::render_all(&sig, cache, &[]);
    let (page, ink) = if dark {
        (shown.dark, "#ececf1")
    } else {
        (shown.light, "#1f1f23")
    };
    page.replacen(
        "<body style=\"margin:0\">",
        &format!("<body style=\"margin:0;color:{ink}\">"),
        1,
    )
}

impl qobject::SignatureView {
    fn set_stored(mut self: Pin<&mut Self>, stored: QString) {
        if stored == self.stored {
            return;
        }
        self.as_mut().rust_mut().stored = stored;
        self.as_mut().stored_changed();
        self.draw();
    }

    fn set_dark(mut self: Pin<&mut Self>, dark: bool) {
        if dark == self.dark {
            return;
        }
        self.as_mut().rust_mut().dark = dark;
        self.as_mut().dark_changed();
        self.draw();
    }

    fn draw(mut self: Pin<&mut Self>) {
        let generation = {
            let mut rust = self.as_mut().rust_mut();
            rust.generation += 1;
            rust.generation
        };
        let stored = self.stored.to_string();
        if stored.trim().is_empty() || stored == "null" {
            self.set_html(QString::default());
            return;
        }
        let dark = self.dark;
        let qt = self.qt_thread();
        let work: Work = Box::new(move |cache| {
            let page = preview_page(&stored, dark, cache);
            let _ = qt.queue(move |mut view| {
                if view.rust().generation == generation {
                    view.as_mut().set_html(QString::from(page.as_str()));
                }
            });
        });
        if let Ok(tx) = worker().lock() {
            let _ = tx.send(work);
        }
    }

    fn fetch_image(self: Pin<&mut Self>, url: &QUrl) {
        let target = url.to_string();
        let hosted = hyperbox_signature::is_hosted_image(&target);
        let custom_remote = !hosted
            && hyperbox_signature::is_remote_image(&target)
            && serde_json::from_str::<serde_json::Value>(&self.stored.to_string())
                .ok()
                .and_then(|v| Signature::from_stored(&v).ok())
                .is_some_and(|sig| sig.design == hyperbox_signature::Design::Custom);
        if !hosted && !custom_remote {
            return;
        }
        let url = url.clone();
        let qt = self.qt_thread();
        crate::thread_reader::image_runtime().spawn(async move {
            // An image saved a moment ago can still be on its way to the host: try again a few
            // times before the card leaves a gap. Remote custom images are fetched once.
            let waits: &[u64] = if hosted { &[0, 2, 5, 10] } else { &[0] };
            for &wait in waits {
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                if let Some(bytes) = crate::thread_reader::remote_image(&target).await {
                    let _ = qt.queue(move |view| {
                        view.image_ready(url, QByteArray::from(bytes.as_slice()))
                    });
                    return;
                }
            }
            if hosted {
                log::info!("signature: an image of the signature did not load from the image host");
            }
        });
    }

    fn look_for_sent(mut self: Pin<&mut Self>, account: f64, address: &QString) {
        let search = {
            let mut rust = self.as_mut().rust_mut();
            rust.search += 1;
            rust.search
        };
        self.as_mut().set_sent(QString::from("looking"));
        let fixture_text = self.sent_fixture.to_string();
        let fixture: Option<Vec<String>> = (!fixture_text.is_empty())
            .then(|| serde_json::from_str(&fixture_text).unwrap_or_default());
        let (account, address) = (AccountId(account as i64), address.to_string());
        let qt = self.qt_thread();
        service().spawn(async move {
            let bodies = match fixture {
                Some(bodies) => bodies,
                None => service()
                    .sent_bodies(account, &address, SENT_MESSAGES)
                    .await
                    .unwrap_or_else(|e| {
                        log::warn!("signature: the sent mail was not read: {e}");
                        Vec::new()
                    }),
            };
            let refs: Vec<&str> = bodies.iter().map(String::as_str).collect();
            let found = hyperbox_signature::sent::find(&refs).is_some();
            let _ = qt.queue(move |mut view| {
                if view.rust().search == search {
                    view.as_mut()
                        .set_sent(QString::from(if found { "found" } else { "none" }));
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms_draw_on_both_papers_with_nothing_to_fetch_but_the_logo() {
        let mut cache = IconCache::default();
        let designed = serde_json::json!({
            "v": 2, "design": "side",
            "fields": { "name": "Lina Haddad", "links": [{ "url": "github.com/lina" }] },
        })
        .to_string();
        let light = preview_page(&designed, false, &mut cache);
        let dark = preview_page(&designed, true, &mut cache);
        for page in [&light, &dark] {
            assert!(page.contains("Lina Haddad"), "{page}");
            assert!(
                page.contains("data:image/png;base64,"),
                "the icons are data"
            );
            assert!(!page.contains(hyperbox_signature::IMAGE_HOST), "{page}");
        }
        assert!(light.contains("color:#1f1f23") && dark.contains("color:#ececf1"));
        assert_ne!(light, dark);
        // The first form shows as it is (Custom), through the sanitizer.
        let first =
            serde_json::json!({"html": "<p><b>Hossam</b></p><script>x()</script>"}).to_string();
        let page = preview_page(&first, true, &mut cache);
        assert!(
            page.contains("<b>Hossam</b>") && !page.contains("script"),
            "{page}"
        );
        assert_eq!(preview_page("null", false, &mut cache), "");
        assert_eq!(preview_page("{\"v\": 9}", false, &mut cache), "");
    }
}
