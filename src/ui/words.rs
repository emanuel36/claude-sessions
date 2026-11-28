//! Words, numbers, bars and styles the sidebar and the landing page share.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::ui::line::{cell_len, cells, push, start, width_of, ELBOW, INDENT};

/// While a session works the screen redraws `FPS` times a second, a spinner frame each time.
pub const FPS: u32 = 8;
/// Fixed English names, not the locale's, so the screens read the same everywhere.
pub const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
/// Fixed English month names.
pub const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// The three rows of Claude's mascot.
pub const MASCOT_ROWS: [&str; 3] = [" ▐▛███▜▌", "▝▜█████▛▘", "  ▘▘ ▝▝  "];

/// Quota bars turn yellow from this percentage.
const AMBER: f64 = 70.0;
/// Quota bars turn red from this percentage.
const RED: f64 = 85.0;

// Colours by name: ANSI numbers, so they follow the terminal palette.

/// Plain text in the terminal's own colours.
pub const INK: Style = Style::new();
/// ANSI green.
pub const GREEN: Style = Style::new().fg(Color::Green);
/// ANSI magenta.
pub const MAGENTA: Style = Style::new().fg(Color::Magenta);
/// Palette grey 244.
pub const SOFT: Style = Style::new().fg(Color::Indexed(244));
/// Palette grey 240.
pub const FAINT: Style = Style::new().fg(Color::Indexed(240));
/// Palette grey 238, for rules.
pub const RULE: Style = Style::new().fg(Color::Indexed(238));
/// Bright white, bold.
pub const STRONG: Style = Style::new().fg(Color::White).add_modifier(Modifier::BOLD);

// Claude Code's own dark-theme colours, so the sidebar reads as part of it.

/// Claude's orange.
pub const CLAUDE: Style = Style::new().fg(Color::Rgb(0xd7, 0x77, 0x57));
/// Success green.
pub const SUCCESS: Style = Style::new().fg(Color::Rgb(0x4e, 0xba, 0x65));
/// Error red.
pub const ERROR: Style = Style::new().fg(Color::Rgb(0xff, 0x6b, 0x80));
/// Warning yellow.
pub const WARNING: Style = Style::new().fg(Color::Rgb(0xff, 0xc1, 0x07));
/// Permission lavender.
pub const PERMISSION: Style = Style::new().fg(Color::Rgb(0xb1, 0xb9, 0xf9));
/// Inactive grey.
pub const INACTIVE: Style = Style::new().fg(Color::Rgb(0x99, 0x99, 0x99));
/// Blue, for what the owner typed, as the search's prompts source.
pub const BLUE: Style = Style::new().fg(Color::Rgb(0x7a, 0xa2, 0xf7));
/// Subtle dark grey, for empty bar cells.
pub const SUBTLE: Style = Style::new().fg(Color::Rgb(0x50, 0x50, 0x50));
/// The mascot's colour: Claude's orange.
pub const MASCOT: Style = CLAUDE;
/// The background of the current session's row.
pub const CURRENT: Style = Style::new().bg(Color::Indexed(235));

