//! Terminal rendering for the interactive session.
//!
//! Fixed vertical regions: header / transcript / composer / status. The composer grows with the
//! draft (multi-line input) up to a cap, and the transcript takes whatever is left — so a long
//! paste never pushes the status line off-screen.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use super::state::{AppState, Entry, ToolStatus};

/// Spinner frames for a turn in flight.
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Composer height cap, in text rows (borders add two more).
const COMPOSER_MAX_ROWS: u16 = 8;

pub fn render(f: &mut Frame, state: &AppState) {
    let area = f.area();

    // The draft's line count drives the height, so multi-line input is fully visible instead of
    // scrolling inside a one-row box. +2 for the borders.
    let draft_rows = state.composer.lines().count().max(1) as u16;
    let composer_h = draft_rows.min(COMPOSER_MAX_ROWS) + 2;

    let palette_h = state.suggestions.len().min(6) as u16;
    let rows = Layout::vertical([
        Constraint::Length(1),          // header
        Constraint::Min(3),             // transcript
        Constraint::Length(palette_h),  // slash-command palette
        Constraint::Length(composer_h), // composer
        Constraint::Length(1),          // status
    ])
    .split(area);

    f.render_widget(header(state), rows[0]);
    render_transcript(f, rows[1], state);
    if palette_h > 0 {
        f.render_widget(command_palette(state), rows[2]);
    }
    f.render_widget(
        Paragraph::new(composer_text(state))
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(Borders::ALL)),
        rows[3],
    );
    f.render_widget(status(state), rows[4]);
}

fn command_palette(state: &AppState) -> Paragraph<'static> {
    let lines = state
        .suggestions
        .iter()
        .take(6)
        .enumerate()
        .map(|(i, item)| {
            let selected = i == state.suggestion;
            let marker = if selected { " > " } else { "   " };
            let style = if selected {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::DarkGray)
            };
            Line::from(vec![
                Span::styled(format!("{marker}{:<18}", item.command), style),
                Span::styled(
                    item.description.clone(),
                    Style::default().fg(Color::DarkGray),
                ),
            ])
        })
        .collect::<Vec<_>>();
    Paragraph::new(lines)
}

fn header(state: &AppState) -> Paragraph<'static> {
    let workspace = state
        .workspace
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| state.workspace.display().to_string());
    let mut spans = vec![
        Span::styled(
            " autocode ",
            Style::default()
                .fg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(state.model.clone(), Style::default().fg(Color::DarkGray)),
        Span::styled("  ·  ", Style::default().fg(Color::DarkGray)),
        Span::styled(workspace, Style::default().fg(Color::DarkGray)),
    ];
    // The gateway, dim and abbreviated to host:port. A model name says nothing about WHICH server
    // is serving it, and a session pointed at a dead or wrong gateway looks identical to a healthy
    // one until the first turn fails. Absent when unknown rather than guessed.
    if !state.gateway.is_empty() {
        spans.push(Span::styled("  ·  ", Style::default().fg(Color::DarkGray)));
        spans.push(Span::styled(
            state.gateway.clone(),
            Style::default().fg(Color::DarkGray),
        ));
    }
    Paragraph::new(Line::from(spans))
}

/// Transcript pane, following the tail unless the user has scrolled back.
///
/// Scroll math counts *logical* lines, not wrapped rows: a very long wrapped line can therefore
/// leave the viewport slightly off at the bottom. Good enough for a scrollback that follows the
/// tail by default; width-aware counting is the upgrade if it ever bites.
fn render_transcript(f: &mut Frame, area: ratatui::layout::Rect, state: &AppState) {
    let mut lines: Vec<Line> = Vec::new();
    for entry in &state.entries {
        push_entry(&mut lines, entry);
    }
    // The round in flight: reasoning first (dim, transient), then the answer as it streams.
    if !state.reasoning.is_empty() {
        for l in state.reasoning.lines() {
            lines.push(Line::from(Span::styled(
                format!("  {l}"),
                Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::ITALIC),
            )));
        }
    }
    if !state.streaming.is_empty() {
        for l in state.streaming.lines() {
            lines.push(Line::from(l.to_string()));
        }
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "  Ask anything. Enter sends · Alt+Enter newline · /help for commands",
            Style::default().fg(Color::DarkGray),
        )));
    }

    let total = lines.len() as u16;
    let max_top = total.saturating_sub(area.height);
    let top = max_top.saturating_sub(state.scroll);
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((top, 0)),
        area,
    );
}

