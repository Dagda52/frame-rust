//! Turns the ES module of a SceneScript into the body of a function.

/// Replaces the imports of a script with constants and drops its `export` keywords, wherever they
/// are: a minified script has all of them in one line.
pub(crate) fn module_to_body(source: &str) -> String {
    let mut body = String::with_capacity(source.len() + 64);
    // Everything before this byte is already in `body`.
    let mut copied = 0;
    let mut scanner = Scanner::new(source);
    while let Some(word) = scanner.next_top_level_word() {
        let start = scanner.at - word.len();
        let replaced = match word {
            "export" => replace_export(&source[scanner.at..]),
            "import" => replace_import(&source[scanner.at..]),
            _ => None,
        };
        if let Some((length, replacement)) = replaced {
            body.push_str(&source[copied..start]);
            body.push_str(&replacement);
            scanner.at += length;
            copied = scanner.at;
            // What follows starts a statement.
            scanner.last = b';';
            scanner.last_word = "";
        }
    }
    body.push_str(&source[copied..]);
    body
}

/// Reads what follows `export`. Returns how many bytes to drop, and what to write in their place.
fn replace_export(rest: &str) -> Option<(usize, String)> {
    let declaration = rest.trim_start();
    let spaces = rest.len() - declaration.len();
    if let Some(list) = declaration.strip_prefix('{') {
        let end = list.find('}')?;
        let renamed = list[..end].split(',').filter_map(|name| {
            let (local, exported) = name.split_once(" as ")?;
            Some(format!("const {} = {};", exported.trim(), local.trim()))
        });
        return Some((spaces + end + 2, renamed.collect()));
    }
    let default = declaration
        .strip_prefix("default")
        .filter(|value| !value.starts_with(is_word_char));
    let dropped = match default {
        Some(value) => rest.len() - value.trim_start().len(),
        None => spaces,
    };
    Some((dropped, String::new()))
}

/// Reads what follows `import`. Returns how many bytes to drop, and what to write in their place.
fn replace_import(rest: &str) -> Option<(usize, String)> {
    // `import(…)` and `import.meta` are expressions.
    if rest.trim_start().starts_with(['(', '.']) {
        return None;
    }
    let open = rest.find(['\'', '"'])?;
    let quote = rest[open..].chars().next()?;
    let module = &rest[open + 1..];
    let module = &module[..module.find(quote)?];
    let end = open + module.len() + 2;
    let names = rest[..open].trim();
    let names = names.strip_suffix("from").unwrap_or(names).trim();
    let names = names.strip_prefix('*').map_or(names, |alias| {
        let alias = alias.trim_start();
        alias.strip_prefix("as").unwrap_or(alias).trim_start()
    });
    let replacement = if names.is_empty() {
        String::new()
    } else {
        let names = names.replace(" as ", ": ");
        format!("const {names} = globalThis.__WE_MODULES[{module:?}] || {{}};")
    };
    let semicolon = usize::from(rest[end..].starts_with(';'));
    Some((end + semicolon, replacement))
}

const fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$') || !byte.is_ascii()
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$')
}

/// Finds the words of a script that are not inside brackets, strings, comments or expressions.
struct Scanner<'a> {
    source: &'a str,
    at: usize,
    /// How many brackets are open.
    depth: usize,
    /// How many brackets were open at each `${` that is still open.
    templates: Vec<usize>,
    /// Last byte that is not in a space or a comment.
    last: u8,
    /// Last word, if nothing but spaces and comments follow it.
    last_word: &'a str,
}

impl<'a> Scanner<'a> {
    const fn new(source: &'a str) -> Self {
        Self {
            source,
            at: 0,
            depth: 0,
            templates: Vec::new(),
            last: b';',
            last_word: "",
        }
    }

