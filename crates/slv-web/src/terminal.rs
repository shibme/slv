//! The terminal that `slv web` was started in. It says who is connected and what they do, and only
//! here can somebody let a browser in or enter a password.

use crate::browser;
use crate::peer::{Owner, Peer};
use crate::shared::{End, Shared};
use chrono::{DateTime, Local};
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::SetTitle;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph, Wrap};
use slv_core::config;
use slv_tui::support::{clipboard, mark_pasted_text};
use slv_tui::theme::Palette;
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// Somebody who presses Enter a moment too long must not let a browser in without looking.
const QUESTION_WAITS: Duration = Duration::from_millis(800);
const TICK: Duration = Duration::from_millis(80);
/// More than fits on a screen
const MAX_ENTRIES: usize = 500;

/// A browser that knew the key of the link.
#[derive(Clone, Debug)]
pub struct Visitor {
    pub session_id: String,
    pub peer: Peer,
    pub from: SocketAddr,
}

pub enum Question {
    /// Something that nobody else may see.
    Secret {
        text: String,
        /// What is good to know for the answer.
        details: String,
        /// What was wrong with the last one.
        problem: String,
    },
    /// `needs_y` is for what can't be undone.
    Confirm {
        text: String,
        details: Vec<String>,
        needs_y: bool,
    },
}

/// Something that has happened in the page.
#[derive(Clone, Debug)]
pub struct Entry {
    time: DateTime<Local>,
    what: &'static str,
    name: String,
    place: String,
}

impl Entry {
    pub fn now(what: &'static str, name: String, place: String) -> Self {
        Self {
            time: Local::now(),
            what,
            name,
            place,
        }
    }
}

impl std::fmt::Display for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts = [self.what, &self.name, &self.place].map(plain);
        let parts: Vec<_> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        f.write_str(&parts.join(" "))
    }
}

type Answer = Option<Vec<u8>>;

pub enum Message {
    /// The environment was opened, or there is a reason why not.
    Opened(String),
    Visitor(Visitor, oneshot::Sender<bool>),
    Ended(End),
    Ask(Question, Sender<Answer>),
    /// Whoever has asked doesn't wait for the answer any more.
    Withdraw,
    Happened(Entry),
    /// SLV has to end.
    Quit,
}

/// The way to the terminal, for all other parts.
#[derive(Clone)]
pub struct Handle(Sender<Message>);

impl Handle {
    pub fn new() -> (Self, Receiver<Message>) {
        let (sender, receiver) = channel();
        (Self(sender), receiver)
    }

    pub fn tell(&self, message: Message) {
        let _ = self.0.send(message);
    }

    pub fn ask(&self, question: Question) -> Answer {
        let (sender, receiver) = channel();
        self.tell(Message::Ask(question, sender));
        receiver.recv().ok().flatten()
    }
}

enum Pending {
    Visitor(Visitor, oneshot::Sender<bool>),
    Other(Question, Sender<Answer>),
}

impl Pending {
    /// True if nobody waits for the answer any more.
    fn is_withdrawn(&self) -> bool {
        matches!(self, Self::Visitor(_, answer) if answer.is_closed())
    }

    fn answer(self, answer: Answer) {
        match self {
            Self::Visitor(_, sender) => drop(sender.send(answer.is_some())),
            Self::Other(_, sender) => drop(sender.send(answer)),
        }
    }
}

enum Status {
    /// SLV gets the key of the environment.
    Opening,
    Waiting {
        link: String,
        is_open: bool,
    },
    Connected(Visitor, DateTime<Local>),
    Ended(End),
}

pub struct Screen {
    folder: String,
    environment: String,
    idle: Duration,
    status: Status,
    questions: VecDeque<Pending>,
    /// Since when the first question is on the screen.
    asked_at: Instant,
    typed: String,
    entries: Vec<Entry>,
    note: Option<(String, Instant)>,
    palette: Palette,
}

enum Action {
    None,
    NewLink,
    CopyLink,
    Quit,
}

impl Screen {
    fn new(folder: String, idle: Duration) -> Self {
        Self {
            folder,
            environment: String::new(),
            idle,
            status: Status::Opening,
            questions: VecDeque::new(),
            asked_at: Instant::now(),
            typed: String::new(),
            entries: Vec::new(),
            note: None,
            palette: Palette::from_env(),
        }
    }