fn push_entry(lines: &mut Vec<Line<'static>>, entry: &Entry) {
    match entry {
        Entry::User(text) => {
            lines.push(Line::from(""));
            for (i, l) in text.lines().enumerate() {
                // Only the first row gets the caret; continuation rows align under it so a
                // multi-line prompt reads as one block.
                let prefix = if i == 0 { "› " } else { "  " };
                lines.push(Line::from(Span::styled(
                    format!("{prefix}{l}"),
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                )));
            }
        }
        Entry::Assistant(text) => {
            lines.push(Line::from(""));
            for l in text.lines() {
                lines.push(Line::from(l.to_string()));
            }
        }
        Entry::Tool {
            name,
            target,
            band,
            stats,
            status,
        } => {
            let color = match status {
                ToolStatus::Running => Color::Yellow,
                ToolStatus::Ok => Color::Green,
                ToolStatus::Failed => Color::Red,
            };
            let mut spans = vec![
                Span::styled("  ● ", Style::default().fg(color)),
                Span::styled(name.clone(), Style::default().add_modifier(Modifier::BOLD)),
            ];
            if !target.is_empty() {
                spans.push(Span::styled(
                    format!("  {target}"),
                    Style::default().fg(Color::Blue),
                ));
            }
            let mut tail: Vec<String> = Vec::new();
            if !band.is_empty() {
                tail.push(band.clone());
            }
            if !stats.is_empty() {
                tail.push(stats.clone());
            }
            if !tail.is_empty() {
                spans.push(Span::styled(
                    format!("  [{}]", tail.join(" · ")),
                    Style::default().fg(Color::DarkGray),
                ));
            }
            lines.push(Line::from(spans));
        }
        Entry::Notice(text) => {
            // Notices can be multi-line (/help, /models listings); a Line must not carry
            // embedded newlines, so split here with continuation rows aligned under the dot.
            for (i, l) in text.lines().enumerate() {
                let prefix = if i == 0 { "  · " } else { "    " };
                lines.push(Line::from(Span::styled(
                    format!("{prefix}{l}"),
                    Style::default().fg(Color::DarkGray),
                )));
            }
        }
        Entry::Error(text) => {
            lines.push(Line::from(""));
            for l in text.lines() {
                lines.push(Line::from(Span::styled(
                    format!("  ✗ {l}"),
                    Style::default().fg(Color::Red),
                )));
            }
        }
    }
}

/// The composer. While a turn runs the box shows that Esc interrupts, rather than a prompt the
/// user cannot submit into — what the box shows always matches what typing will do.
fn composer_text(state: &AppState) -> Line<'static> {
    if state.stage.busy() {
        return Line::from(Span::styled(
            " esc to interrupt",
            Style::default().fg(Color::DarkGray),
        ));
    }
    Line::from(vec![
        Span::styled(" › ", Style::default().fg(Color::Cyan)),
        Span::raw(state.composer.clone()),
        Span::styled("▏", Style::default().fg(Color::Cyan)),
    ])
}

