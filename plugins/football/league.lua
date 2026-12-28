local squads = require "teams"
local leagues = { teams = {}, groups = {} }

-- 球队只登记一次。跟队时同步所属联赛、本国杯赛和所在洲的杯赛，晋级后不用重新选队。
local function group(name, zone, entries)
    entries.name = name
    leagues.groups[#leagues.groups + 1] = entries
    for _, league in ipairs(entries) do
        league.group, league.zone = name, zone
        leagues[#leagues + 1], leagues[league.code] = league, league
        for id, team in pairs(squads[league.code] or {}) do
            team.league = league
            leagues.teams[id] = team
        end
    end
end

group("中国", "亚洲", {
    { code = "chn.1", name = "中超", demo = { "977", "15515", "2052", "7521", "21355", "18203", "8240", "8239", "21910", "22536" } },
})
group("亚洲", "亚洲", {
    { code = "afc.champions", name = "亚冠精英", title = "亚冠精英联赛", cup = true, demo = { "15515", "8346" } },
    { code = "afc.cup", name = "亚冠二级", title = "亚冠二级联赛", cup = true, demo = { "977", "5321" } },
})
group("欧洲", "欧洲", {
    { code = "uefa.champions", name = "欧冠", cup = true, demo = { "359", "86", "132", "83", "104", "362", "1068", "124", "887", "570" } },
    { code = "uefa.europa", name = "欧联", cup = true, demo = { "103", "131" } },
    { code = "uefa.europa.conf", name = "欧协联", cup = true, demo = { "139", "105" } },
    { code = "uefa.super_cup", name = "欧超杯", title = "欧洲超级杯", cup = true, demo = { "362", "160" } },
})
group("英格兰", "欧洲", {
    { code = "eng.1", name = "英超", demo = { "359", "367", "364", "363", "360", "382", "361", "362", "331", "368" } },
    { code = "eng.2", name = "英冠", demo = { "371", "380" } },
    { code = "eng.fa", name = "足总杯", title = "英格兰足总杯", cup = true, demo = { "364", "382" } },
    { code = "eng.league_cup", name = "联赛杯", title = "英格兰联赛杯", cup = true, demo = { "359", "363" } },
    { code = "eng.charity", name = "社区盾", cup = true, demo = { "359", "382" } },
})
group("西班牙", "欧洲", {
    { code = "esp.1", name = "西甲", demo = { "86", "83", "85", "1068", "96", "88", "94", "243", "93", "244" } },
    { code = "esp.2", name = "西乙", demo = { "9812", "84" } },
    { code = "esp.copa_del_rey", name = "国王杯", title = "西班牙国王杯", cup = true, demo = { "86", "1068" } },
    { code = "esp.super_cup", name = "西超杯", title = "西班牙超级杯", cup = true, demo = { "83", "86" } },
})
group("德国", "欧洲", {
    { code = "ger.1", name = "德甲", demo = { "132", "124", "131", "11420", "125", "134", "133", "137", "122", "268" } },
    { code = "ger.2", name = "德乙", demo = { "129", "138" } },
    { code = "ger.dfb_pokal", name = "德国杯", cup = true, demo = { "131", "132" } },
    { code = "ger.super_cup", name = "德超杯", title = "德国超级杯", cup = true, demo = { "132", "124" } },
})
group("意大利", "欧洲", {
    { code = "ita.1", name = "意甲", demo = { "110", "103", "111", "114", "104", "112", "105", "109", "113", "107" } },
    { code = "ita.2", name = "意乙", demo = { "119", "2734" } },
    { code = "ita.coppa_italia", name = "意大利杯", cup = true, demo = { "111", "103" } },
    { code = "ita.super_cup", name = "意超杯", title = "意大利超级杯", cup = true, demo = { "110", "112" } },
})
group("法国", "欧洲", {
    { code = "fra.1", name = "法甲", demo = { "160", "176", "167", "174", "166", "175", "2502", "169", "180", "179" } },
    { code = "fra.2", name = "法乙", demo = { "177", "274" } },
    { code = "fra.coupe_de_france", name = "法国杯", cup = true, demo = { "160", "167" } },
    { code = "fra.super_cup", name = "法超杯", title = "法国超级杯", cup = true, demo = { "175", "160" } },
})
group("南美", "南美", {
    { code = "conmebol.libertadores", name = "解放者杯", title = "南美解放者杯", cup = true, demo = { "5", "6086" } },
})

return leagues
