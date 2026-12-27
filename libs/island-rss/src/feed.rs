use crate::{digest, html, web};
use chrono::DateTime;
use roxmltree::{Document, Node};
use std::collections::HashSet;
use url::Url;

pub struct Feed {
    pub title: String,
    pub items: Vec<Item>,
}

pub struct Item {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub link: Option<Url>,
    pub time: Option<i64>,
}

pub fn timestamp(text: &str) -> Option<i64> {
    let t = DateTime::parse_from_rfc3339(text)
        .or_else(|_| DateTime::parse_from_rfc2822(text))
        .ok()?
        .timestamp();
    // Windows 的 os.date 仅支持有限年份，缺失或越界的日期沿用源内顺序。
    (86_400..32_503_593_600).contains(&t).then_some(t)
}

// RSS/Atom 的同名正文优先于 media:title 等扩展，仍允许 dc:date 和 content:encoded。
fn field<'a, 'doc>(node: Node<'a, 'doc>, name: &str) -> Option<Node<'a, 'doc>> {
    node.children()
        .filter(|n| n.has_tag_name(name))
        .min_by_key(|n| n.tag_name().namespace() != node.tag_name().namespace())
}

fn value<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    field(node, name)?
        .text()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn content(node: Node<'_, '_>, name: &str) -> String {
    let Some(n) = field(node, name) else {
        return String::new();
    };
    // XHTML 保留标签边界给分词器处理，跳过脚本和样式，并保留段落之间的空格。
    if n.first_element_child().is_some() {
        return html::plain(&n.document().input_text()[n.range()]);
    }
    let text: String = n
        .children()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect();
    // Atom 默认是纯文本；只有显式 HTML 才能再次解码，否则会吞掉标题里的泛型等字面量。
    let kind = n.attribute("type");
    if kind == Some("text")
        || ((node.has_tag_name("entry") || node.has_tag_name("feed"))
            && !matches!(kind, Some("html" | "text/html" | "xhtml")))
    {
        html::clean(&text)
    } else {
        html::plain(&text)
    }
}

fn link(node: Node<'_, '_>, base: &Url) -> Option<Url> {
    // 同一条目可能同时列出站点 API、音频和网页。原文只取无类型或标成 HTML 的 alternate。
    if node
        .attribute("rel")
        .is_some_and(|s| !s.eq_ignore_ascii_case("alternate"))
    {
        return None;
    }
    let kind = node
        .attribute("type")
        .unwrap_or("")
        .split(';')
        .next()?
        .trim();
    if !kind.is_empty()
        && !kind.eq_ignore_ascii_case("text/html")
        && !kind.eq_ignore_ascii_case("application/xhtml+xml")
    {
        return None;
    }
    resolve(node, node.attribute("href").or_else(|| node.text())?, base)
}

// xml:base 从外层到内层依次解析，同样适用于 RDF 的文章地址。
fn resolve(node: Node<'_, '_>, href: &str, base: &Url) -> Option<Url> {
    let mut base = base.clone();
    for n in node
        .ancestors()
        .filter(Node::is_element)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        if let Some(path) = n.attribute(("http://www.w3.org/XML/1998/namespace", "base")) {
            base = web(path, Some(&base))?;
        }
    }
    web(href, Some(&base))
}

fn item(node: Node<'_, '_>, base: &Url, atom: bool) -> Option<Item> {
    let guid = value(node, if atom { "id" } else { "guid" });
    let about = node.attribute(("http://www.w3.org/1999/02/22-rdf-syntax-ns#", "about"));
    // 优先读条目自身的 link；RSS 也可借用 Atom 链接，但不把媒体扩展里的同名字段当作原文。
    let webpage = |ns| {
        node.children()
            .filter(|n| n.has_tag_name("link") && n.tag_name().namespace() == ns)
            .find_map(|n| link(n, base))
    };
    let link = webpage(node.tag_name().namespace())
        .or_else(|| webpage(Some("http://www.w3.org/2005/Atom")))
        .or_else(|| {
            // Atom id 和明确声明非永久链接的 GUID 只是标识，不能拿来打开浏览器。
            let n = field(node, "guid")?;
            if atom
                || n.attribute("isPermaLink")
                    .is_some_and(|s| s.eq_ignore_ascii_case("false"))
            {
                return None;
            }
            web(guid?, None)
        })
        .or_else(|| resolve(node, about?, base));
    let time = ["pubDate", "published", "date", "updated"]
        .into_iter()
        .find_map(|k| timestamp(value(node, k)?));
    let mut title = content(node, "title");
    let summary = ["summary", "description", "encoded", "content"]
        .into_iter()
        .map(|k| content(node, k))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    if title.is_empty() {
        if summary.is_empty() {
            return None;
        }
        title.clone_from(&summary);
    }
    // 固定标识优先，编辑标题、调整发布时间或变化的跟踪参数都不应重发。
    let id = match guid.or(about).or_else(|| link.as_ref().map(Url::as_str)) {
        Some(key) => digest(key),
        None => digest(&format!("{}\n{}", title, time.unwrap_or_default())),
    };
    Some(Item {
        id,
        title,
        summary,
        link,
        time,
    })
}

pub fn parse(xml: &str, base: &Url) -> Option<Feed> {
    // 默认解析选项禁止 DTD，订阅源无需声明外部实体。
    let doc = Document::parse(xml.trim()).ok()?;
    let root = doc.root_element();
    let atom = root.has_tag_name("feed");
    let (channel, parent, tag) = if atom {
        (root, root, "entry")
    } else {
        let channel = root.children().find(|n| n.has_tag_name("channel"))?;
        match root.tag_name().name() {
            "rss" => (channel, channel, "item"),
            "RDF" => (channel, root, "item"),
            _ => return None,
        }
    };
    let mut rows = parent.children().filter(|n| n.has_tag_name(tag)).peekable();
    let nonempty = rows.peek().is_some();
    let mut seen = HashSet::new();
    let mut items: Vec<_> = rows
        .filter_map(|n| item(n, base, atom))
        .filter(|r| seen.insert(r.id.clone()))
        .collect();
    // 允许尚无文章的有效源；整页条目都损坏时保留上次成功的列表。
    if nonempty && items.is_empty() {
        return None;
    }
    if items.iter().all(|r| r.time.is_some()) {
        items.sort_by_key(|r| std::cmp::Reverse(r.time));
    }
    Some(Feed {
        title: content(channel, "title"),
        items,
    })
}