fn status(state: &AppState) -> Paragraph<'static> {
    if state.help {
        return Paragraph::new(Line::from(Span::styled(
            " /help /skills /config /models /model <id> /clear /quit  ·  PgUp/PgDn scroll  ·  Esc interrupt  ·  ^C quit",
            Style::default().fg(Color::DarkGray),
        )));
    }

    let mut spans = Vec::new();
    if state.stage.busy() {
        let frame = SPINNER[state.tick % SPINNER.len()];
        spans.push(Span::styled(
            format!(" {frame} {} ", state.stage.label()),
            Style::default().fg(Color::Yellow),
        ));
        spans.push(Span::styled(
            format!("{:.1}s", state.elapsed_ms as f64 / 1000.0),
            Style::default().fg(Color::DarkGray),
        ));
        if state.rounds > 0 {
            spans.push(Span::styled(
                format!("  ·  round {}", state.rounds),
                Style::default().fg(Color::DarkGray),
            ));
        }
    } else {
        spans.push(Span::styled(" ready ", Style::default().fg(Color::Green)));
    }

    let tokens = state.input_tokens + state.output_tokens;
    if tokens > 0 {
        spans.push(Span::styled(
            format!("  ·  {tokens} tokens"),
            Style::default().fg(Color::DarkGray),
        ));
    }
    if state.scroll > 0 {
        spans.push(Span::styled(
            format!("  ·  ↑{} (PgDn to follow)", state.scroll),
            Style::default().fg(Color::Yellow),
        ));
    }
    spans.push(Span::styled(
        "  ·  /help",
        Style::default().fg(Color::DarkGray),
    ));
    Paragraph::new(Line::from(spans))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::state::Stage;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn draw_sized(state: &AppState, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| render(f, state)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn draw(state: &AppState) -> String {
        draw_sized(state, 80, 24)
    }

    #[test]
    fn empty_session_shows_the_model_and_a_usage_hint() {
        let s = AppState::new("qwen-coder", "/home/me/proj");
        let screen = draw(&s);
        assert!(screen.contains("autocode"), "header present");
        assert!(screen.contains("qwen-coder"), "model shown");
        assert!(screen.contains("proj"), "workspace shown");
        assert!(
            screen.contains("Enter sends"),
            "a fresh session explains how to use itself"
        );
    }

    #[test]
    fn the_header_names_the_gateway_when_one_is_known() {
        let mut s = AppState::new("qwen-coder", "/home/me/proj");
        assert!(
            !draw(&s).contains("4000"),
            "an unknown gateway renders nothing, never a guessed default"
        );
        s.gateway = "192.168.0.157:4000".into();
        assert!(
            draw(&s).contains("192.168.0.157:4000"),
            "the gateway is visible at a glance"
        );
    }

    #[test]
    fn transcript_shows_prompt_answer_and_tool_line_with_target_and_band() {
        let mut s = AppState::new("m", "/ws");
        s.entries.push(Entry::User("fix the test".into()));
        s.entries.push(Entry::Assistant("Looking now.".into()));
        s.entries.push(Entry::Tool {
            name: "edit_file".into(),
            target: "src/lib.rs".into(),
            band: "direct".into(),
            stats: "+3 -1".into(),
            status: ToolStatus::Ok,
        });
        let screen = draw(&s);
        assert!(screen.contains("› fix the test"));
        assert!(screen.contains("Looking now."));
        assert!(screen.contains("edit_file"));
        assert!(screen.contains("src/lib.rs"), "the real target is shown");
        assert!(screen.contains("direct"), "the classify band is shown");
        assert!(screen.contains("+3 -1"));
    }

    #[test]
    fn a_running_turn_shows_the_interrupt_affordance_not_a_dead_prompt() {
        // The composer must never look editable while a turn is in flight — typing then does
        // something different from what the box implies.
        let mut s = AppState::new("m", "/ws");
        s.stage = Stage::Streaming;
        s.elapsed_ms = 2500;
        let screen = draw(&s);
        assert!(screen.contains("esc to interrupt"));
        assert!(
            screen.contains("responding"),
            "stage named in the status bar"
        );
        assert!(screen.contains("2.5s"), "elapsed time shown");
    }

    #[test]
    fn multiline_draft_grows_the_composer_so_every_row_is_visible() {
        let mut s = AppState::new("m", "/ws");
        s.composer = "line one\nline two\nline three".into();
        let screen = draw(&s);
        assert!(screen.contains("line one"));
        assert!(
            screen.contains("line three"),
            "the last row of a multi-line draft must not be hidden"
        );
    }

    #[test]
    fn slash_suggestions_render_as_a_selected_palette_above_the_composer() {
        use crate::tui::state::CommandSuggestion;
        let mut s = AppState::new("m", "/ws");
        s.composer = "/mo".into();
        s.suggestions.push(CommandSuggestion {
            command: "/model".into(),
            description: "switch model".into(),
        });
        let screen = draw(&s);
        assert!(screen.contains("/model"));
        assert!(screen.contains("switch model"));
        assert!(screen.contains("/mo"));
    }

    #[test]
    fn scrollback_indicator_appears_only_when_scrolled_off_the_tail() {
        let mut s = AppState::new("m", "/ws");
        assert!(!draw(&s).contains("PgDn to follow"));
        s.scroll = 4;
        assert!(draw(&s).contains("PgDn to follow"));
    }

    #[test]
    fn layout_holds_at_a_small_terminal() {
        // The regions are constraint-driven; at 40x12 they must all still be present and the
        // draw must not panic.
        let mut s = AppState::new("m", "/ws");
        s.entries.push(Entry::User("hi".into()));
        let small = draw_sized(&s, 40, 12);
        assert!(small.contains("autocode"), "header survives");
        assert!(small.contains("ready"), "status line survives");
    }

    #[test]
    fn help_replaces_the_status_line_with_the_command_list() {
        let mut s = AppState::new("m", "/ws");
        s.help = true;
        let screen = draw(&s);
        assert!(screen.contains("/quit"));
        assert!(screen.contains("/model"));
    }
}
