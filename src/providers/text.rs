const STEAM_CLAN_IMAGE_CDN: &str = "https://clan.fastly.steamstatic.com/images";
const ESCAPED_LBRACKET_SENTINEL: char = '\u{E000}';
const ESCAPED_RBRACKET_SENTINEL: char = '\u{E001}';

/// Безопасно обрезает строку по количеству символов UTF-8 с многоточием.
pub fn truncate_with_ellipsis(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let cut: String = text.chars().take(max_chars - 1).collect();
    format!("{}…", cut.trim_end())
}

pub fn is_ui_boilerplate(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("не помните свое имя пользователя")
        || lower.contains("помощи при входе в учетную запись")
        || lower.contains("can't sign in")
        || lower.contains("учетную запись riot")
        || lower.contains("политика конфиденциальности")
        || lower.contains("условия оказания услуг")
}

/// Разворачивает макросы Steam ({STEAM_CLAN_LOC_IMAGE}, {STEAM_CLAN_IMAGE}),
/// извлекает первую картинку для обложки и вырезает теги [img]...[/img] из текста.
pub fn extract_steam_news_content(raw: &str) -> (String, Option<String>) {
    let expanded = raw
        .replace("{STEAM_CLAN_LOC_IMAGE}", STEAM_CLAN_IMAGE_CDN)
        .replace("{STEAM_CLAN_IMAGE}", STEAM_CLAN_IMAGE_CDN);

    let mut first_image: Option<String> = None;
    let mut without_img_blocks = String::with_capacity(expanded.len());
    let mut rest = expanded.as_str();

    while let Some(start_idx) = rest.to_ascii_lowercase().find("[img]") {
        without_img_blocks.push_str(&rest[..start_idx]);
        let after_open = &rest[start_idx + 5..];
        if let Some(end_idx) = after_open.to_ascii_lowercase().find("[/img]") {
            let candidate = after_open[..end_idx].trim();
            if first_image.is_none()
                && (candidate.starts_with("http://") || candidate.starts_with("https://"))
            {
                first_image = Some(candidate.to_string());
            }
            rest = &after_open[end_idx + 6..];
        } else {
            rest = after_open;
            break;
        }
    }
    without_img_blocks.push_str(rest);

    // На случай, если в ленте Steam ссылка на картинку шла без [img]...[/img]
    let mut cleaned_lines = Vec::new();
    for line in without_img_blocks.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        let is_bare_image = (lower.starts_with("http://") || lower.starts_with("https://"))
            && !trimmed.contains(' ')
            && (lower.contains("steamstatic.com/images/")
                || lower.ends_with(".png")
                || lower.ends_with(".jpg")
                || lower.ends_with(".jpeg")
                || lower.ends_with(".webp")
                || lower.ends_with(".gif"));

        if is_bare_image {
            if first_image.is_none() {
                first_image = Some(trimmed.to_string());
            }
            continue;
        }

        // Выделяем BBCode-заголовки в Markdown и нормализуем переносы абзацев
        let formatted = line
            .replace("[p]", "\n")
            .replace("[/p]", "\n")
            .replace("[P]", "\n")
            .replace("[/P]", "\n")
            .replace("[h1]", "\n**")
            .replace("[/h1]", "**\n")
            .replace("[h2]", "\n**")
            .replace("[/h2]", "**\n")
            .replace("[h3]", "\n**")
            .replace("[/h3]", "**\n")
            .replace("[b]", "**")
            .replace("[/b]", "**");
        cleaned_lines.push(formatted);
    }

    (cleaned_lines.join("\n"), first_image)
}

/// Удаляет только похожие на HTML/BBCode теги, не трогая обычные знаки сравнения вроде `HP < 50%`.
fn strip_markup(input: &str, strip_bbcode: bool) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;

    while i < len {
        let ch = chars[i];

        if ch == '<'
            && i + 1 < len
            && (chars[i + 1].is_ascii_alphabetic() || matches!(chars[i + 1], '/' | '!' | '?'))
        {
            let mut j = i + 2;
            let mut found_end = None;
            let limit = (i + 512).min(len);
            while j < limit {
                if chars[j] == '>' {
                    found_end = Some(j);
                    break;
                }
                if chars[j] == '<' {
                    break;
                }
                j += 1;
            }
            if let Some(end) = found_end {
                i = end + 1;
                continue;
            }
        }

        if strip_bbcode
            && ch == '['
            && i + 1 < len
            && (chars[i + 1].is_ascii_alphabetic() || matches!(chars[i + 1], '/' | '*'))
        {
            let mut j = i + 2;
            let mut found_end = None;
            let limit = (i + 256).min(len);
            while j < limit {
                if chars[j] == ']' {
                    found_end = Some(j);
                    break;
                }
                if chars[j] == '[' || chars[j] == '\n' {
                    break;
                }
                j += 1;
            }
            if let Some(end) = found_end {
                i = end + 1;
                continue;
            }
        }

        out.push(ch);
        i += 1;
    }

    out
}

