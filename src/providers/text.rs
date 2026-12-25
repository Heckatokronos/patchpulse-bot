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

fn is_standalone_cta_label(lower: &str) -> bool {
    let cleaned = lower.trim().trim_matches(|c: char| {
        matches!(
            c,
            '↗' | '→' | '←' | '»' | '«' | '>' | '<' | '!' | '.' | ':' | '-' | '–' | '—' | '•'
        ) || c.is_whitespace()
    });
    matches!(
        cleaned,
        "погасить код"
            | "активировать код"
            | "подробнее"
            | "узнать больше"
            | "читать далее"
            | "читать полностью"
            | "смотреть"
            | "смотреть сейчас"
            | "смотреть трейлер"
            | "играть бесплатно"
            | "играть сейчас"
            | "скачать"
            | "подписаться"
            | "войти"
            | "зарегистрироваться"
            | "купить"
            | "перейти"
            | "открыть"
            | "наверх"
            | "к началу"
            | "поделиться"
            | "redeem code"
            | "redeem now"
            | "redeem"
            | "learn more"
            | "read more"
            | "watch now"
            | "watch trailer"
            | "play free"
            | "play now"
            | "play for free"
            | "download"
            | "sign up"
            | "sign in"
            | "log in"
            | "subscribe"
            | "buy now"
            | "shop now"
            | "top of post"
            | "back to top"
            | "share"
    )
}

