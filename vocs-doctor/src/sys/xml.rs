//! Just enough XML for what Windows writes itself: opening tags in order, with what follows them.

pub struct Tags<'a>(pub &'a str);

pub struct Tag<'a> {
    /// Without its namespace.
    pub name: &'a str,
    pub attributes: &'a str,
    /// What follows, up to the next tag. Still with its entities.
    pub text: &'a str,
}

impl<'a> Iterator for Tags<'a> {
    type Item = Tag<'a>;

    fn next(&mut self) -> Option<Tag<'a>> {
        loop {
            let rest = &self.0[self.0.find('<')? + 1..];
            if let Some(comment) = rest.strip_prefix("!--") {
                self.0 = &comment[comment.find("-->")? + 3..];
                continue;
            }
            let end = rest.find('>')?;
            let (inside, after) = (&rest[..end], &rest[end + 1..]);
            self.0 = after;
            if inside.starts_with(['/', '?', '!']) {
                continue;
            }
            let (name, attributes) = inside.split_once(char::is_whitespace).unwrap_or((inside, ""));
            let name = name.trim_end_matches('/');
            return Some(Tag {
                name: name.rsplit(':').next().unwrap_or(name),
                attributes,
                // What comes after `<a/>` is not in it.
                text: if inside.ends_with('/') {
                    ""
                } else {
                    after.split('<').next().unwrap_or_default().trim()
                },
            });
        }
    }
}

impl Tag<'_> {
    pub fn attribute(&self, name: &str) -> Option<String> {
        let mut rest = self.attributes;
        loop {
            let (key, after) = rest.split_once('=')?;
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let (value, after) = after[1..].split_once(quote)?;
            if key.trim() == name {
                return Some(unescape(value));
            }
            rest = after;
        }
    }
}

pub fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let decoded = after.split_once(';').and_then(|(entity, after)| {
            let c = match entity {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let number = entity.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16),
                        None => number.parse(),
                    };
                    char::from_u32(code.ok()?)?
                }
            };
            Some((c, after))
        });
        match decoded {
            Some((c, after)) => {
                out.push(c);
                rest = after;
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_come_in_order_with_their_text() {
        let text = "<?xml version='1.0'?><!-- <no/> --><a:one x='1 &lt; 2' y=\"b\">hi &amp; bye<two/>after</a:one>";
        let tags: Vec<_> = Tags(text).collect();
        assert_eq!(tags.len(), 2);
        assert_eq!((tags[0].name, tags[0].text), ("one", "hi &amp; bye"));
        assert_eq!(tags[0].attribute("x").as_deref(), Some("1 < 2"));
        assert_eq!(tags[0].attribute("y").as_deref(), Some("b"));
        assert_eq!(tags[0].attribute("z"), None);
        assert_eq!((tags[1].name, tags[1].text), ("two", ""));
        assert_eq!(Tags("<broken").count(), 0);
    }

    #[test]
    fn odd_entities_are_left_alone() {
        assert_eq!(unescape("a & b &unknown; &#x41;&#0;"), "a & b &unknown; A\u{0}");
    }
}
