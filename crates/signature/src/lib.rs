//! Hyperbox signatures (docs/adr/0025): designed HTML signatures, with AI. No Qt.
//!
//! - [`Signature`]: the model and its stored form, with the migration from the first form
//!   ([`Signature::from_stored`]).
//! - [`render`]: the three built-in designs as mail-safe HTML, and the AI and own designs with
//!   the fields bound in ([`bind`], the `data-hb` contract). [`text_part`] gives the text/plain
//!   form.
//! - [`sanitize`]: the allow-list every stored and sent signature goes through.
//! - [`darken`]: the dark-mail preview.
//! - [`kind_of`] and [`icon_png`]: link kinds and their icons as PNG bytes; [`ImageHost`]
//!   uploads them and the logo to the image host.
//! - [`sent::find`]: the signature a person already uses, found in their sent mail.
//! - [`site::look`]: the company name and logo of a work address's website.
//! - [`ai`]: the "suggest" and "change" tasks for `hyperbox-ai`, and the check of an answer.

pub mod ai;
mod bind;
mod brands;
pub mod color;
mod css;
mod dark;
mod html;
mod icons;
mod links;
mod model;
mod render;
mod sanitize;
pub mod sent;
pub mod site;
mod text;
mod upload;

pub use bind::bind;
pub use color::{Preset, Rgb, Tones};
pub use dark::darken;
pub use icons::{ICON_PX, icon_png, icon_svg};
pub use links::{LinkKind, default_words, href, kind_of};
pub use model::{
    Accent, Builtin, Design, Fields, Link, LinkStyle, Logo, LogoSize, Signature, StoredError,
    VERSION,
};
pub use render::{Icons, Paper, render};
pub use sanitize::{
    Clean, IMAGE_HOST, MARKS, MAX_BYTES, Policy, SanitizeError, is_hosted_image, is_remote_image,
    remote_images, sanitize,
};
pub use text::text_part;
pub use upload::{HOST, Hosted, HttpImageHost, ImageHost, MAX_IMAGE_BYTES};
