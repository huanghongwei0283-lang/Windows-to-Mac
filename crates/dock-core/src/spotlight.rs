#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemCommand {
    LockScreen,
    ShowDesktop,
    MissionControl,
    ToggleTaskbar,
    ToggleDesktopIcons,
    ToggleWidget,
    ReloadConfig,
    OpenSettings,
    ExitSilkDock,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpotlightAction {
    Launch {
        target: String,
        args: Option<String>,
    },
    FocusWindow {
        hwnd: usize,
    },
    CopyText(String),
    Command(SystemCommand),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotlightSourceItem {
    pub title: String,
    pub subtitle: String,
    pub action: SpotlightAction,
}

pub fn builtin_commands() -> Vec<SpotlightSourceItem> {
    vec![
        SpotlightSourceItem {
            title: "锁定屏幕".to_string(),
            subtitle: "Lock Screen · 系统命令".to_string(),
            action: SpotlightAction::Command(SystemCommand::LockScreen),
        },
        SpotlightSourceItem {
            title: "显示桌面".to_string(),
            subtitle: "Show Desktop (Win + D)".to_string(),
            action: SpotlightAction::Command(SystemCommand::ShowDesktop),
        },
        SpotlightSourceItem {
            title: "调度中心 / 多任务视图".to_string(),
            subtitle: "Mission Control / Task View (Win + Tab)".to_string(),
            action: SpotlightAction::Command(SystemCommand::MissionControl),
        },
        SpotlightSourceItem {
            title: "切换 Windows 原生任务栏".to_string(),
            subtitle: "Toggle Native Taskbar (Ctrl+Alt+Shift+T)".to_string(),
            action: SpotlightAction::Command(SystemCommand::ToggleTaskbar),
        },
        SpotlightSourceItem {
            title: "显示 / 隐藏桌面图标".to_string(),
            subtitle: "Toggle Desktop Icons · 桌面美化".to_string(),
            action: SpotlightAction::Command(SystemCommand::ToggleDesktopIcons),
        },
        SpotlightSourceItem {
            title: "显示 / 隐藏桌面时钟日历组件".to_string(),
            subtitle: "Toggle Glass Clock & Calendar Widget".to_string(),
            action: SpotlightAction::Command(SystemCommand::ToggleWidget),
        },
        SpotlightSourceItem {
            title: "重新加载配置文件".to_string(),
            subtitle: "Reload config.toml".to_string(),
            action: SpotlightAction::Command(SystemCommand::ReloadConfig),
        },
        SpotlightSourceItem {
            title: "打开 Windows 系统设置".to_string(),
            subtitle: "Settings (Win + I)".to_string(),
            action: SpotlightAction::Command(SystemCommand::OpenSettings),
        },
        SpotlightSourceItem {
            title: "退出 SilkDock".to_string(),
            subtitle: "Quit and restore taskbar & desktop".to_string(),
            action: SpotlightAction::Command(SystemCommand::ExitSilkDock),
        },
    ]
}

/// Evaluates simple arithmetic expressions (`+ - * / % ^` and parentheses).
/// Rejects plain numbers without any operator so searching "360" still finds apps.
pub fn eval_math_expr(input: &str) -> Option<f64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let expr = trimmed.strip_prefix('=').unwrap_or(trimmed).trim();
    if expr.is_empty() {
        return None;
    }
    let has_operator = expr
        .chars()
        .any(|c| matches!(c, '+' | '-' | '*' | '/' | '%' | '^' | '(' | ')'));
    if !has_operator {
        return None;
    }

    let mut parser = MathParser::new(expr);
    let value = parser.parse_expr()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() || !value.is_finite() {
        return None;
    }
    Some(value)
}

pub fn format_math_result(value: f64) -> String {
    if !value.is_finite() {
        return String::new();
    }
    if value.abs() < 1e15 && (value - value.round()).abs() < 1e-10 {
        return format!("{}", value.round() as i64);
    }
    let s = format!("{value:.8}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

struct MathParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> MathParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut lhs = self.parse_term()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'+') => {
                    self.pos += 1;
                    lhs += self.parse_term()?;
                }
                Some(b'-') => {
                    self.pos += 1;
                    lhs -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut lhs = self.parse_power()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    lhs *= self.parse_power()?;
                }
                Some(b'/') => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs.abs() < 1e-15 {
                        return None;
                    }
                    lhs /= rhs;
                }
                Some(b'%') => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs.abs() < 1e-15 {
                        return None;
                    }
                    lhs %= rhs;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_unary()?;
        self.skip_ws();
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp = self.parse_power()?;
            let result = base.powf(exp);
            return result.is_finite().then_some(result);
        }
        Some(base)
    }

    fn parse_unary(&mut self) -> Option<f64> {
        self.skip_ws();
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary()
            }
            Some(b'-') => {
                self.pos += 1;
                Some(-self.parse_unary()?)
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        self.skip_ws();
        if self.peek() == Some(b'(') {
            self.pos += 1;
            let val = self.parse_expr()?;
            self.skip_ws();
            if self.peek() != Some(b')') {
                return None;
            }
            self.pos += 1;
            return Some(val);
        }
        self.parse_number()
    }

    fn parse_number(&mut self) -> Option<f64> {
        let start = self.pos;
        let mut saw_digit = false;
        let mut saw_dot = false;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                saw_digit = true;
                self.pos += 1;
            } else if b == b'.' && !saw_dot {
                saw_dot = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        if !saw_digit {
            return None;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        s.parse::<f64>().ok()
    }
}

