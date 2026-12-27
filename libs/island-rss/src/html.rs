//! 只取纯文本和网页声明的订阅入口，不构造 DOM，也不加载任何子资源。
use crate::web;
use html5ever::tokenizer::{
    BufferQueue, CharacterTokens, EndTag, StartTag, TagToken, Token, TokenSink, TokenSinkResult,
    Tokenizer, states::Rawtext,
};
use std::cell::RefCell;
use url::Url;

#[derive(Default)]
struct Extract {
    text: String,
    links: Vec<(String, Url)>,
    base: Option<Url>,
    hidden: bool,
}

struct Sink<'a> {
    base: Option<&'a Url>,
    output: RefCell<Extract>,
}

impl TokenSink for Sink<'_> {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let mut out = self.output.borrow_mut();
        match token {
            CharacterTokens(s) if !out.hidden && self.base.is_none() => out.text.push_str(&s),
            TagToken(tag) => match &*tag.name {
                "script" | "style" => {
                    out.hidden = tag.kind != EndTag;
                    if out.hidden {
                        return TokenSinkResult::RawData(Rawtext);
                    }
                }
                "base" | "link" if tag.kind == StartTag => {
                    let Some(page) = self.base else {
                        return TokenSinkResult::Continue;
                    };
                    let attr = |name: &str| {
                        tag.attrs
                            .iter()
                            .find(|a| a.name.local == *name)
                            .map_or("", |a| &*a.value)
                    };
                    // 首页声明的首个 base 只影响候选地址解析，不会触发额外请求。
                    if &*tag.name == "base" {
                        if out.base.is_none() {
                            out.base = web(attr("href"), Some(page));
                        }
                        return TokenSinkResult::Continue;
                    }
                    let kind = attr("type").split(';').next().unwrap_or("").trim();
                    if attr("rel")
                        .split_ascii_whitespace()
                        .any(|s| s.eq_ignore_ascii_case("alternate"))
                        && (kind.eq_ignore_ascii_case("application/rss+xml")
                            || kind.eq_ignore_ascii_case("application/atom+xml"))
                        && let Some(mut url) = web(attr("href"), out.base.as_ref().or(self.base))
                    {
                        url.set_fragment(None);
                        if !out.links.iter().any(|(_, u)| u == &url) {
                            out.links.push((clean(attr("title")), url));
                        }
                    }
                }
                "p" | "div" | "br" | "li" | "tr" | "h1" | "h2" | "h3" => out.text.push(' '),
                _ => {}
            },
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

fn extract(input: &str, base: Option<&Url>) -> Extract {
    let queue = BufferQueue::default();
    queue.push_back(input.into());
    let sink = Sink {
        base,
        output: RefCell::default(),
    };
    let tokenizer = Tokenizer::new(sink, Default::default());
    let _ = tokenizer.feed(&queue);
    tokenizer.end();
    tokenizer.sink.output.into_inner()
}

pub fn discover(input: &str, base: &Url) -> Vec<(String, Url)> {
    extract(input, Some(base)).links
}

pub fn clean(text: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    // 折叠空白并移除方向控制符，避免订阅内容干扰界面上的其他文字。
    for c in text.chars() {
        if c.is_whitespace() {
            space = !out.is_empty();
        } else if !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    out
}

pub fn plain(text: &str) -> String {
    if text.contains(['<', '&']) {
        clean(&extract(text, None).text)
    } else {
        clean(text)
    }
}
