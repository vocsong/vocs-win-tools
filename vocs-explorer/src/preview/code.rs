//! Colours for source code. One small reader knows what most languages have in common: comments,
//! texts, numbers and words. That is enough for a preview, and it reads 100 MB in a second.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Plain,
    Comment,
    Text,
    Number,
    Keyword,
    /// `true`, `null` and other fixed values.
    Constant,
    Function,
    Type,
    /// Names in markup, keys in data.
    Name,
    Added,
    Removed,
}

#[derive(Debug, Default)]
pub struct Language {
    pub name: &'static str,
    endings: &'static str,
    line: &'static [&'static str],
    block: &'static [(&'static str, &'static str)],
    quotes: &'static str,
    /// Texts that go over many lines.
    long: &'static [&'static str],
    keywords: &'static str,
    style: Style,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Style {
    #[default]
    Code,
    /// Capitals do not matter.
    Loose,
    Markup,
    /// `key: value` and `key = value`.
    Data,
    Diff,
}

const C: &str = "if else for while do switch case default break continue return goto struct union \
    enum typedef static const extern inline volatile register sizeof void int char short long \
    float double unsigned signed bool auto class public private protected virtual override final \
    namespace using template typename new delete this throw try catch noexcept constexpr operator \
    friend explicit mutable static_cast dynamic_cast reinterpret_cast const_cast decltype concept \
    requires co_await co_return co_yield import module export";
const JS: &str = "if else for while do switch case default break continue return function var let \
    const class extends super this new delete typeof instanceof in of import export from as async \
    await yield try catch finally throw void static get set type interface enum implements \
    namespace declare readonly abstract public private protected keyof infer is satisfies";

const SLASHES: &[&str] = &["//"];
const STARS: &[(&str, &str)] = &[("/*", "*/")];

macro_rules! language {
    ($name:literal, $endings:literal, $($field:ident: $value:expr),* $(,)?) => {
        Language { name: $name, endings: $endings, $($field: $value,)* ..NONE }
    };
}

const NONE: Language = Language {
    name: "",
    endings: "",
    line: &[],
    block: &[],
    quotes: "\"'",
    long: &[],
    keywords: "",
    style: Style::Code,
};