/// Python's `x // y` on floats: the floor of the exact quotient, as CPython computes it.
pub(crate) fn floor_div(x: f64, y: f64) -> f64 {
    let rem = x % y;
    let mut div = (x - rem) / y;
    if rem != 0.0 && ((y < 0.0) != (rem < 0.0)) {
        div -= 1.0;
    }
    if div == 0.0 {
        return 0.0_f64.copysign(x / y);
    }
    let floor = div.floor();
    if div - floor > 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

/// Says a length of time, as the sidebar and the statistics show every one: `<1m` under a
/// minute, `40m` under an hour, `1h12` under a day, then days and hours as `2d18h` or `3d00h`.
///
/// A negative length is a moment already past, said as `<1m`.
pub fn span(seconds: f64) -> String {
    let minutes = floor_div(seconds.max(0.0), 60.0) as i64;
    match minutes {
        0 => "<1m".to_owned(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h{:02}", minutes / 60, minutes % 60),
        _ => format!("{}d{:02}h", minutes / 1440, minutes % 1440 / 60),
    }
}

/// How long a session has waited, as the sidebar shows it; empty under a minute.
pub fn waiting_label(seconds: f64) -> String {
    if seconds < 60.0 {
        String::new()
    } else if seconds < 3600.0 {
        format!("{}m", floor_div(seconds, 60.0) as i64)
    } else {
        format!("{}h", floor_div(seconds, 3600.0) as i64)
    }
}

/// An amount in dollars, as `$4.12`; empty when unknown.
pub fn money(amount: Option<f64>) -> String {
    amount.map_or_else(String::new, |amount| format!("${amount:.2}"))
}

/// The model families Claude's ids and names start with, lower case.
const FAMILIES: [&str; 5] = ["opus", "sonnet", "haiku", "fable", "mythos"];

/// A model as the screens name it: its family, as `Opus`, whether it comes as an id
/// (`claude-opus-4-6`), a display name (`Opus 5.5`) or bare (`opus`).
///
/// A model of no known family keeps its name, without a `claude-` prefix.
pub fn model_name(model: &str) -> String {
    let model = model.trim();
    let family = model
        .split(|c: char| !c.is_ascii_alphanumeric())
        .map(str::to_ascii_lowercase)
        .find(|word| FAMILIES.contains(&word.as_str()));
    let Some(family) = family else {
        return model.strip_prefix("claude-").unwrap_or(model).to_owned();
    };
    let mut chars = family.chars();
    chars
        .next()
        .map(|c| c.to_ascii_uppercase())
        .into_iter()
        .chain(chars)
        .collect()
}

/// Cuts text to a number of terminal columns, marking a cut with an ellipsis.
///
/// Runs of whitespace collapse to one space first. Text that fits is returned whole; a width
/// of 0 gives an empty string.
pub fn fit(text: &str, width: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().map(cells).sum::<usize>() <= width {
        return text;
    }
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        if used + cells(c) > width - 1 {
            break;
        }
        out.push(c);
        used += cells(c);
    }
    out.push('…');
    out
}

/// Ends a line with `value` against the right edge.
pub(crate) fn right(line: &mut Line<'static>, value: &str, style: Style, content: usize) {
    let used = cell_len(line).saturating_sub(1) + width_of(value);
    push(line, " ".repeat(content.saturating_sub(used)), INK);
    push(line, value, style);
}

/// A `•` line: the mark, a title cut to fit, and a value on the right.
pub(crate) struct Bullet<'a> {
    /// The character before the title, such as `•` or a spinner frame.
    pub(crate) mark: char,
    /// The mark's style.
    pub(crate) mark_style: Style,
    /// The text after the mark, cut with `…` to the room the value leaves.
    pub(crate) title: &'a str,
    /// The title's style.
    pub(crate) title_style: Style,
    /// The text flush right; empty for none, which gives the title the whole width.
    pub(crate) value: &'a str,
    /// The value's style.
    pub(crate) value_style: Style,
    /// The style of the line's margin and gaps.
    pub(crate) base: Style,
    /// The cells between the margins.
    pub(crate) content: usize,
}

impl Bullet<'_> {
    /// The styled line.
    pub(crate) fn line(&self) -> Line<'static> {
        let mut line = start(self.base);
        push(&mut line, format!("{} ", self.mark), self.mark_style);
        let taken = if self.value.is_empty() {
            0
        } else {
            width_of(self.value) + 1
        };
        let room = self.content.saturating_sub(2 + taken);
        push(&mut line, fit(self.title, room), self.title_style);
        if !self.value.is_empty() {
            right(&mut line, self.value, self.value_style, self.content);
        }
        line
    }
}

/// The start of a `⎿` line, or of the lines after it, which only indent.
pub(crate) fn elbow(first: bool, base: Style) -> Line<'static> {
    let mut line = start(base);
    push(&mut line, if first { ELBOW } else { INDENT }, SUBTLE);
    line
}

/// A bar cell: a line through the middle of the cell, level with the text, so stacked bars
/// have a gap between them.
pub const BAR: &str = "━";

/// The style of a quota bar's filled cells: Claude's orange, then yellow, then red.
fn bar_style(pct: f64) -> Style {
    if pct >= RED {
        ERROR
    } else if pct >= AMBER {
        WARNING
    } else {
        CLAUDE
    }
}

/// A share of 100 as a bar of `cells` [`BAR`] cells, coloured by level, empty in subtle.
///
/// The filled part rounds half to even, as Python's `round` does. A part with no cells is left
/// out, so the bar has at most two spans.
pub fn bar(pct: f64, cells: usize) -> Vec<Span<'static>> {
    let filled = (pct * cells as f64 / 100.0)
        .round_ties_even()
        .clamp(0.0, cells as f64) as usize;
    [(filled, bar_style(pct)), (cells - filled, SUBTLE)]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, style)| Span::styled(BAR.repeat(count), style))
        .collect()
}

