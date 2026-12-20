//! Oczyszczanie tekstów i nazw plików pochodzących z internetu.

const MAX_LINE: usize = 200;
const MAX_DESCRIPTION: usize = 6000;

/// Jednowierszowy tekst bez znaków sterujących i o rozsądnej długości.
pub fn clean(text: &str) -> String {
    let text: String = decode_entities(text)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| !is_invisible(*c))
        .take(MAX_LINE)
        .collect();
    text.trim().to_owned()
}

/// Dłuższy opis: zostają tylko zwykłe znaki i pojedyncze puste wiersze.
pub fn paragraphs(text: &str) -> String {
    let mut result = String::new();
    let mut empty = 0;
    for line in text.lines() {
        let line: String = line
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .filter(|c| !is_invisible(*c))
            .collect();
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            empty += 1;
            continue;
        }
        if !result.is_empty() {
            result.push_str(if empty > 0 { "\n\n" } else { "\n" });
        }
        empty = 0;
        result.push_str(&line);
    }
    if result.chars().count() > MAX_DESCRIPTION {
        result = result.chars().take(MAX_DESCRIPTION).collect();
        result.push('…');
    }
    result
}

/// Znaki zmieniające kierunek pisma mogą fałszować nazwy, np. plików.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200b}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

/// Zamienia HTML na zwykły tekst. Niczego nie wykonuje ani nie pobiera.
pub fn from_html(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        text.push_str(&rest[..start]);
        rest = &rest[start + 1..];
        let Some(end) = rest.find('>') else {
            // Samotny znak „<” to zwykły tekst.
            text.push('<');
            break;
        };
        let name: String = rest[..end]
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        let closing = rest.starts_with('/');
        rest = &rest[end + 1..];
        match name.as_str() {
            "script" | "style" | "iframe" if !closing => {
                let stop = format!("</{name}");
                // Małe litery ASCII nie zmieniają położenia znaków w tekście.
                rest = match rest.to_ascii_lowercase().find(&stop) {
                    Some(position) => &rest[position..],
                    None => "",
                };
            }
            "br" => text.push('\n'),
            "li" if !closing => text.push_str("\n• "),
            "p" | "div" | "ul" | "ol" | "table" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                text.push_str("\n\n");
            }
            "tr" => text.push('\n'),
            _ => {}
        }
    }
    text.push_str(rest);
    paragraphs(&decode_entities(&text))
}

/// Zamienia opis w BBCode (z domieszką HTML) na zwykły tekst.
pub fn from_bbcode(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        result.push_str(&rest[..start]);
        rest = &rest[start..];
        let tag = rest.find(']').map(|end| &rest[1..end]);
        let name = tag.map(|tag| {
            let name = tag.trim_start_matches('/');
            let end = name.find(['=', ' ']).unwrap_or(name.len());
            name[..end].to_ascii_lowercase()
        });
        match (tag, name.as_deref()) {
            // Z obrazów i filmów zostałby sam adres.
            (Some(tag), Some(name @ ("img" | "youtube"))) if !tag.starts_with('/') => {
                let stop = format!("[/{name}]");
                rest = match rest.to_ascii_lowercase().find(&stop) {
                    Some(position) => &rest[position + stop.len()..],
                    None => &rest[tag.len() + 2..],
                };
            }
            (Some(tag), Some("*")) => {
                result.push_str("<br>• ");
                rest = &rest[tag.len() + 2..];
            }
            (
                Some(tag),
                Some(
                    "b" | "i" | "u" | "s" | "url" | "img" | "youtube" | "size" | "color" | "font"
                    | "center" | "left" | "right" | "list" | "quote" | "code" | "spoiler" | "line"
                    | "heading" | "email",
                ),
            ) => rest = &rest[tag.len() + 2..],
            // Zwykły nawias w zdaniu.
            _ => {
                result.push('[');
                rest = &rest[1..];
            }
        }
    }
    result.push_str(rest);
    from_html(&result)
}

/// Data w formacie `2026-12-06T13:34:09Z` jako czas uniksowy.
pub fn timestamp(text: &str) -> Option<u64> {
    let part = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (part(0..4)?, part(5..7)?, part(8..10)?);
    let (hour, minute, second) = (part(11..13)?, part(14..16)?, part(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Rok liczony od marca, dzięki czemu dzień przestępny wypada na końcu.
    let shifted = if month > 2 { year } else { year - 1 };
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = shifted * 365 + shifted / 4 - shifted / 100 + shifted / 400 + day_of_year - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second).ok()
}

/// Sama nazwa pliku, bez znaków, które mogłyby zmienić miejsce zapisu.
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(100)
        .collect();
    format!("mod-{cleaned}")
}

/// GameBanana zapisuje część znaków jako encje HTML, np. `&#955;` zamiast `λ`.
fn decode_entities(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        result.push_str(&rest[..start]);
        rest = &rest[start..];
        let decoded = rest
            .find(';')
            .and_then(|end| Some((entity(&rest[1..end])?, end + 1)));
        let (character, length) = decoded.unwrap_or(('&', 1));
        result.push(character);
        rest = &rest[length..];
    }
    result.push_str(rest);
    result
}

fn entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse(),
            };
            char::from_u32(code.ok()?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_html_entities_once() {
        assert_eq!(clean("FReeM&#955;N &amp; &#x3bb;"), "FReeMλN & λ");
        assert_eq!(
            clean("a & b; &amp;lt; &ż; &#xD800; &"),
            "a & b; &lt; &ż; &#xD800; &"
        );
        assert_eq!(clean("a&#27;[2J"), "a [2J");
        assert_eq!(clean("exe.\u{202e}piz"), "exe.piz");
    }

    #[test]
    fn html_becomes_plain_text() {
        let html = "<h3>Tytuł</h3>a<br>b<ul><li>x</li><li>y &lt;z&gt;</li></ul>\
                    <SCRIPT>zło()</script><img src=x onerror=y>koniec 1 < 2";
        assert_eq!(
            from_html(html),
            "Tytuł\n\na\nb\n\n• x\n• y <z>\n\nkoniec 1 < 2"
        );
        assert_eq!(from_html("<script>bez końca"), "");
        assert!(from_html(&"ż".repeat(9000)).chars().count() <= MAX_DESCRIPTION + 1);
    }

    #[test]
    fn bbcode_becomes_plain_text() {
        let text = "[size=5][b]Opis[/b][/size]\n<br />[img]https://a/b.png[/img]Zobacz \
                    [url=https://x]stronę[/url] [tutaj]\n[list][*]a[*]b[/list]";
        assert_eq!(
            from_bbcode(text),
            "Opis\n\nZobacz stronę [tutaj]\n\n• a\n• b"
        );
        assert_eq!(from_bbcode("[img]bez końca"), "bez końca");
        assert_eq!(from_bbcode("a ["), "a [");
    }

    #[test]
    fn reads_dates() {
        assert_eq!(timestamp("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(timestamp("2000-02-29T12:00:00Z"), Some(951_825_600));
        assert_eq!(timestamp("2026-13-01T00:00:00Z"), None);
        assert_eq!(timestamp("wczoraj"), None);
    }

    #[test]
    fn file_name_cannot_leave_folder() {
        assert_eq!(safe_name("../../.bashrc"), "mod-.._.._.bashrc");
        assert_eq!(safe_name("C:\\a b.zip"), "mod-C__a_b.zip");
    }
}