    fn receive(&mut self, message: Message) {
        match message {
            Message::Opened(environment) => self.environment = environment,
            Message::Visitor(visitor, answer) => self.add(Pending::Visitor(visitor, answer)),
            Message::Ask(question, answer) => self.add(Pending::Other(question, answer)),
            // In these cases, the screen shows already what comes next.
            Message::Ended(End::NewLink | End::Quit) => self.withdraw(),
            Message::Ended(reason) => {
                self.withdraw();
                self.status = Status::Ended(reason);
            }
            Message::Withdraw => self.withdraw(),
            Message::Happened(entry) => {
                self.entries.push(entry);
                let excess = self.entries.len().saturating_sub(MAX_ENTRIES);
                self.entries.drain(..excess);
            }
            Message::Quit => {}
        }
    }

    fn note(&mut self, text: impl Into<String>) {
        self.note = Some((text.into(), Instant::now()));
    }

    fn add(&mut self, question: Pending) {
        if self.questions.is_empty() {
            self.asked_at = Instant::now();
            self.typed.clear();
        }
        self.questions.push_back(question);
    }

    /// Drops the questions of the page. Those about a page go away along with it.
    fn withdraw(&mut self) {
        let is_first_kept = matches!(self.questions.front(), Some(Pending::Visitor(..)));
        self.questions
            .retain(|question| matches!(question, Pending::Visitor(..)));
        if !is_first_kept {
            self.asked_at = Instant::now();
        }
        self.typed.clear();
    }

    fn answer(&mut self, answer: Answer) {
        self.typed.clear();
        self.asked_at = Instant::now();
        let Some(question) = self.questions.pop_front() else {
            return;
        };
        if let (Pending::Visitor(visitor, _), Some(_)) = (&question, &answer) {
            self.status = Status::Connected(visitor.clone(), Local::now());
        }
        question.answer(answer);
    }

    fn tick(&mut self) {
        if self.questions.front().is_some_and(Pending::is_withdrawn) {
            self.questions.pop_front();
            self.asked_at = Instant::now();
        }
        let is_old = |(_, since): &(String, Instant)| since.elapsed() > Duration::from_secs(5);
        if self.note.as_ref().is_some_and(is_old) {
            self.note = None;
        }
    }

    fn press(&mut self, key: KeyEvent) -> Action {
        let has_control = key.modifiers.contains(KeyModifiers::CONTROL);
        if has_control && matches!(key.code, KeyCode::Char('c')) {
            return Action::Quit;
        }
        if let Some(question) = self.questions.front() {
            let (is_secret, needs_y) = match question {
                Pending::Other(Question::Secret { .. }, _) => (true, false),
                Pending::Other(Question::Confirm { needs_y, .. }, _) => (false, *needs_y),
                Pending::Visitor(..) => (false, false),
            };
            self.press_in_question(key, is_secret, needs_y);
            return Action::None;
        }
        match (&self.status, key.code) {
            (_, KeyCode::Char('q')) => Action::Quit,
            // The page tells people to press Enter. If they do that before the question is here, it
            // must not make the link worthless that they have just opened.
            (Status::Ended(_), KeyCode::Enter)
            | (Status::Waiting { .. } | Status::Connected(..), KeyCode::Char('n' | 'N')) => {
                Action::NewLink
            }
            (Status::Waiting { .. }, KeyCode::Char('c' | 'C')) => Action::CopyLink,
            _ => Action::None,
        }
    }