static ALL: &[Language] = &[
    language!("Rust", "rs", line: SLASHES, block: STARS, quotes: "\"", keywords: "as async await \
        break const continue crate dyn else enum extern fn for if impl in let loop match mod move \
        mut pub ref return self Self static struct super trait type unsafe use where while yield"),
    language!("Python", "py pyw pyi gd", line: &["#"], long: &["\"\"\"", "'''"], keywords: "and as \
        assert async await break class continue def del elif else except finally for from global if \
        import in is lambda match case nonlocal not or pass raise return try while with yield func \
        var extends signal"),
    language!("JavaScript", "js mjs cjs jsx", line: SLASHES, block: STARS, long: &["`"], keywords: JS),
    language!("TypeScript", "ts tsx cts mts", line: SLASHES, block: STARS, long: &["`"], keywords: JS),
    language!("C", "c h", line: SLASHES, block: STARS, keywords: C),
    language!("C++", "cpp cc cxx hpp hh hxx inl ino", line: SLASHES, block: STARS, keywords: C),
    language!("C#", "cs", line: SLASHES, block: STARS, keywords: "abstract as async await base \
        break case catch class const continue default delegate do else enum event explicit extern \
        finally fixed for foreach get goto if implicit in init interface internal is lock \
        namespace new operator out override params partial private protected public readonly \
        record ref return sealed set sizeof static struct switch this throw try typeof unsafe \
        using var virtual void volatile when where while yield int string bool double float long \
        decimal object byte char short uint ulong"),
    language!("Java", "java kt kts scala groovy gradle", line: SLASHES, block: STARS, long: &["\"\"\""],
        keywords: "abstract assert boolean break byte case catch char class continue default do \
        double else enum extends final finally float for if implements import instanceof int \
        interface long native new package private protected public return short static super \
        switch synchronized this throw throws transient try void volatile while var val fun object \
        when is in override data sealed companion lateinit suspend def trait yield record"),
    language!("Go", "go", line: SLASHES, block: STARS, long: &["`"], keywords: "break case chan \
        const continue default defer else fallthrough for func go goto if import interface map \
        package range return select struct switch type var"),
    language!("Swift", "swift", line: SLASHES, block: STARS, quotes: "\"", long: &["\"\"\""],
        keywords: "actor any as associatedtype async await break case catch class continue \
        default defer deinit do else enum extension fallthrough for func guard if import in init \
        inout internal is lazy let mutating open operator override private protocol public repeat \
        rethrows return self Self some static struct subscript super switch throw throws try \
        typealias var weak where while"),
    language!("Dart", "dart", line: SLASHES, block: STARS, long: &["'''", "\"\"\""], keywords: JS),
    language!("PHP", "php", line: &["//", "#"], block: STARS, keywords: "abstract and array as \
        break case catch class clone const continue declare default do echo else elseif empty \
        extends final finally fn for foreach function global goto if implements include \
        instanceof interface isset list match namespace new or print private protected public \
        readonly require require_once return static switch throw trait try unset use var while yield"),
    language!("Ruby", "rb ex exs jl", line: &["#"], keywords: "alias and begin break case class \
        def defined do else elsif end ensure for if in module next not or redo rescue retry \
        return self super then undef unless until when while yield defmodule defp using function \
        struct mutable const local global let import export require attr_reader attr_accessor"),
    language!("Lua", "lua", line: &["--"], block: &[("--[[", "]]")], long: &["[["], keywords: "and \
        break do else elseif end for function goto if in local not or repeat return then until while"),
    language!("SQL", "sql", line: &["--"], block: STARS, style: Style::Loose, keywords: "add all \
        alter and as asc begin between by case cast check column commit constraint create cross \
        database default delete desc distinct drop else end exists foreign from full function \
        grant group having if in index inner insert into is join key left like limit not null on \
        or order outer over partition primary procedure references return right rollback select \
        set table then top transaction trigger union unique update using values view when where \
        with int integer text varchar char bigint boolean date timestamp numeric real"),
    language!("Shell", "sh bash zsh fish", line: &["#"], keywords: "if then else elif fi for \
        while until do done case esac in function return local export readonly declare unset \
        shift source alias exit set eval exec trap"),
    language!("PowerShell", "ps1 psm1 psd1", line: &["#"], block: &[("<#", "#>")],
        style: Style::Loose, keywords: "begin break catch class continue data do dynamicparam else \
        elseif end enum exit filter finally for foreach from function if in param process return \
        switch throw trap try until using while"),
    language!("Batch", "bat cmd", line: &["::", "rem ", "REM ", "@rem "], quotes: "\"",
        style: Style::Loose, keywords: "call cd copy del do echo else endlocal exist exit for goto \
        if in md mkdir move not off on pause popd pushd rd rmdir set setlocal shift start"),
    language!("R", "r", line: &["#"], keywords: "break else for function if in next repeat return while library"),
    language!("Haskell", "hs elm ml mli fs fsx", line: &["--", "//"], block: &[("{-", "-}"), ("(*", "*)")],
        quotes: "\"", keywords: "case class data deriving do else if import in infix instance let \
        module newtype of then type where fun match with rec open val mutable begin end member"),
    language!("Zig", "zig nim v sv", line: SLASHES, block: STARS, keywords: "and break catch \
        comptime const continue defer else enum error export extern fn for if inline or orelse \
        packed pub return struct switch test threadlocal try union unreachable var volatile while \
        module input output wire reg always assign begin end initial"),
    language!("Shader", "glsl hlsl wgsl vert frag shader gdshader", line: SLASHES, block: STARS,
        keywords: "if else for while do return break continue discard struct uniform varying \
        attribute in out inout const void float vec2 vec3 vec4 mat3 mat4 int bool sampler2D fn \
        var let float2 float3 float4 cbuffer layout precision shader_type render_mode"),
    language!("Pine", "pine mq4 mq5", line: SLASHES, block: STARS, keywords: "if else for while to \
        by switch import export method type var varip int float bool string color void return \
        break continue input extern static const struct class public private double datetime"),
    language!("Clojure", "clj cljs lisp el scm", line: &[";"], quotes: "\"", keywords: "def defn \
        defun let if cond when do fn lambda loop recur ns require import setq progn define"),
    language!("Solidity", "sol prisma proto graphql gql", line: &["//", "#"], block: STARS,
        keywords: "contract function modifier event struct mapping address public private external \
        internal view pure payable returns return if else for while require emit memory storage \
        calldata model enum datasource generator message service rpc syntax package import option \
        repeated optional type query mutation subscription input interface union scalar on fragment"),
    language!("Terraform", "tf hcl nix", line: &["#", "//"], block: STARS, quotes: "\"",
        style: Style::Data, keywords: "resource data variable output module provider locals \
        terraform for in if let with rec inherit"),
    language!("Visual Basic", "vb vbs", line: &["'"], quotes: "\"", style: Style::Loose,
        keywords: "as boolean byref byval call case class const dim do each else elseif end enum \
        exit false for function get if imports in integer is loop me mod module new next not \
        nothing on option or private property public return select set step string sub then to \
        until wend while with"),
    language!("AutoHotkey", "ahk", line: &[";"], block: STARS, style: Style::Loose, keywords: "if \
        else loop while for return break continue global local static class extends new try catch"),
    language!("Assembly", "asm s", line: &[";", "#"], block: STARS, style: Style::Loose,
        keywords: "mov add sub mul div push pop call ret jmp je jne jz jnz cmp test lea xor and or \
        not shl shr nop int section global extern db dw dd dq"),
    language!("CMake", "cmake", line: &["#"], quotes: "\"", style: Style::Loose, keywords: "if \
        else elseif endif foreach endforeach while endwhile function endfunction macro endmacro \
        set project add_executable add_library target_link_libraries include find_package"),
    language!("Dockerfile", "dockerfile containerfile", line: &["#"], style: Style::Loose,
        keywords: "from run cmd label expose env add copy entrypoint volume user workdir arg \
        onbuild stopsignal healthcheck shell as"),
    language!("Makefile", "mk makefile", line: &["#"], keywords: "ifeq ifneq ifdef ifndef else \
        endif include define endef export override"),
    language!("CSS", "css scss sass less", line: SLASHES, block: STARS, style: Style::Data,
        keywords: "important media import keyframes supports font-face include mixin extend"),
    language!("HTML", "html htm xhtml vue svelte astro", block: &[("<!--", "-->")], style: Style::Markup),
    language!("XML", "xml svg xaml csproj vcxproj plist kml gpx rels resx config targets props nuspec dae",
        block: &[("<!--", "-->")], style: Style::Markup),
    language!("JSON", "json jsonl ndjson json5 jsonc geojson topojson har code-workspace webmanifest gltf",
        line: SLASHES, block: STARS, style: Style::Data),
    language!("YAML", "yaml yml", line: &["#"], style: Style::Data),
    language!("TOML", "toml lock", line: &["#"], long: &["\"\"\"", "'''"], style: Style::Data),
    language!("Settings", "ini cfg conf env properties reg editorconfig gitconfig tscn tres url",
        line: &["#", ";"], quotes: "\"", style: Style::Data),
    language!("Diff", "diff patch", style: Style::Diff),
];