pub fn is_ui_boilerplate(text: &str) -> bool {
    let lower = text.to_lowercase().replace(['’', '‘', '`'], "'");
    if is_standalone_cta_label(&lower) {
        return true;
    }
    lower.contains("не помните свое имя пользователя")
        || lower.contains("не помните своё имя пользователя")
        || lower.contains("помощи при входе в учетную запись")
        || lower.contains("помощи при входе в учётную запись")
        || lower.contains("учетную запись riot")
        || lower.contains("учётную запись riot")
        || lower.contains("политика конфиденциальности")
        || lower.contains("условия оказания услуг")
        || lower.contains("can't sign in")
        || lower.contains("can't remember your username")
        || lower.contains("remember your username or password")
        || lower.contains("sign-in help")
        || lower.contains("sign in help")
        || lower.contains("privacy notice")
        || lower.contains("terms of service")
        || lower.contains("cookie preferences")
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

/// Извлекает имя HTML-тега (в нижнем регистре) и флаг закрывающего тега из среза внутри `<...>`.
fn parse_html_tag_name(inner: &str) -> (bool, String) {
    let trimmed = inner.trim();
    let (is_closing, rest) = match trimmed.strip_prefix('/') {
        Some(r) => (true, r.trim_start()),
        None => (false, trimmed),
    };
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    (is_closing, name)
}

fn is_button_like_anchor(inner: &str) -> bool {
    let lower = inner.to_ascii_lowercase();
    if lower.contains("role=\"button\"") || lower.contains("role='button'") {
        return true;
    }
    for prefix in ["class=\"", "class='"] {
        if let Some(pos) = lower.find(prefix) {
            let quote = prefix.as_bytes()[prefix.len() - 1] as char;
            let rest = &lower[pos + prefix.len()..];
            let classes = rest.split(quote).next().unwrap_or("");
            if classes.split_whitespace().any(|tok| {
                tok == "button"
                    || tok == "btn"
                    || tok.starts_with("btn-")
                    || tok.starts_with("button-")
                    || tok.starts_with("cta-")
            }) {
                return true;
            }
        }
    }
    false
}

fn has_closing_tag_ahead(chars: &[char], from: usize, tag: &str) -> bool {
    let mut k = from;
    let len = chars.len();
    while k + 2 < len {
        if chars[k] == '<' && chars[k + 1] == '/' {
            let mut end = k + 2;
            while end < len && chars[end] != '>' && end - k < 64 {
                end += 1;
            }
            if end < len && chars[end] == '>' {
                let name: String = chars[k + 2..end]
                    .iter()
                    .take_while(|c| !c.is_whitespace())
                    .map(|c| c.to_ascii_lowercase())
                    .collect();
                if name == tag {
                    return true;
                }
            }
        }
        k += 1;
    }
    false
}

/// Преобразует HTML-блоки в читаемый текст: вырезает `<script>`/`<style>`/`<svg>`/`<button>`
/// целиком, выделяет заголовки `<h1>..<h4>` в `### ...`, а `<h5>..<h6>` в `**...**`,
/// и сохраняет переносы строк на границах абзацев и списков без склеивания слов.
fn render_html_to_text(input: &str, strip_bbcode: bool) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut skip_until_tag: Option<&'static str> = None;
    let mut heading: Option<(u8, String)> = None;

    let flush_heading = |heading: &mut Option<(u8, String)>, out: &mut String| {
        if let Some((level, raw_h)) = heading.take() {
            let clean = decode_html_entities(&raw_h)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !clean.is_empty() {
                if !out.ends_with('\n') && !out.is_empty() {
                    out.push('\n');
                }
                if level <= 4 {
                    out.push_str("### ");
                    out.push_str(&clean);
                } else {
                    out.push_str("**");
                    out.push_str(&clean);
                    out.push_str("**");
                }
                out.push('\n');
            }
        }
    };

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
                let inner: String = chars[i + 1..end].iter().collect();
                let (is_closing, tag) = parse_html_tag_name(&inner);
                let is_self_closing = inner.trim_end().ends_with('/');

                if let Some(target) = skip_until_tag {
                    if is_closing && tag == target {
                        skip_until_tag = None;
                    }
                    i = end + 1;
                    continue;
                }

                if !is_closing && !is_self_closing {
                    let skip_tag = match tag.as_str() {
                        "script" => Some("script"),
                        "style" => Some("style"),
                        "noscript" => Some("noscript"),
                        "svg" => Some("svg"),
                        "button" => Some("button"),
                        "a" if is_button_like_anchor(&inner) => Some("a"),
                        _ => None,
                    };
                    if let Some(target_tag) = skip_tag {
                        if has_closing_tag_ahead(&chars, end + 1, target_tag) {
                            skip_until_tag = Some(target_tag);
                        }
                        i = end + 1;
                        continue;
                    }
                }

                match tag.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        let level = tag.as_bytes()[1].saturating_sub(b'0');
                        if is_closing {
                            flush_heading(&mut heading, &mut out);
                        } else {
                            flush_heading(&mut heading, &mut out);
                            heading = Some((level, String::new()));
                        }
                    }
                    "br" => {
                        if let Some((_, ref mut buf)) = heading {
                            buf.push(' ');
                        } else {
                            out.push('\n');
                        }
                    }
                    "li" => {
                        flush_heading(&mut heading, &mut out);
                        if is_closing {
                            out.push('\n');
                        } else {
                            out.push_str("\n• ");
                        }
                    }
                    "p" | "div" | "section" | "article" | "blockquote" | "tr" | "hr" | "ul"
                    | "ol" | "header" | "footer" => {
                        flush_heading(&mut heading, &mut out);
                        out.push('\n');
                    }
                    _ => {}
                }

                i = end + 1;
                continue;
            }
        }

        if skip_until_tag.is_some() {
            i += 1;
            continue;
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

        if let Some((_, ref mut buf)) = heading {
            buf.push(ch);
        } else {
            out.push(ch);
        }
        i += 1;
    }

    flush_heading(&mut heading, &mut out);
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
            .replace("[/hr]", "\n")
            .replace("[*]", "\n• ");
    }

    let stripped = decode_html_entities(&render_html_to_text(&pre, strip_bbcode))
        .replace(ESCAPED_LBRACKET_SENTINEL, "[")
        .replace(ESCAPED_RBRACKET_SENTINEL, "]");

    let lines: Vec<String> = stripped
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty() && l != "###" && (!filter_boilerplate || !is_ui_boilerplate(l)))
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
    let mut kept: Vec<&str> = Vec::new();
    let mut cut_chars = 0usize;
    for line in &lines {
        let line_len = line.chars().count();
        let next_len = if kept.is_empty() {
            line_len
        } else {
            cut_chars + 1 + line_len
        };
        if next_len > line_budget {
            break;
        }
        if !kept.is_empty() {
            cut_chars += 1;
        }
        kept.push(line.as_str());
        cut_chars += line_len;
    }

    // Не оставляем висячий заголовок раздела в самом конце обрезанного текста
    while kept.last().is_some_and(|l| {
        l.starts_with("### ") || (l.starts_with("**") && l.ends_with("**") && l.len() > 4)
    }) {
        kept.pop();
    }

    if !kept.is_empty() {
        format!("{}\n…", kept.join("\n"))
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

/// Убирает одиночную строку многоточия (`\n…` / `\n...`) в конце обрезанного текста,
/// возвращая `(очищенный_текст, была_ли_обрезка_по_строке)`.
pub fn strip_trailing_ellipsis_line(text: &str) -> (String, bool) {
    let trimmed = text.trim_end();
    if let Some(before) = trimmed.strip_suffix("\n…") {
        (before.trim_end().to_string(), true)
    } else if let Some(before) = trimmed.strip_suffix("\n...") {
        (before.trim_end().to_string(), true)
    } else {
        (trimmed.to_string(), false)
    }
}

fn is_summary_fluff_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed == "…" || trimmed == "..." {
        return true;
    }
    let lower = trimmed.to_lowercase().replace(['’', '‘', '`'], "'");
    if is_ui_boilerplate(&lower) {
        return true;
    }
    // Подписи авторов Riot в начале/конце патчноутов: `Austin "Riot wroadie" Wright`
    if trimmed.chars().count() < 80
        && (lower.contains("\"riot ") || lower.contains("«riot ") || lower.contains("'riot "))
    {
        return true;
    }
    // Типовые ссылки на вики и промо-рассылки
    lower.contains("community-run wiki")
        || lower.contains("looking for more information on all things")
        || lower.contains("подпишитесь на рассылку")
        || lower.contains("subscribe to our newsletter")
        || lower.starts_with("автор:")
        || lower.starts_with("by riot ")
}

fn is_wrapper_heading(heading: &str, article_title: &str) -> bool {
    let h_norm = heading.trim().trim_end_matches(':').to_lowercase();
    let t_norm = article_title.trim().to_lowercase();
    if h_norm.is_empty() || h_norm == t_norm {
        return true;
    }
    matches!(
        h_norm.as_str(),
        "patch highlights"
            | "краткий обзор патча"
            | "краткий обзор"
            | "table of contents"
            | "содержание"
            | "оглавление"
            | "overview"
            | "обзор"
            | "related articles"
            | "похожие статьи"
    )
}

fn clamp_at_word_boundary(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars <= 1 {
        return "…".to_string();
    }
    let cut: String = text.chars().take(max_chars - 1).collect();
    let trimmed = cut
        .rfind(' ')
        .filter(|&idx| idx > cut.len() / 2)
        .map(|idx| &cut[..idx])
        .unwrap_or(&cut);
    format!(
        "{}…",
        trimmed.trim_end_matches([' ', ',', ';', ':', '-', '–', '—'])
    )
}

