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
    let lower = text.to_lowercase().replace(['’', '‘', '`'], "'");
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
        if let Some(unbolded) = title.strip_prefix("**").and_then(|s| s.strip_suffix("**")) {
            if !unbolded.contains("**") {
                title = unbolded.trim();
            }
        }
        if let Some(unbracketed) = title.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if !unbracketed.contains('[') && !unbracketed.contains(']') {
                title = unbracketed.trim();
            }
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

fn decode_html_entities(input: &str) -> String {
    input
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&ldquo;", "\"")
        .replace("&rdquo;", "\"")
        .replace("&#39;", "'")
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
                    if let Some(last) = rendered.last() {
                        if !matches!(
                            last,
                            RenderedSteamLine::Blank | RenderedSteamLine::SectionHeading(_)
                        ) {
                            rendered.push(RenderedSteamLine::Blank);
                        }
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
        assert!(!is_ui_boilerplate(
            "Happy holidays, gamers! Welcome to the final patch of 2026!"
        ));
    }
}