    fn press_in_question(&mut self, key: KeyEvent, is_secret: bool, needs_y: bool) {
        let has_control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.answer(None),
            KeyCode::Enter if is_secret => {
                let typed = std::mem::take(&mut self.typed).into_bytes();
                self.answer((!typed.is_empty()).then_some(typed));
            }
            KeyCode::Char('u') if is_secret && has_control => self.typed.clear(),
            KeyCode::Char(_) if is_secret && has_control => {
                // With AltGr, which Windows reports as Ctrl and Alt, somebody types a character.
                if let (true, KeyCode::Char(ch)) =
                    (key.modifiers.contains(KeyModifiers::ALT), key.code)
                {
                    self.typed.push(ch);
                }
            }
            KeyCode::Char(ch) if is_secret => self.typed.push(ch),
            KeyCode::Backspace if is_secret => drop(self.typed.pop()),
            KeyCode::Char('n' | 'N') if !is_secret => self.answer(None),
            _ if self.asked_at.elapsed() < QUESTION_WAITS => {}
            KeyCode::Char('y' | 'Y') if !is_secret => self.answer(Some(Vec::new())),
            KeyCode::Enter if !needs_y => self.answer(Some(Vec::new())),
            _ => {}
        }
    }

    fn paste(&mut self, text: &str) {
        let question = self.questions.front();
        if matches!(question, Some(Pending::Other(Question::Secret { .. }, _))) {
            self.typed.push_str(text.trim_end_matches(['\r', '\n']));
        }
    }
}