/// By the ending of the file, or by its first line.
pub fn language(extension: &str, first_line: &str) -> Option<&'static Language> {
    let lower = extension.to_ascii_lowercase();
    if !lower.is_empty() {
        let has = |l: &&Language| l.endings.split_ascii_whitespace().any(|e| e == lower);
        // Blocks of code in Markdown go by the name of the language.
        let called = |l: &&Language| l.name.eq_ignore_ascii_case(&lower);
        if let Some(found) = ALL.iter().find(has).or_else(|| ALL.iter().find(called)) {
            return Some(found);
        }
    }
    let named = |name: &str| ALL.iter().find(|l| l.name == name);
    match first_line {
        l if l.starts_with("#!") && l.contains("python") => named("Python"),
        l if l.starts_with("#!") && l.contains("node") => named("JavaScript"),
        l if l.starts_with("#!") => named("Shell"),
        l if l.starts_with("<?xml") => named("XML"),
        l if l.to_ascii_lowercase().starts_with("<!doctype html") => named("HTML"),
        l if l.starts_with("diff --git") => named("Diff"),
        _ => None,
    }
}

const CONSTANTS: [&str; 16] = [
    "true",
    "false",
    "null",
    "nil",
    "none",
    "None",
    "True",
    "False",
    "undefined",
    "NaN",
    "nullptr",
    "NULL",
    "Infinity",
    "TRUE",
    "FALSE",
    "yes",
];

impl Language {
    pub fn tokens(&self, text: &str) -> Vec<(u32, Token)> {
        let mut out: Vec<(u32, Token)> = Vec::new();
        let mut add = |at: usize, token: Token| {
            if let Some(last) = out.last_mut() {
                if last.1 == token {
                    return;
                }
                if last.0 == at as u32 {
                    last.1 = token;
                    return;
                }
            }
            out.push((at as u32, token));
        };
        match self.style {
            Style::Diff => {
                let mut at = 0;
                for line in text.split_inclusive('\n') {
                    add(
                        at,
                        match line.as_bytes() {
                            [b'+', b'+', ..] | [b'-', b'-', ..] | [b'd', b'i', b'f', b'f', ..] => {
                                Token::Name
                            }
                            [b'+', ..] => Token::Added,
                            [b'-', ..] => Token::Removed,
                            [b'@', b'@', ..] => Token::Keyword,
                            _ => Token::Plain,
                        },
                    );
                    at += line.len();
                }
            }
            Style::Markup => self.markup(text, &mut add),
            _ => self.code(text, &mut add),
        }
        out
    }

