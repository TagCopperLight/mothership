use super::style::{self, Paint, Style};

const LABEL: usize = 8;
pub const NAMES_AT: usize = LABEL + 5;
const NAME: usize = 40;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    Gained,
    Changed,
    Lost,
    Unreadable,
}

impl Mark {
    fn shown(self) -> (&'static str, Paint) {
        match self {
            Mark::Gained => ("+", Paint::Green),
            Mark::Changed => ("~", Paint::Yellow),
            Mark::Lost => ("-", Paint::Red),
            Mark::Unreadable => ("?", Paint::Dim),
        }
    }
}

pub struct Note {
    text: String,
    paint: Option<Paint>,
}

pub struct Row {
    label: String,
    mark: Option<Mark>,
    name: String,
    notes: Vec<Note>,
}

impl Row {
    pub fn new(label: impl Into<String>, name: impl AsRef<str>) -> Row {
        Row {
            label: label.into(),
            mark: None,
            name: style::clean(name.as_ref()),
            notes: Vec::new(),
        }
    }

    pub fn marked(label: impl Into<String>, mark: Mark, name: impl AsRef<str>) -> Row {
        Row {
            mark: Some(mark),
            ..Row::new(label, name)
        }
    }

    pub fn saying(mut self, text: impl AsRef<str>, paint: Option<Paint>) -> Row {
        if !text.as_ref().is_empty() {
            self.notes.push(Note {
                text: style::clean(text.as_ref()),
                paint,
            });
        }
        self
    }

    pub fn noting(self, text: impl AsRef<str>) -> Row {
        self.saying(text, Some(Paint::Dim))
    }
}

pub struct Block {
    pub title: &'static str,
    pub paint: Paint,
    pub rows: Vec<Row>,
}

pub fn show(blocks: &[Block]) {
    let style = Style::stdout();
    let width = style.terminal.then(style::width);
    for line in lines(blocks, style, width) {
        println!("{line}");
    }
}

pub fn show_row(row: Row) {
    let style = Style::stdout();
    let width = style.terminal.then(style::width);
    let label = style::visible(&row.label).max(LABEL);
    for line in row_lines(labelled(&row.label, label, style), &row, 0, style, width) {
        println!("{line}");
    }
}

fn labelled(label: &str, width: usize, style: Style) -> String {
    let label = style.paint(style::pad(label, width), &[Paint::Dim]);
    format!("  {label}   ")
}

fn lines(blocks: &[Block], style: Style, width: Option<usize>) -> Vec<String> {
    let blocks: Vec<&Block> = blocks.iter().filter(|b| !b.rows.is_empty()).collect();
    let rows = || blocks.iter().flat_map(|b| &b.rows);
    let label = rows().map(|row| style::visible(&row.label)).max();
    let label = label.unwrap_or(0).max(LABEL);
    let name = rows()
        .filter(|row| row.mark.is_some() && !row.notes.is_empty())
        .map(|row| style::visible(&row.name))
        .filter(|width| *width <= NAME)
        .max()
        .unwrap_or(0);
    let mut out = Vec::new();
    for block in blocks {
        if !out.is_empty() {
            out.push(String::new());
        }
        out.push(style.paint(block.title, &[Paint::Bold, block.paint]));
        let mut last = None;
        for row in &block.rows {
            let shown = match last == Some(&row.label) {
                true => "",
                false => &row.label,
            };
            last = Some(&row.label);
            let text = labelled(shown, label, style);
            out.extend(row_lines(text, row, name, style, width));
        }
    }
    out
}