/// Names can come from anybody, and must not control the terminal.
fn plain(text: &str) -> String {
    let is_unsafe = |ch: char| {
        ch.is_control()
            || matches!(ch, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    text.replace(is_unsafe, "")
}

/// The end of a path says more than its start.
fn end_of(path: &str, room: usize) -> String {
    let excess = path.chars().count().saturating_sub(room);
    match excess {
        0 => path.to_string(),
        _ => std::iter::once('…')
            .chain(path.chars().skip(excess + 1))
            .collect(),
    }
}

fn minutes(duration: Duration) -> String {
    match duration.as_secs() {
        seconds if seconds % 60 == 0 && seconds > 0 => match seconds / 60 {
            1 => "1 minute".to_string(),
            minutes => format!("{minutes} minutes"),
        },
        seconds => format!("{seconds} seconds"),
    }
}

/// What the end means, and what the user can do about it.
fn explain(reason: End, idle: Duration) -> (String, &'static str) {
    let text = match reason {
        End::Idle => {
            return (
                format!(
                    "Nobody has used SLV for {}, so it has closed the connection and forgotten your key.",
                    minutes(idle)
                ),
                "Locked",
            );
        }
        End::LinkUsedTwice => {
            return (
                "The link was used a second time. One of the two wasn't you, so SLV has closed the connection."
                    .to_string(),
                "Closed, because the link was used twice",
            );
        }
        End::Stranger => {
            return (
                "A program of another user of this computer has used the link. It got nothing."
                    .to_string(),
                "Refused",
            );
        }
        End::Declined => "You have refused the browser. It got nothing.",
        End::Finished => "You have ended the connection in the browser.",
        End::Unreadable => "The browser has sent something that can't be read.",
        _ => "The page was closed or loaded again. Its key was only in the memory of the page.",
    };
    (text.to_string(), "Not connected")
}

impl Screen {
    fn draw(&self, frame: &mut Frame) {
        let p = &self.palette;
        let area = frame.area();
        let [header, _, status, _, entries, footer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Length(self.status_height(area.width)),
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(2),
        ])
        .horizontal_margin(2)
        .areas(area);
        let line = Style::new().fg(p.border);
        let title = Line::from(vec![
            Span::styled("SLV web", Style::new().fg(p.accent_bright).bold()),
            Span::styled(
                format!("  {}", config::VERSION),
                Style::new().fg(p.text_secondary),
            ),
        ]);
        let rule = "─".repeat(usize::from(header.width));
        let room = usize::from(header.width).saturating_sub(title.width() + 3);
        frame.render_widget(
            Paragraph::new(vec![title, Line::styled(rule.clone(), line)]),
            header,
        );
        let folder = Line::styled(
            end_of(&plain(&self.folder), room),
            Style::new().fg(p.text_primary),
        );
        frame.render_widget(Paragraph::new(folder).alignment(Alignment::Right), header);
        frame.render_widget(
            Paragraph::new(self.status_lines()).wrap(Wrap { trim: false }),
            status,
        );
        frame.render_widget(Paragraph::new(self.entry_lines(entries)), entries);
        let keys = vec![Line::styled(rule, line), self.key_line()];
        frame.render_widget(Paragraph::new(keys), footer);
        if let Some(question) = self.questions.front() {
            self.draw_question(frame, question, area);
        }
    }

    fn fact(&self, name: &str, value: impl Into<String>, more: impl Into<String>) -> Line<'static> {
        let p = &self.palette;
        Line::from(vec![
            Span::styled(format!("  {name:<13}"), Style::new().fg(p.text_secondary)),
            Span::styled(value.into(), Style::new().fg(p.text_primary)),
            Span::styled(
                format!("  {}", more.into()),
                Style::new().fg(p.text_secondary),
            ),
        ])
    }

    fn head(&self, text: impl Into<String>, is_good: bool) -> Line<'static> {
        let p = &self.palette;
        let color = if is_good { p.success } else { p.accent_bright };
        Line::from(vec![
            Span::styled("● ", Style::new().fg(color)),
            Span::styled(text.into(), Style::new().fg(p.text_primary).bold()),
        ])
    }

    fn status_height(&self, width: u16) -> u16 {
        let width = width.saturating_sub(4).max(1);
        let lines = self.status_lines();
        let height = |line: &Line| (line.width() as u16).div_ceil(width).max(1);
        lines.iter().map(height).sum()
    }

    fn status_lines(&self) -> Vec<Line<'static>> {
        let p = &self.palette;
        let soft = Style::new().fg(p.text_secondary);
        let environment = self.fact("Environment", plain(&self.environment), "");
        match &self.status {
            Status::Opening => vec![self.head("Opening your environment", false)],
            Status::Waiting { link, is_open } => {
                let (title, text) = match is_open {
                    true => (
                        "Look at your browser",
                        "It shows the ID of the session. If it hasn't opened, use this link. It works once:",
                    ),
                    false => ("Open this link in your browser", "It works once:"),
                };
                let mut lines = vec![
                    self.head(title, false),
                    Line::styled(format!("  {text}"), soft),
                    Line::default(),
                    Line::styled(link.clone(), Style::new().fg(p.accent_bright)),
                    Line::default(),
                    environment,
                ];
                if browser::is_remote() {
                    let port = link
                        .split(['/', ':'])
                        .find(|part| part.parse::<u16>().is_ok());
                    let port = port.unwrap_or_default();
                    lines.push(self.fact(
                        "From afar",
                        format!("ssh -L {port}:127.0.0.1:{port} …"),
                        "connects your computer to this one",
                    ));
                }
                lines
            }
            Status::Connected(visitor, since) => vec![
                self.head("Connected", true),
                Line::from(vec![
                    Span::styled(format!("  {:<13}", "Session"), soft),
                    Span::styled(
                        visitor.session_id.clone(),
                        Style::new().fg(p.accent_bright).bold(),
                    ),
                    Span::styled("  the page shows the same", soft),
                ]),
                self.fact("Program", program(&visitor.peer), ""),
                self.fact(
                    "From",
                    visitor.from.to_string(),
                    format!("since {}", since.format("%H:%M")),
                ),
                environment,
                self.fact(
                    "Ends",
                    format!("after {} without use", minutes(self.idle)),
                    "",
                ),
            ],
            Status::Ended(reason) => {
                let (text, title) = explain(*reason, self.idle);
                vec![
                    self.head(title, false),
                    Line::styled(format!("  {text}"), soft),
                ]
            }
        }
    }

    fn entry_lines(&self, area: Rect) -> Vec<Line<'static>> {
        let p = &self.palette;
        if self.entries.is_empty() {
            return Vec::new();
        }
        let soft = Style::new().fg(p.text_secondary);
        let title = Style::new().fg(p.accent_bright);
        let room = usize::from(area.height).saturating_sub(1);
        let latest = &self.entries[self.entries.len().saturating_sub(room)..];
        let width = |part: fn(&Entry) -> &str| {
            let widths = latest
                .iter()
                .map(|entry| plain(part(entry)).chars().count());
            widths.max().unwrap_or(0).min(44)
        };
        let (what, name) = (width(|entry| entry.what), width(|entry| &entry.name));
        let mut lines = vec![Line::styled("What has happened", title)];
        lines.extend(latest.iter().map(|entry| {
            Line::from(vec![
                Span::styled(format!("  {}  ", entry.time.format("%H:%M")), soft),
                Span::styled(
                    format!("{:<what$}  ", entry.what),
                    Style::new().fg(p.success),
                ),
                Span::styled(
                    format!("{:<name$}  ", plain(&entry.name)),
                    Style::new().fg(p.text_primary),
                ),
                Span::styled(plain(&entry.place), soft),
            ])
        }));
        lines
    }

    fn key_line(&self) -> Line<'static> {
        let p = &self.palette;
        if let Some((note, _)) = &self.note {
            return Line::styled(plain(note), Style::new().fg(p.warning));
        }
        let mut keys: Vec<(&str, &str)> = Vec::new();
        if self.questions.is_empty() {
            keys.extend_from_slice(match &self.status {
                Status::Opening => &[],
                Status::Waiting { .. } => &[("n", "new link"), ("c", "copy the link")],
                Status::Connected(..) => &[("n", "new link, ends this session")],
                Status::Ended(End::Idle) => &[("Enter", "open again")],
                Status::Ended(_) => &[("Enter", "new link")],
            });
        }
        keys.push(("Ctrl+C", "end"));
        let mut spans = Vec::new();
        for (key, meaning) in keys {
            spans.push(Span::styled(
                key.to_string(),
                Style::new().fg(p.accent_bright).bold(),
            ));
            spans.push(Span::styled(
                format!("  {meaning}      "),
                Style::new().fg(p.text_secondary),
            ));
        }
        Line::from(spans)
    }

    fn draw_question(&self, frame: &mut Frame, question: &Pending, area: Rect) {
        let p = &self.palette;
        let soft = Style::new().fg(p.text_secondary);
        let strong = Style::new().fg(p.text_primary);
        let key = |key: &str, meaning: &str| {
            [
                Span::styled(key.to_string(), Style::new().fg(p.accent_bright).bold()),
                Span::styled(format!("  {meaning}      "), soft),
            ]
        };
        let is_ready = self.asked_at.elapsed() >= QUESTION_WAITS;
        let (title, mut lines, keys) = match question {
            Pending::Visitor(visitor, _) => (
                " A browser wants to connect ",
                vec![
                    Line::styled(
                        visitor.session_id.clone(),
                        Style::new().fg(p.accent_bright).bold(),
                    ),
                    Line::default(),
                    self.fact("Program", program(&visitor.peer), ""),
                    self.fact("From", visitor.from.to_string(), ""),
                    Line::default(),
                    Line::styled("Does your browser show the same ID?", strong),
                ],
                [key("Enter", "yes"), key("Esc", "no")],
            ),
            Pending::Other(
                Question::Confirm {
                    text,
                    details,
                    needs_y,
                },
                _,
            ) => {
                let mut lines = vec![Line::styled(plain(text), strong)];
                lines.extend(details.iter().map(|line| Line::styled(plain(line), soft)));
                let yes = if *needs_y { "y" } else { "Enter" };
                (
                    " The page asks ",
                    lines,
                    [key(yes, "yes"), key("Esc", "no")],
                )
            }
            Pending::Other(
                Question::Secret {
                    text,
                    details,
                    problem,
                },
                _,
            ) => {
                let dots = "•".repeat(self.typed.chars().count().min(48));
                let mut lines = vec![Line::styled(plain(text), strong)];
                if !details.is_empty() {
                    lines.push(Line::styled(plain(details), soft));
                }
                lines.push(Line::default());
                lines.push(Line::from(vec![
                    Span::styled("› ", Style::new().fg(p.accent_bright)),
                    Span::styled(dots, strong),
                    Span::styled("▏", Style::new().fg(p.accent_bright)),
                ]));
                if !problem.is_empty() {
                    lines.push(Line::default());
                    lines.push(Line::styled(plain(problem), Style::new().fg(p.warning)));
                }
                (
                    " Only you can answer this ",
                    lines,
                    [key("Enter", "done"), key("Esc", "cancel")],
                )
            }
        };
        lines.push(Line::default());
        lines.push(
            match is_ready || matches!(question, Pending::Other(Question::Secret { .. }, _)) {
                true => Line::from(keys.concat()),
                false => Line::styled("…", soft),
            },
        );
        let width = area.width.min(74);
        let inner = usize::from(width.saturating_sub(6)).max(1);
        let height = lines.iter().map(|line| line.width().div_ceil(inner).max(1));
        let height = (height.sum::<usize>() as u16 + 4).min(area.height);
        let place = Rect {
            x: area.x + (area.width - width) / 2,
            y: area.y + (area.height - height) / 3,
            width,
            height,
        };
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(p.accent_bright))
            .title(Span::styled(
                title,
                Style::new()
                    .fg(p.accent_bright)
                    .add_modifier(Modifier::BOLD),
            ))
            .padding(Padding::new(2, 2, 1, 1));
        frame.render_widget(Clear, place);
        frame.render_widget(
            Paragraph::new(lines)
                .block(block)
                .wrap(Wrap { trim: false }),
            place,
        );
    }
}