pub fn clean_rich_text(
    raw: &str,
    max_chars: usize,
    strip_bbcode: bool,
    filter_boilerplate: bool,
) -> String {
    let mut pre = raw.to_string();
    if strip_bbcode {
        pre = pre
            .replace(r"\[", &ESCAPED_LBRACKET_SENTINEL.to_string())
            .replace(r"\]", &ESCAPED_RBRACKET_SENTINEL.to_string())
            .replace("[p]", "\n")
            .replace("[/p]", "\n")
            .replace("[P]", "\n")
            .replace("[/P]", "\n")
            .replace("[list]", "\n")
            .replace("[/list]", "\n")
            .replace("[hr]", "\n")
            .replace("[/hr]", "\n");
    }

    let pre = pre
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</p>", "\n\n")
        .replace("</div>", "\n")
        .replace("</li>", "\n")
        .replace("<li>", "\n• ")
        .replace("[*]", "\n• ")
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&#10;", "\n");

    let stripped = strip_markup(&pre, strip_bbcode)
        .replace(ESCAPED_LBRACKET_SENTINEL, "[")
        .replace(ESCAPED_RBRACKET_SENTINEL, "]");

    let lines: Vec<String> = stripped
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty() && (!filter_boilerplate || !is_ui_boilerplate(l)))
        .map(|l| {
            if let Some(rest) = l.strip_prefix("-- ") {
                format!("  ◦ {rest}")
            } else if let Some(rest) = l.strip_prefix("• - ") {
                format!("• {rest}")
            } else if let Some(rest) = l.strip_prefix("• – ") {
                format!("• {rest}")
            } else if let Some(rest) = l.strip_prefix("- ") {
                format!("• {rest}")
            } else {
                l
            }
        })
        .collect();

    let joined = lines.join("\n");
    if joined.chars().count() <= max_chars {
        return joined;
    }
    if max_chars == 0 {
        return String::new();
    }
    if max_chars == 1 {
        return "…".to_string();
    }

    // Резервируем 2 символа под "\n…", чтобы итоговая строка строго укладывалась в max_chars
    let line_budget = max_chars.saturating_sub(2);
    let mut cut = String::new();
    let mut cut_chars = 0usize;
    for line in &lines {
        let line_len = line.chars().count();
        let next_len = if cut.is_empty() {
            line_len
        } else {
            cut_chars + 1 + line_len
        };
        if next_len > line_budget {
            break;
        }
        if !cut.is_empty() {
            cut.push('\n');
            cut_chars += 1;
        }
        cut.push_str(line);
        cut_chars += line_len;
    }

    if !cut.is_empty() {
        format!("{cut}\n…")
    } else {
        let truncated: String = joined.chars().take(max_chars - 1).collect();
        let trimmed = truncated
            .rfind(' ')
            .filter(|&idx| idx > 0)
            .map(|idx| &truncated[..idx])
            .unwrap_or(&truncated);
        format!("{}…", trimmed.trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_with_ellipsis_handles_utf8_and_bounds() {
        assert_eq!(truncate_with_ellipsis("Привет", 0), "");
        assert_eq!(truncate_with_ellipsis("Привет", 1), "…");
        assert_eq!(truncate_with_ellipsis("Привет", 6), "Привет");
        assert_eq!(truncate_with_ellipsis("Привет мир", 7), "Привет…");
        assert!(
            truncate_with_ellipsis(&"а".repeat(300), 256)
                .chars()
                .count()
                <= 256
        );
    }

    #[test]
    fn extract_steam_news_content_expands_macros_and_strips_img() {
        let raw = "[img]{STEAM_CLAN_IMAGE}/123/cover.png[/img]\n[h2]Патч[/h2]\nТекст обновления";
        let (body, img) = extract_steam_news_content(raw);
        assert_eq!(
            img.as_deref(),
            Some("https://clan.fastly.steamstatic.com/images/123/cover.png")
        );
        assert!(body.contains("**Патч**"));
        assert!(!body.contains("[img]"));
    }
}