fn row_lines(
    mut line: String,
    row: &Row,
    name: usize,
    style: Style,
    width: Option<usize>,
) -> Vec<String> {
    let start = style::visible(&line);
    if let Some(mark) = row.mark {
        let (sign, paint) = mark.shown();
        line.push_str(&format!("{} ", style.paint(sign, &[paint, Paint::Bold])));
    }
    match row.mark.is_some() && !row.notes.is_empty() {
        true => line.push_str(&style::pad(&row.name, name)),
        false => line.push_str(&row.name),
    }
    let mut lines = vec![line];
    let mut at = style::visible(&lines[0]);
    let hang = match width {
        Some(width) if at + 2 + width / 4 > width => start + 2,
        _ => at + 2,
    };
    for note in &row.notes {
        let paints = note.paint.as_slice();
        let mut words = note.text.split(' ').peekable();
        let mut gap = 2;
        while words.peek().is_some() {
            let room = width.map(|width| width.saturating_sub(at + gap));
            let mut part = String::new();
            while let Some(word) = words.peek() {
                let longer = match part.is_empty() {
                    true => (*word).to_owned(),
                    false => format!("{part} {word}"),
                };
                let fits = room.is_none_or(|room| style::visible(&longer) <= room);
                if !fits && !(part.is_empty() && at == hang && gap == 0) {
                    break;
                }
                part = longer;
                words.next();
            }
            let line = lines.last_mut().expect("a row has a line");
            if !part.is_empty() {
                line.push_str(&" ".repeat(gap));
                line.push_str(&style.paint(&part, paints));
                at += gap + style::visible(&part);
            }
            if words.peek().is_some() {
                lines.push(" ".repeat(hang));
                at = hang;
                gap = 0;
            }
        }
    }
    lines
        .iter()
        .map(|line| line.trim_end().to_owned())
        .collect()
}

pub fn done(text: impl AsRef<str>) {
    let style = Style::stdout();
    println!("{} {}", style.done(), text.as_ref());
}

pub fn failed(text: impl AsRef<str>) {
    let style = Style::stdout();
    println!("{} {}", style.failed(), text.as_ref());
}

pub struct Next {
    command: String,
    why: String,
}

impl Next {
    pub fn new(command: impl Into<String>, why: impl Into<String>) -> Next {
        Next {
            command: command.into(),
            why: why.into(),
        }
    }

    pub fn mothership(command: &str, why: impl Into<String>) -> Next {
        Next::new(format!("sudo mothership {command}"), why)
    }

    pub fn review(count: usize) -> Option<Next> {
        (count > 0).then(|| Next::mothership("review", format!("{count} to settle")))
    }

    pub fn apply(count: usize) -> Option<Next> {
        (count > 0).then(|| Next::mothership("apply", format!("{count} to bring in")))
    }
}

pub fn next(steps: impl IntoIterator<Item = Next>) {
    let style = Style::stdout();
    let steps: Vec<Next> = steps.into_iter().collect();
    let width = steps.iter().map(|step| style::visible(&step.command)).max();
    for step in &steps {
        let command = style.paint(&step.command, &[Paint::Cyan]);
        let line = format!(
            "{} {}   {}",
            style.next(),
            style::pad(&command, width.unwrap_or(0)),
            step.why
        );
        println!("{}", line.trim_end());
    }
}

pub fn error(error: &anyhow::Error, style: Style, width: Option<usize>) -> String {
    let causes = || {
        error
            .chain()
            .map(|cause| style::clean_lines(&cause.to_string()))
    };
    let mut lines: Vec<String> = Vec::new();
    match width {
        None => lines.push(causes().collect::<Vec<_>>().join(": ")),
        Some(width) => {
            for cause in causes() {
                match lines.as_mut_slice() {
                    [head] if style::visible(head) + style::visible(&cause) + 4 <= width => {
                        *head = format!("{head}: {cause}");
                    }
                    _ => lines.push(cause),
                }
            }
        }
    }
    let text = lines.join("\n");
    let mut lines = text.lines();
    let head = format!("{} {}", style.failed(), lines.next().unwrap_or_default());
    let rest = lines.map(|line| format!("  {}", style.paint(line, &[Paint::Dim])));
    std::iter::once(head)
        .chain(rest)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
#[path = "../../tests/util/output.rs"]
mod tests;