fn program(peer: &Peer) -> String {
    let name = peer.program.as_deref().map(plain);
    let name = name.unwrap_or_else(|| "unknown, this system doesn't say".to_string());
    match (peer.process, peer.owner) {
        (Some(process), _) => format!("{name} (process {process})"),
        (None, Owner::Me) => format!("{name}, but it is yours"),
        (None, _) => name,
    }
}

/// Shows the screen until the user ends SLV. `open` gets the key of the environment, and may ask
/// for a password here.
pub fn run(
    shared: &Arc<Shared>,
    messages: &Receiver<Message>,
    opens_browser: bool,
    open: impl Fn(&Arc<Shared>) + Clone + Send + 'static,
) -> Result<(), String> {
    let folder = crate::api::shown_path(&shared.folder);
    let mut screen = Screen::new(folder, shared.idle);
    let mut terminal = ratatui::try_init().map_err(|error| error.to_string())?;
    let _ = execute!(std::io::stdout(), SetTitle("SLV web"));
    mark_pasted_text(&mut std::io::stdout(), true);
    let result = show(
        shared,
        messages,
        opens_browser,
        open,
        &mut screen,
        &mut terminal,
    );
    mark_pasted_text(&mut std::io::stdout(), false);
    ratatui::restore();
    screen.withdraw();
    shared.end(End::Quit);
    for line in summary(&screen.entries) {
        println!("{line}");
    }
    result.map_err(|error| error.to_string())
}

