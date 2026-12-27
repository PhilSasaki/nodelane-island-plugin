# RSS 订阅

适用于 Windows x64、NodeLane Island 0.4.16 及以上。[界面预览](store/expanded.png) · [添加订阅、阅读原文和配置提醒](../../docs/modules/rss.md)

在「插件 → 已安装 → 导入插件包」选择[签名安装包](../../packages/rss-0.1.1.island)。打开「RSS 订阅 → 订阅源」，粘贴订阅地址或网站首页，点「添加订阅」。

自行构建时，在仓库根目录执行：

```powershell
.\scripts\pack.ps1 -Only rss
```

如果默认 CLI 版本过低，可用 `-Cli ..\island\target\debug\island-cli.exe` 指定已构建的新版 CLI。未配置本地签名身份时可按[装配调试目录](../../docs/modules/index.md#装配调试目录)运行：复制入口同级 Lua、`assets/icon.png` 到 `rss.store/icon.png`、`island_rss.dll` 到 `island/rss.dll`。

```powershell
cargo test --locked -p island-rss
Push-Location qa\host
try { cargo test --locked --test plugin_rss } finally { Pop-Location }
```

联测使用临时配置和独立的本机记录目录。`tests/http.lua` 回放网络响应、时钟和原文打开请求，不随插件打包。另有回环测试通过宿主 HTTP 请求本机临时服务，验证缓存头和计时器提醒。