/// Извлекает первое законченное предложение из текста, не ломаясь на номерах патчей (`26.24`)
/// и коротких сокращениях (`т.д.`, `e.g.`, `vs.`), и ограничивает длину по границе слова.
fn extract_first_sentence(raw: &str, max_chars: usize) -> String {
    let cleaned = raw
        .trim()
        .trim_start_matches(['•', '-', '–', '—', ' '])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    let chars: Vec<char> = cleaned.chars().collect();
    let len = chars.len();
    let mut sentence_end: Option<usize> = None;

    for i in 0..len {
        let ch = chars[i];
        if !matches!(ch, '.' | '!' | '?') {
            continue;
        }
        // Пропускаем числа с точкой вроде `26.24` или `1.5`
        if ch == '.'
            && i > 0
            && chars[i - 1].is_ascii_digit()
            && i + 1 < len
            && chars[i + 1].is_ascii_digit()
        {
            continue;
        }
        let at_end = i + 1 == len;
        let followed_by_space = i + 1 < len && chars[i + 1].is_whitespace();
        if !at_end && !followed_by_space {
            continue;
        }
        // Пропускаем короткие сокращения (`т.д.`, `e.g.`, `vs.`)
        if ch == '.' {
            let prefix_word: String = chars[..i]
                .iter()
                .rev()
                .take_while(|c| !c.is_whitespace())
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            let pw_lower = prefix_word.to_lowercase();
            if prefix_word.chars().count() <= 2
                || matches!(
                    pw_lower.as_str(),
                    "т.д" | "т.п" | "e.g" | "i.e" | "vs" | "dr" | "mr"
                )
            {
                continue;
            }
        }
        // Не останавливаемся на совсем коротком приветствии вроде `Привет!` если дальше есть текст
        if i + 1 < 28 && !at_end {
            continue;
        }
        sentence_end = Some(i + 1);
        break;
    }

    let candidate = match sentence_end {
        Some(end) => chars[..end].iter().collect::<String>(),
        None => cleaned,
    };

    clamp_at_word_boundary(candidate.trim(), max_chars)
}

fn unwrap_bold_subhead(line: &str) -> Option<&str> {
    let inner = line.trim().strip_prefix("**")?.strip_suffix("**")?.trim();
    if inner.is_empty()
        || inner.contains("**")
        || inner.chars().count() > 34
        || inner.ends_with(['.', '!', '?'])
    {
        return None;
    }
    Some(inner)
}

/// Строит детерминированную краткую выжимку (3–4 буллита) для длинных `/dev`-статей и патчноутов
/// без использования LLM: опирается на реальные заголовки `###`, списки правок и абзацы.
/// Возвращает `None`, если текст слишком короткий или из него не собирается качественная выжимка.
pub fn build_article_highlights(
    full_text: &str,
    article_title: &str,
    max_bullets: usize,
) -> Option<String> {
    const MIN_SUMMARY_SOURCE_CHARS: usize = 950;
    let limit = max_bullets.clamp(2, 6);

    if full_text.chars().count() < MIN_SUMMARY_SOURCE_CHARS {
        return None;
    }

    // Проход 1: структурные секции `### Заголовок` -> краткая суть раздела
    let mut sections: Vec<(Option<String>, Vec<&str>)> = Vec::new();
    let mut current_heading: Option<String> = None;
    let mut current_lines: Vec<&str> = Vec::new();

    for raw_line in full_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || is_summary_fluff_line(line) {
            continue;
        }
        if let Some(h) = line.strip_prefix("### ") {
            if current_heading.is_some() || !current_lines.is_empty() {
                sections.push((current_heading.take(), std::mem::take(&mut current_lines)));
            }
            let clean_h = h
                .trim()
                .trim_start_matches("**")
                .trim_end_matches("**")
                .trim_end_matches(':')
                .trim()
                .to_string();
            current_heading = Some(clean_h);
        } else {
            current_lines.push(line);
        }
    }
    if current_heading.is_some() || !current_lines.is_empty() {
        sections.push((current_heading, current_lines));
    }

    let mut section_bullets: Vec<String> = Vec::new();
    let mut seen_headings: Vec<String> = Vec::new();

    for (heading_opt, lines) in &sections {
        if section_bullets.len() >= limit {
            break;
        }
        let Some(heading) = heading_opt else {
            continue;
        };
        if is_wrapper_heading(heading, article_title) || lines.is_empty() {
            continue;
        }
        let h_key = heading.to_lowercase();
        if seen_headings.contains(&h_key) {
            continue;
        }

        // Если внутри секции перечислены подзаголовки сущностей (например, чемпионы/агенты `**Vayne**`)
        let mut subheads: Vec<&str> = Vec::new();
        for &l in lines {
            if let Some(sub) = unwrap_bold_subhead(l)
                && !subheads
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(sub))
            {
                subheads.push(sub);
            }
        }

        let summary_text = if subheads.len() >= 2 {
            let shown = subheads
                .iter()
                .take(5)
                .copied()
                .collect::<Vec<_>>()
                .join(", ");
            if subheads.len() > 5 {
                format!("{shown}…")
            } else {
                shown
            }
        } else {
            let Some(first_body) = lines
                .iter()
                .copied()
                .find(|l| unwrap_bold_subhead(l).is_none() && l.chars().count() >= 18)
                .or_else(|| lines.first().copied())
            else {
                continue;
            };
            let snippet = extract_first_sentence(first_body, 145);
            if snippet.is_empty() {
                continue;
            }
            snippet
        };

        let clean_heading = clamp_at_word_boundary(heading, 55);
        seen_headings.push(h_key);
        section_bullets.push(format!("• **{clean_heading}:** {summary_text}"));
    }

    if section_bullets.len() >= 2 {
        return Some(section_bullets.join("\n"));
    }

    // Проход 2: явный список буллитов `• ...` (если в тексте нет `###`-заголовков)
    let mut flat_bullets: Vec<String> = Vec::new();
    for raw_line in full_text.lines() {
        if flat_bullets.len() >= limit {
            break;
        }
        let line = raw_line.trim();
        if let Some(item) = line.strip_prefix("• ").or_else(|| line.strip_prefix("- "))
            && !is_summary_fluff_line(item)
            && item.chars().count() >= 18
        {
            let snippet = extract_first_sentence(item, 155);
            if !snippet.is_empty() && !flat_bullets.iter().any(|b| b == &snippet) {
                flat_bullets.push(snippet);
            }
        }
    }
    if flat_bullets.len() >= 3 {
        let formatted: Vec<String> = flat_bullets.into_iter().map(|b| format!("• {b}")).collect();
        return Some(formatted.join("\n"));
    }

    // Проход 3: длинный `/dev`-лонгрид без подзаголовков — первые предложения ключевых абзацев
    let mut para_bullets: Vec<String> = Vec::new();
    for raw_line in full_text.lines() {
        if para_bullets.len() >= limit {
            break;
        }
        let line = raw_line.trim();
        if line.starts_with("### ") || is_summary_fluff_line(line) || line.chars().count() < 45 {
            continue;
        }
        let snippet = extract_first_sentence(line, 160);
        if snippet.chars().count() >= 24 && !para_bullets.iter().any(|b| b == &snippet) {
            para_bullets.push(snippet);
        }
    }
    if para_bullets.len() >= 3 {
        let formatted: Vec<String> = para_bullets.into_iter().map(|b| format!("• {b}")).collect();
        return Some(formatted.join("\n"));
    }

    None
}

