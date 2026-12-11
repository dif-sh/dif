//! Terminal prompts that more than one command uses.

use console::Term;
use std::io::IsTerminal;

/// True when a command can ask the person a question.
pub(crate) fn is_interactive(json: bool) -> bool {
    !json && Term::stderr().is_term() && std::io::stdin().is_terminal()
}

/// One-choice prompt. `None` when the person cancels.
pub(crate) fn pick(prompt: &str, items: &[String]) -> Option<usize> {
    let rows: Vec<(&str, &str)> = items.iter().map(|i| (i.as_str(), "")).collect();
    pick_with_hints(prompt, &rows)
}

/// As [`pick`]. Each row is a label and its hint.
pub(crate) fn pick_with_hints(prompt: &str, rows: &[(&str, &str)]) -> Option<usize> {
    let mut select = cliclack::select(prompt);
    for (i, (label, hint)) in rows.iter().enumerate() {
        select = select.item(i, label, hint);
    }
    select.initial_value(0).interact().ok()
}