/// The units [`age`] counts in: below each limit (seconds), the unit's length and suffix; past
/// the last limit it counts in [`AGE_WEEKS`]. Each limit is a whole number of the next unit, so
/// a change of unit falls on a multiple of it.
const AGE_UNITS: [(f64, f64, &str); 3] = [
    (3600.0, 60.0, "m"),
    (86400.0, 3600.0, "h"),
    (100.0 * 86400.0, 86400.0, "d"),
];
/// The unit [`age`] counts in past the last of [`AGE_UNITS`]: its length and suffix.
const AGE_WEEKS: (f64, &str) = (7.0 * 86400.0, "w");

/// The unit's length and suffix [`age`] uses for something `seconds` old.
fn age_unit(seconds: f64) -> (f64, &'static str) {
    AGE_UNITS
        .iter()
        .find(|(limit, ..)| seconds < *limit)
        .map_or(AGE_WEEKS, |&(_, unit, suffix)| (unit, suffix))
}

/// How long ago, in four cells at most: `5m`, `3h`, `12d` or `40w`.
pub fn age(timestamp: f64, now: f64) -> String {
    let seconds = (now - timestamp).max(0.0);
    let (unit, suffix) = age_unit(seconds);
    // Under a minute still reads `1m`; past it every unit counts one at least
    format!("{}{suffix}", (floor_div(seconds, unit) as i64).max(1))
}

/// The unit [`age`] counts in for something `seconds` old: its text changes only when a whole
/// one more of it has passed. Each unit is a whole number of the one before, so the text holds
/// from one multiple of the period to the next.
pub fn age_period(seconds: f64) -> f64 {
    age_unit(seconds).0
}

