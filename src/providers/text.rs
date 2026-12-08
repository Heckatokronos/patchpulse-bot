pub fn is_ui_boilerplate(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("не помните свое имя пользователя")
        || lower.contains("помощи при входе в учетную запись")
        || lower.contains("can't sign in")
        || lower.contains("учетную запись riot")
        || lower.contains("политика конфиденциальности")
        || lower.contains("условия оказания услуг")
}

pub fn clean_rich_text(raw: &str, max_chars: usize, strip_bbcode: bool, filter_boilerplate: bool) -> String {
    let pre = raw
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

    let mut stripped = String::with_capacity(pre.len());
    let mut in_tag = false;
    let mut in_bbcode = false;

    for ch in pre.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            '[' if strip_bbcode => in_bbcode = true,
            ']' if strip_bbcode => in_bbcode = false,
            _ if !in_tag && !in_bbcode => stripped.push(ch),
            _ => {}
        }
    }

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

    let mut cut = String::new();
    for line in &lines {
        let next_len = if cut.is_empty() {
            line.chars().count()
        } else {
            cut.chars().count() + 1 + line.chars().count()
        };
        if next_len > max_chars {
            break;
        }
        if !cut.is_empty() {
            cut.push('\n');
        }
        cut.push_str(line);
    }

    if !cut.is_empty() {
        format!("{cut}\n…")
    } else {
        let truncated: String = joined.chars().take(max_chars).collect();
        let trimmed = truncated
            .rfind(' ')
            .map(|idx| &truncated[..idx])
            .unwrap_or(&truncated);
        format!("{}…", trimmed.trim_end())
    }
}