/// Преобразует BBCode-ссылки `[url=https://...]Текст[/url]` в Markdown-ссылки Discord.
fn convert_bbcode_urls(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(start) = rest.to_ascii_lowercase().find("[url=") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 5..];
        let Some(url_end) = after_open.find(']') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let raw_url = after_open[..url_end].trim().trim_matches('"');
        let after_bracket = &after_open[url_end + 1..];
        let Some(close_idx) = after_bracket.to_ascii_lowercase().find("[/url]") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let label = after_bracket[..close_idx].trim();
        let valid_url = (raw_url.starts_with("http://") || raw_url.starts_with("https://"))
            && !raw_url.chars().any(|c| c.is_whitespace() || c == ')');

        if valid_url && !label.is_empty() && label != raw_url {
            out.push(ESCAPED_LBRACKET_SENTINEL);
            out.push_str(label);
            out.push(ESCAPED_RBRACKET_SENTINEL);
            out.push_str(&format!("({raw_url})"));
        } else if !label.is_empty() {
            out.push_str(label);
        } else if valid_url {
            out.push_str(raw_url);
        }

        rest = &after_bracket[close_idx + 6..];
    }

    out.push_str(rest);
    out
}

/// Извлекает заголовок раздела из строки вида `[ General ]`, `**[ MAPS ]**` или короткого `**Заголовка**`.
fn extract_steam_heading(line: &str) -> Option<String> {
    if let Some(rest) = line.strip_prefix("### ") {
        let mut title = rest.trim();
        if let Some(unbolded) = title.strip_prefix("**").and_then(|s| s.strip_suffix("**"))
            && !unbolded.contains("**")
        {
            title = unbolded.trim();
        }
        if let Some(unbracketed) = title.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
            && !unbracketed.contains('[')
            && !unbracketed.contains(']')
        {
            title = unbracketed.trim();
        }
        let title = title.trim_end_matches(':').trim();
        if !title.is_empty() {
            return Some(title.to_string());
        }
        return None;
    }

    let unwrapped = line
        .strip_prefix("**")
        .and_then(|s| s.strip_suffix("**"))
        .filter(|inner| !inner.contains("**"))
        .map(str::trim);

    let candidate = unwrapped.unwrap_or(line).trim();

    // Valve-заголовки разделов в квадратных скобках: [ General ], [ MAPS ], [ Heroes ]
    if let Some(inner) = candidate
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
    {
        let title = inner.trim();
        if !title.is_empty()
            && title.chars().count() <= 60
            && !title.contains('[')
            && !title.contains(']')
            && !title.contains("://")
        {
            return Some(title.to_string());
        }
    }

    // Короткие отдельные жирные заголовки (в том числе из [h1]/[h2]/[h3] после extract_steam_news_content)
    if let Some(bold_inner) = unwrapped {
        let title = bold_inner.trim_end_matches(':').trim();
        let len = title.chars().count();
        if (2..=55).contains(&len)
            && !bold_inner.ends_with('.')
            && !bold_inner.ends_with('!')
            && !bold_inner.ends_with('?')
            && !bold_inner.contains(": ")
            && !bold_inner.contains("://")
        {
            return Some(title.to_string());
        }
    }

    None
}

/// Разбивает пункт патчноута вида `Unstable Rift: ...` на короткий префикс и остаток текста.
fn split_patch_lead_in(text: &str) -> Option<(&str, &str)> {
    let (label, rest) = text.split_once(": ")?;
    let label = label.trim();
    let rest = rest.trim();
    let label_chars = label.chars().count();
    let word_count = label.split_whitespace().count();

    if (2..=36).contains(&label_chars)
        && (1..=4).contains(&word_count)
        && rest.chars().count() >= 3
        && !label.chars().next().is_some_and(|c| c.is_ascii_digit())
        && !label.contains('*')
        && !label.contains('[')
        && !label.contains(']')
        && !label.contains('(')
        && !label.contains(')')
        && !label.contains('/')
        && !label.to_ascii_lowercase().contains("http")
    {
        Some((label, rest))
    } else {
        None
    }
}

/// Выделяет жирным короткий префикс до двоеточия в пункте патчноута (например, `Unstable Rift: ...`).
fn bold_patch_lead_in(text: &str) -> String {
    match split_patch_lead_in(text) {
        Some((label, rest)) => format!("**{label}:** {rest}"),
        None => text.to_string(),
    }
}