fn show(
    shared: &Arc<Shared>,
    messages: &Receiver<Message>,
    opens_browser: bool,
    open: impl Fn(&Arc<Shared>) + Clone + Send + 'static,
    screen: &mut Screen,
    terminal: &mut ratatui::DefaultTerminal,
) -> std::io::Result<()> {
    let start_opening = || {
        let (shared, open) = (Arc::clone(shared), open.clone());
        std::thread::spawn(move || open(&shared));
    };
    start_opening();
    loop {
        while let Ok(message) = messages.try_recv() {
            let is_open = matches!(message, Message::Opened(_));
            let is_idle = matches!(message, Message::Ended(End::Idle));
            if matches!(message, Message::Quit) {
                return Ok(());
            }
            screen.receive(message);
            if is_open && matches!(screen.status, Status::Opening) {
                offer_link(shared, screen, opens_browser);
            }
            if is_idle {
                shared.forget();
            }
        }
        screen.tick();
        let is_alone = matches!(screen.status, Status::Waiting { .. } | Status::Ended(_));
        if is_alone && !matches!(screen.status, Status::Ended(End::Idle)) && shared.is_idle() {
            shared.end(End::Idle);
            shared.forget();
            screen.status = Status::Ended(End::Idle);
        }
        terminal.draw(|frame| screen.draw(frame))?;
        if !event::poll(TICK)? {
            continue;
        }
        let action = match event::read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => screen.press(key),
            Event::Paste(text) => {
                screen.paste(&text);
                Action::None
            }
            _ => Action::None,
        };
        match action {
            Action::None => {}
            Action::Quit => return Ok(()),
            Action::CopyLink => {
                if let Status::Waiting { link, .. } = &screen.status {
                    let note = match clipboard::write(link) {
                        true => "The link is in the clipboard.",
                        false => "There is no way to the clipboard here.",
                    };
                    screen.note(note);
                }
            }
            Action::NewLink => {
                if matches!(screen.status, Status::Ended(End::Idle)) {
                    shared.touch();
                    screen.status = Status::Opening;
                    start_opening();
                } else {
                    offer_link(shared, screen, opens_browser);
                }
            }
        }
    }
}

