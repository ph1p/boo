//! Shell-integration marks (OSC 133, `BOO_CMD`): prompts, command output, failed blocks.

use std::collections::HashMap;

use super::{CommandAbove, FailedBlock, Mark, MarkKind, Terminal, MARKS_MAX};

/// The first line of a command's output: the one after the command line.
fn output_line(output: Mark) -> u64 {
    output.line + u64::from(output.col > 0)
}

impl Terminal {
    pub(super) fn prune_marks(&mut self) {
        let dropped = self.dropped;
        self.marks.retain(|mark| mark.line >= dropped);
        self.commands.retain(|(line, _)| *line >= dropped);
    }

    /// Records a mark at the cursor; marks on the alternate screen are dropped.
    pub(super) fn add_mark(&mut self, kind: MarkKind) {
        if self.alt_screen() {
            return;
        }
        let (row, col) = self.cursor_screen_point();
        let line = self.dropped + row as u64;
        // A shell can report one boundary twice (its own OSC 133 and Boo's
        // `BOO_CMD`); keep one.
        if self.marks.last().is_some_and(|last| last.kind == kind && last.line == line) {
            return;
        }
        self.marks.push(Mark { kind, line, col });
        if self.marks.len() > MARKS_MAX {
            self.marks.drain(..self.marks.len() - MARKS_MAX);
        }
    }

    /// The screen row of absolute line `line`, if it is still kept.
    pub(super) fn mark_row(&self, line: u64) -> Option<usize> {
        let row = line.checked_sub(self.dropped)? as usize;
        (row < self.screen_rows()).then_some(row)
    }

    /// Screen rows where a prompt starts (shell integration), top to bottom.
    pub fn prompt_rows(&self) -> Vec<usize> {
        let mut rows: Vec<usize> = self
            .marks
            .iter()
            .filter(|mark| mark.kind == MarkKind::Prompt)
            .filter_map(|mark| self.mark_row(mark.line))
            .collect();
        rows.dedup();
        rows
    }

    /// Scrolls the previous (`up`) or next prompt to the top of the view,
    /// counting from the current top. Past the last prompt, going down shows
    /// the live screen. False when there is nowhere to go.
    pub fn scroll_to_prompt(&mut self, up: bool) -> bool {
        if self.alt_screen() {
            return false;
        }
        let top = self.viewport_top();
        let rows = self.prompt_rows();
        let target = if up {
            rows.iter().rev().find(|&&row| row < top).copied()
        } else {
            rows.iter().find(|&&row| row > top).copied()
        };
        match target {
            Some(row) => {
                let before = self.display_offset();
                self.scroll_to_row(row);
                self.display_offset() != before
            }
            None if !up && self.display_offset() != 0 => {
                self.scroll_to_bottom();
                true
            }
            None => false,
        }
    }