pub fn search_spotlight(
    query: &str,
    items: &[SpotlightSourceItem],
    max_results: usize,
) -> Vec<SpotlightSourceItem> {
    if max_results == 0 {
        return Vec::new();
    }
    let trimmed = query.trim();
    let mut results = Vec::with_capacity(max_results);

    if trimmed.is_empty() {
        for item in items.iter().take(max_results) {
            results.push(item.clone());
        }
        return results;
    }

    if let Some(val) = eval_math_expr(trimmed) {
        let formatted = format_math_result(val);
        if !formatted.is_empty() {
            results.push(SpotlightSourceItem {
                title: format!("= {formatted}"),
                subtitle: format!("{trimmed} · 按 Enter 复制结果到剪贴板"),
                action: SpotlightAction::CopyText(formatted),
            });
        }
    }

    let q_lower = trimmed.to_lowercase();
    let mut scored: Vec<(i32, &SpotlightSourceItem)> = Vec::new();
    for item in items {
        let title_score = fuzzy_score(&q_lower, &item.title.to_lowercase()).map(|s| s + 20);
        let sub_score = fuzzy_score(&q_lower, &item.subtitle.to_lowercase());
        if let Some(best) = title_score.into_iter().chain(sub_score).max() {
            scored.push((best, item));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.len().cmp(&b.1.title.len())));
    for (_, item) in scored {
        if results.len() >= max_results {
            break;
        }
        results.push(item.clone());
    }

    results
}

fn fuzzy_score(query: &str, target: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    if target == query {
        return Some(1000);
    }
    if target.starts_with(query) {
        return Some(850 - (target.len() as i32 - query.len() as i32).min(150));
    }
    if let Some(pos) = target.find(query) {
        let is_boundary = pos == 0
            || target[..pos]
                .chars()
                .next_back()
                .is_some_and(|c| matches!(c, ' ' | '-' | '_' | '/' | '·'));
        let bonus = if is_boundary { 220 } else { 0 };
        return Some(520 + bonus - (pos as i32).min(120));
    }

    // Subsequence match.
    let mut t_chars = target.char_indices();
    let mut score = 120_i32;
    let mut last_match_byte: Option<usize> = None;
    for qc in query.chars() {
        let found = t_chars.find(|(_, tc)| *tc == qc)?;
        if let Some(prev) = last_match_byte {
            if found.0 == prev + 1 {
                score += 18;
            }
        } else if found.0 == 0 {
            score += 24;
        }
        last_match_byte = Some(found.0);
        score += 8;
    }
    Some(score - (target.len() as i32 / 4).min(60))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_evaluator_handles_precedence_and_errors() {
        assert_eq!(eval_math_expr("2 + 3 * 4"), Some(14.0));
        assert_eq!(eval_math_expr("(2 + 3) * 4"), Some(20.0));
        assert_eq!(eval_math_expr("2^10"), Some(1024.0));
        assert_eq!(eval_math_expr("= -5 + 12.5"), Some(7.5));
        assert_eq!(format_math_result(14.0), "14");
        assert_eq!(format_math_result(2.500), "2.5");
        assert_eq!(eval_math_expr("10 / 0"), None);
        assert_eq!(eval_math_expr("360"), None); // plain number must not hijack app search
        assert_eq!(eval_math_expr("hello"), None);
    }

    #[test]
    fn spotlight_search_ranks_prefix_and_includes_math_and_chinese_commands() {
        let mut items = vec![
            SpotlightSourceItem {
                title: "My Chrome Helper".into(),
                subtitle: "App".into(),
                action: SpotlightAction::Launch {
                    target: "helper.exe".into(),
                    args: None,
                },
            },
            SpotlightSourceItem {
                title: "Google Chrome".into(),
                subtitle: "Browser".into(),
                action: SpotlightAction::Launch {
                    target: "chrome.exe".into(),
                    args: None,
                },
            },
            SpotlightSourceItem {
                title: "Chrome".into(),
                subtitle: "Browser".into(),
                action: SpotlightAction::Launch {
                    target: "chrome.exe".into(),
                    args: None,
                },
            },
        ];
        items.extend(builtin_commands());

        let res = search_spotlight("chr", &items, 5);
        assert_eq!(res[0].title, "Chrome");

        let math = search_spotlight("12*8", &items, 5);
        assert_eq!(math[0].action, SpotlightAction::CopyText("96".into()));

        let zh = search_spotlight("锁屏", &items, 5);
        assert!(
            zh.iter()
                .any(|i| i.action == SpotlightAction::Command(SystemCommand::LockScreen))
        );
    }
}
