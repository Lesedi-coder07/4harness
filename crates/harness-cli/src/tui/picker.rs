//! Type-to-filter list behind `/model`.

/// Rows shown at once.
pub const VISIBLE: usize = 10;

pub struct Picker {
    models: Vec<String>,
    pub filter: String,
    selected: usize,
}

impl Picker {
    pub fn new(models: Vec<String>, current: &str) -> Self {
        let selected = models.iter().position(|m| m == current).unwrap_or(0);
        Self {
            models,
            filter: String::new(),
            selected,
        }
    }

    pub fn matches(&self) -> Vec<&str> {
        let needle = self.filter.to_ascii_lowercase();
        self.models
            .iter()
            .filter(|m| m.to_ascii_lowercase().contains(&needle))
            .map(String::as_str)
            .collect()
    }

    pub fn push(&mut self, text: &str) {
        self.filter.extend(
            text.chars()
                .filter(|c| !c.is_whitespace() && !c.is_control()),
        );
        self.selected = 0;
    }

    pub fn backspace(&mut self) {
        self.filter.pop();
        self.selected = 0;
    }

    pub fn up(&mut self) {
        let len = self.matches().len().max(1);
        self.selected = (self.selected + len - 1) % len;
    }

    pub fn down(&mut self) {
        let len = self.matches().len().max(1);
        self.selected = (self.selected + 1) % len;
    }

    /// The highlighted model, else the typed name so unlisted models stay reachable.
    pub fn choice(&self) -> Option<String> {
        match self.matches().get(self.selected) {
            Some(model) => Some((*model).to_string()),
            None => (!self.filter.is_empty()).then(|| self.filter.clone()),
        }
    }

    /// The scrolled slice of matches and the highlighted row within it.
    pub fn window(&self) -> (Vec<&str>, usize) {
        let matches = self.matches();
        let start = (self.selected + 1).saturating_sub(VISIBLE);
        let rows = matches.into_iter().skip(start).take(VISIBLE).collect();
        (rows, self.selected - start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker() -> Picker {
        let models = (0..15).map(|i| format!("gpt-{i}")).collect();
        Picker::new(models, "gpt-12")
    }

    #[test]
    fn starts_on_current_model_and_scrolls_to_it() {
        let p = picker();
        assert_eq!(p.choice().as_deref(), Some("gpt-12"));
        let (rows, selected) = p.window();
        assert_eq!(rows.len(), VISIBLE);
        assert_eq!(rows[selected], "gpt-12");
    }

    #[test]
    fn filter_narrows_wraps_and_falls_back_to_typed_name() {
        let mut p = picker();
        p.push("-1");
        assert_eq!(p.choice().as_deref(), Some("gpt-1"));
        p.up();
        assert_eq!(p.choice().as_deref(), Some("gpt-14"));
        p.push("zzz");
        assert_eq!(p.choice().as_deref(), Some("-1zzz"));
    }
}