    fn markup(&self, text: &str, add: &mut dyn FnMut(usize, Token)) {
        let b = text.as_bytes();
        let mut i = 0;
        while let Some(open) = memchr::memchr(b'<', &b[i..]).map(|n| i + n) {
            add(i, Token::Plain);
            i = open;
            if let Some((_, close)) =
                self.block.iter().find(|(o, _)| b[i..].starts_with(o.as_bytes()))
            {
                add(i, Token::Comment);
                i = after(b, i, close);
                continue;
            }
            add(i, Token::Plain);
            i += 1;
            while i < b.len() && matches!(b[i], b'/' | b'?' | b'!') {
                i += 1;
            }
            add(i, Token::Keyword);
            while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'>' | b'/') {
                i += 1;
            }
            while i < b.len() && b[i] != b'>' {
                match b[i] {
                    q @ (b'"' | b'\'') => {
                        add(i, Token::Text);
                        i = memchr::memchr(q, &b[i + 1..]).map_or(b.len(), |n| i + n + 2);
                        add(i, Token::Plain);
                    }
                    c if c.is_ascii_alphabetic() || c == b':' || c == b'@' => {
                        add(i, Token::Name);
                        while i < b.len()
                            && !matches!(b[i], b'=' | b'>' | b'/')
                            && !b[i].is_ascii_whitespace()
                        {
                            i += 1;
                        }
                        add(i, Token::Plain);
                    }
                    _ => {
                        add(i, Token::Plain);
                        i += 1;
                    }
                }
            }
            add(i, Token::Plain);
            i = (i + 1).min(b.len());
        }
        add(i, Token::Plain);
    }

    fn code(&self, text: &str, add: &mut dyn FnMut(usize, Token)) {
        let b = text.as_bytes();
        let keywords: std::collections::HashSet<&str> =
            self.keywords.split_ascii_whitespace().collect();
        let loose = self.style == Style::Loose;
        let data = self.style == Style::Data;
        let mut lower = String::new();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            if c.is_ascii_whitespace() {
                add(i, Token::Plain);
                i += 1;
                continue;
            }
            let rest = &b[i..];
            if let Some((_, close)) =
                self.block.iter().find(|(open, _)| rest.starts_with(open.as_bytes()))
            {
                add(i, Token::Comment);
                i = after(b, i + 2, close);
                continue;
            }
            if self.line.iter().any(|l| {
                rest.starts_with(l.as_bytes())
                    // `a#b` in a shell, and `http://` in settings, are no comments.
                    && (matches!(l.as_bytes(), [b'-', ..])
                        || i == 0
                        || b[i - 1].is_ascii_whitespace()
                        || !(data || *l == "#") )
            }) {
                add(i, Token::Comment);
                i = memchr::memchr(b'\n', rest).map_or(b.len(), |n| i + n);
                continue;
            }
            if let Some(long) = self.long.iter().find(|l| rest.starts_with(l.as_bytes())) {
                add(i, Token::Text);
                let close = if *long == "[[" { "]]" } else { long };
                i = after(b, i + long.len(), close);
                continue;
            }
            if self.quotes.as_bytes().contains(&c) {
                let end = string_end(b, i);
                let key = data && b[end..].iter().find(|c| **c != b' ') == Some(&b':');
                add(i, if key { Token::Name } else { Token::Text });
                i = end;
                continue;
            }
            if c.is_ascii_digit() {
                add(i, Token::Number);
                while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'.')) {
                    // `0..5` in Rust, and `1.max(2)`, are not one number.
                    if b[i] == b'.' && !b.get(i + 1).is_some_and(u8::is_ascii_digit) {
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            if c.is_ascii_alphabetic() || c == b'_' || c >= 128 {
                let start = i;
                let dash = data || loose && self.name == "PowerShell";
                while i < b.len()
                    && (b[i].is_ascii_alphanumeric()
                        || b[i] == b'_'
                        || b[i] >= 128
                        || dash && b[i] == b'-')
                {
                    i += 1;
                }
                let word = &text[start..i];
                let known = if loose {
                    lower.clear();
                    lower.push_str(word);
                    lower.make_ascii_lowercase();
                    keywords.contains(lower.as_str())
                } else {
                    keywords.contains(word)
                };
                let next = b[i..].iter().find(|c| **c != b' ');
                let token = match () {
                    () if CONSTANTS.contains(&word) => Token::Constant,
                    () if known => Token::Keyword,
                    () if data && matches!(next, Some(b':' | b'=')) => Token::Name,
                    () if data => Token::Plain,
                    () if b.get(i) == Some(&b'(') || b[i..].starts_with(b"!(") => Token::Function,
                    () if !loose
                        && c.is_ascii_uppercase()
                        && word.bytes().any(|c| c.is_ascii_lowercase()) =>
                    {
                        Token::Type
                    }
                    () => Token::Plain,
                };
                add(start, token);
                continue;
            }
            add(i, Token::Plain);
            i += 1;
        }
    }
}