/// A count with a comma between thousands, as `4,210`.
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use ratatui::style::{Color, Modifier, Style};

    use crate::ui::line::cells;
    use crate::ui::words::{
        age, age_period, bar, bar_style, fit, floor_div, model_name, money, span, thousands,
        waiting_label, CLAUDE, CURRENT, ERROR, MASCOT, STRONG, SUBTLE, WARNING,
    };

    #[test]
    fn bar_fills_by_rounding_and_colours_by_level() {
        let b = bar(58.0, 14);
        let text: String = b.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, "━".repeat(14));
        assert_eq!(b[0].content.chars().count(), 8);
        assert_eq!(b[0].style, CLAUDE);
        assert_eq!(b[1].style, SUBTLE);
        assert_eq!(bar_style(69.0), CLAUDE);
        assert_eq!(bar_style(70.0), WARNING);
        assert_eq!(bar_style(85.0), ERROR);
        assert_eq!(bar(31.0, 16)[0].content.chars().count(), 5);
    }

    #[test]
    fn bar_rounds_half_to_even_like_python() {
        // round(2.5) == 2 and round(3.5) == 4 in Python
        assert_eq!(bar(50.0, 5)[0].content.chars().count(), 2);
        assert_eq!(bar(70.0, 5)[0].content.chars().count(), 4);
    }

    #[test]
    fn bar_clamps_and_leaves_out_empty_spans() {
        assert_eq!(bar(-20.0, 4).len(), 1);
        assert_eq!(bar(-20.0, 4)[0].style, SUBTLE);
        let full = bar(250.0, 4);
        assert_eq!(full.len(), 1);
        assert_eq!(full[0].content, "━━━━");
        assert_eq!(full[0].style, ERROR);
        assert!(bar(50.0, 0).is_empty());
    }

    #[test]
    fn floor_div_floors_negative_quotients_like_python() {
        // -1.0 // 60.0 == -1.0 and -7.5 // 2.0 == -4.0 in Python
        assert_eq!(floor_div(-1.0, 60.0), -1.0);
        assert_eq!(floor_div(-120.0, 60.0), -2.0);
        assert_eq!(floor_div(-7.5, 2.0), -4.0);
        assert_eq!(floor_div(7.5, 2.0), 3.0);
        assert_eq!(floor_div(3599.9, 60.0), 59.0);
    }

    #[test]
    fn thousands_uses_a_comma() {
        assert_eq!(thousands(4210), "4,210");
        assert_eq!(thousands(23), "23");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(thousands(0), "0");
    }

    #[test]
    fn moved_helpers() {
        assert_eq!(fit("abcdefghij", 5), "abcd…");
        assert_eq!(money(Some(4.1)), "$4.10");
        assert_eq!(money(None), "");
        assert_eq!(waiting_label(30.0), "");
        assert_eq!(waiting_label(125.0), "2m");
    }

    #[test]
    fn money_rounds_the_exact_value_half_to_even_like_python() {
        // f"{0.125:.2f}" == "0.12" in Python
        assert_eq!(money(Some(0.125)), "$0.12");
        assert_eq!(money(Some(1234.5)), "$1234.50");
    }

    #[test]
    fn waiting_label_switches_to_hours() {
        assert_eq!(waiting_label(3599.0), "59m");
        assert_eq!(waiting_label(7300.0), "2h");
    }

    #[test]
    fn span_is_minutes_then_hours_then_days_in_one_family() {
        assert_eq!(span(0.0), "<1m");
        assert_eq!(span(59.0), "<1m");
        assert_eq!(span(-5.0), "<1m");
        assert_eq!(span(60.0), "1m");
        assert_eq!(span(2400.0), "40m");
        assert_eq!(span(4320.0), "1h12");
        assert_eq!(span(10800.0), "3h00");
        assert_eq!(span(86399.0), "23h59");
        assert_eq!(span(86400.0 * 3.0 + 4.0 * 3600.0 + 59.0), "3d04h");
        assert_eq!(span(86400.0 * 2.0 + 18.0 * 3600.0), "2d18h");
        assert_eq!(span(86400.0 * 3.0 + 60.0), "3d00h");
    }

    #[test]
    fn model_name_is_the_capitalized_family() {
        assert_eq!(model_name("claude-opus-4-6"), "Opus");
        assert_eq!(model_name("Opus 5.5"), "Opus");
        assert_eq!(model_name("opus"), "Opus");
        assert_eq!(model_name("Sonnet 5.5 (1M context)"), "Sonnet");
        assert_eq!(model_name("claude-3-5-haiku-20241022"), "Haiku");
        assert_eq!(model_name("claude-haiku-4-5[1m]"), "Haiku");
        assert_eq!(model_name("claude-newmodel-1"), "newmodel-1");
        assert_eq!(model_name("unknown"), "unknown");
        assert_eq!(model_name(""), "");
    }

    #[test]
    fn age_picks_the_largest_unit_that_fits() {
        let now = 1_000_000.0;
        assert_eq!(age(now + 10.0, now), "1m");
        assert_eq!(age(now - 10.0, now), "1m");
        assert_eq!(age(now - 300.0, now), "5m");
        assert_eq!(age(now - 3.0 * 3600.0, now), "3h");
        assert_eq!(age(now - 12.0 * 86400.0, now), "12d");
        assert_eq!(age(now - 99.0 * 86400.0, now), "99d");
        assert_eq!(age(now - 280.0 * 86400.0, now), "40w");
    }

    #[test]
    fn age_period_is_the_unit_age_counts_in() {
        assert_eq!(age_period(-10.0), 60.0);
        assert_eq!(age_period(3599.0), 60.0);
        assert_eq!(age_period(3600.0), 3600.0);
        assert_eq!(age_period(86399.0), 3600.0);
        assert_eq!(age_period(86400.0), 86400.0);
        assert_eq!(age_period(100.0 * 86400.0 - 1.0), 86400.0);
        assert_eq!(age_period(100.0 * 86400.0), 7.0 * 86400.0);
    }

    #[test]
    fn age_holds_until_its_period_ends() {
        let since = 1_000_000.0;
        let olds = [
            -30.0,
            5.0,
            61.0,
            3599.0,
            3600.0,
            5000.0,
            9e4,
            99.5 * 86400.0,
            3e7,
        ];
        for seconds in olds {
            let period = age_period(seconds);
            let end = since + period * ((seconds / period).floor() + 1.0);
            assert_eq!(
                age(since, since + seconds),
                age(since, end - 0.001),
                "{seconds}"
            );
        }
    }

    #[test]
    fn fit_cuts_wide_chars_by_cells() {
        // 2 + 2 cells, then the ellipsis
        assert_eq!(fit("日本語テキスト", 6), "日本…");
    }

    proptest::proptest! {
        #[test]
        fn fit_never_exceeds_the_width(text in "[a-z日本é \\t]{0,30}", width in 0usize..20) {
            let fitted = fit(&text, width);
            proptest::prop_assert!(fitted.chars().map(cells).sum::<usize>() <= width);
        }
    }

    #[test]
    fn fit_zero_width_is_empty() {
        assert_eq!(fit("abc", 0), "");
    }

    #[test]
    fn fit_collapses_whitespace_and_keeps_what_fits() {
        assert_eq!(fit("  a \n b\t c ", 10), "a b c");
        assert_eq!(fit("abcde", 5), "abcde");
        assert_eq!(fit("", 3), "");
    }

    #[test]
    fn styles_are_the_python_ones() {
        assert_eq!(
            STRONG,
            Style::new().fg(Color::White).add_modifier(Modifier::BOLD)
        );
        assert_eq!(CLAUDE, Style::new().fg(Color::Rgb(0xd7, 0x77, 0x57)));
        assert_eq!(MASCOT, CLAUDE);
        assert_eq!(CURRENT, Style::new().bg(Color::Indexed(235)));
    }
}