enum ParsedSteamLine {
    SectionHeading(String),
    Bullet { label: Option<String>, body: String },
    SubBullet(String),
    Plain(String),
}

enum RenderedSteamLine {
    Blank,
    SectionHeading(String),
    GroupHeading(String),
    Text(String),
}

impl RenderedSteamLine {
    fn as_str(&self) -> &str {
        match self {
            Self::Blank => "",
            Self::SectionHeading(s) | Self::GroupHeading(s) | Self::Text(s) => s.as_str(),
        }
    }

    fn is_trailing_orphan(&self) -> bool {
        matches!(
            self,
            Self::Blank | Self::SectionHeading(_) | Self::GroupHeading(_)
        )
    }
}

fn decode_numeric_entities(input: &str) -> String {
    if !input.contains("&#") {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find("&#") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 2..];
        if let Some(semi) = after.find(';').filter(|&idx| idx > 0 && idx <= 8) {
            let num_str = &after[..semi];
            let parsed = if let Some(hex) = num_str
                .strip_prefix('x')
                .or_else(|| num_str.strip_prefix('X'))
            {
                u32::from_str_radix(hex, 16).ok()
            } else {
                num_str.parse::<u32>().ok()
            };
            if let Some(ch) = parsed.and_then(char::from_u32) {
                match ch {
                    '\u{2018}' | '\u{2019}' => out.push('\''),
                    '\u{201C}' | '\u{201D}' => out.push('"'),
                    '\u{2013}' | '\u{2014}' => out.push('-'),
                    '\u{00A0}' => out.push(' '),
                    c => out.push(c),
                }
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push_str("&#");
        rest = after;
    }
    out.push_str(rest);
    out
}

fn decode_html_entities(input: &str) -> String {
    // Сначала декодируем числовые сущности, затем именованные (и &amp; последним),
    // чтобы не допускать двойного анэскейпа вида &amp;#8217; -> ’
    let numeric = decode_numeric_entities(input);
    numeric
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&ldquo;", "\"")
        .replace("&rdquo;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&rsquo;", "'")
        .replace("&lsquo;", "'")
        .replace("&ndash;", "-")
        .replace("&mdash;", "-")
        .replace("&hellip;", "…")
        .replace("&#10;", "\n")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Форматирует текст новостей Steam и Deadlock RSS в аккуратный Discord Markdown:
/// - `[ General ]` / `[ MAPS ]` / `[h1..h3]` -> заголовки `### Раздел` с пустой строкой сверху;
/// - списки `[*]` / `<li>` / `- ` / `-- ` -> нативные списки Discord `- ` и вложенные `  - `;
/// - 2+ подряд идущих пункта с одинаковым префиксом (`Apollo:`, `Baba:`) группируются под `**Имя**`;
/// - одиночные префиксы (`Unstable Rift:`) выделяются жирным внутри пункта;
/// - при обрезке по `max_chars` не оставляет «висячих» заголовков разделов и групп без пунктов.
pub fn format_steam_news_text(raw: &str, max_chars: usize) -> String {
    let pre = raw
        .replace(r"\[", &ESCAPED_LBRACKET_SENTINEL.to_string())
        .replace(r"\]", &ESCAPED_RBRACKET_SENTINEL.to_string());
    let pre = convert_bbcode_urls(&pre)
        .replace("[p]", "\n")
        .replace("[/p]", "\n")
        .replace("[P]", "\n")
        .replace("[/P]", "\n")
        .replace("[list]", "\n")
        .replace("[/list]", "\n")
        .replace("[LIST]", "\n")
        .replace("[/LIST]", "\n")
        .replace("[olist]", "\n")
        .replace("[/olist]", "\n")
        .replace("[hr]", "\n")
        .replace("[/hr]", "\n")
        .replace("[*]", "\n- ")
        .replace("[h1]", "\n### ")
        .replace("[/h1]", "\n")
        .replace("[h2]", "\n### ")
        .replace("[/h2]", "\n")
        .replace("[h3]", "\n### ")
        .replace("[/h3]", "\n")
        .replace("[H1]", "\n### ")
        .replace("[/H1]", "\n")
        .replace("[H2]", "\n### ")
        .replace("[/H2]", "\n")
        .replace("[H3]", "\n### ")
        .replace("[/H3]", "\n")
        .replace("[b]", "**")
        .replace("[/b]", "**")
        .replace("[B]", "**")
        .replace("[/B]", "**")
        .replace("[i]", "*")
        .replace("[/i]", "*")
        .replace("[I]", "*")
        .replace("[/I]", "*")
        .replace("[strike]", "~~")
        .replace("[/strike]", "~~")
        .replace("<h1>", "\n### ")
        .replace("</h1>", "\n")
        .replace("<h2>", "\n### ")
        .replace("</h2>", "\n")
        .replace("<h3>", "\n### ")
        .replace("</h3>", "\n")
        .replace("<b>", "**")
        .replace("</b>", "**")
        .replace("<strong>", "**")
        .replace("</strong>", "**")
        .replace("<i>", "*")
        .replace("</i>", "*")
        .replace("<em>", "*")
        .replace("</em>", "*")
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</p>", "\n\n")
        .replace("</div>", "\n")
        .replace("</li>", "\n")
        .replace("<li>", "\n- ");

    let stripped = strip_markup(&pre, true)
        .replace(ESCAPED_LBRACKET_SENTINEL, "[")
        .replace(ESCAPED_RBRACKET_SENTINEL, "]");
    let decoded = decode_html_entities(&stripped);

    let mut parsed: Vec<ParsedSteamLine> = Vec::new();
    for raw_line in decoded.lines() {
        let cleaned = raw_line
            .replace("****", "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let trimmed = cleaned.trim();
        if trimmed.is_empty() || trimmed == "**" || trimmed == "*" || trimmed == "-" {
            continue;
        }

        if let Some(heading) = extract_steam_heading(trimmed) {
            parsed.push(ParsedSteamLine::SectionHeading(heading));
            continue;
        }

        if let Some(rest) = trimmed
            .strip_prefix("-- ")
            .or_else(|| trimmed.strip_prefix("- -- "))
            .or_else(|| trimmed.strip_prefix("◦ "))
        {
            let rest = rest.trim();
            if !rest.is_empty() {
                parsed.push(ParsedSteamLine::SubBullet(bold_patch_lead_in(rest)));
            }
            continue;
        }

        if let Some(rest) = trimmed
            .strip_prefix("- - ")
            .or_else(|| trimmed.strip_prefix("- – "))
            .or_else(|| trimmed.strip_prefix("- — "))
            .or_else(|| trimmed.strip_prefix("• - "))
            .or_else(|| trimmed.strip_prefix("• – "))
            .or_else(|| trimmed.strip_prefix("• — "))
            .or_else(|| trimmed.strip_prefix("• "))
            .or_else(|| trimmed.strip_prefix("- "))
            .or_else(|| trimmed.strip_prefix("– "))
            .or_else(|| trimmed.strip_prefix("— "))
        {
            let rest = rest.trim();
            if !rest.is_empty() {
                let (label, body) = match split_patch_lead_in(rest) {
                    Some((lbl, b)) => (Some(lbl.to_string()), b.to_string()),
                    None => (None, rest.to_string()),
                };
                parsed.push(ParsedSteamLine::Bullet { label, body });
            }
            continue;
        }

        parsed.push(ParsedSteamLine::Plain(trimmed.to_string()));
    }

    let mut rendered: Vec<RenderedSteamLine> = Vec::new();
    let mut idx = 0usize;
    let mut prev_was_group = false;

    while idx < parsed.len() {
        match &parsed[idx] {
            ParsedSteamLine::SectionHeading(heading) => {
                if !rendered.is_empty()
                    && !matches!(rendered.last(), Some(RenderedSteamLine::Blank))
                {
                    rendered.push(RenderedSteamLine::Blank);
                }
                rendered.push(RenderedSteamLine::SectionHeading(format!("### {heading}")));
                prev_was_group = false;
                idx += 1;
            }
            ParsedSteamLine::Bullet {
                label: Some(group_label),
                ..
            } => {
                let mut end = idx;
                let mut primary_count = 0usize;
                while end < parsed.len() {
                    match &parsed[end] {
                        ParsedSteamLine::Bullet {
                            label: Some(lbl), ..
                        } if lbl == group_label => {
                            primary_count += 1;
                            end += 1;
                        }
                        ParsedSteamLine::SubBullet(_) if primary_count > 0 => {
                            end += 1;
                        }
                        _ => break,
                    }
                }

                if primary_count >= 2 {
                    if let Some(last) = rendered.last()
                        && !matches!(
                            last,
                            RenderedSteamLine::Blank | RenderedSteamLine::SectionHeading(_)
                        )
                    {
                        rendered.push(RenderedSteamLine::Blank);
                    }
                    rendered.push(RenderedSteamLine::GroupHeading(format!(
                        "**{group_label}**"
                    )));
                    for item in &parsed[idx..end] {
                        match item {
                            ParsedSteamLine::Bullet { body, .. } => {
                                rendered.push(RenderedSteamLine::Text(format!("- {body}")));
                            }
                            ParsedSteamLine::SubBullet(sub) => {
                                rendered.push(RenderedSteamLine::Text(format!("  - {sub}")));
                            }
                            _ => {}
                        }
                    }
                    prev_was_group = true;
                    idx = end;
                } else {
                    if prev_was_group && !matches!(rendered.last(), Some(RenderedSteamLine::Blank))
                    {
                        rendered.push(RenderedSteamLine::Blank);
                    }
                    if let ParsedSteamLine::Bullet {
                        label: Some(lbl),
                        body,
                    } = &parsed[idx]
                    {
                        rendered.push(RenderedSteamLine::Text(format!("- **{lbl}:** {body}")));
                    }
                    prev_was_group = false;
                    idx += 1;
                }
            }
            ParsedSteamLine::Bullet { label: None, body } => {
                if prev_was_group && !matches!(rendered.last(), Some(RenderedSteamLine::Blank)) {
                    rendered.push(RenderedSteamLine::Blank);
                }
                rendered.push(RenderedSteamLine::Text(format!("- {body}")));
                prev_was_group = false;
                idx += 1;
            }
            ParsedSteamLine::SubBullet(sub) => {
                rendered.push(RenderedSteamLine::Text(format!("  - {sub}")));
                idx += 1;
            }
            ParsedSteamLine::Plain(line) => {
                if prev_was_group && !matches!(rendered.last(), Some(RenderedSteamLine::Blank)) {
                    rendered.push(RenderedSteamLine::Blank);
                }
                rendered.push(RenderedSteamLine::Text(line.clone()));
                prev_was_group = false;
                idx += 1;
            }
        }
    }

    let joined: String = rendered
        .iter()
        .map(RenderedSteamLine::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    if joined.chars().count() <= max_chars {
        return joined;
    }
    if max_chars == 0 {
        return String::new();
    }
    if max_chars == 1 {
        return "…".to_string();
    }

    let line_budget = max_chars.saturating_sub(2);
    let mut kept: Vec<&RenderedSteamLine> = Vec::new();
    let mut kept_chars = 0usize;
    for line in &rendered {
        let line_len = line.as_str().chars().count();
        let next_len = if kept.is_empty() {
            line_len
        } else {
            kept_chars + 1 + line_len
        };
        if next_len > line_budget {
            break;
        }
        if !kept.is_empty() {
            kept_chars += 1;
        }
        kept.push(line);
        kept_chars += line_len;
    }

    // Не оставляем висячий заголовок раздела/группы или пустую строку перед многоточием
    while kept.last().is_some_and(|l| l.is_trailing_orphan()) {
        kept.pop();
    }

    if !kept.is_empty() {
        let body = kept
            .iter()
            .map(|l| l.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        format!("{body}\n…")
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

    #[test]
    fn format_steam_news_formats_sections_bullets_and_lead_ins() {
        let raw = r#"
[p]- For one day a year, the people of New York gather.[/p]
[p][b]\[ General ][/b][/p]
[list]
[*]Hero base health reduced by 8%.
[*]Unstable Rift: Trailing bonuses now reach their max at 20% deficit.
[*]-- Note: Audio tracks are 6s and 9s.
[/list]
[p]\[ MAPS ][/p]
[p]- Ancient: Fixed a gap near mid. See [url=https://example.com/patch]full notes[/url].[/p]
"#;
        let (extracted, _) = extract_steam_news_content(raw);
        let formatted = format_steam_news_text(&extracted, 1400);

        let expected = [
            "- For one day a year, the people of New York gather.",
            "",
            "### General",
            "- Hero base health reduced by 8%.",
            "- **Unstable Rift:** Trailing bonuses now reach their max at 20% deficit.",
            "  - **Note:** Audio tracks are 6s and 9s.",
            "",
            "### MAPS",
            "- **Ancient:** Fixed a gap near mid. See [full notes](https://example.com/patch).",
        ]
        .join("\n");

        assert_eq!(formatted, expected);
    }

    #[test]
    fn format_steam_news_drops_orphan_heading_on_truncation() {
        let raw = "[p]\\[ General ][/p][p]- First change[/p][p]\\[ Heroes ][/p][p]- Very long hero description that will not fit into the tight budget[/p]";
        let (extracted, _) = extract_steam_news_content(raw);
        let formatted = format_steam_news_text(&extracted, 45);
        assert!(formatted.chars().count() <= 45, "{formatted:?}");
        assert!(!formatted.contains("### Heroes"), "{formatted:?}");
        assert!(formatted.ends_with("\n…"), "{formatted:?}");
    }

    #[test]
    fn format_steam_news_preserves_inequality_and_decodes_entities() {
        let raw = "Damage if HP < 50% &amp; armor &gt; 10 reduced.";
        let formatted = format_steam_news_text(raw, 200);
        assert_eq!(formatted, "Damage if HP < 50% & armor > 10 reduced.");
    }

    #[test]
    fn strip_trailing_ellipsis_line_works() {
        let (clean, truncated) = strip_trailing_ellipsis_line("- Line 1\n- Line 2\n…");
        assert!(truncated);
        assert_eq!(clean, "- Line 1\n- Line 2");

        let (plain, truncated2) = strip_trailing_ellipsis_line("- Line 1");
        assert!(!truncated2);
        assert_eq!(plain, "- Line 1");
    }

    #[test]
    fn format_steam_news_groups_consecutive_hero_prefixes() {
        let raw = r#"
[list]
[*]Apollo: Riposte - Now procs on melee hits
[*]Apollo: Riposte - Cooldown reduced from 22s to 20s
[*]Mirage: Solo adjustment
[*]Baba: Base bullet resistance increased from -7% to -4%
[*]Baba: Threadsap - Cooldown reduced from 28s to 26s
[*]-- Note: Applies at all ranks
[/list]
"#;
        let (extracted, _) = extract_steam_news_content(raw);
        let formatted = format_steam_news_text(&extracted, 1400);

        let expected = [
            "**Apollo**",
            "- Riposte - Now procs on melee hits",
            "- Riposte - Cooldown reduced from 22s to 20s",
            "",
            "- **Mirage:** Solo adjustment",
            "",
            "**Baba**",
            "- Base bullet resistance increased from -7% to -4%",
            "- Threadsap - Cooldown reduced from 28s to 26s",
            "  - **Note:** Applies at all ranks",
        ]
        .join("\n");

        assert_eq!(formatted, expected);
    }

    #[test]
    fn format_steam_news_drops_orphan_group_heading_on_truncation() {
        let raw = r#"
- Apollo: Change one
- Apollo: Change two
- Baba: Very long description that will not fit into the budget
- Baba: Second change
"#;
        // "**Apollo**\n- Change one\n- Change two" = 10 + 1 + 12 + 1 + 12 = 36 chars.
        // + "\n\n**Baba**" = 46 chars. Budget 52 fits "**Baba**" (46 <= 50), but NOT Baba's first bullet (46 + 1 + 57 = 104).
        let formatted = format_steam_news_text(raw, 52);
        assert!(formatted.chars().count() <= 52, "{formatted:?}");
        assert!(!formatted.contains("**Baba**"), "{formatted:?}");
        assert!(formatted.ends_with("\n…"), "{formatted:?}");
    }

    #[test]
    fn is_ui_boilerplate_filters_en_and_ru_riot_signin_notices() {
        assert!(is_ui_boilerplate(
            "Can’t remember your username or password? Visit our Sign-In Help page."
        ));
        assert!(is_ui_boilerplate("Can't sign in? Check your Riot Account."));
        assert!(is_ui_boilerplate(
            "Не помните своё имя пользователя или пароль?"
        ));
        assert!(is_ui_boilerplate("ПОГАСИТЬ КОД"));
        assert!(is_ui_boilerplate("Redeem Code ↗"));
        assert!(!is_ui_boilerplate(
            "Happy holidays, gamers! Welcome to the final patch of 2026!"
        ));
    }

    #[test]
    fn clean_rich_text_separates_headings_and_strips_cta_buttons() {
        let html = r#"
            <h2>ТРЕЙЛЕР &quot;OPERATION NIGHTFALL&quot; // СМОТРИТЕ И ПОЛУЧАЙТЕ НАГРАДЫ</h2><p>Смотрите официальный трейлер &quot;OPERATION NIGHTFALL&quot; &ndash; 24-минутного анимационного короткометражного фильма VALORANT.</p>
            <h3>ПОЛУЧИТЕ КАРТОЧКУ ИГРОКА &quot;НОЧНАЯ ПОЕЗДКА&quot;</h3><p>Ваш код: CC-NEVER-SLEEP-AGAIN</p>
            <p><a href="https://shop.riotgames.com/redeem">ПОГАСИТЬ КОД</a></p>
            <button>ИГРАТЬ БЕСПЛАТНО</button>
        "#;

        let cleaned = clean_rich_text(html, 900, false, true);
        assert!(
            cleaned.contains(
                "### ТРЕЙЛЕР \"OPERATION NIGHTFALL\" // СМОТРИТЕ И ПОЛУЧАЙТЕ НАГРАДЫ\nСмотрите официальный трейлер"
            ),
            "{cleaned}"
        );
        assert!(
            cleaned.contains(
                "### ПОЛУЧИТЕ КАРТОЧКУ ИГРОКА \"НОЧНАЯ ПОЕЗДКА\"\nВаш код: CC-NEVER-SLEEP-AGAIN"
            ),
            "{cleaned}"
        );
        assert!(!cleaned.contains("ПОГАСИТЬ КОД"), "{cleaned}");
        assert!(!cleaned.contains("ИГРАТЬ БЕСПЛАТНО"), "{cleaned}");
    }

    #[test]
    fn build_article_highlights_extracts_sections_and_subheads_for_long_patches() {
        let filler =
            "Дополнительные детали правок и объяснения разработчиков для контекста обновления. "
                .repeat(14);
        let full = format!(
            "Happy holidays, gamers! {filler}\n\
            Austin \"Riot wroadie\" Wright\n\
            ### Patch Highlights\n\
            ### Champions\n\
            **Vayne**\n\
            Base AD increased from 60 to 62.\n\
            **Ahri**\n\
            Q mana cost reduced across all ranks.\n\
            **Jinx**\n\
            Attack speed growth adjusted.\n\
            ### Ranked Regalia\n\
            Loading screen crests now update dynamically after each split milestone. Additional details follow in the breakdown.\n\
            ### Min Spec Update\n\
            Minimum system requirements are updating next year for smoother performance across older GPUs.\n\
            ### Bugfixes\n\
            Fixed a rare crash when reconnecting during Clash lock-in."
        );

        let summary = build_article_highlights(&full, "Patch 26.24 Notes", 4).unwrap();
        let bullets: Vec<&str> = summary.lines().collect();
        assert_eq!(bullets.len(), 4, "{summary}");
        assert!(
            bullets[0].contains("**Champions:** Vayne, Ahri, Jinx"),
            "{summary}"
        );
        assert!(
            bullets[1].contains("**Ranked Regalia:** Loading screen crests now update dynamically"),
            "{summary}"
        );
        assert!(bullets[2].contains("**Min Spec Update:**"), "{summary}");
        assert!(bullets[3].contains("**Bugfixes:**"), "{summary}");
        assert!(!summary.contains("Riot wroadie"), "{summary}");
    }

    #[test]
    fn build_article_highlights_handles_long_dev_essay_and_skips_short_posts() {
        let short = "### Quick Update\nShort announcement under 200 characters.";
        assert!(build_article_highlights(short, "Quick Update", 4).is_none());

        let long_essay = [
            "We are reworking matchmaking queues in version 26.24 to cut average wait times by 25% across Emerald and Diamond. Extra explanation padding to make the dev blog realistic and sufficiently detailed for summarization.",
            "Champion mastery milestones will now unlock seasonal borders directly on the loading screen without extra blue essence costs. More design reasoning follows in this paragraph to simulate a real Riot dev blog post.",
            "Anti-smurf detection receives a new behavioral signal that flags account sharing within five ranked games. Additional telemetry details explain how false positives are audited every patch cycle.",
            "Clash tournaments move to a bi-weekly cadence starting next split so teams can plan rosters ahead of time. More schedule details and trophy rewards are listed at the end of the post.",
            "Behavioral honour rewards are also moving to a unified track so consistent sportsmanship unlocks seasonal skins and recall animations automatically across every queue. Full reward tables and regional rollout dates will be shared before the next split begins.",
        ]
        .join("\n");
        assert!(long_essay.chars().count() >= 950);

        let summary = build_article_highlights(&long_essay, "/dev: Matchmaking Update", 4).unwrap();
        let bullets: Vec<&str> = summary.lines().collect();
        assert_eq!(bullets.len(), 4, "{summary}");
        assert!(
            bullets[0].contains("26.24"),
            "Must not break on version dot: {summary}"
        );
        assert!(
            bullets[1].starts_with("• Champion mastery milestones"),
            "{summary}"
        );
        assert!(
            bullets[2].starts_with("• Anti-smurf detection"),
            "{summary}"
        );
        assert!(bullets[3].starts_with("• Clash tournaments"), "{summary}");
    }

    #[test]
    fn decode_html_entities_handles_numeric_entities_and_unclosed_button() {
        let html = "<p>Don&#8217;t miss Patch&#x2013;26.24</p><button>Broken<p>Still visible</p>";
        let cleaned = clean_rich_text(html, 500, false, false);
        assert!(cleaned.contains("Don't miss Patch-26.24"), "{cleaned}");
        assert!(cleaned.contains("Still visible"), "{cleaned}");
    }
}