/// Behind the next `close`, or at the end.
fn after(b: &[u8], from: usize, close: &str) -> usize {
    let from = from.min(b.len());
    memchr::memmem::find(&b[from..], close.as_bytes()).map_or(b.len(), |n| from + n + close.len())
}

/// Texts in quotes end on their line. A lone apostrophe must not colour the rest of the file.
fn string_end(b: &[u8], start: usize) -> usize {
    let quote = b[start];
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'\n' => return i,
            c if c == quote => return i + 1,
            _ => {}
        }
        i += 1;
    }
    b.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(extension: &str, text: &str) -> Vec<(String, Token)> {
        let t = super::super::text::Text::new(text.into(), extension);
        t.pieces(0..text.len() as u32)
            .into_iter()
            .filter(|(r, k)| *k != Token::Plain && !text[r.clone()].trim().is_empty())
            .map(|(r, k)| (text[r].to_owned(), k))
            .collect()
    }

    fn has(extension: &str, text: &str, piece: &str, token: Token) {
        let all = told(extension, text);
        assert!(all.contains(&(piece.into(), token)), "{piece} is not {token:?} in {all:?}");
    }

    #[test]
    fn words_get_their_colours() {
        let rust =
            "fn main() { let x = 0..5; println!(\"a \\\" b\"); /* c\nd */ None::<Vec> } // end";
        has("rs", rust, "fn", Token::Keyword);
        has("rs", rust, "main", Token::Function);
        has("rs", rust, "0", Token::Number);
        has("rs", rust, "\"a \\\" b\"", Token::Text);
        has("rs", rust, "/* c\nd */", Token::Comment);
        has("rs", rust, "Vec", Token::Type);
        has("rs", rust, "// end", Token::Comment);
        has("py", "x = '''a\nb''' # c", "'''a\nb'''", Token::Text);
        has("sql", "SELECT a FROM b", "SELECT", Token::Keyword);
        has("json", "{\"a\": \"b\", \"c\": true}", "\"a\"", Token::Name);
        has("json", "{\"a\": \"b\", \"c\": true}", "\"b\"", Token::Text);
        has("yaml", "url: http://x.y/#z # note", "# note", Token::Comment);
        has("html", "<a href=\"x\">it's</a><!-- c -->", "a", Token::Keyword);
        has("html", "<a href=\"x\">it's</a><!-- c -->", "\"x\"", Token::Text);
        has("html", "<a href=\"x\">it's</a><!-- c -->", "<!-- c -->", Token::Comment);
        has("diff", "+a\n-b\n", "+a\n", Token::Added);
    }

    #[test]
    fn odd_text_never_breaks_it() {
        let odd =
            ["\"", "'", "/*", "<", "<a", "<a b=\"", "ü\"ä", "\\", "0x", "`", "--[[", "漢'字\\"];
        for language in ALL {
            for text in odd {
                let tokens = language.tokens(text);
                assert!(tokens.iter().all(|(at, _)| text.is_char_boundary(*at as usize)), "{text}");
                assert!(tokens.is_sorted_by_key(|(at, _)| *at), "{} {text}", language.name);
            }
        }
    }

    #[test]
    fn languages_are_known_by_name_or_first_line() {
        let name = |e: &str, l: &str| language(e, l).map(|l| l.name);
        assert_eq!((name("RS", ""), name("rust", "")), (Some("Rust"), Some("Rust")));
        assert_eq!(name("", "#!/usr/bin/env python3"), Some("Python"));
        assert_eq!(name("txt", "hello"), None);
    }
}
