//! RSS 的网络与调度留给宿主。模块只处理不可信的订阅内容、浏览器入口和本机已读记录。
mod feed;
mod html;
#[allow(dead_code, reason = "复用 Lua 5.1 参数、结果和宿主 ABI 校验")]
#[path = "../../lua.rs"]
mod lua;
#[cfg(test)]
mod tests;

use lua::{BusyGuard, Lua};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, c_int},
    fs,
    io::{self, Write},
    path::PathBuf,
};
use url::Url;
use windows::{
    Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    core::{HSTRING, w},
};

#[link(name = "lua51", kind = "raw-dylib")]
unsafe extern "C-unwind" {
    fn lua_rawseti(l: Lua, index: c_int, n: c_int);
}

// 去重文件和控件 Key 只用固定长度的标识，不写 URL、标题或正文。
fn digest(s: &str) -> String {
    format!("{:x}", Sha256::digest(s))[..32].to_owned()
}

fn web(s: &str, base: Option<&Url>) -> Option<Url> {
    let s = s.trim();
    if s.is_empty() || s.contains(['\\', '"']) || s.contains(char::is_control) {
        return None;
    }
    if base.is_none() {
        let (_, rest) = s.split_once("://")?;
        if rest.starts_with('/') || rest.contains(char::is_whitespace) {
            return None;
        }
    }
    let url = Url::options().base_url(base).parse(s).ok()?;
    // 和宿主 HTTP 的地址要求一致，避免把不能发起请求的端口写入订阅。
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.port() != Some(0)
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

fn absolute(lua: Lua, index: c_int) -> Option<Url> {
    web(&lua.text(index).ok()?, None)
}

extern "C-unwind" fn source(lua: Lua) -> c_int {
    let base = if lua.kind(2) > 0 {
        let Some(url) = absolute(lua, 2) else {
            return lua.failure("invalid");
        };
        Some(url)
    } else {
        None
    };
    let Some(mut url) = lua.text(1).ok().and_then(|s| web(&s, base.as_ref())) else {
        return lua.failure("invalid");
    };
    url.set_fragment(None);
    lua.push_bytes(url.as_str().as_bytes());
    lua.push_bytes(url.host_str().unwrap_or_default().as_bytes());
    lua.push_bytes(digest(url.as_str()).as_bytes());
    3
}

fn text(lua: Lua, key: &CStr, s: &str) {
    lua.push_bytes(s.as_bytes());
    lua.set(key);
}

extern "C-unwind" fn parse(lua: Lua) -> c_int {
    let (Ok(body), Some(base)) = (lua.text(1), absolute(lua, 2)) else {
        return lua.failure("invalid");
    };
    let body = body.trim_start_matches('\u{feff}');
    lua.table(2);
    if let Some(feed) = feed::parse(body, &base) {
        text(lua, c"title", &feed.title);
        lua.table(0);
        for (i, item) in feed.items.iter().enumerate() {
            lua.table(5);
            text(lua, c"id", &item.id);
            text(lua, c"title", &item.title);
            text(lua, c"summary", &item.summary);
            if let Some(link) = &item.link {
                text(lua, c"link", link.as_str());
            }
            if let Some(time) = item.time {
                lua.push_integer(time as isize);
                lua.set(c"time");
            }
            // SAFETY: 栈顶为条目，下一层为新建的数组。
            unsafe { lua_rawseti(lua, -2, i as c_int + 1) };
        }
        lua.set(c"items");
    } else {
        let links = html::discover(body, &base);
        if links.is_empty() {
            return lua.failure("invalid");
        }
        lua.table(0);
        for (i, (title, url)) in links.iter().enumerate() {
            lua.table(2);
            text(lua, c"title", title);
            text(lua, c"url", url.as_str());
            // SAFETY: 栈顶为候选，下一层为新建的数组。
            unsafe { lua_rawseti(lua, -2, i as c_int + 1) };
        }
        lua.set(c"links");
    }
    1
}

extern "C-unwind" fn date(lua: Lua) -> c_int {
    let Some(t) = lua.text(1).ok().and_then(|s| feed::timestamp(&s)) else {
        return lua.failure("invalid");
    };
    lua.push_integer(t as isize);
    1
}

extern "C-unwind" fn open(lua: Lua) -> c_int {
    // 即使调用方绕过解析器，也不能把本机路径或自定义协议交给 Shell。
    let Some(url) = absolute(lua, 1) else {
        return lua.failure("invalid");
    };
    let target = HSTRING::from(url.as_str());
    let result = {
        let _guard = BusyGuard::enter(lua);
        // SAFETY: 只传入检查过的 HTTP(S) 地址，宽字符串在同步调用期间有效。
        unsafe { ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL) }
    };
    if result.0 as isize <= 32 {
        return lua.failure("unavailable");
    }
    lua.push_integer(1);
    1
}

fn storage(root: PathBuf, data: Option<String>) -> io::Result<String> {
    let dir = root.join("Island/state");
    let path = dir.join("rss-seen");
    if let Some(data) = data {
        if data.is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // 同目录原子替换，写满磁盘或停机不会截断已有的阅读记录。
        fs::create_dir_all(&dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(data.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        return Ok(String::new());
    }
    // 缺少文件表示首次运行；已有的空文件按损坏处理，不能静默覆盖。
    match fs::read_to_string(path) {
        Ok(text) if text.is_empty() => Err(io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => result,
    }
}

extern "C-unwind" fn history(lua: Lua) -> c_int {
    let Some(root) = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    else {
        return lua.failure("unavailable");
    };
    let data = if lua.kind(1) > 0 {
        let Ok(data) = lua.text(1) else {
            return lua.failure("invalid");
        };
        Some(data)
    } else {
        None
    };
    let result = {
        let _guard = BusyGuard::enter(lua);
        storage(root, data)
    };
    match result {
        Ok(s) => {
            lua.push_bytes(s.as_bytes());
            1
        }
        Err(_) => lua.failure("unavailable"),
    }
}

#[unsafe(no_mangle)]
extern "C-unwind" fn luaopen_island_rss(lua: Lua) -> c_int {
    lua.module(&[
        (c"source", source),
        (c"parse", parse),
        (c"date", date),
        (c"open", open),
        (c"history", history),
    ])
}
