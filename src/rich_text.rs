//! Text a sender wrote, shown with its Markdown.

use gpui_kit::component::text::TextView;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::*;

/// Draws `text`. It cannot reach the network by itself: a picture in it stays
/// closed, and a link opens only when clicked, after showing its address.
pub fn rich_text(id: impl Into<ElementId>, text: impl Into<SharedString>) -> TextView {
    TextView::markdown(id, text)
        .selectable(true)
        .image_source(|_| {
            ImageSource::Custom(std::sync::Arc::new(|_, _| {
                let reason = "본문 속 사진은 열지 않습니다";
                Some(Err(ImageCacheError::Asset(reason.into())))
            }))
        })
        .link_tooltip(|url, window, cx| {
            let text = if is_web(url) {
                url.clone()
            } else {
                format!("열지 않는 주소입니다: {url}").into()
            };
            Tooltip::new(text).build(window, cx)
        })
        .on_link_click(|url, _, _, cx| open_link(url, cx))
}

/// Opens a web address in the browser. Any other address could start a program
/// on this machine.
pub fn open_link(url: &str, cx: &App) {
    if is_web(url) {
        cx.open_url(url);
    }
}

pub fn is_web(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
}

#[cfg(test)]
mod tests {
    use super::is_web;

    #[test]
    fn only_web_addresses_open() {
        assert!(is_web("https://example.com/a"));
        assert!(is_web("HTTP://example.com"));
        for url in ["file:///etc/passwd", "ssh://host", "javascript:1", "/tmp/a"] {
            assert!(!is_web(url), "{url}");
        }
    }
}