fn offer_link(shared: &Shared, screen: &mut Screen, opens_browser: bool) {
    let link = shared.new_link();
    let is_open = opens_browser && browser::open(&link);
    screen.status = Status::Waiting { link, is_open };
}

/// What stays in the terminal afterwards.
fn summary(entries: &[Entry]) -> Vec<String> {
    let mut lines = vec!["SLV web has ended.".to_string()];
    let line = |entry: &Entry| format!("  {}  {entry}", entry.time.format("%H:%M"));
    lines.extend(entries.iter().map(line));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn screen() -> Screen {
        Screen::new("~/code/shop".to_string(), Duration::from_secs(900))
    }

    fn text(screen: &Screen, width: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
        terminal.draw(|frame| screen.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        let rows = buffer.content.chunks(usize::from(width));
        let rows = rows.map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>());
        rows.collect::<Vec<_>>().join("\n")
    }

    fn visitor() -> Visitor {
        Visitor {
            session_id: "NV5K-EXS9".to_string(),
            peer: Peer {
                owner: Owner::Me,
                process: Some(812),
                program: Some("Google Chrome".to_string()),
            },
            from: "127.0.0.1:49404".parse().unwrap(),
        }
    }

    fn press(screen: &mut Screen, code: KeyCode) -> Action {
        screen.press(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn wait(screen: &mut Screen) {
        screen.asked_at = Instant::now().checked_sub(QUESTION_WAITS).unwrap();
    }

    #[test]
    fn a_browser_is_only_let_in_by_somebody_who_had_time_to_look() {
        let mut screen = screen();
        let (sender, mut answer) = oneshot::channel();
        screen.receive(Message::Visitor(visitor(), sender));
        press(&mut screen, KeyCode::Enter);
        assert!(answer.try_recv().is_err(), "that was too fast");
        assert!(!text(&screen, 90).contains("Enter  yes"));
        wait(&mut screen);
        let shown = text(&screen, 90);
        for part in [
            "NV5K-EXS9",
            "Google Chrome (process 812)",
            "127.0.0.1:49404",
            "Enter  yes",
        ] {
            assert!(shown.contains(part), "{shown}");
        }
        press(&mut screen, KeyCode::Char('x'));
        assert!(answer.try_recv().is_err());
        press(&mut screen, KeyCode::Enter);
        assert_eq!(answer.try_recv(), Ok(true));
        assert!(text(&screen, 90).contains("Connected"));
        // Another Enter doesn't end what has just begun.
        assert!(matches!(press(&mut screen, KeyCode::Enter), Action::None));
        assert!(matches!(
            press(&mut screen, KeyCode::Char('n')),
            Action::NewLink
        ));

        for refusal in [KeyCode::Esc, KeyCode::Char('n')] {
            let (sender, mut answer) = oneshot::channel();
            screen.receive(Message::Visitor(visitor(), sender));
            press(&mut screen, refusal);
            assert_eq!(answer.try_recv(), Ok(false));
        }
    }

    #[test]
    fn a_question_goes_away_with_whoever_has_asked() {
        let mut screen = screen();
        let (sender, answer) = oneshot::channel();
        screen.receive(Message::Visitor(visitor(), sender));
        drop(answer);
        screen.tick();
        assert!(screen.questions.is_empty());
        let (sender, answer) = channel();
        let question = Question::Secret {
            text: "Password".to_string(),
            details: String::new(),
            problem: String::new(),
        };
        screen.receive(Message::Ask(question, sender));
        press(&mut screen, KeyCode::Char('x'));
        screen.receive(Message::Withdraw);
        assert!(answer.recv().is_err() && screen.typed.is_empty());
    }

    #[test]
    fn a_password_is_never_on_the_screen() {
        let mut screen = screen();
        let (sender, answer) = channel();
        let question = Question::Secret {
            text: "Password of alice".to_string(),
            details: "Esc goes on without it.".to_string(),
            problem: "That was the wrong one.".to_string(),
        };
        screen.receive(Message::Ask(question, sender));
        for ch in "nq y".chars() {
            press(&mut screen, KeyCode::Char(ch));
        }
        screen.paste("zebra\n");
        let shown = text(&screen, 90);
        assert!(
            shown.contains("•••••••••") && !shown.contains("zebra"),
            "{shown}"
        );
        let places = ["Password of alice", "Esc goes on", "•••", "the wrong one"];
        let places = places.map(|part| shown.find(part).expect(part));
        assert!(places.is_sorted(), "{shown}");
        press(&mut screen, KeyCode::Backspace);
        press(&mut screen, KeyCode::Enter);
        assert_eq!(answer.recv(), Ok(Some(b"nq yzebr".to_vec())));
        assert!(screen.typed.is_empty());
    }

    #[test]
    fn what_can_not_be_undone_needs_more_than_enter() {
        let mut screen = screen();
        let (sender, answer) = channel();
        let question = Question::Confirm {
            text: "Delete everything?".to_string(),
            details: vec!["alice".to_string()],
            needs_y: true,
        };
        screen.receive(Message::Ask(question, sender));
        wait(&mut screen);
        press(&mut screen, KeyCode::Enter);
        assert!(answer.try_recv().is_err());
        press(&mut screen, KeyCode::Char('y'));
        assert_eq!(answer.recv(), Ok(Some(Vec::new())));
    }

    #[test]
    fn every_status_fits_on_the_screen() {
        let mut screen = screen();
        let link = format!("http://127.0.0.1:47474/#{}", "x".repeat(43));
        screen.receive(Message::Opened("alice".to_string()));
        for width in [60, 80, 120] {
            screen.status = Status::Waiting {
                link: link.clone(),
                is_open: true,
            };
            let shown = text(&screen, width);
            let shown: String = shown.split_whitespace().collect();
            assert!(shown.contains(&link) && shown.contains("alice"), "{shown}");
            // Somebody was faster than the question.
            assert!(matches!(press(&mut screen, KeyCode::Enter), Action::None));
            assert!(matches!(
                press(&mut screen, KeyCode::Char('n')),
                Action::NewLink
            ));
            for reason in [
                End::Idle,
                End::LinkUsedTwice,
                End::Stranger,
                End::Declined,
                End::Gone,
            ] {
                screen.status = Status::Ended(reason);
                assert!(text(&screen, width).contains("Enter"));
            }
        }
        // The end of a connection doesn't hide the link that has replaced it.
        screen.status = Status::Waiting {
            link,
            is_open: true,
        };
        screen.receive(Message::Ended(End::NewLink));
        assert!(matches!(screen.status, Status::Waiting { .. }));
    }

    #[test]
    fn a_long_folder_leaves_room_for_the_title() {
        let folder = format!("~/{}/shop", "work/".repeat(40));
        let shown = text(&Screen::new(folder, Duration::from_secs(900)), 80);
        let first = shown.lines().next().unwrap();
        assert!(
            first.contains("SLV web") && first.contains(config::VERSION),
            "{first}"
        );
        assert!(
            first.contains(" …") && first.trim_end().ends_with("work//shop"),
            "{first}"
        );
        assert_eq!(end_of("~/shop", 6), "~/shop");
        assert_eq!(end_of("~/shop", 5), "…shop");
    }

    #[test]
    fn the_latest_entries_are_on_the_screen_without_control_characters() {
        let mut screen = screen();
        screen.status = Status::Connected(visitor(), Local::now());
        for number in 0..60 {
            let name = format!("KEY_{number}\u{1b}[31m\u{202e}");
            screen.receive(Message::Happened(Entry::now(
                "shown",
                name,
                "shop.slv.yaml".into(),
            )));
        }
        let shown = text(&screen, 90);
        assert!(shown.contains("KEY_59[31m  shop.slv.yaml") && !shown.contains("KEY_1["));
        assert!(!shown.contains(['\u{1b}', '\u{202e}']));
        assert!(summary(&screen.entries).last().unwrap().contains("KEY_59"));
    }
}
