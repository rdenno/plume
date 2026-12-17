//! Minimal HTML -> plain text conversion for store descriptions.
//!
//! Strips tags (and the content of `script`/`style`/`video`/`iframe`/`svg`), decodes common
//! entities, turns block elements into paragraph breaks and `<br>` into line breaks.

/// Convert an HTML fragment to plain text; paragraphs are separated by one blank line.
pub fn html_to_text(html: &str) -> String {
    let b: Vec<char> = html.chars().collect();
    let mut out = String::with_capacity(html.len() / 2);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == '<' {
            if let Some((name, closing, end)) = parse_tag(&b, i) {
                i = end;
                match name.as_str() {
                    "br" => out.push('\n'),
                    "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol"
                    | "table" | "hr" | "blockquote" | "section" | "article" => out.push_str("\n\n"),
                    "li" if !closing => out.push_str("\n- "),
                    "tr" => out.push('\n'),
                    "script" | "style" | "video" | "iframe" | "svg" | "noscript" if !closing => {
                        i = skip_element(&b, i, &name);
                    }
                    _ => {}
                }
                continue;
            }
            out.push('<');
            i += 1;
        } else if c == '&' {
            match decode_entity(&b, i) {
                Some((s, end)) => {
                    out.push_str(&s);
                    i = end;
                }
                None => {
                    out.push('&');
                    i += 1;
                }
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    tidy(&out)
}

/// Parse a tag starting at `b[start] == '<'`. Returns (lowercase name, is_closing, index after
/// `>`), or `None` if this is not a tag (a literal `<`). Comments are returned with an empty
/// name.
fn parse_tag(b: &[char], start: usize) -> Option<(String, bool, usize)> {
    let mut i = start + 1;
    if b[i..].starts_with(&['!', '-', '-']) {
        // comment
        let mut j = i + 3;
        while j + 2 < b.len() {
            if b[j] == '-' && b[j + 1] == '-' && b[j + 2] == '>' {
                return Some((String::new(), false, j + 3));
            }
            j += 1;
        }
        return Some((String::new(), false, b.len()));
    }
    let closing = b.get(i) == Some(&'/');
    if closing {
        i += 1;
    }
    let name_start = i;
    while i < b.len() && (b[i].is_ascii_alphanumeric()) {
        i += 1;
    }
    if i == name_start {
        if b.get(name_start) == Some(&'!') || b.get(name_start) == Some(&'?') {
            // doctype / processing instruction
            while i < b.len() && b[i] != '>' {
                i += 1;
            }
            return Some((String::new(), false, (i + 1).min(b.len())));
        }
        return None;
    }
    let name: String = b[name_start..i].iter().collect::<String>().to_lowercase();
    // skip attributes up to '>' honouring quotes
    let mut quote: Option<char> = None;
    while i < b.len() {
        let c = b[i];
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some((name, closing, i + 1)),
            None => {}
        }
        i += 1;
    }
    Some((name, closing, b.len()))
}

/// Index just after `</name>` (or the end of input).
fn skip_element(b: &[char], from: usize, name: &str) -> usize {
    let needle: Vec<char> = format!("</{name}").chars().collect();
    let mut i = from;
    while i + needle.len() <= b.len() {
        if b[i] == '<'
            && b[i..i + needle.len()]
                .iter()
                .zip(&needle)
                .all(|(a, n)| a.to_ascii_lowercase() == *n)
        {
            while i < b.len() && b[i] != '>' {
                i += 1;
            }
            return (i + 1).min(b.len());
        }
        i += 1;
    }
    b.len()
}

fn decode_entity(b: &[char], start: usize) -> Option<(String, usize)> {
    // longest entity we care about is short; look for ';' within 10 chars
    let end = (start + 1..b.len().min(start + 12)).find(|&j| b[j] == ';')?;
    let body: String = b[start + 1..end].iter().collect();
    let s = if let Some(num) = body.strip_prefix('#') {
        let code = match num.strip_prefix(['x', 'X']) {
            Some(h) => u32::from_str_radix(h, 16).ok()?,
            None => num.parse::<u32>().ok()?,
        };
        char::from_u32(code)?.to_string()
    } else {
        match body.as_str() {
            "amp" => "&",
            "lt" => "<",
            "gt" => ">",
            "quot" => "\"",
            "apos" => "'",
            "nbsp" => " ",
            "mdash" => "\u{2014}",
            "ndash" => "\u{2013}",
            "hellip" => "\u{2026}",
            "lsquo" => "\u{2018}",
            "rsquo" => "\u{2019}",
            "ldquo" => "\u{201C}",
            "rdquo" => "\u{201D}",
            "bull" => "\u{2022}",
            "middot" => "\u{00B7}",
            "copy" => "\u{00A9}",
            "reg" => "\u{00AE}",
            "trade" => "\u{2122}",
            "eacute" => "\u{00E9}",
            "times" => "\u{00D7}",
            _ => return None,
        }
        .to_string()
    };
    Some((s, end + 1))
}

/// Collapse whitespace within lines, trim lines, keep at most one blank line in a row.
fn tidy(s: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for raw in s.split('\n') {
        let line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() && lines.last().is_none_or(|l| l.is_empty()) {
            continue;
        }
        lines.push(line);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::html_to_text;

    #[test]
    fn strips_tags_and_keeps_paragraphs() {
        let t = html_to_text(
            "<p class=\"module\">Hello &amp; welcome</p>\n\n<br>\n\n<br>\nSecond <b>para</b>.",
        );
        assert_eq!(t, "Hello & welcome\n\nSecond para.");
    }

    #[test]
    fn drops_video_script_and_decodes_numeric_entities() {
        let t = html_to_text(
            "A<video autoplay><source src=\"x>y\"></video>B<script>var a = '<p>';</script>C &#8212; &#x41; &nbsp;&bogus; 1 < 2",
        );
        assert_eq!(t, "ABC \u{2014} A &bogus; 1 < 2");
    }

    #[test]
    fn lists_and_line_breaks() {
        let t = html_to_text("Intro<ul><li>one</li><li>two &quot;q&quot;</li></ul>a<br>b");
        assert_eq!(t, "Intro\n\n- one\n- two \"q\"\n\na\nb");
    }
}