    /// The output of the last finished command that printed any (shell
    /// integration: from its `C` mark to its `D` mark), trailing blanks
    /// removed. `None` without one, or when its output is gone.
    pub fn last_command_output(&self) -> Option<String> {
        if self.alt_screen() {
            return None;
        }
        let last_col = self.grid.cols().saturating_sub(1);
        let mut end: Option<&Mark> = None;
        for mark in self.marks.iter().rev() {
            match (mark.kind, end) {
                (MarkKind::End(_), _) => end = Some(mark),
                (MarkKind::Output, Some(stop)) => {
                    end = None;
                    // Output starts on the line after the command line.
                    let start = if mark.col > 0 { (mark.line + 1, 0) } else { (mark.line, 0) };
                    let stop = match stop.col {
                        0 => match stop.line.checked_sub(1) {
                            Some(line) => (line, last_col),
                            None => continue,
                        },
                        col => (stop.line, col - 1),
                    };
                    if stop < start || stop.0 < self.dropped {
                        continue;
                    }
                    let start_row = self.mark_row(start.0.max(self.dropped)).unwrap_or(0);
                    let start_col = if start.0 < self.dropped { 0 } else { start.1 };
                    let Some(stop_row) = self.mark_row(stop.0) else { continue };
                    let text = self.screen_text((start_row, start_col), (stop_row, stop.1));
                    let text = text.trim_end();
                    if !text.is_empty() {
                        return Some(text.to_string());
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The finished command that failed whose block holds screen row `row`
    /// (from its prompt to its end mark), for the "Ask agent" pill. `None`
    /// on the alternate screen, for a passing or running command, and for a
    /// block with no command (Enter on an empty prompt keeps the last code).
    pub fn failed_block_at(&self, row: usize) -> Option<FailedBlock> {
        if self.alt_screen() {
            return None;
        }
        let line = self.dropped + row as u64;
        let (mut prompt, mut input, mut output) = (None::<Mark>, None::<Mark>, None::<Mark>);
        for mark in &self.marks {
            match mark.kind {
                MarkKind::Prompt => {
                    if mark.line > line {
                        return None;
                    }
                    (prompt, input, output) = (Some(*mark), None, None);
                }
                MarkKind::Input => input = Some(*mark),
                MarkKind::Output => output = Some(*mark),
                MarkKind::End(code) => {
                    // An end at column 0 shares its line with the next prompt.
                    let holds = mark.line > line || (mark.line == line && mark.col > 0);
                    if let Some(prompt) = prompt.filter(|_| holds) {
                        return self.failed_block(prompt, input, output?, *mark, code?);
                    }
                    (prompt, input, output) = (None, None, None);
                }
            }
        }
        None
    }

    fn failed_block(
        &self,
        prompt: Mark,
        input: Option<Mark>,
        output: Mark,
        end: Mark,
        code: i32,
    ) -> Option<FailedBlock> {
        if code == 0 {
            return None;
        }
        let command = self.command_of(input, output)?;
        let start = (output_line(output), 0);
        let output = self.before(end).map(|stop| self.text_between(start, stop)).unwrap_or_default();
        Some(FailedBlock { prompt_row: self.mark_row(prompt.line)?, command, output, exit_code: code })
    }

    /// The command that printed from `output` on, on one line: as the shell
    /// reported it, else as it stands on the screen after `input`.
    fn command_of(&self, input: Option<Mark>, output: Mark) -> Option<String> {
        let reported = self.commands.iter().rev().find(|(line, _)| *line == output.line).map(|(_, c)| c.clone());
        let command = match reported {
            Some(command) => command,
            None => self.text_between((input?.line, input?.col), self.before(output)?),
        };
        let command = command.split_whitespace().collect::<Vec<_>>().join(" ");
        (!command.is_empty()).then_some(command)
    }

    /// Screen rows where the prompt of a failed command starts, top to
    /// bottom. Empty on the alternate screen.
    pub fn failed_rows(&self) -> Vec<usize> {
        let mut rows = Vec::new();
        if self.alt_screen() {
            return rows;
        }
        let (mut prompt, mut ran) = (None, false);
        for mark in &self.marks {
            match mark.kind {
                MarkKind::Prompt => (prompt, ran) = (Some(mark.line), false),
                MarkKind::Input => {}
                MarkKind::Output => ran = true,
                MarkKind::End(code) => {
                    let failed = ran && code.is_some_and(|code| code != 0);
                    rows.extend(prompt.take().filter(|_| failed).and_then(|line| self.mark_row(line)));
                    ran = false;
                }
            }
        }
        rows
    }

    /// The command whose output holds screen row `row` while the command
    /// itself is above it. `None` on the alternate screen, and when its
    /// prompt has left the history.
    pub fn command_above(&self, row: usize) -> Option<CommandAbove> {
        if self.alt_screen() {
            return None;
        }
        let line = self.dropped + row as u64;
        let (mut prompt, mut input, mut output) = (None::<Mark>, None::<Mark>, None::<Mark>);
        let mut ended = None;
        for mark in &self.marks {
            match mark.kind {
                MarkKind::Prompt if mark.line > line => break,
                MarkKind::Prompt => (prompt, input, output) = (Some(*mark), None, None),
                MarkKind::Input => input = Some(*mark),
                MarkKind::Output => output = Some(*mark),
                MarkKind::End(code) => {
                    // An end at column 0 shares its line with the next prompt.
                    if mark.line > line || (mark.line == line && mark.col > 0) {
                        ended = Some(code);
                        break;
                    }
                    (prompt, input, output) = (None, None, None);
                }
            }
        }
        let output = output.filter(|output| output_line(*output) <= line)?;
        Some(CommandAbove {
            prompt_row: self.mark_row(prompt?.line).filter(|&prompt| prompt < row)?,
            command: self.command_of(input, output)?,
            exit_code: ended.flatten(),
            running: ended.is_none(),
        })
    }

    /// The cell just before `mark`: the end of the line above at column 0.
    fn before(&self, mark: Mark) -> Option<(u64, usize)> {
        match mark.col {
            0 => Some((mark.line.checked_sub(1)?, self.grid.cols().saturating_sub(1))),
            col => Some((mark.line, col - 1)),
        }
    }

    /// The text from absolute `(line, col)` `start` to `stop`, both kept,
    /// cut to the lines still held; trailing blanks removed.
    fn text_between(&self, start: (u64, usize), stop: (u64, usize)) -> String {
        if stop < start || stop.0 < self.dropped {
            return String::new();
        }
        let start_row = self.mark_row(start.0.max(self.dropped)).unwrap_or(0);
        let start_col = if start.0 < self.dropped { 0 } else { start.1 };
        let Some(stop_row) = self.mark_row(stop.0) else { return String::new() };
        self.screen_text((start_row, start_col), (stop_row, stop.1)).trim_end().to_string()
    }

    /// Clears the history and moves the current prompt (or the cursor's
    /// line) to the top of the screen. False on the alternate screen.
    pub fn clear_scrollback(&mut self) -> bool {
        if self.alt_screen() {
            return false;
        }
        self.grid.scroll_bottom();
        let history = self.history_size();
        let cursor_row = self.cursor_screen_point().0;
        let top = self
            .prompt_rows()
            .into_iter()
            .rev()
            .find(|&row| row <= cursor_row)
            .filter(|&row| row >= history)
            .unwrap_or(cursor_row);
        self.grid.clear_history(top - history);
        self.dropped += top as u64;
        self.prune_marks();
        self.collect_events();
        self.touch_all();
        true
    }
    /// The cursor-relative place of each mark: how many logical (unwrapped)
    /// lines above the cursor's its line is, and its cell offset in that
    /// line. A reflow keeps both, so `remap_marks` can find the mark again.
    /// `None` for a mark that is gone or below the cursor.
    pub(super) fn mark_places(&self) -> Vec<Option<(usize, usize)>> {
        let (cursor, _) = self.cursor_screen_point();
        let cols = self.size().cols as usize;
        let rows: Vec<Option<usize>> = self.marks.iter().map(|mark| self.mark_row(mark.line)).collect();
        let Some(top) = rows.iter().flatten().copied().filter(|&row| row <= cursor).min() else {
            return vec![None; rows.len()];
        };
        // For rows `top..=cursor`: the logical line above the cursor's and
        // the first row of that line.
        let mut lines = vec![(0, 0); cursor - top + 1];
        let mut above = 0;
        let mut row = cursor;
        loop {
            let start = self.logical_start(row);
            for r in start.max(top)..=row {
                lines[r - top] = (above, start);
            }
            if start <= top {
                break;
            }
            row = start - 1;
            above += 1;
        }
        self.marks
            .iter()
            .zip(rows)
            .map(|(mark, row)| {
                let row = row.filter(|&row| row <= cursor)?;
                let (above, start) = lines[row - top];
                Some((above, (row - start) * cols + mark.col))
            })
            .collect()
    }

    /// Moves the marks, and the commands on them, to the places
    /// `mark_places` took before a reflow. Marks whose lines fell out of
    /// the history are dropped.
    pub(super) fn remap_marks(&mut self, places: Vec<Option<(usize, usize)>>) {
        let (cursor, _) = self.cursor_screen_point();
        let cols = (self.size().cols as usize).max(1);
        let last = self.screen_rows().saturating_sub(1);
        let deepest = places.iter().flatten().map(|&(above, _)| above).max().unwrap_or(0);
        // The first row of each logical line above the cursor's, nearest first.
        let mut starts = Vec::new();
        let mut row = cursor;
        while starts.len() <= deepest {
            let start = self.logical_start(row);
            starts.push(start);
            if start == 0 {
                break;
            }
            row = start - 1;
        }
        let dropped = self.dropped;
        // Old line to new line (`None`: gone) of the output marks, which the
        // commands hang on.
        let mut moved = HashMap::new();
        let mut kept = Vec::with_capacity(self.marks.len());
        for (mark, place) in self.marks.drain(..).zip(places) {
            let Some((above, offset)) = place else {
                // Below the cursor: nothing to anchor on; keep it as it was.
                kept.push(mark);
                continue;
            };
            let Some(&start) = starts.get(above) else {
                if mark.kind == MarkKind::Output {
                    moved.insert(mark.line, None);
                }
                continue;
            };
            let row = (start + offset / cols).min(last);
            let line = dropped + row as u64;
            if mark.kind == MarkKind::Output {
                moved.insert(mark.line, Some(line));
            }
            kept.push(Mark { line, col: offset % cols, ..mark });
        }
        self.marks = kept;
        self.commands.retain_mut(|(line, _)| match moved.get(line) {
            Some(Some(new)) => {
                *line = *new;
                true
            }
            Some(None) => false,
            None => true,
        });
    }

    /// The first row of the logical line that holds screen row `row`.
    fn logical_start(&self, mut row: usize) -> usize {
        while row > 0 && self.wraps(row - 1) {
            row -= 1;
        }
        row
    }
}
