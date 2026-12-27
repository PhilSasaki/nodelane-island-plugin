---@meta island.rss

local rss = {}

---@class IslandRssArticle
---@field id string # 源内去重标识，32 位十六进制。
---@field title string
---@field summary string # 纯文本；无摘要时为空串。
---@field time? integer # Unix 秒。
---@field link? string # 已解析相对路径，保留原文片段。

---@class IslandRssFeed
---@field title string
---@field items IslandRssArticle[]

---@class IslandRssDiscovery
---@field links {title:string, url:string}[]

---规范化 HTTP(S) 订阅地址，移除片段。传入基址时允许相对引用。
---@param address string
---@param base? string
---@return string? url
---@return string host_or_error # 失败为 invalid。
---@return string? id # 地址的 32 位十六进制去重标识。
function rss.source(address, base) end

---解析 UTF-8 响应。网页仅返回候选地址，由调用方确认后再请求。
---@param body string
---@param url string # 最终响应地址。
---@return IslandRssFeed|IslandRssDiscovery|nil data
---@return "invalid"|nil err
function rss.parse(body, url) end

---解析 RFC 3339 或 RFC 2822 时间。
---@param text string
---@return integer? seconds
---@return "invalid"|nil err
function rss.date(text) end

---仅在用户主动选择打开原文时调用。成功表示系统接受请求。
---@param url string
---@return 1? accepted
---@return "invalid"|"unavailable"|nil err
function rss.open(url) end

---无参数读取本机记录，不存在时返回空串；传入非空文本时原子替换，成功返回空串。
---@param text? string # 只写入标识与未读位。
---@return string? result
---@return "invalid"|"unavailable"|nil err
function rss.history(text) end

return rss
