use super::*;

fn base() -> Url {
    Url::parse("https://example.org/news/index.xml").unwrap()
}

#[test]
fn rss_uses_guids_entities_and_permalinks() {
    let xml = r#"<rss version="2.0" xmlns:content="urn:content"><channel>
        <title>风与海 &amp; 周刊</title>
        <item><title><![CDATA[旧闻]]></title><guid>https://example.org/old</guid>
        <pubDate>Tue, 03 Jun 2003 09:39:21 GMT</pubDate></item>
        <item><title>茶 &amp; 咖啡</title><link>../story?q=1&amp;p=2#part</link>
        <guid isPermaLink="false">id:42</guid><pubDate>Tue, 03 Jun 2003 18:39:21 +0800</pubDate>
        <content:encoded><![CDATA[<p>第一段&nbsp;<b>加粗</b></p><script>bad()</script><p>第二段&#33;</p>]]></content:encoded></item>
        <item><title>重复</title><guid>id:42</guid></item>
    </channel></rss>"#;
    let feed = feed::parse(xml, &base()).unwrap();
    assert_eq!(feed.title, "风与海 & 周刊");
    assert_eq!(feed.items.len(), 2);
    let row = &feed.items[0];
    assert_eq!(row.title, "茶 & 咖啡");
    assert_eq!(row.id, digest("id:42"));
    assert_eq!(row.summary, "第一段 加粗 第二段!");
    assert_eq!(
        row.link.as_ref().unwrap().as_str(),
        "https://example.org/story?q=1&p=2#part"
    );
    assert_eq!(row.time.unwrap() - feed.items[1].time.unwrap(), 3600);
    assert_eq!(feed.items[1].link.as_ref().unwrap().path(), "/old");
}

#[test]
fn atom_prefers_alternate_link_and_publication_time() {
    let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom" xmlns:media="urn:media" xml:base="../blog/">
        <title>星图</title><entry xml:base="posts/">
        <id>tag:example.org,2026:1</id><media:title>配图</media:title><title>Rust &lt;T&gt;</title>
        <updated>2026-12-20T00:00:00Z</updated><published>2026-12-18T08:00:00+08:00</published>
        <link href="/api" rel="self"/><link href="clip" type="audio/mpeg"/>
        <media:link href="/photo"/>
        <link rel="alternate" type="text/html; charset=utf-8" href="winter"/>
        <media:content url="cover.jpg"/>
        <content type="xhtml"><div xmlns="http://www.w3.org/1999/xhtml">看<b>星星</b><script>bad()</script></div></content>
        </entry><entry><id>2</id><title>没有网页</title><link href="file:///c:/foo"/></entry>
    </feed>"#;
    let feed = feed::parse(xml, &base()).unwrap();
    assert_eq!(feed.items.len(), 2);
    let row = &feed.items[0];
    assert_eq!(row.link.as_ref().unwrap().path(), "/blog/posts/winter");
    assert_eq!(row.title, "Rust <T>");
    assert_eq!(row.summary, "看星星");
    assert_eq!(row.time, feed::timestamp("2026-12-18T00:00:00Z"));
    assert!(feed.items[1].link.is_none());
}

#[test]
fn accepts_rdf_but_rejects_dtd_malformed_and_unreadable_items() {
    let xml = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns="http://purl.org/rss/1.0/">
        <channel><title>测试</title></channel><item xml:base="/blog/" rdf:about="ref"><description>无标题文章</description></item></rdf:RDF>"#;
    let feed = feed::parse(xml, &base()).unwrap();
    assert_eq!(feed.items[0].title, "无标题文章");
    assert_eq!(feed.items[0].link.as_ref().unwrap().path(), "/blog/ref");
    assert!(
        feed::parse("<rss><channel/></rss>", &base())
            .unwrap()
            .items
            .is_empty()
    );
    for bad in [
        "<!DOCTYPE rss><rss><channel/></rss>",
        "<html/>",
        "<rss><channel><item/></channel></rss>",
        "<feed><entry></feed>",
    ] {
        assert!(feed::parse(bad, &base()).is_none());
    }
}

#[test]
fn discovers_only_public_feed_links_and_rejects_other_protocols() {
    let html = r#"<html><head>
        <link type="application/rss+xml" href="/skip"/>
        <link rel="alternate" type="text/html" href="/skip"/>
        <link rel="alternate" type="application/atom+xml" href="javascript:foo"/>
        <script>'<link rel="alternate" type="application/atom+xml" href="bad">'</script>
        <base href="/blog/">
        <LINK title='A &amp; B' rel="alternate" href="feed#rss" type="application/rss+xml; charset=utf-8">
        <link rel="alternate" type="application/rss+xml" href="/blog/feed"/>
    </head></html>"#;
    let links = html::discover(html, &base());
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].0, "A & B");
    assert_eq!(links[0].1.as_str(), "https://example.org/blog/feed");
    for s in [
        "file:///C:/",
        "javascript:alert(0)",
        "https://name:pwd@example.org/feed",
        "https://a.test/\rb",
        "https://x\\a",
        "http:///missing",
        "http://example.org:0/feed",
        "no scheme",
    ] {
        assert!(web(s, None).is_none(), "{s}");
    }
}

#[test]
fn keeps_complete_feeds_and_multibyte_content() {
    let entries: String = (1..=140)
        .map(|i| format!("<entry><title>消息{i}</title></entry>"))
        .collect();
    let text = "云🌊".repeat(5000);
    let xml = format!(
        "<feed>{entries}<entry><content type='html'>&lt;p&gt;{text}&lt;/p&gt;</content></entry></feed>"
    );
    let rows = feed::parse(&xml, &base()).unwrap().items;
    assert_eq!(rows.len(), 141);
    assert_eq!(rows.last().unwrap().summary, text);
}

#[test]
fn state_file_is_replaced_as_a_whole() {
    let dir = tempfile::tempdir().unwrap();
    let store = |data| storage(dir.path().to_owned(), data);
    assert_eq!(store(None).unwrap(), "");
    store(Some("v1\n".into())).unwrap();
    store(Some("second".into())).unwrap();
    assert!(store(Some(String::new())).is_err());
    assert_eq!(store(None).unwrap(), "second");
}
