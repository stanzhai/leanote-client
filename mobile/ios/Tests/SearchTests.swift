import Testing
import Foundation
@testable import Leanote

/// bigram / FTS 表达式 / 摘录的 fixture 与 Rust 侧测试期望一致（core-port-spec §4）。
struct SearchTests {
    @Test func bigramIndexTokens() {
        #expect(Search.bigramTokenize("笔记搜索") == ["笔", "记", "搜", "索", "笔记", "记搜", "搜索"])
        #expect(Search.bigramTokenize("Hello, Rust") == ["h", "e", "l", "l", "o", "he", "el", "ll", "lo", "r", "u", "s", "t", "ru", "us", "st"])
        #expect(Search.bigramTokenize("a").count == 1)
        #expect(Search.bigramTokenize(",, ").isEmpty)
    }

    @Test func queryTokensAndMatchExpression() {
        #expect(Search.queryPhrases("Meeting") == [["me", "ee", "et", "ti", "in", "ng"]])
        #expect(Search.queryPhrases("a b") == [["a"], ["b"]])
        #expect(Search.ftsExpr("笔记搜索") == "\"笔记 记搜 搜索\"")
        // 多词：每段一个短语、段间 AND；标题列版本逐短语加 title:
        #expect(Search.ftsExpr("this week") == "\"th hi is\" \"we ee ek\"")
        #expect(Search.titleExpr("this week") == "title:\"th hi is\" title:\"we ee ek\"")
        #expect(Search.ftsExpr("  ,, ") == nil)
        #expect(Search.titleExpr("  ,, ") == nil)
    }

    @Test func plainTextHelpers() {
        #expect(Search.stripHTML("<p>a&nbsp;<b>b</b>&amp;c</p>") == " a  b &c ")
        #expect(Search.plainDesc("# 标题\n正文") == "标题 正文")
    }

    @Test func goTimeParsesAsUTC() {
        let fallback: Int64 = 42
        #expect(Store.goNowMs("2026-01-04T00:00:00Z", now: fallback) == 1_767_484_800_000)
        #expect(Store.goNowMs("2026-01-04 00:00:00", now: fallback) == fallback)
        #expect(Store.goNowMs("2026-13-04T00:00:00Z", now: fallback) == fallback)
    }

    @Test func excerptRule() {
        let content = String(repeating: "x", count: 40) + "关键字" + String(repeating: "y", count: 80)
        let excerpt = Search.excerpt(content: content, desc: "", keyword: "关键字")
        #expect(excerpt.hasPrefix("...") && excerpt.hasSuffix("..."))
        #expect(excerpt.contains("关键字"))
        // 前 30 字符 + 关键词 3 + 后 50 = 83 个 UTF-16 单位，再加两端省略号
        #expect(excerpt.count == 83 + 6)
        #expect(Search.excerpt(content: "abc", desc: "desc here", keyword: "zzz") == "desc here")
    }

    @Test func hostNormalization() {
        #expect(ApiClient.normalizeHost("note.example.com/") == "https://note.example.com")
        #expect(ApiClient.normalizeHost("http://a.b//") == "http://a.b")
        #expect(ApiClient.normalizeHost("https://a.b/") == "https://a.b")
        #expect(ApiClient.normalizeHost("") == nil)
        #expect(ApiClient.normalizeHost("has space") == nil)
        #expect(ApiClient.normalizeHost("ftp://a.b") == nil)
    }

    @Test func contentNormalizationDropsAbsoluteImageHost() {
        #expect(ApiClient.normalizeServerContent("![a](https://n.io/api/file/getImage?fileId=ab) ![b](/api/file/getImage?fileId=cd)")
            == "![a](/api/file/getImage?fileId=ab) ![b](/api/file/getImage?fileId=cd)")
        #expect(ApiClient.normalizeServerContent("x https://n.io/path/api/file/getImage?fileId=ab") == "x https://n.io/path/api/file/getImage?fileId=ab")
    }
}
