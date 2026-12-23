//! Inline renderer: finished output goes to normal scrollback, while a small
//! "live" region at the bottom is repainted in place.

use std::io::{self, Write};

use crossterm::{
    cursor::{MoveToColumn, MoveUp},
    queue,
    terminal::{self, BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate},
};

#[derive(Default)]
pub struct Screen {
    /// Column widths of the live rows above the cursor, as last painted.
    above: Vec<usize>,
}

impl Screen {
    pub fn size() -> (usize, usize) {
        let (w, h) = terminal::size().unwrap_or((80, 24));
        ((w as usize).max(20), (h as usize).max(8))
    }

    fn erase(&self, out: &mut impl Write) -> io::Result<()> {
        // A narrower terminal re-flows earlier rows onto several lines.
        let (w, _) = Self::size();
        let up: usize = self.above.iter().map(|&n| n.max(1).div_ceil(w)).sum();
        if up > 0 {
            queue!(out, MoveUp(up as u16))?;
        }
        queue!(out, MoveToColumn(0), Clear(ClearType::FromCursorDown))
    }

    /// Append `commit` to scrollback and repaint the live region.
    /// `cursor` is (row, column) within `live`.
    pub fn draw(
        &mut self,
        commit: &[String],
        live: &[(String, usize)],
        cursor: (usize, usize),
    ) -> io::Result<()> {
        let mut out = io::stdout().lock();
        queue!(out, BeginSynchronizedUpdate)?;
        self.erase(&mut out)?;
        for line in commit {
            write!(out, "{line}\r\n")?;
        }
        let (_, h) = Self::size();
        let skip = live.len().saturating_sub(h - 1);
        let live = &live[skip..];
        for (i, (line, _)) in live.iter().enumerate() {
            if i > 0 {
                write!(out, "\r\n")?;
            }
            write!(out, "{line}")?;
        }
        let row = cursor
            .0
            .saturating_sub(skip)
            .min(live.len().saturating_sub(1));
        let up = live.len().saturating_sub(1) - row;
        if up > 0 {
            queue!(out, MoveUp(up as u16))?;
        }
        queue!(out, MoveToColumn(cursor.1 as u16), EndSynchronizedUpdate)?;
        out.flush()?;
        self.above = live[..row].iter().map(|l| l.1).collect();
        Ok(())
    }

    /// Remove the live region, leaving the cursor where it began.
    pub fn close(&mut self) -> io::Result<()> {
        let mut out = io::stdout().lock();
        self.erase(&mut out)?;
        self.above.clear();
        out.flush()
    }

    pub fn clear_all(&mut self) -> io::Result<()> {
        let mut out = io::stdout().lock();
        write!(out, "\x1b[2J\x1b[3J\x1b[H")?;
        self.above.clear();
        out.flush()
    }
}