    /// Next word outside of brackets that is not the name of a member. It ends at `self.at`.
    fn next_top_level_word(&mut self) -> Option<&'a str> {
        let bytes = self.source.as_bytes();
        while let Some(&byte) = bytes.get(self.at) {
            let start = self.at;
            let mut last = byte;
            match byte {
                _ if byte.is_ascii_whitespace() => {
                    self.at += 1;
                    continue;
                }
                b'/' if bytes.get(start + 1) == Some(&b'/') => {
                    self.skip_past("\n", 2);
                    continue;
                }
                b'/' if bytes.get(start + 1) == Some(&b'*') => {
                    self.skip_past("*/", 2);
                    continue;
                }
                b'/' if self.expects_value() => self.skip_regex(),
                b'\'' | b'"' => self.skip_quoted(byte),
                b'`' => last = self.skip_template(),
                b'(' | b'[' | b'{' => {
                    self.depth += 1;
                    self.at += 1;
                }
                b')' | b']' | b'}' => {
                    self.depth = self.depth.saturating_sub(1);
                    if byte == b'}' && self.templates.last() == Some(&self.depth) {
                        self.templates.pop();
                        last = self.skip_template();
                    } else {
                        self.at += 1;
                    }
                }
                _ if is_word_byte(byte) => {
                    let length = bytes[start..].iter().take_while(|b| is_word_byte(**b));
                    self.at += length.count();
                    let is_member = self.last == b'.';
                    self.last = byte;
                    self.last_word = &self.source[start..self.at];
                    if self.depth == 0 && !is_member {
                        return Some(self.last_word);
                    }
                    continue;
                }
                _ => self.at += 1,
            }
            self.last = last;
            self.last_word = "";
        }
        None
    }

    /// Whether a value can come next, so that a slash starts a regular expression.
    fn expects_value(&self) -> bool {
        if self.last_word.is_empty() {
            !matches!(self.last, b')' | b']' | b'}' | b'\'' | b'"' | b'`')
        } else {
            matches!(
                self.last_word,
                "return" | "typeof" | "case" | "in" | "of" | "delete" | "void" | "throw" | "new"
            )
        }
    }

    /// Moves after the next `end`, which is at least `from` bytes ahead.
    fn skip_past(&mut self, end: &str, from: usize) {
        let from = self.at + from;
        let found = self.source.get(from..).and_then(|rest| rest.find(end));
        self.at = found.map_or(self.source.len(), |index| from + index + end.len());
    }

    /// Moves after the first byte that `ends`, from the one after the current one. Of an escaped
    /// character, it only sees the backslash.
    fn skip_until(&mut self, mut ends: impl FnMut(u8) -> bool) {
        let bytes = self.source.as_bytes();
        self.at += 1;
        while let Some(&byte) = bytes.get(self.at) {
            self.at += if byte == b'\\' { 2 } else { 1 };
            if ends(byte) {
                break;
            }
        }
        self.at = self.at.min(bytes.len());
    }

    fn skip_quoted(&mut self, quote: u8) {
        self.skip_until(|byte| byte == quote || byte == b'\n');
    }

    fn skip_regex(&mut self) {
        let mut in_class = false;
        self.skip_until(|byte| {
            match byte {
                b'[' => in_class = true,
                b']' => in_class = false,
                _ => {}
            }
            byte == b'\n' || (byte == b'/' && !in_class)
        });
    }

    /// Moves to the end of a template, or into its next `${`. Returns the byte that stands for what
    /// was skipped.
    fn skip_template(&mut self) -> u8 {
        let mut previous = 0;
        let mut enters_value = false;
        self.skip_until(|byte| {
            enters_value = byte == b'{' && previous == b'$';
            previous = byte;
            enters_value || byte == b'`'
        });
        if !enters_value {
            return b'`';
        }
        self.templates.push(self.depth);
        self.depth += 1;
        b'{'
    }
}

#[cfg(test)]
mod tests {
    use super::module_to_body;

    #[test]
    fn exports_are_dropped_wherever_they_are() {
        for (source, expected) in [
            (
                "'use strict';\nexport function update(value) {\n    return value;\n}\n",
                "'use strict';\nfunction update(value) {\n    return value;\n}\n",
            ),
            (
                "const a=[1];(function(){}());export function update(v){return v;}export let b=2;",
                "const a=[1];(function(){}());function update(v){return v;}let b=2;",
            ),
            ("export default function init() {}", "function init() {}"),
            (
                "export  async function init() {}",
                "async function init() {}",
            ),
            (
                "function u(){}function i(){}export{u as update, i as init};",
                "function u(){}function i(){}const update = u;const init = i;;",
            ),
            ("let update; export { update };", "let update; ;"),
        ] {
            assert_eq!(module_to_body(source), expected);
        }
    }

    #[test]
    fn imports_become_constants() {
        let modules = "globalThis.__WE_MODULES[\"WEMath\"] || {};";
        for (source, names) in [
            ("import * as WEMath from 'WEMath';", "WEMath"),
            ("import*as m from\"WEMath\"", "m"),
            (
                "import { mix, clamp as c } from 'WEMath';",
                "{ mix, clamp: c }",
            ),
            ("import{mix}from'WEMath';", "{mix}"),
        ] {
            let body = module_to_body(&format!("{source}let a = 1;"));
            assert_eq!(body, format!("const {names} = {modules}let a = 1;"));
        }
        let expression = "const later = import('WEMath');";
        assert_eq!(module_to_body(expression), expression);
    }

    #[test]
    fn words_inside_other_things_are_kept() {
        for source in [
            "let a = 'export function';",
            "// export function a() {}\nlet b;",
            "/* export function a() {} */ let b;",
            "let a = `export ${ { b: `export ${1}` }.b } export`; let c;",
            "let a = /['\"`/]export/g.test(b);",
            "let a = b / 2; let c = \"it's / export\";",
            "a.export = { export: 1, import: 2 }; if (x) { a.import(); }",
            "let a = 'it\\'s export';",
        ] {
            assert_eq!(module_to_body(source), source);
        }
        assert_eq!(
            module_to_body("let a = b / 2; let c = `${ a / 2 }`; export let d = /}/;"),
            "let a = b / 2; let c = `${ a / 2 }`; let d = /}/;"
        );
    }

    #[test]
    fn a_script_that_never_ends_is_read_to_the_end() {
        for source in [
            "let a = 'x",
            "let a = `x${",
            "let a = /x",
            "/* x",
            "export {",
            "export",
            "import",
        ] {
            module_to_body(source);
        }
    }
}
